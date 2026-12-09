use crate::{models::PluginRecord, plugins, storage::Result};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};
use walkdir::WalkDir;

const SAVE_DELAY: Duration = Duration::from_millis(650);
const WATCH_RETRY_DELAY: Duration = Duration::from_secs(2);

#[derive(Clone, Serialize)]
pub struct DevelopmentChange {
    pub id: String,
    pub error: Option<String>,
}

enum Message {
    Refresh(std::sync::Arc<[PluginRecord]>),
    Changed(notify::Result<Event>),
    Stop,
}

pub struct DevelopmentWatch {
    sender: mpsc::Sender<Message>,
    pending: Arc<Mutex<BTreeMap<String, DevelopmentChange>>>,
}

struct Source {
    manifest_only: bool,
    path: PathBuf,
    observed: Result<[u8; 32]>,
    changed_at: Option<Instant>,
    report_recovery: bool,
}

#[cfg(test)]
fn fingerprint(root: &Path) -> Result<[u8; 32]> {
    fingerprint_mode(root, false)
}
fn fingerprint_mode(root: &Path, manifest_only: bool) -> Result<[u8; 32]> {
    if manifest_only {
        let (path, _) = bbar_plugin_protocol::package::manifest_path(root)?;
        return std::fs::read(path)
            .map(|bytes| Sha256::digest(&bytes).into())
            .map_err(|e| e.to_string());
    }
    if !root.is_dir() {
        return Err("开发目录不存在或不可访问；恢复目录后会重新检查".into());
    }
    let mut hash = Sha256::new();
    let mut total = 0;
    let mut buffer = [0u8; 32 * 1024];
    for (index, entry) in WalkDir::new(root)
        .min_depth(1)
        .sort_by_file_name()
        .into_iter()
        .enumerate()
    {
        let entry = entry.map_err(|e| e.to_string())?;
        if index >= plugins::MAX_ENTRIES {
            return Err("开发目录文件数超过限制".into());
        }
        if entry.file_type().is_symlink() {
            return Err("开发目录不支持符号链接".into());
        }
        let relative = entry.path().strip_prefix(root).map_err(|e| e.to_string())?;
        let name = relative.to_string_lossy();
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update([u8::from(entry.file_type().is_file())]);
        if entry.file_type().is_file() {
            let size = entry.metadata().map_err(|e| e.to_string())?.len();
            total += size;
            if size > plugins::MAX_RESOURCE_BYTES || total > plugins::MAX_PACKAGE_BYTES {
                return Err("开发目录超过大小限制".into());
            }
            hash.update(size.to_le_bytes());
            let mut file = fs::File::open(entry.path())
                .map_err(|e| e.to_string())?
                .take(plugins::MAX_RESOURCE_BYTES + 1);
            let mut read = 0;
            loop {
                let count = file.read(&mut buffer).map_err(|e| e.to_string())?;
                if count == 0 {
                    break;
                }
                read += count as u64;
                hash.update(&buffer[..count]);
            }
            if read != size {
                return Err("文件仍在写入，等待下次保存后重试".into());
            }
        }
    }
    Ok(hash.finalize().into())
}

fn changes_source(event: &Event, path: &Path) -> bool {
    matches!(
        event.kind,
        EventKind::Any | EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
    ) && event
        .paths
        .iter()
        .any(|changed| path_starts_with(changed, path) || path_starts_with(path, changed))
}

fn comparable_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    }
    #[cfg(target_os = "macos")]
    {
        // FSEvents resolves /var and /tmp through /private. Resolve the closest
        // existing ancestor too, so deletion/rename events still match sources.
        for ancestor in path.ancestors() {
            if let Ok(canonical) = ancestor.canonicalize() {
                return canonical.join(path.strip_prefix(ancestor).unwrap());
            }
        }
        path.to_path_buf()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        path.to_path_buf()
    }
}

fn path_starts_with(path: &Path, root: &Path) -> bool {
    comparable_path(path).starts_with(comparable_path(root))
}

