use crate::commands::AppState;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
#[cfg(target_os = "macos")]
use std::path::Path;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Default)]
pub struct Monitor {
    scan: Mutex<()>,
    sender: Mutex<Option<SyncSender<()>>>,
    stopping: AtomicBool,
    rescan_pending: Arc<AtomicBool>,
}

#[derive(Clone)]
struct Invalidation {
    sender: SyncSender<()>,
    pending: Arc<AtomicBool>,
}

impl Invalidation {
    fn notify(&self) {
        self.pending.store(true, Ordering::Release);
        let _ = self.sender.try_send(());
    }
}

pub fn refresh(app: &AppHandle) {
    refresh_inner(app, true, true);
}

fn refresh_inner(app: &AppHandle, force: bool, refresh_unknown: bool) {
    let state = app.state::<AppState>();
    // Automatic and manual scans share one lock so older results cannot win a race.
    let _scan = state.app_monitor.scan.lock().unwrap();
    if state.app_monitor.stopping.load(Ordering::Acquire) {
        return;
    }
    state
        .app_monitor
        .rescan_pending
        .store(false, Ordering::Release);
    let mut entries = super::discover();
    let mut current = state.apps.lock().unwrap();
    let previous: HashMap<_, _> = current
        .iter()
        .map(|entry| (&entry.command.id, entry))
        .collect();
    for entry in &mut entries {
        if let Some(previous) = previous.get(&entry.command.id)
            && previous.path == entry.path
        {
            entry.command.icon = previous.command.icon.clone();
        }
    }
    let catalog_changed = *current != entries;
    if catalog_changed {
        *current = entries.clone();
    }
    drop(current);
    if catalog_changed {
        crate::commands::catalog_changed(app);
        if let Err(error) = super::cache::save(&state.data_dir, &entries) {
            crate::host_error!("应用索引缓存保存失败：{error}");
        }
    }

    // Names and launch paths are usable before Windows extracts all high-resolution icons.
    let mut icons = HashMap::new();
    let mut icons_changed = false;
    let mut stamps = super::icon_cache::load(&state.data_dir);
    let entry_ids: std::collections::HashSet<&str> = entries
        .iter()
        .map(|entry| entry.command.id.as_str())
        .collect();
    let before_stamps = stamps.len();
    stamps.retain(|id, _| entry_ids.contains(id.as_str()));
    let mut stamps_changed = stamps.len() != before_stamps;
    let mut extracted = 0;
    let started = Instant::now();
    let mut published_at = Instant::now();
    let mut order: Vec<_> = (0..entries.len()).collect();
    order.sort_by_key(|&index| entries[index].command.icon.is_some());
    #[cfg(windows)]
    let mut worker = None;
    for index in order {
        if state.app_monitor.stopping.load(Ordering::Acquire) {
            return;
        }
        // New installations take priority over finishing the previous batch of icons.
        if state.app_monitor.rescan_pending.load(Ordering::Acquire) {
            break;
        }
        let entry = &mut entries[index];
        let stamp = super::icon_cache::Stamp::capture(&entry.path);
        if !force
            && entry.command.icon.is_some()
            && stamps
                .get(&entry.command.id)
                .is_some_and(|old| old.reusable(&stamp, refresh_unknown))
        {
            continue;
        }
        extracted += 1;
        #[cfg(windows)]
        let icon = {
            use crate::isolated_worker::{Request, TIMEOUT, Worker};
            if worker.is_none() {
                match Worker::start() {
                    Ok(started) => worker = Some(started),
                    Err(error) => {
                        crate::host_error!("图标工作进程启动失败：{error}");
                        break;
                    }
                }
            }
            match worker.as_mut().unwrap().call(
                &Request::Icon {
                    path: entry.path.clone(),
                },
                TIMEOUT,
                || {
                    state.app_monitor.stopping.load(Ordering::Acquire)
                        || state.app_monitor.rescan_pending.load(Ordering::Acquire)
                },
            ) {
                Ok(value) => value.as_str().map(str::to_owned),
                Err(error) => {
                    crate::host_error!("图标工作进程停止：{error}");
                    break;
                }
            }
        };
        #[cfg(not(windows))]
        let icon = super::icon(&entry.path);
        if let Some(icon) = icon {
            stamps.insert(entry.command.id.clone(), stamp);
            stamps_changed = true;
            if entry.command.icon.as_deref() != Some(icon.as_str()) {
                icons_changed = true;
                entry.command.icon = Some(icon.clone().into());
                icons.insert(entry.command.id.clone(), icon);
            }
        }
        if published_at.elapsed() >= Duration::from_millis(100) {
            publish_icons(app, &icons);
            icons.clear();
            published_at = Instant::now();
        }
    }
    publish_icons(app, &icons);
    if icons_changed && let Err(error) = super::cache::save(&state.data_dir, &entries) {
        crate::host_error!("应用索引缓存保存失败：{error}");
        return;
    }
    if stamps_changed && let Err(error) = super::icon_cache::save(&state.data_dir, &stamps) {
        crate::host_error!("应用图标状态保存失败：{error}");
    }
    crate::host_error!(
        "应用图标扫描：{extracted}/{} 项，{} ms",
        entries.len(),
        started.elapsed().as_millis()
    );
}

