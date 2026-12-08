use crate::{
    sdk::{Error, Result},
    storage::Store,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub const MAX_BYTES: usize = 64 * 1024 * 1024;

// A transactional projection for frequent catalog/scheduler reads. Triggers also
// cover restore, rollback and older hosts writing the original snapshot table.
pub fn initialize_catalog(db: &Connection) -> Result<()> {
    let tx = db.unchecked_transaction().map_err(sql)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS plugin_platform_catalog (plugin_id TEXT PRIMARY KEY, snapshot TEXT NOT NULL);
         CREATE TRIGGER IF NOT EXISTS platform_catalog_insert AFTER INSERT ON plugin_platform BEGIN
           INSERT INTO plugin_platform_catalog VALUES(NEW.plugin_id,
             CASE WHEN json_valid(NEW.snapshot) THEN json_remove(NEW.snapshot,'$.entries.documents','$.entries.attachments') ELSE NEW.snapshot END) ON CONFLICT(plugin_id) DO UPDATE SET snapshot=excluded.snapshot;
         END;
         CREATE TRIGGER IF NOT EXISTS platform_catalog_update AFTER UPDATE OF snapshot ON plugin_platform BEGIN
           INSERT INTO plugin_platform_catalog VALUES(NEW.plugin_id,
             CASE WHEN json_valid(NEW.snapshot) THEN json_remove(NEW.snapshot,'$.entries.documents','$.entries.attachments') ELSE NEW.snapshot END) ON CONFLICT(plugin_id) DO UPDATE SET snapshot=excluded.snapshot;
         END;
         CREATE TRIGGER IF NOT EXISTS platform_catalog_delete AFTER DELETE ON plugin_platform BEGIN
           DELETE FROM plugin_platform_catalog WHERE plugin_id=OLD.plugin_id;
         END;
         INSERT INTO plugin_platform_catalog SELECT plugin_id,
           CASE WHEN json_valid(snapshot) THEN json_remove(snapshot,'$.entries.documents','$.entries.attachments') ELSE snapshot END
           FROM plugin_platform WHERE plugin_id NOT IN (SELECT plugin_id FROM plugin_platform_catalog);"
    ).map_err(sql)?;
    tx.commit().map_err(sql)
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub revision: String,
    pub entries: BTreeMap<String, BTreeMap<String, Value>>,
}

fn sql(error: rusqlite::Error) -> Error {
    Error::new("IO_ERROR", error.to_string())
}

pub fn validate(snapshot: &Snapshot) -> Result<()> {
    if snapshot.entries.keys().any(|name| {
        ![
            "features",
            "documents",
            "attachments",
            "schedules",
            "tools",
            "grants",
        ]
        .contains(&name.as_str())
    }) {
        return Err(Error::invalid("未知的平台数据命名空间"));
    }
    if snapshot.entries.values().map(BTreeMap::len).sum::<usize>() > 10000
        || serde_json::to_vec(snapshot)
            .map_err(|e| Error::invalid(e.to_string()))?
            .len()
            > MAX_BYTES
    {
        return Err(Error::limit("插件平台数据最多 10,000 项、64 MiB"));
    }
    for namespace in snapshot.entries.values() {
        for key in namespace.keys() {
            crate::plugin_data::valid_key(key)?;
        }
    }
    for (name, entries) in &snapshot.entries {
        if matches!(name.as_str(), "features" | "schedules") && entries.len() > 100
            || name == "tools" && entries.len() > 50
            || name == "grants" && entries.len() > 64
        {
            return Err(Error::limit("平台命名空间条目超限"));
        }
        for (key, value) in entries {
            match name.as_str() {
                "features" => {
                    let feature: crate::models::Feature = serde_json::from_value(value.clone())
                        .map_err(|e| Error::invalid(e.to_string()))?;
                    if &feature.code != key
                        || !crate::plugins::identifier(key)
                        || feature.title.trim().is_empty()
                    {
                        return Err(Error::invalid("动态功能身份无效"));
                    }
                    crate::instructions::validate(&feature, &["files:binary".into()])
                        .map_err(Error::invalid)?;
                }
                "attachments" => {
                    use base64::Engine;
                    let text = |name| {
                        value
                            .get(name)
                            .and_then(Value::as_str)
                            .ok_or_else(|| Error::invalid("附件数据无效"))
                    };
                    let id = text("documentId")?;
                    let name = text("name")?;
                    let mime = text("mime")?;
                    crate::plugin_io::validate_suggested_name(name)?;
                    if !snapshot
                        .entries
                        .get("documents")
                        .is_some_and(|docs| docs.contains_key(id))
                        || key != &crate::documents::attachment_key(id, name)
                        || mime.len() > 200
                        || mime.contains(['\r', '\n'])
                    {
                        return Err(Error::invalid("附件引用或元数据无效"));
                    }
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(text("data")?)
                        .map_err(|_| Error::invalid("附件编码无效"))?;
                    if bytes.len() > 8 * 1024 * 1024
                        || value.get("size").and_then(Value::as_u64) != Some(bytes.len() as u64)
                    {
                        return Err(Error::invalid("附件长度无效"));
                    }
                }
                "schedules" => {
                    let task: crate::schedules::Schedule = serde_json::from_value(value.clone())
                        .map_err(|e| Error::invalid(e.to_string()))?;
                    let plugin = task
                        .command_id
                        .split(':')
                        .nth(1)
                        .ok_or_else(|| Error::invalid("定时指令身份无效"))?;
                    if &task.id != key {
                        return Err(Error::invalid("定时任务身份无效"));
                    }
                    crate::schedules::validate(&task, plugin)?;
                }
                "tools" => {
                    let tool: crate::mcp::Tool = serde_json::from_value(value.clone())
                        .map_err(|e| Error::invalid(e.to_string()))?;
                    if &tool.name != key
                        || !crate::plugins::identifier(key)
                        || tool.input_schema.get("type").and_then(Value::as_str) != Some("object")
                    {
                        return Err(Error::invalid("工具身份或Schema无效"));
                    }
                    if let Some(schema) = &tool.output_schema
                        && schema.get("type").and_then(Value::as_str) != Some("object")
                    {
                        return Err(Error::invalid("工具输出Schema须为object"));
                    }
                    crate::schema_validation::schemas(
                        &std::iter::once(&tool.input_schema)
                            .chain(tool.output_schema.iter())
                            .collect::<Vec<_>>(),
                    )
                    .map_err(Error::invalid)?;
                }
                "grants"
                    if (value.get("id").and_then(Value::as_str) != Some(key)
                        || value
                            .get("path")
                            .and_then(Value::as_str)
                            .is_none_or(|path| !std::path::Path::new(path).is_absolute())
                        || value
                            .get("name")
                            .and_then(Value::as_str)
                            .is_none_or(|name| name.len() > 200)) =>
                {
                    return Err(Error::invalid("目录授权数据无效"));
                }
                _ => (),
            }
        }
    }
    Ok(())
}

