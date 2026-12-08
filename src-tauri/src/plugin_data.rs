use crate::{
    models::PluginRecord,
    sdk::{Error, Result},
    storage::Store,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
    time::{Duration, Instant},
};

pub const MAX_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_KEYS: usize = 1000;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Snapshot {
    pub revision: String,
    pub data_version: u32,
    pub entries: Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Operation {
    Set { key: String, value: Value },
    Remove { key: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Commit {
    pub expected_revision: String,
    pub operations: Vec<Operation>,
    pub data_version: Option<u32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Committed {
    pub revision: String,
    pub data_version: u32,
}

fn sql(error: rusqlite::Error) -> Error {
    Error::new("IO_ERROR", error.to_string())
}

pub fn valid_key(key: &str) -> Result<()> {
    if key.is_empty() || key.len() > 200 {
        Err(Error::invalid("存储键长度应为 1～200 字节"))
    } else {
        Ok(())
    }
}

pub fn bytes(entries: &Map<String, Value>) -> usize {
    serde_json::to_vec(entries)
        .expect("JSON values serialize")
        .len()
}

pub fn validate(entries: &Map<String, Value>) -> Result<()> {
    for key in entries.keys() {
        valid_key(key)?;
    }
    if entries.len() > MAX_KEYS || bytes(entries) > MAX_BYTES {
        return Err(Error::limit("每个插件的数据最多 1,000 个键、16 MiB"));
    }
    Ok(())
}

pub fn initialize(db: &Connection, id: &str, target: u32) -> Result<()> {
    let has_data: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM plugin_kv WHERE plugin_id=?1)",
            [id],
            |row| row.get(0),
        )
        .map_err(sql)?;
    db.execute(
        "INSERT OR IGNORE INTO plugin_data_meta(plugin_id,revision,data_version) VALUES(?1,?2,?3)",
        params![
            id,
            uuid::Uuid::new_v4().to_string(),
            if has_data { 0 } else { target }
        ],
    )
    .map_err(sql)?;
    Ok(())
}

pub fn read(db: &Connection, id: &str) -> Result<Snapshot> {
    let metadata = db
        .query_row(
            "SELECT revision,data_version FROM plugin_data_meta WHERE plugin_id=?1",
            [id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?)),
        )
        .optional()
        .map_err(sql)?;
    let (revision, data_version) = metadata.unwrap_or_else(|| ("uninitialized".into(), 0));
    let mut query = db
        .prepare("SELECT key,value FROM plugin_kv WHERE plugin_id=?1 ORDER BY key")
        .map_err(sql)?;
    let entries = query
        .query_map([id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(sql)?
        .map(|row| {
            let (key, raw) = row.map_err(sql)?;
            let value = serde_json::from_str(&raw)
                .map_err(|error| Error::new("IO_ERROR", format!("数据项 {key} 已损坏：{error}")))?;
            Ok((key, value))
        })
        .collect::<Result<Map<_, _>>>()?;
    Ok(Snapshot {
        revision,
        data_version,
        entries,
    })
}

pub fn replace(db: &Connection, id: &str, snapshot: &Snapshot) -> Result<Committed> {
    db.execute("DELETE FROM plugin_kv WHERE plugin_id=?1", [id])
        .map_err(sql)?;
    let mut insert = db
        .prepare("INSERT INTO plugin_kv(plugin_id,key,value) VALUES(?1,?2,?3)")
        .map_err(sql)?;
    for (key, value) in &snapshot.entries {
        insert
            .execute(params![id, key, value.to_string()])
            .map_err(sql)?;
    }
    let revision = uuid::Uuid::new_v4().to_string();
    db.execute("INSERT INTO plugin_data_meta(plugin_id,revision,data_version) VALUES(?1,?2,?3) ON CONFLICT(plugin_id) DO UPDATE SET revision=excluded.revision,data_version=excluded.data_version",
        params![id, revision, snapshot.data_version]).map_err(sql)?;
    Ok(Committed {
        revision,
        data_version: snapshot.data_version,
    })
}

impl Store {
    pub fn data_snapshot(&self, id: &str) -> Result<Snapshot> {
        read(&self.db, id)
    }

    pub fn data_commit(&self, id: &str, request: Commit, target: u32) -> Result<Committed> {
        if request.operations.len() > 2000 {
            return Err(Error::limit("一次提交最多 2,000 个不同键"));
        }
        let mut keys = HashSet::new();
        for op in &request.operations {
            let key = match op {
                Operation::Set { key, .. } | Operation::Remove { key } => key,
            };
            valid_key(key)?;
            if !keys.insert(key) {
                return Err(Error::invalid("一次提交不能重复操作同一个键"));
            }
        }
        let tx = self.db.unchecked_transaction().map_err(sql)?;
        let mut snapshot = read(&tx, id)?;
        if snapshot.revision != request.expected_revision {
            return Err(Error::new(
                "STATE_CONFLICT",
                "数据已由另一个页面修改，请重新读取后处理冲突",
            ));
        }
        if let Some(version) = request.data_version {
            if version != target || snapshot.data_version > target {
                return Err(Error::invalid(
                    "迁移版本必须等于当前插件声明的目标版本，且不能降级",
                ));
            }
            snapshot.data_version = version;
        } else if snapshot.data_version != target {
            return Err(Error::new("BUSY", "请先原子提交插件数据迁移"));
        }
        let old_size = bytes(&snapshot.entries);
        let old_keys = snapshot.entries.len();
        for operation in request.operations {
            match operation {
                Operation::Set { key, value } => {
                    snapshot.entries.insert(key, value);
                }
                Operation::Remove { key } => {
                    snapshot.entries.remove(&key);
                }
            }
        }
        let size = bytes(&snapshot.entries);
        let count = snapshot.entries.len();
        if (size > MAX_BYTES && size > old_size)
            || (count > MAX_KEYS && count > old_keys)
            || ((size > MAX_BYTES || count > MAX_KEYS) && size >= old_size && count >= old_keys)
        {
            // A legacy oversized store remains readable; only shrinking changes may stay oversized.
            return Err(Error::limit("插件数据超限；请减少数据量或使用原生数据目录"));
        }
        if request.data_version.is_some() {
            validate(&snapshot.entries)?;
        }
        let result = replace(&tx, id, &snapshot)?;
        tx.commit().map_err(sql)?;
        Ok(result)
    }

    pub fn data_single(&self, id: &str, operation: Operation) -> Result<()> {
        let snapshot = self.data_snapshot(id)?;
        self.data_commit(
            id,
            Commit {
                expected_revision: snapshot.revision,
                operations: vec![operation],
                data_version: None,
            },
            snapshot.data_version,
        )?;
        Ok(())
    }
}

struct Migration {
    token: String,
    target: u32,
    remaining: Duration,
    last: Instant,
}

#[derive(Default)]
pub struct MigrationManager {
    entries: Mutex<HashMap<String, Migration>>,
}

impl MigrationManager {
    pub fn release(&self, token: &str) {
        self.entries
            .lock()
            .unwrap()
            .retain(|_, migration| migration.token != token);
    }

    pub fn pending(&self, token: &str) -> bool {
        self.entries
            .lock()
            .unwrap()
            .values()
            .any(|migration| migration.token == token)
    }

    pub fn gate(&self, plugin: &str, token: &str, method: &str) -> Result<()> {
        let entries = self.entries.lock().unwrap();
        if let Some(migration) = entries.get(plugin)
            && (migration.token != token
                || !matches!(
                    method,
                    "host.capabilities"
                        | "native.capabilities"
                        | "theme.get"
                        | "log"
                        | "storage.get"
                        | "storage.snapshot"
                        | "storage.commit"
                        | "runtime.ready"
                        | "runtime.pulse"
                        | "window.hide"
                        | "window.back"
                        | "window.height"
                ))
        {
            return Err(Error::new(
                "BUSY",
                "插件正在准备数据，迁移提交成功后才能使用此能力",
            ));
        }
        Ok(())
    }

    pub fn commit(
        &self,
        store: &Store,
        plugin: &str,
        token: &str,
        request: Commit,
        target: u32,
        cancellation: &tokio_util::sync::CancellationToken,
    ) -> Result<Committed> {
        let mut entries = self.entries.lock().unwrap();
        if cancellation.is_cancelled() {
            return Err(Error::closed());
        }
        if let Some(migration) = entries.get(plugin)
            && (migration.token != token || request.data_version != Some(migration.target))
        {
            return Err(Error::invalid(
                "只有当前准备页面可以提交完整目标版本的数据迁移",
            ));
        }
        let result = store.data_commit(plugin, request, target)?;
        entries.remove(plugin);
        Ok(result)
    }

    pub fn expired(&self, active: &HashMap<String, crate::models::ActivePlugin>) -> Vec<String> {
        let now = Instant::now();
        let mut expired = Vec::new();
        self.entries.lock().unwrap().retain(|_, migration| {
            let Some(session) = active.get(&migration.token) else {
                return false;
            };
            let elapsed = now.duration_since(migration.last);
            if !session.visible || session.debugging || elapsed > Duration::from_secs(5) {
                migration.remaining = Duration::from_secs(15);
            } else {
                migration.remaining = migration.remaining.saturating_sub(elapsed);
            }
            migration.last = now;
            if migration.remaining.is_zero() {
                // Cancel before releasing the migration lock so a late commit cannot begin.
                session.cancellation.cancel();
                expired.push(migration.token.clone());
                false
            } else {
                true
            }
        });
        expired
    }
}

pub fn prepare_session(
    state: &crate::commands::AppState,
    record: &PluginRecord,
    token: &str,
) -> crate::storage::Result<()> {
    if crate::system_plugins::trusted_record(record) {
        return Ok(());
    }
    if !record.runnable() {
        return Err(record.issue.clone().unwrap_or_else(|| "插件已停用".into()));
    }
    let snapshot = {
        let store = state.store.lock().unwrap();
        initialize(
            &store.db,
            &record.manifest.id,
            record.manifest.data_version(),
        )
        .map_err(|error| error.to_string())?;
        store
            .data_snapshot(&record.manifest.id)
            .map_err(|error| error.to_string())?
    };
    let target = record.manifest.data_version();
    if snapshot.data_version > target {
        return Err(format!(
            "当前数据版本 {} 高于程序支持的 {target}，请安装兼容程序或恢复数据",
            snapshot.data_version
        ));
    }
    if snapshot.data_version < target {
        validate(&snapshot.entries)
            .map_err(|_| "数据超限，无法迁移；请使用兼容旧程序整理，或导出后清空".to_string())?;
        let mut entries = state.migrations.entries.lock().unwrap();
        if entries.contains_key(&record.manifest.id) {
            return Err("正在准备此插件的数据，请定位已有页面".into());
        }
        entries.insert(
            record.manifest.id.clone(),
            Migration {
                token: token.into(),
                target,
                remaining: Duration::from_secs(15),
                last: Instant::now(),
            },
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn store() -> Store {
        Store::open(std::path::Path::new(":memory:")).unwrap()
    }
    #[test]
    fn atomic_batch_conflict_and_failed_sql_preserve_every_key() {
        let store = store();
        initialize(&store.db, "p", 0).unwrap();
        let before = store.data_snapshot("p").unwrap();
        let request = |revision: String| Commit {
            expected_revision: revision,
            data_version: None,
            operations: vec![
                Operation::Set {
                    key: "one".into(),
                    value: json!(1),
                },
                Operation::Set {
                    key: "two".into(),
                    value: json!(2),
                },
            ],
        };
        store
            .data_commit("p", request(before.revision.clone()), 0)
            .unwrap();
        assert_eq!(
            store
                .data_commit("p", request(before.revision), 0)
                .err()
                .unwrap()
                .code,
            "STATE_CONFLICT"
        );
        store.db.execute_batch("CREATE TRIGGER reject_two BEFORE INSERT ON plugin_kv WHEN NEW.key='two' BEGIN SELECT RAISE(ABORT,'test'); END;").unwrap();
        let before = store.data_snapshot("p").unwrap();
        assert!(
            store
                .data_commit("p", request(before.revision.clone()), 0)
                .is_err()
        );
        let after = store.data_snapshot("p").unwrap();
        assert_eq!(before.entries, after.entries);
        assert_eq!(before.revision, after.revision);
    }
    #[test]
    fn oversized_legacy_data_stays_readable_and_can_only_shrink() {
        let store = store();
        initialize(&store.db, "p", 0).unwrap();
        let big = "x".repeat(MAX_BYTES);
        store
            .db
            .execute(
                "INSERT INTO plugin_kv VALUES('p','large',?1)",
                [json!(big).to_string()],
            )
            .unwrap();
        let before = store.data_snapshot("p").unwrap();
        assert!(bytes(&before.entries) > MAX_BYTES);
        let change = |revision, value| Commit {
            expected_revision: revision,
            operations: vec![Operation::Set {
                key: "large".into(),
                value,
            }],
            data_version: None,
        };
        assert_eq!(
            store
                .data_commit(
                    "p",
                    change(before.revision.clone(), json!(format!("{big}x"))),
                    0
                )
                .err()
                .unwrap()
                .code,
            "LIMIT_EXCEEDED"
        );
        assert_eq!(store.data_snapshot("p").unwrap().revision, before.revision);
        store
            .data_commit(
                "p",
                change(before.revision, json!(&big[..big.len() - 1])),
                0,
            )
            .unwrap();
        let smaller = store.data_snapshot("p").unwrap();
        assert!(bytes(&smaller.entries) > MAX_BYTES);
        store
            .data_commit(
                "p",
                Commit {
                    expected_revision: smaller.revision,
                    operations: vec![Operation::Remove {
                        key: "large".into(),
                    }],
                    data_version: None,
                },
                0,
            )
            .unwrap();
        assert!(store.data_snapshot("p").unwrap().entries.is_empty());
    }

    #[test]
    fn cancelled_migration_cannot_commit_or_open_the_gate() {
        let store = store();
        initialize(&store.db, "p", 0).unwrap();
        let manager = MigrationManager::default();
        manager.entries.lock().unwrap().insert(
            "p".into(),
            Migration {
                token: "page".into(),
                target: 1,
                remaining: Duration::ZERO,
                last: Instant::now(),
            },
        );
        assert!(manager.gate("p", "other", "storage.snapshot").is_err());
        assert!(manager.gate("p", "page", "native.request").is_err());
        assert!(manager.gate("p", "page", "storage.snapshot").is_ok());
        let cancellation = tokio_util::sync::CancellationToken::new();
        cancellation.cancel();
        let before = store.data_snapshot("p").unwrap();
        let result = manager.commit(
            &store,
            "p",
            "page",
            Commit {
                expected_revision: before.revision.clone(),
                operations: vec![Operation::Set {
                    key: "late".into(),
                    value: json!(1),
                }],
                data_version: Some(1),
            },
            1,
            &cancellation,
        );
        assert_eq!(result.err().unwrap().code, "SESSION_CLOSED");
        assert_eq!(store.data_snapshot("p").unwrap().revision, before.revision);
        assert!(manager.pending("page"));
        manager.release("page");
        assert!(!manager.pending("page"));
    }

    #[test]
    fn duplicate_keys_and_data_downgrades_leave_the_revision_unchanged() {
        let store = store();
        initialize(&store.db, "p", 1).unwrap();
        let before = store.data_snapshot("p").unwrap();
        let request = Commit {
            expected_revision: before.revision.clone(),
            operations: vec![
                Operation::Set {
                    key: "a".into(),
                    value: json!(1),
                },
                Operation::Remove { key: "a".into() },
            ],
            data_version: None,
        };
        assert_eq!(
            store.data_commit("p", request, 1).err().unwrap().code,
            "INVALID_ARGUMENT"
        );
        let request = Commit {
            expected_revision: before.revision.clone(),
            operations: vec![],
            data_version: Some(0),
        };
        assert_eq!(
            store.data_commit("p", request, 0).err().unwrap().code,
            "INVALID_ARGUMENT"
        );
        assert_eq!(store.data_snapshot("p").unwrap().revision, before.revision);
    }

    #[test]
    fn migration_and_final_result_quota_are_atomic() {
        let store = store();
        initialize(&store.db, "p", 0).unwrap();
        for index in 0..1000 {
            store
                .db
                .execute(
                    "INSERT INTO plugin_kv VALUES('p',?1,'1')",
                    [format!("old-{index}")],
                )
                .unwrap();
        }
        let before = store.data_snapshot("p").unwrap();
        let mut operations: Vec<_> = (0..1000)
            .map(|i| Operation::Set {
                key: format!("new-{i}"),
                value: json!(2),
            })
            .collect();
        operations.extend((0..1000).map(|i| Operation::Remove {
            key: format!("old-{i}"),
        }));
        store
            .data_commit(
                "p",
                Commit {
                    expected_revision: before.revision,
                    operations,
                    data_version: Some(1),
                },
                1,
            )
            .unwrap();
        let next = store.data_snapshot("p").unwrap();
        assert_eq!(next.data_version, 1);
        assert_eq!(next.entries.len(), 1000);
        assert!(next.entries.keys().all(|key| key.starts_with("new-")));
        let result = store.data_commit(
            "p",
            Commit {
                expected_revision: next.revision.clone(),
                operations: vec![Operation::Set {
                    key: "overflow".into(),
                    value: json!(3),
                }],
                data_version: None,
            },
            1,
        );
        assert_eq!(result.err().unwrap().code, "LIMIT_EXCEEDED");
        assert_eq!(store.data_snapshot("p").unwrap().revision, next.revision);
    }
}