fn publish_icons(app: &AppHandle, icons: &HashMap<String, String>) {
    if icons.is_empty() {
        return;
    }
    let state = app.state::<AppState>();
    for entry in state.apps.lock().unwrap().iter_mut() {
        if let Some(icon) = icons.get(&entry.command.id) {
            entry.command.icon = Some(icon.clone().into());
        }
    }
    let _ = app.emit_to("main", "app-icons-changed", icons);
}

fn changes_apps(event: &Event) -> bool {
    // A renamed or removed directory can contain shortcuts, even if its name has an extension.
    if matches!(
        event.kind,
        EventKind::Create(_)
            | EventKind::Remove(_)
            | EventKind::Modify(notify::event::ModifyKind::Name(_))
    ) {
        return true;
    }
    if !matches!(event.kind, EventKind::Modify(_) | EventKind::Any) {
        return false;
    }
    #[cfg(target_os = "macos")]
    if event.paths.iter().any(|path| {
        path.components().any(|part| {
            Path::new(part.as_os_str())
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        })
    }) {
        return true;
    }
    event.paths.iter().any(
        |path| match path.extension().and_then(|value| value.to_str()) {
            Some(extension) => ["lnk", "exe", "url"]
                .iter()
                .any(|value| extension.eq_ignore_ascii_case(value)),
            None => false,
        },
    )
}

fn watch_shortcuts(invalidation: Invalidation) -> notify::Result<RecommendedWatcher> {
    let mut watcher =
        notify::recommended_watcher(move |event: notify::Result<Event>| match event {
            Ok(event) if changes_apps(&event) => {
                invalidation.notify();
            }
            Err(error) => {
                crate::host_error!("应用目录监听失败：{error}");
                invalidation.notify();
            }
            _ => {}
        })?;
    for (path, depth, _) in super::discovery_roots() {
        if !path.is_dir() {
            continue;
        }
        let mode = if depth == 1 {
            RecursiveMode::NonRecursive
        } else {
            RecursiveMode::Recursive
        };
        if let Err(error) = watcher.watch(&path, mode) {
            crate::host_error!("无法监听应用目录 {}：{error}", path.display());
        }
    }
    Ok(watcher)
}