fn sync_watches(
    watcher: &mut RecommendedWatcher,
    watched: &mut HashMap<PathBuf, RecursiveMode>,
    sources: &mut HashMap<String, Source>,
) -> HashMap<PathBuf, String> {
    let mut paths = HashMap::new();
    for source in sources.values() {
        if let Some(parent) = source.path.parent() {
            paths
                .entry(parent.to_path_buf())
                .or_insert(RecursiveMode::NonRecursive);
        }
        if source.path.is_dir() {
            paths.insert(source.path.clone(), RecursiveMode::Recursive);
        }
    }
    let removed: Vec<_> = watched
        .iter()
        .filter(|(path, mode)| paths.get(*path) != Some(*mode) || !path.is_dir())
        .map(|(path, _)| path.clone())
        .collect();
    for path in removed {
        let _ = watcher.unwatch(&path);
        watched.remove(&path);
        for source in sources.values_mut() {
            if path_starts_with(&source.path, &path) {
                source.changed_at.get_or_insert_with(Instant::now);
            }
        }
    }
    let mut failures = HashMap::new();
    for (path, mode) in paths {
        if watched.get(&path) == Some(&mode) {
            continue;
        }
        match watcher.watch(&path, mode) {
            Ok(()) => {
                for source in sources.values_mut() {
                    if path_starts_with(&source.path, &path) {
                        source.changed_at.get_or_insert_with(Instant::now);
                    }
                }
                watched.insert(path, mode);
            }
            Err(error) => {
                failures.insert(path, error.to_string());
            }
        }
    }
    failures
}

