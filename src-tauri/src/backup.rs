use crate::{
    models::Settings,
    plugin_data,
    storage::{Result, Store},
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{collections::HashSet, io::Write, path::Path};

pub const MAX_BYTES: usize = 256 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Data {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_settings: Option<crate::plugin_runtime::Settings>,
    #[serde(default)]
    pub preferences: std::collections::BTreeMap<String, crate::instructions::Preference>,
    #[serde(default)]
    pub platform: crate::platform_store::Snapshot,
    pub plugin_id: String,
    pub data_version: u32,
    pub entries: Map<String, Value>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Inventory {
    pub id: String,
    pub name: String,
    pub version: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Backup {
    pub format_version: u32,
    pub app_version: String,
    pub created_at: u64,
    pub settings: Option<Settings>,
    pub pinned_ids: Option<Vec<String>>,
    pub plugins: Vec<Inventory>,
    pub plugin_data: Vec<Data>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Selection {
    pub settings: bool,
    pub pins: bool,
    pub plugin_ids: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewItem {
    pub id: String,
    pub data_version: u32,
    pub target_version: Option<u32>,
    pub keys: usize,
    pub bytes: usize,
    pub eligible: bool,
    pub reason: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub token: String,
    pub format_version: u32,
    pub has_settings: bool,
    pub has_pins: bool,
    pub items: Vec<PreviewItem>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestorePoint {
    pub id: String,
    pub created_at: i64,
    pub settings: bool,
    pub pins: bool,
    pub plugin_ids: Vec<String>,
    pub removed_plugin_ids: Vec<String>,
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn validate_settings(settings: &Settings) -> Result<()> {
    crate::host_catalog::validate_settings(settings)?;
    if !["dark", "light", "system"].contains(&settings.theme.as_str()) {
        return Err("备份中的主题无效".into());
    }
    if !["ocean", "neutral", "emerald", "amber"].contains(&settings.theme_color.as_str()) {
        return Err("备份中的主题配色无效".into());
    }
    if settings.shortcut.len() > 100
        || !settings.shortcut.contains('+')
        || settings
            .shortcut
            .parse::<tauri_plugin_global_shortcut::Shortcut>()
            .is_err()
    {
        return Err("备份中的快捷键无效".into());
    }
    Ok(())
}

fn validate(backup: &Backup) -> Result<()> {
    if ![2, 3, 4, 5].contains(&backup.format_version) {
        return Err("不支持此备份格式".into());
    }
    if let Some(settings) = &backup.settings {
        validate_settings(settings)?;
    }
    if let Some(pins) = &backup.pinned_ids {
        let mut seen = HashSet::new();
        if pins.len() > 10_000
            || pins
                .iter()
                .any(|id| id.is_empty() || id.len() > 1000 || !seen.insert(id))
        {
            return Err("固定项包含重复或无效命令".into());
        }
    }
    let mut identities = HashSet::new();
    for item in &backup.plugins {
        if !identities.insert(&item.id) {
            return Err("程序清单含重复插件 ID".into());
        }
    }
    let mut seen = HashSet::new();
    for data in &backup.plugin_data {
        if data.plugin_id.is_empty() || data.plugin_id.len() > 120 || !seen.insert(&data.plugin_id)
        {
            return Err("备份包含重复或无效插件 ID".into());
        }
        crate::platform_store::validate(&data.platform).map_err(|e| e.to_string())?;
        for (id, preference) in &data.preferences {
            if !id.starts_with(&format!("plugin:{}:", data.plugin_id))
                || preference.aliases.len() > 20
                || preference
                    .aliases
                    .iter()
                    .any(|alias| alias.trim().is_empty() || alias.len() > 200)
            {
                return Err("备份中的指令设置无效".into());
            }
        }
        plugin_data::validate(&data.entries)
            .map_err(|error| format!("{}：{error}", data.plugin_id))?;
    }
    Ok(())
}

// Reject duplicate JSON keys before serde_json::Value can silently keep only the last value.
struct UniqueValue(Value);
impl<'de> Deserialize<'de> for UniqueValue {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = UniqueValue;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("JSON without duplicate keys")
            }
            fn visit_bool<E: serde::de::Error>(
                self,
                value: bool,
            ) -> std::result::Result<UniqueValue, E> {
                Ok(UniqueValue(value.into()))
            }
            fn visit_i64<E: serde::de::Error>(
                self,
                value: i64,
            ) -> std::result::Result<UniqueValue, E> {
                Ok(UniqueValue(value.into()))
            }
            fn visit_u64<E: serde::de::Error>(
                self,
                value: u64,
            ) -> std::result::Result<UniqueValue, E> {
                Ok(UniqueValue(value.into()))
            }
            fn visit_f64<E: serde::de::Error>(
                self,
                value: f64,
            ) -> std::result::Result<UniqueValue, E> {
                Ok(UniqueValue(
                    serde_json::Number::from_f64(value)
                        .ok_or_else(|| E::custom("nonfinite number"))?
                        .into(),
                ))
            }
            fn visit_str<E: serde::de::Error>(
                self,
                value: &str,
            ) -> std::result::Result<UniqueValue, E> {
                Ok(UniqueValue(value.into()))
            }
            fn visit_string<E: serde::de::Error>(
                self,
                value: String,
            ) -> std::result::Result<UniqueValue, E> {
                Ok(UniqueValue(value.into()))
            }
            fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<UniqueValue, E> {
                Ok(UniqueValue(Value::Null))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<UniqueValue, A::Error> {
                let mut values = Vec::new();
                while let Some(UniqueValue(value)) = seq.next_element()? {
                    values.push(value);
                }
                Ok(UniqueValue(Value::Array(values)))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<UniqueValue, A::Error> {
                let mut values = Map::new();
                while let Some((key, UniqueValue(value))) =
                    map.next_entry::<String, UniqueValue>()?
                {
                    if values.insert(key.clone(), value).is_some() {
                        return Err(serde::de::Error::custom(format!("重复 JSON 键：{key}")));
                    }
                }
                Ok(UniqueValue(Value::Object(values)))
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

pub fn parse(bytes: &[u8]) -> Result<Backup> {
    if bytes.len() > MAX_BYTES {
        return Err("备份超过 256 MiB".into());
    }
    let UniqueValue(value) =
        serde_json::from_slice(bytes).map_err(|error| format!("备份 JSON 无效：{error}"))?;
    let backup = match value.get("formatVersion").and_then(Value::as_u64) {
        Some(2..=5) => serde_json::from_value(value).map_err(|error| error.to_string())?,
        Some(1) => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct Legacy {
                format_version: u32,
                app_version: String,
                settings: Settings,
                pinned_ids: Vec<String>,
                plugins: Vec<Inventory>,
                plugin_data: Vec<LegacyRow>,
            }
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct LegacyRow {
                plugin_id: String,
                key: String,
                value: Value,
            }
            let old: Legacy = serde_json::from_value(value).map_err(|error| error.to_string())?;
            debug_assert_eq!(old.format_version, 1);
            let mut groups = std::collections::BTreeMap::<String, Map<String, Value>>::new();
            for row in old.plugin_data {
                if groups
                    .entry(row.plugin_id)
                    .or_default()
                    .insert(row.key, row.value)
                    .is_some()
                {
                    return Err("旧备份中存在重复插件数据键".into());
                }
            }
            Backup {
                format_version: 2,
                app_version: old.app_version,
                created_at: 0,
                settings: Some(old.settings),
                pinned_ids: Some(old.pinned_ids),
                plugins: old.plugins,
                plugin_data: groups
                    .into_iter()
                    .map(|(plugin_id, entries)| Data {
                        runtime_settings: None,
                        preferences: Default::default(),
                        platform: Default::default(),
                        plugin_id,
                        data_version: 0,
                        entries,
                    })
                    .collect(),
            }
        }
        _ => return Err("未知备份格式，请使用兼容版本的 bBar".into()),
    };
    validate(&backup)?;
    Ok(backup)
}

pub fn write(path: &Path, backup: &Backup) -> Result<()> {
    validate(backup)?;
    let bytes = serde_json::to_vec_pretty(backup).map_err(|error| error.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err("导出超过 256 MiB，请分插件导出".into());
    }
    atomic_write(path, &bytes)
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or("目标路径没有父目录")?)
        .map_err(|error| error.to_string())?;
    file.write_all(bytes).map_err(|error| error.to_string())?;
    file.as_file()
        .sync_all()
        .map_err(|error| error.to_string())?;
    file.persist(path).map_err(|error| error.to_string())?;
    Ok(())
}

impl Store {
    pub fn backup(&self, selection: Option<&Selection>) -> Result<Backup> {
        let plugins = self.plugins()?;
        let ids: Vec<String> = if let Some(selection) = selection {
            selection.plugin_ids.clone()
        } else {
            let mut stmt = self.db.prepare("SELECT plugin_id FROM plugin_data_meta UNION SELECT plugin_id FROM plugin_kv UNION SELECT id FROM plugins UNION SELECT plugin_id FROM plugin_platform UNION SELECT plugin_id FROM instruction_preferences ORDER BY 1").map_err(|e| e.to_string())?;
            stmt.query_map([], |row| row.get(0))
                .map_err(|e| e.to_string())?
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        };
        let plugin_data = ids
            .into_iter()
            .map(|plugin_id| {
                let snapshot = self
                    .data_snapshot(&plugin_id)
                    .map_err(|error| error.to_string())?;
                Ok(Data {
                    runtime_settings: plugins
                        .iter()
                        .any(|p| p.manifest.id == plugin_id)
                        .then(|| self.plugin_runtime_settings(&plugin_id))
                        .transpose()?,
                    preferences: self.instruction_preferences(&plugin_id)?,
                    platform: self
                        .platform_snapshot(&plugin_id)
                        .map_err(|e| e.to_string())?,
                    plugin_id,
                    data_version: snapshot.data_version,
                    entries: snapshot.entries,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let backup = Backup {
            format_version: 5,
            app_version: env!("CARGO_PKG_VERSION").into(),
            created_at: now(),
            settings: selection
                .is_none_or(|selection| selection.settings)
                .then(|| self.settings.clone()),
            pinned_ids: if selection.is_none_or(|selection| selection.pins) {
                Some(self.pins()?)
            } else {
                None
            },
            plugins: plugins
                .iter()
                .map(|record| Inventory {
                    id: record.manifest.id.clone(),
                    name: record.manifest.name.clone(),
                    version: record.manifest.version.clone(),
                })
                .collect(),
            plugin_data,
        };
        validate(&backup)?;
        Ok(backup)
    }

    pub fn preview_backup(&self, backup: &Backup, token: String) -> Result<Preview> {
        let plugins = self.plugins()?;
        let items = backup
            .plugin_data
            .iter()
            .map(|data| {
                let record = plugins
                    .iter()
                    .find(|record| record.manifest.id == data.plugin_id);
                let target = record.map(|record| record.manifest.data_version());
                let reason = match record {
                    _ if crate::system_plugins::reserved(&data.plugin_id) => {
                        Some("内置设置不能作为插件数据恢复".into())
                    }
                    None => Some("先安装相同 ID 的插件再恢复".into()),
                    Some(record) if record.issue.is_some() => {
                        Some("请先修复插件的兼容或登记问题".into())
                    }
                    Some(_) if target.is_some_and(|version| data.data_version > version) => {
                        Some("备份数据版本较新，请先安装兼容程序".into())
                    }
                    _ => None,
                };
                PreviewItem {
                    id: data.plugin_id.clone(),
                    data_version: data.data_version,
                    target_version: target,
                    keys: data.entries.len(),
                    bytes: plugin_data::bytes(&data.entries),
                    eligible: reason.is_none(),
                    reason,
                }
            })
            .collect();
        Ok(Preview {
            token,
            format_version: backup.format_version,
            has_settings: backup.settings.is_some(),
            has_pins: backup.pinned_ids.is_some(),
            items,
        })
    }

    pub fn restore_backup(
        &mut self,
        backup: &Backup,
        selection: &Selection,
        consumed: Option<&str>,
    ) -> Result<String> {
        validate(backup)?;
        let preview = self.preview_backup(backup, String::new())?;
        let mut seen = HashSet::new();
        for id in &selection.plugin_ids {
            crate::system_plugins::mutable(id)?;
            if !seen.insert(id)
                || !preview
                    .items
                    .iter()
                    .any(|item| &item.id == id && item.eligible)
            {
                return Err(format!("插件 {id} 不可恢复或重复选择"));
            }
        }
        if (selection.settings && backup.settings.is_none())
            || (selection.pins && backup.pinned_ids.is_none())
        {
            return Err("备份不包含选中的分类".into());
        }
        if !selection.settings && !selection.pins && selection.plugin_ids.is_empty() {
            return Err("请至少选择一个恢复范围".into());
        }
        let mut restored_settings = backup.settings.clone();
        if backup.format_version < 5
            && let Some(settings) = &mut restored_settings
        {
            settings.share_plugin_browser = self.settings.share_plugin_browser;
        }
        let mut runtime_settings = std::collections::HashMap::new();
        for data in backup
            .plugin_data
            .iter()
            .filter(|data| selection.plugin_ids.contains(&data.plugin_id))
        {
            if let Some(mut settings) = data.runtime_settings.clone() {
                if backup.format_version < 5 {
                    settings.browser_process_mode = self
                        .plugin_runtime_settings(&data.plugin_id)?
                        .browser_process_mode;
                }
                runtime_settings.insert(data.plugin_id.clone(), settings);
            }
        }
        let checkpoint = self.backup(Some(selection))?;
        let id = uuid::Uuid::new_v4().to_string();
        let tx = self.db.transaction().map_err(|error| error.to_string())?;
        tx.execute(
            "INSERT INTO restore_points(id,created_at,backup,removed_ids) VALUES(?1,?2,?3,'[]')",
            params![
                id,
                now() as i64,
                serde_json::to_string(&checkpoint).map_err(|error| error.to_string())?
            ],
        )
        .map_err(|error| error.to_string())?;
        if let Some(consumed) = consumed {
            tx.execute("DELETE FROM restore_points WHERE id=?1", [consumed])
                .map_err(|error| error.to_string())?;
        }
        if selection.settings {
            tx.execute(
                "INSERT OR REPLACE INTO settings(id,value) VALUES(1,?1)",
                [serde_json::to_string(restored_settings.as_ref().unwrap())
                    .map_err(|error| error.to_string())?],
            )
            .map_err(|error| error.to_string())?;
        }
        if selection.pins {
            tx.execute("DELETE FROM pins", [])
                .map_err(|error| error.to_string())?;
            for (index, pin) in backup.pinned_ids.as_ref().unwrap().iter().enumerate() {
                tx.execute(
                    "INSERT INTO pins(id,position) VALUES(?1,?2)",
                    params![pin, index as i64],
                )
                .map_err(|error| error.to_string())?;
            }
        }
        for data in backup
            .plugin_data
            .iter()
            .filter(|data| selection.plugin_ids.contains(&data.plugin_id))
        {
            crate::platform_store::replace(&tx, &data.plugin_id, &data.platform)
                .map_err(|e| e.to_string())?;
            if let Some(settings) = runtime_settings.get(&data.plugin_id) {
                tx.execute("INSERT INTO plugin_runtime_settings(plugin_id,value) SELECT id,?2 FROM plugins WHERE id=?1 ON CONFLICT(plugin_id) DO UPDATE SET value=excluded.value",
                    params![data.plugin_id, serde_json::to_string(settings).map_err(|e| e.to_string())?]).map_err(|e| e.to_string())?;
            }
            tx.execute(
                "DELETE FROM instruction_preferences WHERE plugin_id=?1",
                [&data.plugin_id],
            )
            .map_err(|e| e.to_string())?;
            for (id, preference) in &data.preferences {
                tx.execute("INSERT INTO instruction_preferences(plugin_id,command_id,enabled,aliases,routing) VALUES(?1,?2,?3,?4,?5)", params![data.plugin_id,id,preference.enabled,serde_json::to_string(&preference.aliases).map_err(|e| e.to_string())?,serde_json::to_string(&preference).map_err(|e|e.to_string())?]).map_err(|e|e.to_string())?;
            }
            plugin_data::replace(
                &tx,
                &data.plugin_id,
                &plugin_data::Snapshot {
                    revision: String::new(),
                    data_version: data.data_version,
                    entries: data.entries.clone(),
                },
            )
            .map_err(|error| error.to_string())?;
        }
        tx.execute("DELETE FROM restore_points WHERE id NOT IN (SELECT id FROM restore_points ORDER BY rowid DESC LIMIT 3)", []).map_err(|error| error.to_string())?;
        tx.commit().map_err(|error| error.to_string())?;
        if selection.settings {
            self.settings = restored_settings.unwrap();
        }
        Ok(id)
    }

    pub fn restore_point(&self, id: &str) -> Result<Backup> {
        let raw: String = self
            .db
            .query_row(
                "SELECT backup FROM restore_points WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?
            .ok_or("恢复检查点不存在")?;
        parse(raw.as_bytes())
    }

    pub fn restore_points(&self) -> Result<Vec<RestorePoint>> {
        let mut stmt = self
            .db
            .prepare(
                "SELECT id,created_at,backup,removed_ids FROM restore_points ORDER BY rowid DESC",
            )
            .map_err(|e| e.to_string())?;
        stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(|e| e.to_string())?
        .map(|row| {
            let (id, created_at, raw, removed) = row.map_err(|e| e.to_string())?;
            let backup = parse(raw.as_bytes())?;
            Ok(RestorePoint {
                id,
                created_at,
                settings: backup.settings.is_some(),
                pins: backup.pinned_ids.is_some(),
                plugin_ids: backup
                    .plugin_data
                    .into_iter()
                    .map(|data| data.plugin_id)
                    .collect(),
                removed_plugin_ids: serde_json::from_str(&removed)
                    .map_err(|error| error.to_string())?,
            })
        })
        .collect()
    }

    pub fn delete_plugin_data(
        &self,
        id: &str,
        target: Option<u32>,
        all_copies: bool,
    ) -> Result<()> {
        crate::system_plugins::mutable(id)?;
        let tx = self
            .db
            .unchecked_transaction()
            .map_err(|error| error.to_string())?;
        delete_plugin_data_in(&tx, id, target, all_copies)?;
        tx.commit().map_err(|error| error.to_string())
    }
}

pub(crate) fn delete_plugin_data_in(
    db: &rusqlite::Connection,
    id: &str,
    target: Option<u32>,
    all_copies: bool,
) -> Result<()> {
    db.execute(
        "DELETE FROM instruction_preferences WHERE plugin_id=?1",
        [id],
    )
    .map_err(|e| e.to_string())?;
    db.execute("DELETE FROM plugin_platform WHERE plugin_id=?1", [id])
        .map_err(|e| e.to_string())?;
    if let Some(target) = target {
        plugin_data::replace(
            db,
            id,
            &plugin_data::Snapshot {
                revision: String::new(),
                data_version: target,
                entries: Map::new(),
            },
        )
        .map_err(|error| error.to_string())?;
    } else {
        db.execute("DELETE FROM plugin_kv WHERE plugin_id=?1", [id])
            .map_err(|error| error.to_string())?;
        db.execute("DELETE FROM plugin_data_meta WHERE plugin_id=?1", [id])
            .map_err(|error| error.to_string())?;
    }
    if all_copies {
        db.execute("DELETE FROM plugin_version_platform WHERE version_id IN (SELECT id FROM plugin_versions WHERE plugin_id=?1)", [id]).map_err(|e|e.to_string())?;
        db.execute("DELETE FROM plugin_version_data WHERE version_id IN (SELECT id FROM plugin_versions WHERE plugin_id=?1)", [id]).map_err(|error| error.to_string())?;
        let mut stmt = db
            .prepare("SELECT id,backup,removed_ids FROM restore_points")
            .map_err(|error| error.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        for (point, raw, removed) in rows {
            let mut backup = parse(raw.as_bytes())?;
            let count = backup.plugin_data.len();
            backup.plugin_data.retain(|data| data.plugin_id != id);
            if count != backup.plugin_data.len() {
                let mut removed: Vec<String> =
                    serde_json::from_str(&removed).map_err(|e| e.to_string())?;
                removed.push(id.into());
                db.execute(
                    "UPDATE restore_points SET backup=?2,removed_ids=?3 WHERE id=?1",
                    params![
                        point,
                        serde_json::to_string(&backup).map_err(|e| e.to_string())?,
                        serde_json::to_string(&removed).map_err(|e| e.to_string())?
                    ],
                )
                .map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{Manifest, PluginRecord};
    use serde_json::json;

    fn store() -> Store {
        let mut store = Store::open(Path::new(":memory:")).unwrap();
        for id in ["one", "two"] {
            let mut manifest: Manifest =
                serde_json::from_str(include_str!("../../tests/fixtures/ui-probe/bbar.json"))
                    .unwrap();
            manifest.id = id.into();
            store
                .put_plugin(&PluginRecord {
                    preferences: Default::default(),
                    dynamic_features: vec![],
                    manifest,
                    root: Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/ui-probe"),
                    enabled: true,
                    source_type: "package".into(),
                    development_path: None,
                    auto_reload: false,
                    issue: None,
                })
                .unwrap();
            store
                .kv_set(id, "keep", &json!({"nested":[1,"中文",null]}))
                .unwrap();
        }
        store.set_pinned("builtin:plugins", true).unwrap();
        store
    }
    fn selected() -> Selection {
        Selection {
            settings: false,
            pins: true,
            plugin_ids: vec!["one".into()],
        }
    }

    #[test]
    fn browser_modes_restore_by_version_and_selected_scope() {
        use crate::browser_profiles::Mode;
        for version in [2, 3, 4, 5] {
            for settings_scope in [false, true] {
                for plugin_scope in [false, true] {
                    let mut store = store();
                    let mut backup = store.backup(None).unwrap();
                    assert_eq!(backup.format_version, 5);
                    backup.format_version = version;
                    backup.settings.as_mut().unwrap().share_plugin_browser = false;
                    for data in &mut backup.plugin_data {
                        data.runtime_settings.as_mut().unwrap().browser_process_mode =
                            Mode::Inherit;
                    }
                    store.settings.share_plugin_browser = true;
                    for id in ["one", "two"] {
                        store
                            .set_plugin_runtime_settings(
                                id,
                                &crate::plugin_runtime::Settings {
                                    browser_process_mode: Mode::Shared,
                                    ..Default::default()
                                },
                            )
                            .unwrap();
                    }
                    let backup = parse(&serde_json::to_vec(&backup).unwrap()).unwrap();
                    let selection = Selection {
                        settings: settings_scope,
                        pins: true,
                        plugin_ids: if plugin_scope {
                            vec!["one".into()]
                        } else {
                            vec![]
                        },
                    };
                    let checkpoint = store.restore_backup(&backup, &selection, None).unwrap();
                    assert_eq!(
                        store.settings.share_plugin_browser,
                        version < 5 || !settings_scope
                    );
                    assert_eq!(
                        store
                            .plugin_runtime_settings("one")
                            .unwrap()
                            .browser_process_mode,
                        if version == 5 && plugin_scope {
                            Mode::Inherit
                        } else {
                            Mode::Shared
                        }
                    );
                    assert_eq!(
                        store
                            .plugin_runtime_settings("two")
                            .unwrap()
                            .browser_process_mode,
                        Mode::Shared
                    );
                    let undo = store.restore_point(&checkpoint).unwrap();
                    store
                        .restore_backup(&undo, &selection, Some(&checkpoint))
                        .unwrap();
                    assert!(store.settings.share_plugin_browser);
                    assert_eq!(
                        store
                            .plugin_runtime_settings("one")
                            .unwrap()
                            .browser_process_mode,
                        Mode::Shared
                    );
                }
            }
        }
        let mut store = store();
        store.settings.share_plugin_browser = true;
        store
            .set_plugin_runtime_settings(
                "one",
                &crate::plugin_runtime::Settings {
                    browser_process_mode: Mode::Isolated,
                    ..Default::default()
                },
            )
            .unwrap();
        let legacy = json!({"formatVersion":1,"appVersion":"old","settings":Settings::default(),"pinnedIds":[],"plugins":[],"pluginData":[{"pluginId":"one","key":"a","value":1}]});
        let backup = parse(&serde_json::to_vec(&legacy).unwrap()).unwrap();
        store
            .restore_backup(
                &backup,
                &Selection {
                    settings: true,
                    pins: false,
                    plugin_ids: vec!["one".into()],
                },
                None,
            )
            .unwrap();
        assert!(store.settings.share_plugin_browser);
        assert_eq!(
            store
                .plugin_runtime_settings("one")
                .unwrap()
                .browser_process_mode,
            Mode::Isolated
        );
    }

    #[test]
    fn selected_restore_replaces_whole_store_and_undo_preserves_unselected_data() {
        let mut store = store();
        let backup = store.backup(None).unwrap();
        store.kv_set("one", "later", &json!(true)).unwrap();
        store.kv_set("two", "untouched", &json!(42)).unwrap();
        let before = store.data_snapshot("one").unwrap();
        let other = store.data_snapshot("two").unwrap();
        store.set_pinned("builtin:settings", true).unwrap();
        let point = store.restore_backup(&backup, &selected(), None).unwrap();
        assert_eq!(store.data_snapshot("one").unwrap().entries.len(), 1);
        assert_eq!(store.data_snapshot("two").unwrap().entries, other.entries);
        assert_eq!(store.pins().unwrap(), vec!["builtin:plugins"]);
        let checkpoint = store.restore_point(&point).unwrap();
        store
            .restore_backup(&checkpoint, &selected(), Some(&point))
            .unwrap();
        let restored = store.data_snapshot("one").unwrap();
        assert_eq!(restored.entries, before.entries);
        assert_ne!(restored.revision, before.revision);
        assert_eq!(store.pins().unwrap().len(), 2);
    }

    #[test]
    fn failed_batch_restoration_rolls_back_data_pins_settings_and_checkpoint() {
        let mut store = store();
        let mut backup = store.backup(None).unwrap();
        backup.settings.as_mut().unwrap().theme = "light".into();
        backup.pinned_ids = Some(Vec::new());
        store.kv_set("one", "later", &json!(true)).unwrap();
        let before = store.data_snapshot("one").unwrap();
        store.db.execute_batch("CREATE TRIGGER reject_two BEFORE INSERT ON plugin_kv WHEN NEW.plugin_id='two' BEGIN SELECT RAISE(ABORT,'test restore interruption'); END;").unwrap();
        let selection = Selection {
            settings: true,
            pins: true,
            plugin_ids: vec!["one".into(), "two".into()],
        };
        assert!(store.restore_backup(&backup, &selection, None).is_err());
        assert_eq!(
            store.data_snapshot("one").unwrap().revision,
            before.revision
        );
        assert_eq!(store.data_snapshot("one").unwrap().entries, before.entries);
        assert_eq!(store.settings.theme, "dark");
        assert_eq!(store.pins().unwrap(), vec!["builtin:plugins"]);
        assert!(store.restore_points().unwrap().is_empty());
    }

    #[test]
    fn legacy_import_and_strict_validation_do_not_install_or_authorize_plugins() {
        let mut store = store();
        let legacy = json!({"formatVersion":1,"appVersion":"0.1.0-alpha.24","settings":store.settings,"pinnedIds":[],"plugins":[],"pluginData":[{"pluginId":"one","key":"a","value":1}]});
        let backup = parse(&serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert_eq!(backup.plugin_data[0].data_version, 0);
        let mut duplicate = legacy.clone();
        duplicate["pluginData"]
            .as_array_mut()
            .unwrap()
            .push(legacy["pluginData"][0].clone());
        assert!(parse(&serde_json::to_vec(&duplicate).unwrap()).is_err());
        assert!(parse(br#"{"formatVersion":2,"formatVersion":1}"#).is_err());
        let mut unknown = backup.clone();
        unknown.plugin_data[0].plugin_id = "not-installed".into();
        assert!(!store.preview_backup(&unknown, String::new()).unwrap().items[0].eligible);
        assert!(
            store
                .restore_backup(
                    &unknown,
                    &Selection {
                        settings: false,
                        pins: false,
                        plugin_ids: vec!["not-installed".into()]
                    },
                    None
                )
                .is_err()
        );
        assert_eq!(store.plugins().unwrap().len(), 2);
        unknown = backup;
        unknown.plugin_data[0].data_version = 5;
        assert!(!store.preview_backup(&unknown, String::new()).unwrap().items[0].eligible);
    }

    #[test]
    fn deleting_all_copies_removes_only_selected_plugin_from_shared_checkpoints() {
        let mut store = store();
        let backup = store.backup(None).unwrap();
        let selection = Selection {
            settings: false,
            pins: false,
            plugin_ids: vec!["one".into(), "two".into()],
        };
        for _ in 0..4 {
            store.restore_backup(&backup, &selection, None).unwrap();
        }
        assert_eq!(store.restore_points().unwrap().len(), 3);
        store.remove_plugin("one", true).unwrap();
        let points = store.restore_points().unwrap();
        for point in points {
            assert_eq!(point.plugin_ids, vec!["two"]);
            assert_eq!(point.removed_plugin_ids, vec!["one"]);
        }
        assert!(store.data_snapshot("one").unwrap().entries.is_empty());
        assert!(!store.data_snapshot("two").unwrap().entries.is_empty());
    }

    #[test]
    fn format_two_roundtrip_and_replacing_existing_file_preserve_all_values() {
        let store = store();
        let backup = store.backup(None).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("backup.json");
        std::fs::write(&path, b"old incomplete backup").unwrap();
        write(&path, &backup).unwrap();
        let loaded = parse(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(
            serde_json::to_value(loaded).unwrap(),
            serde_json::to_value(backup).unwrap()
        );
    }
}