pub fn start(app: &AppHandle) {
    let (sender, receiver) = mpsc::sync_channel(1);
    *app.state::<AppState>().app_monitor.sender.lock().unwrap() = Some(sender.clone());
    let invalidation = Invalidation {
        sender,
        pending: app.state::<AppState>().app_monitor.rescan_pending.clone(),
    };
    let app = app.clone();
    std::thread::spawn(move || {
        #[cfg(windows)]
        let _com = {
            use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
            super::ComApartment(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
        };
        let _shortcuts = watch_shortcuts(invalidation.clone())
            .map_err(|error| crate::host_error!("应用目录监听启动失败：{error}"));
        #[cfg(windows)]
        let _packages = PackageWatch::new(invalidation)
            .map_err(|error| crate::host_error!("商店应用监听启动失败：{error}"));
        refresh_inner(&app, false, false);
        while receiver.recv().is_ok() {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !app
                .state::<AppState>()
                .app_monitor
                .stopping
                .load(Ordering::Acquire)
                && Instant::now() < deadline
                && receiver.recv_timeout(Duration::from_millis(400)).is_ok()
            {
                std::hint::spin_loop()
            }
            if app
                .state::<AppState>()
                .app_monitor
                .stopping
                .load(Ordering::Acquire)
            {
                break;
            }
            refresh_inner(&app, false, true);
        }
    });
}

pub fn stop(app: &AppHandle) {
    let state = app.state::<AppState>();
    state.app_monitor.stopping.store(true, Ordering::Release);
    if let Some(sender) = state.app_monitor.sender.lock().unwrap().take() {
        let _ = sender.try_send(());
    }
}

#[cfg(windows)]
struct PackageWatch {
    catalog: windows::ApplicationModel::PackageCatalog,
    tokens: [Option<i64>; 3],
}

#[cfg(windows)]
impl PackageWatch {
    fn new(invalidation: Invalidation) -> windows::core::Result<Self> {
        use windows::{ApplicationModel::*, Foundation::TypedEventHandler};
        let mut watch = Self {
            catalog: PackageCatalog::OpenForCurrentUser()?,
            tokens: [None; 3],
        };
        let installing = invalidation.clone();
        watch.tokens[0] =
            Some(watch.catalog.PackageInstalling(&TypedEventHandler::<
                PackageCatalog,
                PackageInstallingEventArgs,
            >::new(move |_, event| {
                if let Some(event) = event.as_ref()
                    && event.IsComplete()?
                {
                    installing.notify();
                }
                Ok(())
            }))?);
        let updating = invalidation.clone();
        watch.tokens[1] =
            Some(watch.catalog.PackageUpdating(&TypedEventHandler::<
                PackageCatalog,
                PackageUpdatingEventArgs,
            >::new(move |_, event| {
                if let Some(event) = event.as_ref()
                    && event.IsComplete()?
                {
                    updating.notify();
                }
                Ok(())
            }))?);
        watch.tokens[2] =
            Some(watch.catalog.PackageUninstalling(&TypedEventHandler::<
                PackageCatalog,
                PackageUninstallingEventArgs,
            >::new(move |_, event| {
                if let Some(event) = event.as_ref()
                    && event.IsComplete()?
                {
                    invalidation.notify();
                }
                Ok(())
            }))?);
        Ok(watch)
    }
}

#[cfg(windows)]
impl Drop for PackageWatch {
    fn drop(&mut self) {
        if let Some(token) = self.tokens[0] {
            let _ = self.catalog.RemovePackageInstalling(token);
        }
        if let Some(token) = self.tokens[1] {
            let _ = self.catalog.RemovePackageUpdating(token);
        }
        if let Some(token) = self.tokens[2] {
            let _ = self.catalog.RemovePackageUninstalling(token);
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

    #[test]
    fn store_notifications_work_in_an_unpackaged_host() {
        let _com = super::super::ComApartment(
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok(),
        );
        let (sender, _receiver) = mpsc::sync_channel(1);
        let invalidation = Invalidation {
            sender,
            pending: Arc::default(),
        };
        let watch = PackageWatch::new(invalidation.clone())
            .expect("subscribe to Windows app installation changes");
        drop(watch);
        let _watch =
            PackageWatch::new(invalidation).expect("re-subscribe after releasing event handlers");
    }
}
