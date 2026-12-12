use super::*;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const RESOURCE_CHECK_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Default)]
pub(super) struct CatalogCache {
    revision: String,
    include_system: bool,
    records: Arc<[PluginRecord]>,
    checked_at: Option<Instant>,
    resources: Vec<std::result::Result<PathBuf, String>>,
    populated: bool,
}

fn resources(records: &[PluginRecord]) -> Vec<std::result::Result<PathBuf, String>> {
    records
        .iter()
        .filter(|record| !crate::system_plugins::trusted_record(record))
        .flat_map(|record| {
            std::iter::once(record.manifest.main.as_str())
                .chain(
                    record
                        .manifest
                        .native
                        .as_ref()
                        .map(|native| native.executable.as_str()),
                )
                .map(|name| crate::plugins::resource_path(&record.root, name))
        })
        .collect()
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    let version: Option<String> = db
        .query_row(
            "SELECT value FROM metadata WHERE key='catalog_trigger_version'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if version.as_deref() == Some("2") {
        return Ok(());
    }
    let transaction = db.unchecked_transaction().map_err(|e| e.to_string())?;
    // Random tokens are transactional: rolling back a write cannot make a later
    // write accidentally reuse the revision cached inside the aborted transaction.
    db.execute_batch("CREATE TABLE IF NOT EXISTS host_catalog_revision(id INTEGER PRIMARY KEY CHECK(id=1), token TEXT NOT NULL);
        INSERT OR IGNORE INTO host_catalog_revision VALUES(1,hex(randomblob(16)));"
    ).map_err(|e| e.to_string())?;
    for table in [
        "plugins",
        "plugin_development",
        "plugin_auto_reload",
        "instruction_preferences",
        "plugin_platform_catalog",
        "plugin_runtime_settings",
    ] {
        for event in ["INSERT", "UPDATE", "DELETE"] {
            db.execute_batch(&format!("CREATE TRIGGER IF NOT EXISTS host_catalog_{table}_{event} AFTER {event} ON {table} BEGIN
                UPDATE host_catalog_revision SET token=hex(randomblob(16)) WHERE id=1; END;"))
                .map_err(|e| e.to_string())?;
        }
    }
    // KV values and data revisions do not change the set of plugin identities.
    for table in ["plugin_data_meta", "plugin_kv"] {
        for event in ["INSERT", "UPDATE", "DELETE"] {
            db.execute_batch(&format!(
                "DROP TRIGGER IF EXISTS host_catalog_{table}_{event};"
            ))
            .map_err(|e| e.to_string())?;
            let condition = match event {
                "INSERT" => {
                    format!(
                        "NOT EXISTS(SELECT 1 FROM {table} WHERE plugin_id=NEW.plugin_id LIMIT 1 OFFSET 1)"
                    )
                }
                "DELETE" => {
                    format!("NOT EXISTS(SELECT 1 FROM {table} WHERE plugin_id=OLD.plugin_id)")
                }
                _ => "OLD.plugin_id != NEW.plugin_id".into(),
            };
            db.execute_batch(&format!("CREATE TRIGGER host_catalog_{table}_{event} AFTER {event} ON {table} WHEN {condition} BEGIN UPDATE host_catalog_revision SET token=hex(randomblob(16)) WHERE id=1; END;")).map_err(|e|e.to_string())?;
        }
    }
    db.execute("INSERT INTO metadata(key,value) VALUES('catalog_trigger_version','2') ON CONFLICT(key) DO UPDATE SET value=excluded.value", []).map_err(|e|e.to_string())?;
    transaction.commit().map_err(|e| e.to_string())?;
    Ok(())
}

impl Store {
    /// Execution paths can bypass the search-time throttle before using files.
    pub fn recheck_plugins(&self) -> Result<Arc<[PluginRecord]>> {
        self.catalog_cache.borrow_mut().checked_at = None;
        self.plugins()
    }

    pub(crate) fn catalog_revision(&self) -> Result<String> {
        self.db
            .query_row(
                "SELECT token FROM host_catalog_revision WHERE id=1",
                [],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())
    }

    pub fn plugins(&self) -> Result<Arc<[PluginRecord]>> {
        let revision = self.catalog_revision()?;
        let mut cache = self.catalog_cache.borrow_mut();
        let mut changed = !cache.populated
            || cache.revision != revision
            || cache.include_system != self.include_system;
        if !changed
            && cache
                .checked_at
                .is_none_or(|last| last.elapsed() >= RESOURCE_CHECK_INTERVAL)
        {
            changed = cache.resources != resources(&cache.records);
            cache.checked_at = Some(Instant::now());
        }
        if changed {
            let records = self.read_plugins()?;
            *cache = CatalogCache {
                revision,
                include_system: self.include_system,
                resources: resources(&records),
                records: records.into(),
                checked_at: Some(Instant::now()),
                populated: true,
            };
        }
        Ok(cache.records.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialization_is_idempotent_and_uses_wal_settings() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("store.db");
        let store = Store::open(&path).unwrap();
        let version: i64 = store
            .db
            .query_row("PRAGMA schema_version", [], |r| r.get(0))
            .unwrap();
        let changes = store.db.total_changes();
        initialize(&store.db).unwrap();
        assert_eq!(store.db.total_changes(), changes);
        assert_eq!(
            store
                .db
                .query_row("PRAGMA schema_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            version
        );
        assert_eq!(
            store
                .db
                .query_row("PRAGMA busy_timeout", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            5000
        );
        assert_eq!(
            store
                .db
                .query_row("PRAGMA synchronous", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(
            reopened
                .db
                .query_row("PRAGMA schema_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            version
        );
    }

    #[test]
    fn kv_changes_invalidate_only_when_plugin_identity_appears_or_disappears() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        let empty = store.catalog_revision().unwrap();
        store
            .db
            .execute("INSERT INTO plugin_kv VALUES('test','a','1')", [])
            .unwrap();
        let populated = store.catalog_revision().unwrap();
        assert_ne!(populated, empty);
        store.db.execute_batch("INSERT INTO plugin_kv VALUES('test','b','2'); UPDATE plugin_kv SET value='3' WHERE key='a'; DELETE FROM plugin_kv WHERE key='b';").unwrap();
        assert_eq!(store.catalog_revision().unwrap(), populated);
        store
            .db
            .execute("DELETE FROM plugin_kv WHERE key='a'", [])
            .unwrap();
        assert_ne!(store.catalog_revision().unwrap(), populated);
    }

    #[test]
    fn revisions_cover_raw_writes_rollback_and_external_connections_but_not_logs() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("store.db");
        let mut store = Store::open(&path).unwrap();
        let before = store.catalog_revision().unwrap();
        store
            .append_plugin_log("test", "info", "test", "message")
            .unwrap();
        assert_eq!(store.catalog_revision().unwrap(), before);
        store
            .db
            .execute_batch("BEGIN; INSERT INTO plugins VALUES('test','{}','.',1,'directory');")
            .unwrap();
        let aborted = store.catalog_revision().unwrap();
        assert_ne!(aborted, before);
        assert_eq!(store.plugins().unwrap().len(), 1);
        store.db.execute_batch("ROLLBACK").unwrap();
        assert!(store.plugins().unwrap().is_empty());
        let other = Connection::open(path).unwrap();
        other
            .execute(
                "INSERT INTO plugins VALUES('test','{}','.',1,'directory')",
                [],
            )
            .unwrap();
        assert_ne!(store.catalog_revision().unwrap(), aborted);
        assert_eq!(store.plugins().unwrap().len(), 1);
        other.execute("DELETE FROM plugins", []).unwrap();
        assert!(store.plugins().unwrap().is_empty());
    }

    #[test]
    fn cached_records_recheck_missing_and_restored_entry_files() {
        let directory = tempfile::tempdir().unwrap();
        let entry = directory.path().join("index.html");
        std::fs::write(&entry, "<!doctype html>").unwrap();
        let store = Store::open(Path::new(":memory:")).unwrap();
        let raw = include_str!("../../../tests/fixtures/window-probe/bbar.json");
        store
            .db
            .execute(
                "INSERT INTO plugins VALUES('test.bbar.window-probe',?1,?2,1,'directory')",
                params![raw, directory.path().to_str().unwrap()],
            )
            .unwrap();
        assert!(store.plugins().unwrap()[0].issue.is_none());
        let cached = store.plugins().unwrap();
        assert!(Arc::ptr_eq(&cached, &store.plugins().unwrap()));
        std::fs::remove_file(&entry).unwrap();
        assert!(Arc::ptr_eq(&cached, &store.plugins().unwrap()));
        store.catalog_cache.borrow_mut().checked_at = None;
        assert!(store.plugins().unwrap()[0].issue.is_some());
        std::fs::write(&entry, "restored").unwrap();
        store.catalog_cache.borrow_mut().checked_at = None;
        assert!(store.plugins().unwrap()[0].issue.is_none());
        store
            .enable_plugin("test.bbar.window-probe", false)
            .unwrap();
        assert!(!store.plugins().unwrap()[0].enabled);
    }
}