impl DevelopmentWatch {
    pub fn new(app: AppHandle) -> Self {
        let (sender, receiver) = mpsc::channel();
        let pending = Arc::new(Mutex::new(BTreeMap::new()));
        let queue = pending.clone();
        let callback_sender = sender.clone();
        std::thread::spawn(move || {
            let mut sources: HashMap<String, Source> = HashMap::new();
            let mut watcher: Option<RecommendedWatcher> = None;
            let mut watched: HashMap<PathBuf, RecursiveMode> = HashMap::new();
            let mut watch_failures: HashMap<PathBuf, String> = HashMap::new();
            let mut watcher_failure = None;
            let mut checked_at = Instant::now();
            let publish = |id: &str, error: Option<String>| {
                if let Some(message) = &error {
                    let _ = app
                        .state::<crate::commands::AppState>()
                        .store
                        .lock()
                        .unwrap()
                        .append_plugin_log(id, "error", "host", message);
                }
                queue.lock().unwrap().insert(
                    id.into(),
                    DevelopmentChange {
                        id: id.into(),
                        error,
                    },
                );
                let _ = app.emit_to("main", "development-changed", ());
            };
            loop {
                let mut rebuild = false;
                match receiver.recv_timeout(Duration::from_millis(100)) {
                    Ok(Message::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Ok(Message::Refresh(records)) => {
                        let mut next = HashMap::new();
                        for record in records.iter().filter(|p| p.runnable() && p.auto_reload) {
                            let Some(path) = record.development_path.clone() else {
                                continue;
                            };
                            let source = match sources.remove(&record.manifest.id) {
                                Some(source)
                                    if comparable_path(&source.path) == comparable_path(&path)
                                        && source.manifest_only
                                            == record.manifest.development.is_some() =>
                                {
                                    source
                                }
                                _ => Source {
                                    manifest_only: record.manifest.development.is_some(),
                                    path,
                                    observed: fingerprint_mode(
                                        &record.root,
                                        record.manifest.development.is_some(),
                                    ),
                                    changed_at: Some(Instant::now()),
                                    report_recovery: false,
                                },
                            };
                            next.insert(record.manifest.id.clone(), source);
                        }
                        sources = next;
                        queue
                            .lock()
                            .unwrap()
                            .retain(|id, _| sources.contains_key(id));
                        rebuild = true;
                    }
                    Ok(Message::Changed(Ok(event))) => {
                        for source in sources.values_mut() {
                            if changes_source(&event, &source.path)
                                && (!source.manifest_only
                                    || event.paths.iter().any(|path| {
                                        path.file_name().is_some_and(|name| {
                                            bbar_plugin_protocol::package::MANIFEST_FILES
                                                .iter()
                                                .any(|manifest| name == *manifest)
                                        }) || comparable_path(path) == comparable_path(&source.path)
                                    }))
                            {
                                source.changed_at = Some(Instant::now());
                                if event
                                    .paths
                                    .iter()
                                    .any(|changed| path_starts_with(&source.path, changed))
                                {
                                    rebuild = true;
                                }
                            }
                        }
                        if rebuild {
                            let replaced: Vec<_> = watched
                                .keys()
                                .filter(|path| {
                                    event
                                        .paths
                                        .iter()
                                        .any(|changed| path_starts_with(path, changed))
                                })
                                .cloned()
                                .collect();
                            for path in replaced {
                                if let Some(watcher) = &mut watcher {
                                    let _ = watcher.unwatch(&path);
                                }
                                watched.remove(&path);
                            }
                        }
                    }
                    Ok(Message::Changed(Err(error))) => {
                        for (id, source) in &sources {
                            if error.paths.is_empty()
                                || error
                                    .paths
                                    .iter()
                                    .any(|path| path_starts_with(&source.path, path))
                            {
                                publish(id, Some(format!("目录监听失败：{error}")));
                            }
                        }
                        let failed: Vec<_> = watched
                            .keys()
                            .filter(|path| {
                                error.paths.is_empty()
                                    || error
                                        .paths
                                        .iter()
                                        .any(|failed| path_starts_with(path, failed))
                            })
                            .cloned()
                            .collect();
                        for path in failed {
                            if let Some(watcher) = &mut watcher {
                                let _ = watcher.unwatch(&path);
                            }
                            watched.remove(&path);
                            watch_failures.insert(path, error.to_string());
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => (),
                }
                if rebuild || checked_at.elapsed() >= WATCH_RETRY_DELAY {
                    checked_at = Instant::now();
                    if sources.is_empty() {
                        watcher = None;
                        watched.clear();
                        watch_failures.clear();
                        watcher_failure = None;
                    } else if watcher.is_none() {
                        let sender = callback_sender.clone();
                        match notify::recommended_watcher(move |event| {
                            let _ = sender.send(Message::Changed(event));
                        }) {
                            Ok(created) => {
                                watcher = Some(created);
                                if watcher_failure.is_some() {
                                    for source in sources.values_mut() {
                                        source.report_recovery = true;
                                    }
                                }
                                watcher_failure = None;
                            }
                            Err(error) => {
                                let message = format!("无法监听开发目录，将自动重试：{error}");
                                if watcher_failure.as_ref() != Some(&message) {
                                    for id in sources.keys() {
                                        publish(id, Some(message.clone()));
                                    }
                                    watcher_failure = Some(message);
                                }
                            }
                        }
                    }
                    if let Some(watcher) = &mut watcher {
                        let failures = sync_watches(watcher, &mut watched, &mut sources);
                        for source in sources.values_mut() {
                            if watch_failures.keys().any(|path| {
                                !failures.contains_key(path)
                                    && watched.contains_key(path)
                                    && path_starts_with(&source.path, path)
                            }) {
                                source.report_recovery = true;
                                source.changed_at.get_or_insert_with(Instant::now);
                            }
                        }
                        for (path, error) in &failures {
                            if watch_failures.get(path) != Some(error) {
                                for (id, source) in &sources {
                                    if path_starts_with(&source.path, path) {
                                        publish(
                                            id,
                                            Some(format!("无法监听开发目录，将自动重试：{error}")),
                                        );
                                    }
                                }
                            }
                        }
                        watch_failures = failures;
                    }
                }
                for (id, source) in &mut sources {
                    if source
                        .changed_at
                        .is_some_and(|changed| changed.elapsed() >= SAVE_DELAY)
                    {
                        source.changed_at = None;
                        let current = fingerprint_mode(&source.path, source.manifest_only);
                        if current != source.observed || source.report_recovery {
                            let error = current.as_ref().err().cloned();
                            source.observed = current;
                            source.report_recovery = false;
                            publish(id, error);
                        }
                    }
                }
            }
        });
        Self { sender, pending }
    }

    pub fn refresh(&self, records: std::sync::Arc<[PluginRecord]>) {
        let _ = self.sender.send(Message::Refresh(records));
    }

    pub fn take_changes(&self) -> Vec<DevelopmentChange> {
        std::mem::take(&mut *self.pending.lock().unwrap())
            .into_values()
            .collect()
    }

    pub fn stop(&self) {
        let _ = self.sender.send(Message::Stop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, CreateKind, ModifyKind};

    fn source(path: PathBuf) -> Source {
        Source {
            manifest_only: false,
            observed: fingerprint(&path),
            path,
            changed_at: None,
            report_recovery: false,
        }
    }

    fn wait_for_path(receiver: &mpsc::Receiver<notify::Result<Event>>, path: &Path) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let event = receiver
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("expected filesystem event")
                .expect("valid filesystem event");
            if event
                .paths
                .iter()
                .any(|changed| comparable_path(changed) == comparable_path(path))
            {
                return;
            }
        }
    }

    #[test]
    fn observes_content_rename_and_deletion_but_not_identical_writes() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("app.js");
        fs::write(&first, "first").unwrap();
        let baseline = fingerprint(root.path()).unwrap();
        fs::write(&first, "first").unwrap();
        assert_eq!(fingerprint(root.path()).unwrap(), baseline);
        fs::write(&first, "other").unwrap();
        assert_ne!(fingerprint(root.path()).unwrap(), baseline);
        let changed = fingerprint(root.path()).unwrap();
        fs::rename(&first, root.path().join("renamed.js")).unwrap();
        assert_ne!(fingerprint(root.path()).unwrap(), changed);
        fs::remove_file(root.path().join("renamed.js")).unwrap();
        assert_ne!(fingerprint(root.path()).unwrap(), baseline);
    }

    #[test]
    fn filters_read_events_and_sibling_directories_but_detects_root_replacement() {
        let root = Path::new("plugins/source");
        let event = Event::new(EventKind::Access(AccessKind::Any)).add_path(root.join("app.js"));
        assert!(!changes_source(&event, root));
        let event = Event::new(EventKind::Modify(ModifyKind::Any))
            .add_path(PathBuf::from("plugins/other/app.js"));
        assert!(!changes_source(&event, root));
        let event = Event::new(EventKind::Create(CreateKind::Folder)).add_path(root.into());
        assert!(changes_source(&event, root));
        let event =
            Event::new(EventKind::Modify(ModifyKind::Any)).add_path(root.join("assets/style.css"));
        assert!(changes_source(&event, root));
    }

    #[test]
    fn one_missing_parent_does_not_drop_other_watches_and_recovers_on_retry() {
        let temporary = tempfile::tempdir().unwrap();
        let healthy = temporary.path().join("healthy");
        let missing = temporary.path().join("missing-parent").join("plugin");
        fs::create_dir(&healthy).unwrap();
        let mut sources = HashMap::from([
            ("healthy".into(), source(healthy.clone())),
            ("missing".into(), source(missing.clone())),
        ]);
        let (sender, receiver) = mpsc::channel();
        let mut watcher = notify::recommended_watcher(move |event| {
            let _ = sender.send(event);
        })
        .unwrap();
        let mut watched = HashMap::new();
        let failures = sync_watches(&mut watcher, &mut watched, &mut sources);
        assert!(failures.contains_key(missing.parent().unwrap()));
        assert_eq!(watched.get(&healthy), Some(&RecursiveMode::Recursive));
        let healthy_file = healthy.join("app.js");
        fs::write(&healthy_file, "first save").unwrap();
        wait_for_path(&receiver, &healthy_file);

        let failures = sync_watches(&mut watcher, &mut watched, &mut sources);
        assert!(failures.contains_key(missing.parent().unwrap()));
        fs::write(&healthy_file, "still watched after a failed retry").unwrap();
        wait_for_path(&receiver, &healthy_file);

        fs::create_dir_all(&missing).unwrap();
        assert!(sync_watches(&mut watcher, &mut watched, &mut sources).is_empty());
        assert_eq!(watched.get(&missing), Some(&RecursiveMode::Recursive));
        assert!(sources["missing"].changed_at.is_some());
        let recovered_file = missing.join("app.js");
        fs::write(&recovered_file, "recovered").unwrap();
        wait_for_path(&receiver, &recovered_file);

        sources.remove("healthy");
        sync_watches(&mut watcher, &mut watched, &mut sources);
        assert!(!watched.contains_key(&healthy));
        assert_eq!(watched.get(&missing), Some(&RecursiveMode::Recursive));
    }

    #[test]
    fn removing_and_recreating_a_source_restores_its_recursive_watch() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("plugin");
        fs::create_dir(&root).unwrap();
        let mut sources = HashMap::from([("plugin".into(), source(root.clone()))]);
        let (sender, receiver) = mpsc::channel();
        let mut watcher = notify::recommended_watcher(move |event| {
            let _ = sender.send(event);
        })
        .unwrap();
        let mut watched = HashMap::new();
        assert!(sync_watches(&mut watcher, &mut watched, &mut sources).is_empty());
        fs::remove_dir(&root).unwrap();
        assert!(sync_watches(&mut watcher, &mut watched, &mut sources).is_empty());
        assert!(!watched.contains_key(&root));
        assert!(watched.contains_key(temporary.path()));

        fs::create_dir(&root).unwrap();
        assert!(sync_watches(&mut watcher, &mut watched, &mut sources).is_empty());
        let nested = root.join("assets");
        fs::create_dir(&nested).unwrap();
        let file = nested.join("style.css");
        fs::write(&file, "body {}").unwrap();
        wait_for_path(&receiver, &file);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_event_paths_match_aliases_after_deletion_without_folding_case() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("Plugin");
        fs::create_dir(&source).unwrap();
        let real = source.canonicalize().unwrap();
        fs::remove_dir(&source).unwrap();
        assert_eq!(comparable_path(&source), comparable_path(&real));
        let removed =
            Event::new(EventKind::Remove(notify::event::RemoveKind::Folder)).add_path(real.clone());
        assert!(changes_source(&removed, &source));
        assert_ne!(
            comparable_path(&source),
            comparable_path(&source.with_file_name("plugin"))
        );
        assert!(!path_starts_with(
            &real.with_file_name("Plugin-other"),
            &source
        ));
    }

    #[cfg(windows)]
    #[test]
    fn windows_event_paths_match_case_changes_without_matching_sibling_prefixes() {
        let root = Path::new(r"C:\Workspace\Plugin");
        let recreated = PathBuf::from(r"c:\WORKSPACE\plugin");
        let event = Event::new(EventKind::Create(CreateKind::Folder)).add_path(recreated.clone());
        assert!(changes_source(&event, root));
        assert!(path_starts_with(root, &recreated));
        assert_eq!(comparable_path(root), comparable_path(&recreated));
        let event = Event::new(EventKind::Modify(ModifyKind::Any))
            .add_path(recreated.join("assets/app.js"));
        assert!(changes_source(&event, root));
        let sibling = Path::new(r"c:\workspace\plugin-other\app.js");
        assert!(!changes_source(
            &Event::new(EventKind::Create(CreateKind::File)).add_path(sibling.into()),
            root
        ));
    }
}
