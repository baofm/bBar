use super::*;
use std::{
    collections::HashMap,
    io::Read,
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant, SystemTime},
};

const CHECK_INTERVAL: Duration = Duration::from_secs(15);
const MAX_ICON_BYTES: u64 = 1024 * 1024;
const MAX_CACHE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Hash, Eq, PartialEq)]
struct Key {
    id: String,
    root: PathBuf,
    name: String,
}

#[derive(Clone, PartialEq)]
struct Fingerprint {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
}

#[derive(Clone)]
struct Entry {
    checked_at: Instant,
    fingerprint: Option<Fingerprint>,
    data: Option<Arc<str>>,
}

#[derive(Default)]
struct IconCache {
    entries: Mutex<HashMap<Key, Entry>>,
}

impl IconCache {
    fn get(&self, record: &PluginRecord) -> Option<Arc<str>> {
        let key = Key {
            id: record.manifest.id.clone(),
            root: record.root.clone(),
            name: record.manifest.icon.clone()?,
        };
        let previous = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&key)
            .cloned();
        if let Some(entry) = &previous
            && entry.checked_at.elapsed() < CHECK_INTERVAL
        {
            return entry.data.clone();
        }
        // Canonicalize again before each disk read. Never hold the cache lock during I/O.
        let fingerprint = resource_path(&key.root, &key.name).ok().and_then(|path| {
            let metadata = fs::metadata(&path).ok()?;
            Some(Fingerprint {
                path,
                modified: metadata.modified().ok(),
                len: metadata.len(),
            })
        });
        let data = if let Some(entry) = &previous
            && entry.fingerprint == fingerprint
            && (entry.data.is_some() || fingerprint.is_none())
        {
            entry.data.clone()
        } else {
            fingerprint.as_ref().and_then(|file| {
                if file.len > MAX_ICON_BYTES {
                    return None;
                }
                let mime = mime_guess::from_path(&file.path).first_raw()?;
                if !["image/png", "image/jpeg", "image/webp", "image/svg+xml"].contains(&mime) {
                    return None;
                }
                let mut bytes = Vec::new();
                fs::File::open(&file.path)
                    .ok()?
                    .take(MAX_ICON_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .ok()?;
                if bytes.len() as u64 > MAX_ICON_BYTES {
                    return None;
                }
                Some(Arc::from(format!(
                    "data:{mime};base64,{}",
                    STANDARD.encode(bytes)
                )))
            })
        };
        let entry = Entry {
            checked_at: Instant::now(),
            fingerprint,
            data: data.clone(),
        };
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        entries.remove(&key);
        let incoming_bytes = data.as_ref().map_or(0, |data| data.len());
        let mut total_bytes: usize = entries
            .values()
            .filter_map(|entry| entry.data.as_ref())
            .map(|data| data.len())
            .sum();
        while entries.len() >= 256 || total_bytes + incoming_bytes > MAX_CACHE_BYTES {
            let oldest = entries
                .iter()
                .min_by_key(|(_, entry)| entry.checked_at)
                .map(|(key, _)| Key {
                    id: key.id.clone(),
                    root: key.root.clone(),
                    name: key.name.clone(),
                });
            if let Some(oldest) = oldest {
                if let Some(removed) = entries.remove(&oldest) {
                    total_bytes =
                        total_bytes.saturating_sub(removed.data.as_ref().map_or(0, |d| d.len()));
                }
            } else {
                break;
            }
        }
        entries.insert(key, entry);
        data
    }
}

pub(super) fn get(record: &PluginRecord) -> Option<Arc<str>> {
    static SYSTEM: LazyLock<Arc<str>> = LazyLock::new(|| {
        format!(
            "data:image/svg+xml;base64,{}",
            STANDARD.encode(include_bytes!("../../../src/assets/app-icon.svg"))
        )
        .into()
    });
    static CACHE: LazyLock<IconCache> = LazyLock::new(IconCache::default);
    if crate::system_plugins::trusted_record(record) {
        return Some(SYSTEM.clone());
    }
    CACHE.get(record)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_share_storage_and_refresh_changed_missing_and_restored_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut manifest: Manifest = serde_json::from_str(include_str!(
            "../../../tests/fixtures/window-probe/bbar.json"
        ))
        .unwrap();
        manifest.icon = Some("icon.svg".into());
        let record = PluginRecord {
            manifest,
            root: dir.path().into(),
            preferences: Default::default(),
            dynamic_features: vec![],
            enabled: true,
            source_type: "directory".into(),
            development_path: None,
            auto_reload: false,
            issue: None,
        };
        let cache = IconCache::default();
        let expire = || {
            for entry in cache.entries.lock().unwrap().values_mut() {
                entry.checked_at -= CHECK_INTERVAL;
            }
        };
        assert!(cache.get(&record).is_none());
        fs::write(dir.path().join("icon.svg"), "<svg/>").unwrap();
        expire();
        let first = cache.get(&record).unwrap();
        assert!(Arc::ptr_eq(&first, &cache.get(&record).unwrap()));
        fs::write(dir.path().join("icon.svg"), "<svg>changed</svg>").unwrap();
        expire();
        assert_ne!(first, cache.get(&record).unwrap());
        fs::remove_file(dir.path().join("icon.svg")).unwrap();
        expire();
        assert!(cache.get(&record).is_none());
        fs::write(dir.path().join("icon.svg"), "<svg/>").unwrap();
        expire();
        assert_eq!(first, cache.get(&record).unwrap());
    }
}
