use crate::models::{PluginHistory, PluginLogEntry, PluginRecord, Settings};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

pub type Result<T> = std::result::Result<T, String>;

mod catalog_cache;

pub struct Store {
    pub db: Connection,
    pub settings: Settings,
    pub include_system: bool,
    catalog_cache: std::cell::RefCell<catalog_cache::CatalogCache>,
}

fn registered_manifest(
    id: &str,
    raw: &str,
    root: &Path,
) -> (crate::models::Manifest, Option<String>) {
    use crate::models::{Engines, Manifest};
    let reason = match serde_json::from_str::<Manifest>(raw) {
        Ok(manifest) if manifest.id == id => {
            let issue = crate::plugins::runtime_issue(&manifest, root);
            return (manifest, issue);
        }
        Ok(_) => "配置 ID 与登记 ID 不一致".to_string(),
        Err(error) => error.to_string(),
    };
    (
        Manifest {
            schema: None,
            schema_version: 1,
            id: id.into(),
            name: id.into(),
            version: "0.0.0".into(),
            description: String::new(),
            author: String::new(),
            engines: Engines {
                node: None,
                bbar: "*".into(),
                api: "1".into(),
            },
            main: "index.html".into(),
            icon: None,
            permissions: Vec::new(),
            features: Vec::new(),
            tools: Vec::new(),
            native: None,
            data: None,
            instance: None,
            development: None,
        },
        Some(format!("插件登记已损坏：{reason}")),
    )
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path).map_err(|e| e.to_string())?;
        db.execute_batch(
            "PRAGMA busy_timeout=5000;
             PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA foreign_keys=ON;
             CREATE TABLE IF NOT EXISTS settings (id INTEGER PRIMARY KEY CHECK(id=1), value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS plugins (id TEXT PRIMARY KEY, manifest TEXT NOT NULL, root TEXT NOT NULL, enabled INTEGER NOT NULL, source_type TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS plugin_runtime_settings (plugin_id TEXT PRIMARY KEY REFERENCES plugins(id) ON DELETE CASCADE, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS plugin_webview_profiles (plugin_id TEXT PRIMARY KEY, profile TEXT NOT NULL UNIQUE);
             CREATE TABLE IF NOT EXISTS plugin_webview_cleanup (profile TEXT PRIMARY KEY, path TEXT, requested INTEGER NOT NULL DEFAULT 0, error TEXT);
             CREATE TABLE IF NOT EXISTS plugin_platform (plugin_id TEXT PRIMARY KEY, snapshot TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS instruction_preferences (plugin_id TEXT NOT NULL, command_id TEXT NOT NULL, enabled INTEGER NOT NULL, aliases TEXT NOT NULL, routing TEXT NOT NULL DEFAULT '{\"enabled\":true,\"aliases\":[]}', PRIMARY KEY(plugin_id,command_id));
             CREATE TABLE IF NOT EXISTS pins (id TEXT PRIMARY KEY, position INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS history (id TEXT PRIMARY KEY, uses INTEGER NOT NULL, last_used INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS history_last_used ON history(last_used DESC);
             CREATE TABLE IF NOT EXISTS plugin_kv (plugin_id TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY(plugin_id,key));
             CREATE TABLE IF NOT EXISTS plugin_data_meta (plugin_id TEXT PRIMARY KEY, revision TEXT NOT NULL, data_version INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS restore_points (id TEXT PRIMARY KEY, created_at INTEGER NOT NULL, backup TEXT NOT NULL, removed_ids TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS plugin_development (plugin_id TEXT PRIMARY KEY REFERENCES plugins(id) ON DELETE CASCADE, source_path TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS plugin_auto_reload (plugin_id TEXT PRIMARY KEY REFERENCES plugin_development(plugin_id) ON DELETE CASCADE);
             CREATE TABLE IF NOT EXISTS plugin_versions (id TEXT PRIMARY KEY, plugin_id TEXT NOT NULL REFERENCES plugins(id) ON DELETE CASCADE, manifest TEXT NOT NULL, root TEXT NOT NULL, source_type TEXT NOT NULL, source_path TEXT, created_at INTEGER NOT NULL, reason TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS plugin_versions_plugin ON plugin_versions(plugin_id);
             CREATE TABLE IF NOT EXISTS plugin_version_data (version_id TEXT PRIMARY KEY REFERENCES plugin_versions(id) ON DELETE CASCADE, snapshot TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS plugin_version_platform (version_id TEXT PRIMARY KEY REFERENCES plugin_versions(id) ON DELETE CASCADE, snapshot TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS plugin_version_groups (plugin_id TEXT PRIMARY KEY REFERENCES plugins(id) ON DELETE CASCADE, version TEXT NOT NULL, source_path TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS plugin_logs (id INTEGER PRIMARY KEY AUTOINCREMENT, plugin_id TEXT NOT NULL, timestamp INTEGER NOT NULL, level TEXT NOT NULL, source TEXT NOT NULL, message TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS plugin_logs_plugin_id ON plugin_logs(plugin_id,id);"
        ).map_err(|e| e.to_string())?;
        crate::platform_store::initialize_catalog(&db).map_err(|e| e.to_string())?;
        catalog_cache::initialize(&db)?;
        let has_routing = db
            .prepare("PRAGMA table_info(instruction_preferences)")
            .map_err(|e| e.to_string())?
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| e.to_string())?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?
            .iter()
            .any(|name| name == "routing");
        if !has_routing {
            db.execute("ALTER TABLE instruction_preferences ADD COLUMN routing TEXT NOT NULL DEFAULT '{\"enabled\":true,\"aliases\":[]}'", []).map_err(|e|e.to_string())?;
        }
        let settings = db
            .query_row("SELECT value FROM settings WHERE id=1", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()
            .map_err(|e| e.to_string())?
            .map(|s| serde_json::from_str(&s))
            .transpose()
            .map_err(|e| format!("设置数据无法读取：{e}"))?
            .unwrap_or_default();
        Ok(Self {
            db,
            settings,
            include_system: false,
            catalog_cache: Default::default(),
        })
    }

    pub fn save_settings(&mut self, settings: Settings) -> Result<()> {
        let json = serde_json::to_string(&settings).map_err(|e| e.to_string())?;
        self.db
            .execute(
                "INSERT OR REPLACE INTO settings(id,value) VALUES(1,?1)",
                [json],
            )
            .map_err(|e| e.to_string())?;
        self.settings = settings;
        Ok(())
    }

    fn read_plugins(&self) -> Result<Vec<PluginRecord>> {
        let mut stmt = self.db.prepare("SELECT p.id,p.manifest,p.root,p.enabled,p.source_type,d.source_path,a.plugin_id IS NOT NULL FROM plugins p LEFT JOIN plugin_development d ON d.plugin_id=p.id LEFT JOIN plugin_auto_reload a ON a.plugin_id=p.id ORDER BY p.rowid")
            .map_err(|e| e.to_string())?;
        let mut records = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, bool>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, bool>(6)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .map(|row| {
                let (id, raw, root, enabled, source_type, development_path, auto_reload) =
                    row.map_err(|e| e.to_string())?;
                let root = PathBuf::from(root);
                let (manifest, issue) = registered_manifest(&id, &raw, &root);
                Ok(PluginRecord {
                    preferences: self.instruction_preferences(&id)?,
                    dynamic_features: vec![],
                    manifest,
                    root,
                    enabled,
                    source_type,
                    development_path: development_path.map(Into::into),
                    auto_reload,
                    issue,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let mut counts = std::collections::HashMap::new();
        let mut identities = self.db.prepare("SELECT id FROM plugins UNION SELECT plugin_id FROM plugin_data_meta UNION SELECT plugin_id FROM plugin_kv").map_err(|e| e.to_string())?;
        for id in identities
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?
        {
            *counts
                .entry(id.map_err(|e| e.to_string())?.to_ascii_lowercase())
                .or_insert(0) += 1;
        }
        for record in &mut records {
            let platform = self
                .platform_catalog(&record.manifest.id)
                .map_err(|e| e.to_string())?;
            if let Some(features) = platform.entries.get("features") {
                for value in features.values() {
                    let feature = serde_json::from_value::<crate::models::Feature>(value.clone())
                        .map_err(|e| e.to_string())?;
                    if record.manifest.schema_version == 2
                        && record
                            .manifest
                            .permissions
                            .iter()
                            .any(|p| p == "features:manage")
                        && !record
                            .manifest
                            .features
                            .iter()
                            .any(|item| item.code == feature.code)
                        && crate::instructions::validate(&feature, &record.manifest.permissions)
                            .is_ok()
                    {
                        record.dynamic_features.push(feature);
                    }
                }
            }

            if counts[&record.manifest.id.to_ascii_lowercase()] > 1 {
                record.issue =
                    Some("插件 ID 在 Windows 上大小写冲突，请先导出数据，再处理冲突登记".into());
            }
        }
        records.retain(|record| !crate::system_plugins::reserved(&record.manifest.id));
        if self.include_system {
            records.push(crate::system_plugins::settings());
        }
        Ok(records)
    }

    #[cfg(test)]
    pub fn put_plugin(&mut self, plugin: &PluginRecord) -> Result<()> {
        let tx = self.db.transaction().map_err(|e| e.to_string())?;
        Self::write_plugin(&tx, plugin)?;
        tx.commit().map_err(|e| e.to_string())
    }

    fn write_plugin(db: &Connection, plugin: &PluginRecord) -> Result<()> {
        crate::system_plugins::mutable(&plugin.manifest.id)?;
        Self::check_identity_in(db, &plugin.manifest.id)?;
        crate::plugin_data::initialize(db, &plugin.manifest.id, plugin.manifest.data_version())
            .map_err(|error| error.to_string())?;
        db.execute(
            "INSERT INTO plugins(id,manifest,root,enabled,source_type) VALUES(?1,?2,?3,?4,?5)
             ON CONFLICT(id) DO UPDATE SET manifest=excluded.manifest,root=excluded.root,enabled=excluded.enabled,source_type=excluded.source_type",
            params![plugin.manifest.id, serde_json::to_string(&plugin.manifest).map_err(|e| e.to_string())?, plugin.root.to_string_lossy(), plugin.enabled, plugin.source_type],
        ).map_err(|e| e.to_string())?;
        if let Some(path) = &plugin.development_path {
            db.execute("INSERT INTO plugin_development(plugin_id,source_path) VALUES(?1,?2) ON CONFLICT(plugin_id) DO UPDATE SET source_path=excluded.source_path", params![plugin.manifest.id, path.to_string_lossy()])
                .map_err(|e| e.to_string())?;
        } else {
            db.execute(
                "DELETE FROM plugin_development WHERE plugin_id=?1",
                [&plugin.manifest.id],
            )
            .map_err(|e| e.to_string())?;
        }
        if plugin.auto_reload && plugin.development_path.is_some() {
            db.execute(
                "INSERT OR IGNORE INTO plugin_auto_reload(plugin_id) VALUES(?1)",
                [&plugin.manifest.id],
            )
            .map_err(|e| e.to_string())?;
        } else {
            db.execute(
                "DELETE FROM plugin_auto_reload WHERE plugin_id=?1",
                [&plugin.manifest.id],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn check_identity(&self, id: &str) -> Result<()> {
        Self::check_identity_in(&self.db, id)
    }

    fn check_identity_in(db: &Connection, id: &str) -> Result<()> {
        let conflict: Option<String> = db.query_row("SELECT id FROM (SELECT id FROM plugins UNION SELECT plugin_id AS id FROM plugin_data_meta UNION SELECT plugin_id AS id FROM plugin_kv) WHERE lower(id)=lower(?1) AND id!=?1 LIMIT 1", [id], |row| row.get(0)).optional().map_err(|error| error.to_string())?;
        if let Some(conflict) = conflict {
            return Err(format!(
                "插件 ID 与现有登记或遗留数据 {conflict} 大小写冲突，请使用原始 ID"
            ));
        }
        Ok(())
    }

    pub fn plugin_history(&self, plugin: &str) -> Result<Vec<PluginHistory>> {
        let mut statement = self.db.prepare("SELECT id,manifest,root,source_type,source_path,created_at,reason FROM plugin_versions WHERE plugin_id=?1 ORDER BY rowid DESC")
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([plugin], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, String>(6)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        rows.map(|row| {
            let (id, manifest, root, source_type, source, created_at, reason) =
                row.map_err(|e| e.to_string())?;
            let root = PathBuf::from(root);
            let (manifest, issue) = registered_manifest(plugin, &manifest, &root);
            Ok(PluginHistory {
                id,
                created_at,
                reason,
                record: PluginRecord {
                    preferences: Default::default(),
                    dynamic_features: vec![],
                    manifest,
                    root,
                    source_type,
                    development_path: source.map(Into::into),
                    enabled: true,
                    auto_reload: false,
                    issue,
                },
            })
        })
        .collect()
    }

    pub fn retained_plugin_roots(&self) -> Result<Vec<PathBuf>> {
        let mut statement = self
            .db
            .prepare("SELECT root FROM plugins UNION SELECT root FROM plugin_versions")
            .map_err(|e| e.to_string())?;
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .map(|row| row.map(PathBuf::from).map_err(|e| e.to_string()))
            .collect()
    }

    #[cfg(test)]
    pub fn commit_plugin_version(
        &mut self,
        plugin: &PluginRecord,
        old: Option<&PluginRecord>,
        reason: &str,
        consumed: Option<&str>,
    ) -> Result<Vec<PathBuf>> {
        self.switch_plugin_version(plugin, old, reason, consumed, false)
    }

    pub fn version_data(&self, id: &str) -> Result<Option<crate::plugin_data::Snapshot>> {
        self.db
            .query_row(
                "SELECT snapshot FROM plugin_version_data WHERE version_id=?1",
                [id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|error| error.to_string())?
            .map(|raw| serde_json::from_str(&raw).map_err(|error| error.to_string()))
            .transpose()
    }

    pub fn switch_plugin_version(
        &mut self,
        plugin: &PluginRecord,
        old: Option<&PluginRecord>,
        reason: &str,
        consumed: Option<&str>,
        restore_data: bool,
    ) -> Result<Vec<PathBuf>> {
        let restored = if restore_data {
            Some(
                self.version_data(consumed.ok_or("请先选择回退点")?)?
                    .ok_or("旧回退点只有程序，没有关联数据")?,
            )
        } else {
            None
        };
        let restored_platform: Option<crate::platform_store::Snapshot> = if restore_data {
            self.db
                .query_row(
                    "SELECT snapshot FROM plugin_version_platform WHERE version_id=?1",
                    [consumed.ok_or("请选择回退点")?],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(|e| e.to_string())?
                .map(|raw| serde_json::from_str(&raw).map_err(|e| e.to_string()))
                .transpose()?
        } else {
            None
        };
        let tx = self.db.transaction().map_err(|e| e.to_string())?;
        let previous = crate::plugin_data::read(&tx, &plugin.manifest.id)
            .map_err(|error| error.to_string())?;
        if reason == "rollback" {
            if let Some(data) = &restored {
                if data.data_version > plugin.manifest.data_version() {
                    return Err("回退点数据版本高于所选程序支持的版本".into());
                }
            } else if previous.data_version != plugin.manifest.data_version() {
                return Err(
                    "当前数据版本与目标程序不一致；请选择程序和数据一起回退，或先恢复兼容备份"
                        .into(),
                );
            }
        }
        let mut obsolete = Vec::new();
        if let Some(id) = consumed {
            let root: String = tx
                .query_row(
                    "SELECT root FROM plugin_versions WHERE plugin_id=?1 AND id=?2",
                    params![plugin.manifest.id, id],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;
            obsolete.push(root.into());
            tx.execute(
                "DELETE FROM plugin_versions WHERE plugin_id=?1 AND id=?2",
                params![plugin.manifest.id, id],
            )
            .map_err(|e| e.to_string())?;
        }
        if let Some(old) = old
            && old.root != plugin.root
        {
            let source = old
                .development_path
                .as_ref()
                .map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_default();
            let merge = reason == "automatic" && old.manifest.version == plugin.manifest.version && tx.query_row(
                "SELECT 1 FROM plugin_version_groups WHERE plugin_id=?1 AND version=?2 AND source_path=?3",
                params![old.manifest.id, old.manifest.version, source], |_| Ok(true)
            ).optional().map_err(|e| e.to_string())?.unwrap_or(false);
            if merge {
                obsolete.push(old.root.clone());
            } else {
                let history_id = uuid::Uuid::new_v4().to_string();
                // Preserve the registered bytes even when its manifest is damaged. A UI placeholder is never a backup.
                tx.execute("INSERT INTO plugin_versions(id,plugin_id,manifest,root,source_type,source_path,created_at,reason) SELECT ?1,p.id,p.manifest,p.root,p.source_type,d.source_path,unixepoch('subsec')*1000,?2 FROM plugins p LEFT JOIN plugin_development d ON d.plugin_id=p.id WHERE p.id=?3",
                    params![history_id, reason, old.manifest.id]).map_err(|e| e.to_string())?;
                tx.execute(
                    "INSERT INTO plugin_version_data(version_id,snapshot) VALUES(?1,?2)",
                    params![
                        history_id,
                        serde_json::to_string(&previous).map_err(|error| error.to_string())?
                    ],
                )
                .map_err(|error| error.to_string())?;
                let platform = crate::platform_store::read(&tx, &plugin.manifest.id)
                    .map_err(|e| e.to_string())?;
                tx.execute(
                    "INSERT INTO plugin_version_platform(version_id,snapshot) VALUES(?1,?2)",
                    params![
                        history_id,
                        serde_json::to_string(&platform).map_err(|e| e.to_string())?
                    ],
                )
                .map_err(|e| e.to_string())?;
            }
        }
        Self::write_plugin(&tx, plugin)?;
        if let Some(restored) = restored {
            crate::plugin_data::replace(&tx, &plugin.manifest.id, &restored)
                .map_err(|error| error.to_string())?;
        }
        if let Some(platform) = restored_platform {
            crate::platform_store::replace(&tx, &plugin.manifest.id, &platform)
                .map_err(|e| e.to_string())?;
        }
        if reason == "automatic" {
            tx.execute("INSERT INTO plugin_version_groups(plugin_id,version,source_path) VALUES(?1,?2,?3) ON CONFLICT(plugin_id) DO UPDATE SET version=excluded.version,source_path=excluded.source_path",
                params![plugin.manifest.id, plugin.manifest.version, plugin.development_path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()]).map_err(|e| e.to_string())?;
        } else {
            tx.execute(
                "DELETE FROM plugin_version_groups WHERE plugin_id=?1",
                [&plugin.manifest.id],
            )
            .map_err(|e| e.to_string())?;
        }
        {
            let mut query = tx.prepare("SELECT root FROM plugin_versions WHERE plugin_id=?1 ORDER BY rowid DESC LIMIT -1 OFFSET 3").map_err(|e| e.to_string())?;
            for root in query
                .query_map([&plugin.manifest.id], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?
            {
                obsolete.push(root.map_err(|e| e.to_string())?.into());
            }
        }
        tx.execute("DELETE FROM plugin_versions WHERE plugin_id=?1 AND id NOT IN (SELECT id FROM plugin_versions WHERE plugin_id=?1 ORDER BY rowid DESC LIMIT 3)", [&plugin.manifest.id]).map_err(|e| e.to_string())?;
        #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
        if reason == "install" {
            crate::acceptance::checkpoint("before-commit", &plugin.manifest.id)?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
        if reason == "install" {
            crate::acceptance::checkpoint("after-commit", &plugin.manifest.id)?;
        }
        Ok(obsolete)
    }

    pub fn set_auto_reload(&self, id: &str, enabled: bool) -> Result<()> {
        crate::system_plugins::mutable(id)?;
        if enabled {
            self.db.execute(
                "INSERT OR IGNORE INTO plugin_auto_reload(plugin_id) VALUES(?1)",
                [id],
            )
        } else {
            self.db
                .execute("DELETE FROM plugin_auto_reload WHERE plugin_id=?1", [id])
        }
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn enable_plugin(&self, id: &str, enabled: bool) -> Result<()> {
        crate::system_plugins::mutable(id)?;
        let count = self
            .db
            .execute(
                "UPDATE plugins SET enabled=?2 WHERE id=?1",
                params![id, enabled],
            )
            .map_err(|e| e.to_string())?;
        if count == 0 {
            return Err("插件不存在".into());
        }
        Ok(())
    }

    pub fn remove_plugin(&mut self, id: &str, remove_data: bool) -> Result<()> {
        crate::system_plugins::mutable(id)?;
        let tx = self.db.transaction().map_err(|e| e.to_string())?;
        if remove_data {
            crate::backup::delete_plugin_data_in(&tx, id, None, true)?;
            crate::browser_profiles::retire_in(&tx, id)?;
        }
        tx.execute("DELETE FROM plugins WHERE id=?1", [id])
            .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM plugin_logs WHERE plugin_id=?1", [id])
            .map_err(|e| e.to_string())?;
        let prefix = format!("plugin:{id}:");
        tx.execute(
            "DELETE FROM pins WHERE substr(id,1,length(?1))=?1",
            [&prefix],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM history WHERE substr(id,1,length(?1))=?1",
            [&prefix],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    pub fn pins(&self) -> Result<Vec<String>> {
        let mut q = self
            .db
            .prepare("SELECT id FROM pins ORDER BY position")
            .map_err(|e| e.to_string())?;
        q.query_map([], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .map(|r| r.map_err(|e| e.to_string()))
            .collect()
    }

    fn legacy_id_for<'a>(&self, id: &'a str) -> Result<Option<&'a str>> {
        let Some((base, _)) = id
            .rsplit_once(':')
            .filter(|(base, _)| base.starts_with("plugin:"))
        else {
            return Ok(None);
        };
        let normalized = crate::instructions::normalize_legacy_id(base, &self.plugins()?);
        Ok((normalized.as_deref() == Some(id)).then_some(base))
    }

    pub fn set_pinned(&self, id: &str, pinned: bool) -> Result<()> {
        if pinned {
            self.db.execute("INSERT OR IGNORE INTO pins(id,position) VALUES(?1,(SELECT COALESCE(MAX(position),0)+1 FROM pins))", [id])
        } else {
            self.db.execute("DELETE FROM pins WHERE id IN (?1,?2)", params![id, self.legacy_id_for(id)?])
        }.map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn recent(&self, records: &[PluginRecord]) -> Result<Vec<String>> {
        let mut q = self
            .db
            .prepare("SELECT id FROM history ORDER BY last_used DESC")
            .map_err(|e| e.to_string())?;
        let rows = q
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        let mut recent = Vec::new();
        for row in rows {
            let mut id = row.map_err(|e| e.to_string())?;
            if let Some(command) = id.strip_prefix("plugin:") {
                let Some((plugin_id, _)) = command.split_once(':') else {
                    continue;
                };
                let Some(record) = records
                    .iter()
                    .find(|r| r.manifest.id == plugin_id && r.runnable())
                else {
                    continue;
                };
                let Some((feature, item)) = crate::instructions::resolve(record, &id) else {
                    continue;
                };
                if !matches!(item.trigger, crate::instructions::Trigger::Command) {
                    continue;
                }
                id = crate::instructions::command_id(record, feature, &item);
            }
            if !recent.contains(&id) {
                recent.push(id);
                if recent.len() == 24 {
                    break;
                }
            }
        }
        Ok(recent)
    }

    pub fn usage_counts(&self) -> Result<HashMap<String, i64>> {
        let mut query = self
            .db
            .prepare("SELECT id,uses FROM history")
            .map_err(|e| e.to_string())?;
        query
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|e| e.to_string())?
            .map(|row| row.map_err(|e| e.to_string()))
            .collect()
    }

    pub fn record_use(&self, id: &str) -> Result<()> {
        self.db
            .execute(
                "INSERT INTO history(id,uses,last_used) VALUES(?1,1,unixepoch('subsec')*1000)
            ON CONFLICT(id) DO UPDATE SET uses=uses+1,last_used=excluded.last_used",
                [id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn remove_recent(&self, id: &str) -> Result<()> {
        self.db
            .execute(
                "DELETE FROM history WHERE id IN (?1,?2)",
                params![id, self.legacy_id_for(id)?],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    pub fn kv_get(&self, plugin: &str, key: &str) -> Result<Value> {
        self.db
            .query_row(
                "SELECT value FROM plugin_kv WHERE plugin_id=?1 AND key=?2",
                params![plugin, key],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .map(|s| serde_json::from_str(&s).map_err(|e| e.to_string()))
            .transpose()
            .map(|v| v.unwrap_or(Value::Null))
    }

    #[cfg(test)]
    pub fn kv_set(&self, plugin: &str, key: &str, value: &Value) -> Result<()> {
        self.data_single(
            plugin,
            crate::plugin_data::Operation::Set {
                key: key.into(),
                value: value.clone(),
            },
        )
        .map_err(|error| error.to_string())
    }

    pub fn append_plugin_log(
        &mut self,
        plugin: &str,
        level: &str,
        source: &str,
        message: &str,
    ) -> Result<()> {
        let message: String = message.chars().take(4096).collect();
        let tx = self.db.transaction().map_err(|e| e.to_string())?;
        tx.execute("INSERT INTO plugin_logs(plugin_id,timestamp,level,source,message) VALUES(?1,unixepoch('subsec')*1000,?2,?3,?4)", params![plugin, level, source, message])
            .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM plugin_logs WHERE plugin_id=?1 AND id NOT IN (SELECT id FROM plugin_logs WHERE plugin_id=?1 ORDER BY id DESC LIMIT 500)", [plugin])
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    pub fn plugin_logs(&self, plugin: &str) -> Result<Vec<PluginLogEntry>> {
        let mut query = self.db.prepare("SELECT id,timestamp,level,source,message FROM plugin_logs WHERE plugin_id=?1 ORDER BY id")
            .map_err(|e| e.to_string())?;
        query
            .query_map([plugin], |row| {
                Ok(PluginLogEntry {
                    id: row.get(0)?,
                    timestamp: row.get(1)?,
                    level: row.get(2)?,
                    source: row.get(3)?,
                    message: row.get(4)?,
                })
            })
            .map_err(|e| e.to_string())?
            .map(|row| row.map_err(|e| e.to_string()))
            .collect()
    }

    pub fn clear_plugin_logs(&self, plugin: &str) -> Result<()> {
        self.db
            .execute("DELETE FROM plugin_logs WHERE plugin_id=?1", [plugin])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn is_seeded(&self) -> Result<bool> {
        // Keep the legacy marker so upgrades preserve the user's launcher pins.
        self.db
            .query_row(
                "SELECT 1 FROM metadata WHERE key='bundled-seeded'",
                [],
                |_| Ok(true),
            )
            .optional()
            .map(|v| v.unwrap_or(false))
            .map_err(|e| e.to_string())
    }

    pub fn mark_seeded(&self) -> Result<()> {
        self.db
            .execute(
                "INSERT OR REPLACE INTO metadata(key,value) VALUES('bundled-seeded','1')",
                [],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version_record(root: &Path, version: &str) -> PluginRecord {
        let mut manifest: crate::models::Manifest =
            serde_json::from_str(include_str!("../../tests/fixtures/ui-probe/bbar.json"))
                .unwrap();
        manifest.version = version.into();
        PluginRecord {
            preferences: Default::default(),
            dynamic_features: vec![],
            manifest,
            root: root.into(),
            enabled: false,
            source_type: "directory".into(),
            development_path: Some("source".into()),
            auto_reload: true,
            issue: None,
        }
    }

    #[test]
    fn history_keeps_three_points_coalesces_auto_saves_and_survives_restart() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("versions.db");
        let mut store = Store::open(&path).unwrap();
        let mut current = version_record(Path::new("initial"), "0.1.0");
        store.put_plugin(&current).unwrap();
        store
            .kv_set(&current.manifest.id, "draft", &json!({"keep":true}))
            .unwrap();
        for index in 1..=8 {
            let next = version_record(&directory.path().join(format!("auto-{index}")), "0.1.0");
            let removed = store
                .commit_plugin_version(&next, Some(&current), "automatic", None)
                .unwrap();
            if index > 1 {
                assert_eq!(removed, vec![current.root.clone()]);
            }
            current = next;
        }
        let history = store.plugin_history(&current.manifest.id).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].record.root, Path::new("initial"));
        for index in 1..=4 {
            let next = version_record(
                &directory.path().join(format!("release-{index}")),
                &format!("0.1.{index}"),
            );
            store
                .commit_plugin_version(&next, Some(&current), "install", None)
                .unwrap();
            current = next;
        }
        drop(store);
        let mut store = Store::open(&path).unwrap();
        let history = store.plugin_history(&current.manifest.id).unwrap();
        assert_eq!(
            history
                .iter()
                .map(|h| h.record.manifest.version.as_str())
                .collect::<Vec<_>>(),
            vec!["0.1.3", "0.1.2", "0.1.1"]
        );
        assert_eq!(store.retained_plugin_roots().unwrap().len(), 4);
        let selected = &history[1];
        let mut restored = selected.record.clone();
        restored.root = directory.path().join("restored");
        restored.enabled = current.enabled;
        let removed = store
            .commit_plugin_version(&restored, Some(&current), "rollback", Some(&selected.id))
            .unwrap();
        assert!(removed.contains(&selected.record.root));
        assert_eq!(
            store.plugin_history(&current.manifest.id).unwrap()[0]
                .record
                .manifest
                .version,
            "0.1.4"
        );
        assert_eq!(
            store.kv_get(&current.manifest.id, "draft").unwrap(),
            json!({"keep":true})
        );
        assert!(!store.plugins().unwrap()[0].enabled);
        assert!(!store.plugins().unwrap()[0].auto_reload);
        store.remove_plugin(&current.manifest.id, false).unwrap();
        assert!(store.retained_plugin_roots().unwrap().is_empty());
        assert_eq!(
            store
                .db
                .query_row("SELECT COUNT(*) FROM plugin_version_groups", [], |row| row
                    .get::<_, i64>(
                    0
                ))
                .unwrap(),
            0
        );
    }

    #[test]
    fn damaged_registration_is_isolated_and_history_keeps_original_bytes() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/ui-probe");
        let mut good = version_record(&root, "0.1.0");
        good.enabled = true;
        store.put_plugin(&good).unwrap();
        store
            .db
            .execute(
                "INSERT INTO plugins VALUES('damaged','{broken','old',1,'package')",
                [],
            )
            .unwrap();
        let records = store.plugins().unwrap();
        assert!(
            records
                .iter()
                .find(|p| p.manifest.id == good.manifest.id)
                .unwrap()
                .runnable()
        );
        let damaged = records
            .into_iter()
            .find(|p| p.manifest.id == "damaged")
            .unwrap();
        assert!(damaged.enabled);
        assert!(!damaged.runnable());
        store.set_auto_reload("damaged", false).unwrap();
        let mut replacement = good.clone();
        replacement.manifest.id = "damaged".into();
        store
            .switch_plugin_version(&replacement, Some(&damaged), "install", None, false)
            .unwrap();
        let history = store.plugin_history("damaged").unwrap();
        assert_eq!(history.len(), 1);
        assert!(
            history[0]
                .record
                .issue
                .as_ref()
                .unwrap()
                .contains("登记已损坏")
        );
        let raw: String = store
            .db
            .query_row(
                "SELECT manifest FROM plugin_versions WHERE id=?1",
                [&history[0].id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(raw, "{broken");
        assert!(store.plugins().unwrap().iter().all(PluginRecord::runnable));
    }

    #[test]
    fn case_conflicts_preserve_preferences_and_retained_data() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        let mut first = version_record(Path::new("shared"), "0.1.0");
        first.manifest.id = "demo.case".into();
        first.enabled = true;
        store.put_plugin(&first).unwrap();
        store.kv_set("demo.case", "draft", &json!("keep")).unwrap();
        let mut second = first.clone();
        second.manifest.id = "Demo.Case".into();
        assert!(
            store
                .put_plugin(&second)
                .unwrap_err()
                .contains("大小写冲突")
        );
        store.db.execute("INSERT INTO plugins SELECT ?1,?2,root,enabled,source_type FROM plugins WHERE id=?3", params![second.manifest.id, serde_json::to_string(&second.manifest).unwrap(), first.manifest.id]).unwrap();
        let records = store.plugins().unwrap();
        assert_eq!(records.len(), 2);
        assert!(
            records
                .iter()
                .all(|p| p.enabled && p.issue.as_ref().unwrap().contains("大小写冲突"))
        );
        store.remove_plugin("demo.case", false).unwrap();
        assert_eq!(store.kv_get("demo.case", "draft").unwrap(), json!("keep"));
        assert!(store.check_identity("Demo.Case").is_err());
        assert_eq!(
            store.retained_plugin_roots().unwrap(),
            vec![PathBuf::from("shared")]
        );
    }

    #[test]
    fn program_and_data_rollback_can_be_reversed_without_reusing_revision() {
        use crate::plugin_data::{Commit, Operation};
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        let old = version_record(Path::new("old"), "0.1.0");
        let id = &old.manifest.id;
        store.put_plugin(&old).unwrap();
        store.kv_set(id, "draft", &json!("old data")).unwrap();
        let original = store.data_snapshot(id).unwrap();
        let mut next = version_record(Path::new("next"), "0.2.0");
        next.manifest.data = Some(crate::models::DataManifest { version: 1 });
        store
            .switch_plugin_version(&next, Some(&old), "install", None, false)
            .unwrap();
        store
            .data_commit(
                id,
                Commit {
                    expected_revision: original.revision.clone(),
                    operations: vec![Operation::Set {
                        key: "draft".into(),
                        value: json!({"text":"new data"}),
                    }],
                    data_version: Some(1),
                },
                1,
            )
            .unwrap();
        let migrated = store.data_snapshot(id).unwrap();
        let point = store.plugin_history(id).unwrap().remove(0);
        assert!(
            store
                .switch_plugin_version(&old, Some(&next), "rollback", Some(&point.id), false)
                .is_err()
        );
        assert_eq!(store.data_snapshot(id).unwrap().revision, migrated.revision);
        store
            .switch_plugin_version(&old, Some(&next), "rollback", Some(&point.id), true)
            .unwrap();
        let restored = store.data_snapshot(id).unwrap();
        assert_eq!(restored.entries, original.entries);
        assert_eq!(restored.data_version, 0);
        assert_ne!(restored.revision, original.revision);
        let undo = store.plugin_history(id).unwrap().remove(0);
        store
            .switch_plugin_version(&next, Some(&old), "rollback", Some(&undo.id), true)
            .unwrap();
        let restored = store.data_snapshot(id).unwrap();
        assert_eq!(restored.entries, migrated.entries);
        assert_eq!(restored.data_version, 1);
        assert_ne!(restored.revision, migrated.revision);
    }

    #[test]
    fn failed_version_transaction_does_not_change_current_or_history() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        let current = version_record(Path::new("old"), "0.1.0");
        store.put_plugin(&current).unwrap();
        let next = version_record(Path::new("new"), "0.1.1");
        store.db.execute_batch("CREATE TRIGGER reject_version BEFORE UPDATE ON plugins BEGIN SELECT RAISE(ABORT, 'test failure'); END;").unwrap();
        assert!(
            store
                .commit_plugin_version(&next, Some(&current), "install", None)
                .is_err()
        );
        assert_eq!(store.plugins().unwrap()[0].root, current.root);
        assert!(
            store
                .plugin_history(&current.manifest.id)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn existing_plugin_databases_gain_development_sources_without_losing_state() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("old.db");
        let manifest: crate::models::Manifest =
            serde_json::from_str(include_str!("../../tests/fixtures/ui-probe/bbar.json"))
                .unwrap();
        let old = Connection::open(&path).unwrap();
        old.execute_batch("CREATE TABLE plugins (id TEXT PRIMARY KEY, manifest TEXT NOT NULL, root TEXT NOT NULL, enabled INTEGER NOT NULL, source_type TEXT NOT NULL);").unwrap();
        old.execute(
            "INSERT INTO plugins VALUES(?1,?2,'installed',0,'directory')",
            params![manifest.id, serde_json::to_string(&manifest).unwrap()],
        )
        .unwrap();
        drop(old);

        let mut store = Store::open(&path).unwrap();
        let mut record = store.plugins().unwrap()[0].clone();
        assert!(record.development_path.is_none());
        assert!(!record.auto_reload);
        assert!(!record.enabled);
        store
            .kv_set(&manifest.id, "saved", &json!("keep me"))
            .unwrap();
        record.development_path = Some(directory.path().join("source"));
        record.auto_reload = true;
        store.put_plugin(&record).unwrap();
        drop(store);

        let mut store = Store::open(&path).unwrap();
        let mut restored = store.plugins().unwrap()[0].clone();
        assert_eq!(restored.development_path, record.development_path);
        assert!(restored.auto_reload);
        assert_eq!(restored.manifest.permissions, manifest.permissions);
        assert!(!restored.enabled);
        assert_eq!(
            store.kv_get(&manifest.id, "saved").unwrap(),
            json!("keep me")
        );
        restored.development_path = None;
        restored.source_type = "package".into();
        store.put_plugin(&restored).unwrap();
        assert!(store.plugins().unwrap()[0].development_path.is_none());
        assert!(!store.plugins().unwrap()[0].auto_reload);
        restored.development_path = record.development_path;
        restored.source_type = "directory".into();
        store.put_plugin(&restored).unwrap();
        assert!(store.plugins().unwrap()[0].auto_reload);
        restored.auto_reload = false;
        store.put_plugin(&restored).unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert!(!store.plugins().unwrap()[0].auto_reload);
    }

    #[test]
    fn plugin_logs_are_bounded_persistent_and_scoped() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("logs.db");
        let mut store = Store::open(&path).unwrap();
        store
            .append_plugin_log("two", "error", "runtime", "other plugin")
            .unwrap();
        for index in 0..505 {
            store
                .append_plugin_log("one", "info", "console", &format!("entry {index}"))
                .unwrap();
        }
        store
            .append_plugin_log("one", "warn", "sdk", &"测😀".repeat(3000))
            .unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        let logs = store.plugin_logs("one").unwrap();
        assert_eq!(logs.len(), 500);
        assert_eq!(logs[0].message, "entry 6");
        let last = logs.last().unwrap();
        assert_eq!(last.message.chars().count(), 4096);
        assert_eq!(last.level, "warn");
        assert!(last.timestamp > 1_700_000_000_000);
        assert!(logs.windows(2).all(|pair| pair[0].id < pair[1].id));
        store.clear_plugin_logs("one").unwrap();
        assert!(store.plugin_logs("one").unwrap().is_empty());
        assert_eq!(store.plugin_logs("two").unwrap()[0].message, "other plugin");
    }

    #[test]
    fn plugin_storage_and_removal_are_scoped() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        store.kv_set("one", "token", &json!("first")).unwrap();
        store.kv_set("two", "token", &json!("second")).unwrap();
        assert_eq!(store.kv_get("one", "token").unwrap(), json!("first"));
        store.remove_plugin("one", false).unwrap();
        assert_eq!(store.kv_get("one", "token").unwrap(), json!("first"));
        store.remove_plugin("one", true).unwrap();
        assert_eq!(store.kv_get("one", "token").unwrap(), Value::Null);
        assert_eq!(store.kv_get("two", "token").unwrap(), json!("second"));
    }

    #[test]
    fn system_settings_cannot_be_replaced_disabled_or_removed_by_persisted_records() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        store.include_system = true;
        let system = crate::system_plugins::settings();
        // An old database row with the reserved ID never becomes trusted code.
        store.db.execute("INSERT INTO plugins(id,manifest,root,enabled,source_type) VALUES(?1,?2,'forged-root',0,'system')",
            params![system.manifest.id, serde_json::to_string(&system.manifest).unwrap()]).unwrap();
        let records = store.plugins().unwrap();
        assert_eq!(records.len(), 1);
        assert!(crate::system_plugins::trusted_record(&records[0]));
        assert!(records[0].enabled);
        assert!(store.put_plugin(&system).is_err());
        for id in ["bbar.settings", "BBAR.SETTINGS"] {
            assert!(store.enable_plugin(id, false).is_err());
            assert!(store.remove_plugin(id, true).is_err());
            assert!(store.set_auto_reload(id, true).is_err());
            assert!(store.delete_plugin_data(id, None, true).is_err());
            assert!(
                store
                    .set_instruction_preferences(id, "open", &Default::default())
                    .is_err()
            );
        }
        assert_eq!(
            store
                .db
                .query_row(
                    "SELECT root FROM plugins WHERE id=?1",
                    [system.manifest.id],
                    |row| row.get::<_, String>(0)
                )
                .unwrap(),
            "forged-root"
        );
    }

    #[test]
    fn pinning_is_idempotent_and_ordered() {
        let store = Store::open(Path::new(":memory:")).unwrap();
        for id in ["b", "a", "b"] {
            store.set_pinned(id, true).unwrap();
        }
        assert_eq!(store.pins().unwrap(), vec!["b", "a"]);
        store.set_pinned("b", false).unwrap();
        assert_eq!(store.pins().unwrap(), vec!["a"]);
    }

    #[test]
    fn removing_a_recent_item_preserves_pins_other_history_and_allows_reuse() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("history.db");
        let store = Store::open(&path).unwrap();
        store.record_use("app:one").unwrap();
        store.record_use("app:two").unwrap();
        store.set_pinned("app:one", true).unwrap();
        store.remove_recent("app:one").unwrap();
        store.remove_recent("app:one").unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.recent(&[]).unwrap(), vec!["app:two"]);
        assert_eq!(store.pins().unwrap(), vec!["app:one"]);
        store.record_use("app:one").unwrap();
        assert!(store.recent(&[]).unwrap().contains(&"app:one".into()));
    }
}