pub fn read(db: &Connection, id: &str) -> Result<Snapshot> {
    let raw = db
        .query_row(
            "SELECT snapshot FROM plugin_platform WHERE plugin_id=?1",
            [id],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(sql)?;
    raw.map(|raw| serde_json::from_str(&raw).map_err(|e| Error::new("IO_ERROR", e.to_string())))
        .transpose()
        .map(Option::unwrap_or_default)
}

pub fn replace(db: &Connection, id: &str, snapshot: &Snapshot) -> Result<String> {
    let mut next = snapshot.clone();
    next.revision = uuid::Uuid::new_v4().to_string();
    validate(&next)?;
    db.execute("INSERT INTO plugin_platform(plugin_id,snapshot) VALUES(?1,?2) ON CONFLICT(plugin_id) DO UPDATE SET snapshot=excluded.snapshot", params![id, serde_json::to_string(&next).map_err(|e| Error::invalid(e.to_string()))?]).map_err(sql)?;
    Ok(next.revision)
}

impl Store {
    pub fn platform_catalog(&self, id: &str) -> Result<Snapshot> {
        let raw = self
            .db
            .query_row(
                "SELECT snapshot FROM plugin_platform_catalog WHERE plugin_id=?1",
                [id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(sql)?;
        raw.map(|raw| serde_json::from_str(&raw).map_err(|e| Error::new("IO_ERROR", e.to_string())))
            .transpose()
            .map(Option::unwrap_or_default)
    }

    pub fn platform_snapshot(&self, id: &str) -> Result<Snapshot> {
        read(&self.db, id)
    }
    pub fn platform_update(
        &self,
        id: &str,
        expected: Option<&str>,
        update: impl FnOnce(&mut Snapshot) -> Result<()>,
    ) -> Result<String> {
        let tx = self.db.unchecked_transaction().map_err(sql)?;
        let mut snapshot = read(&tx, id)?;
        if expected.is_some_and(|expected| expected != snapshot.revision) {
            return Err(Error::new(
                "STATE_CONFLICT",
                "数据已由另一页面修改，请重新读取后提交",
            ));
        }
        update(&mut snapshot)?;
        let revision = replace(&tx, id, &snapshot)?;
        tx.commit().map_err(sql)?;
        Ok(revision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;

    fn feature() -> Value {
        json!({"code":"dynamic","title":"动态功能","instructions":[
            {"id":"open","label":"动态功能","trigger":{"type":"command"}}
        ]})
    }

    #[test]
    fn restored_tools_reject_invalid_nested_schemas_without_replacing_saved_data() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(&directory.path().join("tools.db")).unwrap();
        let mut snapshot: Snapshot = serde_json::from_value(json!({"revision":"old","entries":{"tools":{"echo":{
            "name":"echo", "title":"Echo", "description":"Echo", "commandId":"plugin:test.restore:main:open",
            "inputSchema":{"type":"object","properties":{"n":{"type":"integer"}}},
            "outputSchema":{"type":"object"}
        }}}})).unwrap();
        replace(&store.db, "test.restore", &snapshot).unwrap();
        let saved = read(&store.db, "test.restore").unwrap();
        for field in ["inputSchema", "outputSchema"] {
            let original = snapshot.entries["tools"]["echo"][field].clone();
            snapshot
                .entries
                .get_mut("tools")
                .unwrap()
                .get_mut("echo")
                .unwrap()[field] = json!({"type":"object","properties":{"n":{"$ref":"#/missing"}}});
            assert!(replace(&store.db, "test.restore", &snapshot).is_err());
            assert_eq!(
                read(&store.db, "test.restore").unwrap().revision,
                saved.revision
            );
            snapshot
                .entries
                .get_mut("tools")
                .unwrap()
                .get_mut("echo")
                .unwrap()[field] = original;
        }
    }

    #[test]
    fn catalog_migrates_existing_data_and_tracks_transactions_and_deletion() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("legacy.db");
        let original = json!({"revision":"old","entries":{
            "features":{"dynamic":feature()},"documents":{"text":"kept"},"attachments":{}
        }});
        let old = Connection::open(&path).unwrap();
        old.execute_batch(
            "CREATE TABLE plugin_platform(plugin_id TEXT PRIMARY KEY,snapshot TEXT NOT NULL)",
        )
        .unwrap();
        old.execute(
            "INSERT INTO plugin_platform VALUES('test.catalog',?1)",
            [original.to_string()],
        )
        .unwrap();
        drop(old);
        let store = Store::open(&path).unwrap();
        let catalog = store.platform_catalog("test.catalog").unwrap();
        assert_eq!(catalog.revision, "old");
        assert_eq!(catalog.entries["features"]["dynamic"], feature());
        assert!(!catalog.entries.contains_key("documents"));
        assert!(!catalog.entries.contains_key("attachments"));
        assert_eq!(
            serde_json::to_value(store.platform_snapshot("test.catalog").unwrap()).unwrap(),
            original
        );
        // Restore/version rollback uses replace inside an outer transaction.
        {
            let tx = store.db.unchecked_transaction().unwrap();
            replace(&tx, "test.catalog", &Snapshot::default()).unwrap();
            assert!(
                store
                    .platform_catalog("test.catalog")
                    .unwrap()
                    .entries
                    .is_empty()
            );
            tx.rollback().unwrap();
        }
        assert_eq!(
            store.platform_catalog("test.catalog").unwrap().revision,
            "old"
        );
        let revision = store
            .platform_update("test.catalog", Some("old"), |snapshot| {
                snapshot.entries.get_mut("features").unwrap().clear();
                Ok(())
            })
            .unwrap();
        assert_eq!(
            store.platform_catalog("test.catalog").unwrap().revision,
            revision
        );
        assert!(store.platform_catalog("test.catalog").unwrap().entries["features"].is_empty());
        store
            .db
            .execute(
                "DELETE FROM plugin_platform WHERE plugin_id='test.catalog'",
                [],
            )
            .unwrap();
        assert_eq!(store.platform_catalog("test.catalog").unwrap().revision, "");
        replace(
            &store.db,
            "test.catalog",
            &serde_json::from_value(original).unwrap(),
        )
        .unwrap();
        drop(store);
        let reopened = Store::open(&path).unwrap();
        assert_eq!(
            reopened.platform_catalog("test.catalog").unwrap().entries["features"]["dynamic"],
            feature()
        );
    }

    #[test]
    #[ignore = "manual 32 MiB catalog performance measurement"]
    fn catalog_large_document_benchmark() {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        let root =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/platform-v2-probe");
        let record = crate::models::PluginRecord {
            manifest: crate::plugins::read_manifest(&root).unwrap(),
            root,
            enabled: true,
            source_type: "package".into(),
            development_path: None,
            auto_reload: false,
            issue: None,
            preferences: Default::default(),
            dynamic_features: vec![],
        };
        store.put_plugin(&record).unwrap();
        let measure = || {
            let start = std::time::Instant::now();
            for _ in 0..8 {
                std::hint::black_box(store.plugins().unwrap());
            }
            start.elapsed().as_secs_f64() * 1000.0 / 8.0
        };
        let empty = measure();
        store
            .platform_update(&record.manifest.id, None, |snapshot| {
                snapshot
                    .entries
                    .entry("documents".into())
                    .or_default()
                    .insert("large".into(), json!({"text":"x".repeat(32 * 1024 * 1024)}));
                snapshot
                    .entries
                    .entry("features".into())
                    .or_default()
                    .insert("dynamic".into(), feature());
                Ok(())
            })
            .unwrap();
        let populated = measure();
        assert_eq!(store.plugins().unwrap()[0].dynamic_features.len(), 1);
        let bytes: i64 = store
            .db
            .query_row(
                "SELECT length(snapshot) FROM plugin_platform_catalog",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(bytes < 4096, "catalog must exclude the document payload");
        println!(
            "store.plugins(): empty={empty:.3} ms; 32 MiB document={populated:.3} ms; catalog={bytes} bytes"
        );
    }
}
