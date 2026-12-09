use crate::{
    backup::{self, Backup, Selection},
    commands::{self, AppState},
    models::Snapshot,
    plugin_data, plugins,
    storage::{Result, Store},
};
use serde::Serialize;
use serde_json::json;
use std::{collections::BTreeSet, fs, path::Path, sync::atomic::Ordering};
use tauri::{AppHandle, Emitter, State, Webview};

pub struct PendingRestore {
    pub token: String,
    pub backup: Backup,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreResult {
    pub snapshot: Snapshot,
    pub checkpoint_id: String,
    pub warnings: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DataInfo {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub data_version: u32,
    pub target_version: Option<u32>,
    pub keys: usize,
    pub bytes: usize,
    pub platform_keys: usize,
    pub platform_bytes: usize,
    pub oversized: bool,
    pub issue: Option<String>,
    pub history_snapshots: u32,
    pub native_data_path: String,
    pub native_data_present: bool,
    pub cache_present: bool,
}

#[tauri::command(async)]
pub fn get_data_overview(webview: Webview, state: State<'_, AppState>) -> Result<Vec<DataInfo>> {
    commands::host(&webview)?;
    let store = state.store.lock().unwrap();
    data_overview(&store, &state.data_dir)
}

fn managed_directory_ids(data_dir: &Path, folder: &str) -> Result<Vec<String>> {
    let root = data_dir.join(folder);
    let metadata = match fs::symlink_metadata(&root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Ok(Vec::new());
    }
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    if root.parent() != Some(data_dir) {
        return Ok(Vec::new());
    }
    let mut ids = Vec::new();
    for entry in fs::read_dir(&root).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let file_type = entry.file_type().map_err(|error| error.to_string())?;
        if !file_type.is_dir() || file_type.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        let Some(id) = name.to_str() else { continue };
        if !plugins::identifier(id) || id.starts_with('.') {
            continue;
        }
        let path = entry
            .path()
            .canonicalize()
            .map_err(|error| error.to_string())?;
        if path.parent() == Some(root.as_path()) {
            ids.push(id.to_string());
        }
    }
    Ok(ids)
}

fn data_overview(store: &Store, data_dir: &Path) -> Result<Vec<DataInfo>> {
    let data_dir = data_dir.canonicalize().map_err(|error| error.to_string())?;
    let plugins = store.plugins()?;
    let mut stmt = store.db.prepare("SELECT plugin_id FROM plugin_data_meta UNION SELECT plugin_id FROM plugin_kv UNION SELECT id FROM plugins UNION SELECT plugin_id FROM plugin_platform UNION SELECT plugin_id FROM instruction_preferences ORDER BY 1").map_err(|e| e.to_string())?;
    let mut ids = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<std::result::Result<BTreeSet<_>, _>>()
        .map_err(|e| e.to_string())?;
    for folder in ["webviews", "plugin-data"] {
        for id in managed_directory_ids(&data_dir, folder)? {
            if !ids.iter().any(|known| known.eq_ignore_ascii_case(&id)) {
                ids.insert(id);
            }
        }
    }
    ids.into_iter().filter(|id| !crate::system_plugins::reserved(id)).map(|id| {
        let record = plugins.iter().find(|record| record.manifest.id == id);
        let (data_version, keys, bytes, issue) = match store.data_snapshot(&id) {
            Ok(data) => (data.data_version, data.entries.len(), plugin_data::bytes(&data.entries), None),
            Err(error) => (0, 0, 0, Some(error.to_string())),
        };
        let platform=store.platform_snapshot(&id).map_err(|e|e.to_string())?;
        let platform_keys=platform.entries.values().map(std::collections::BTreeMap::len).sum::<usize>();
        let platform_bytes=serde_json::to_vec(&platform).map_err(|e|e.to_string())?.len();
        let history_snapshots = store.db.query_row("SELECT COUNT(*) FROM plugin_version_data d JOIN plugin_versions v ON v.id=d.version_id WHERE v.plugin_id=?1", [&id], |row| row.get(0)).map_err(|e| e.to_string())?;
        let directory = data_dir.join("plugin-data").join(&id);
        Ok(DataInfo { name: record.map_or_else(|| id.clone(), |record| record.manifest.name.clone()),
            installed: record.is_some(), data_version, target_version: record.map(|record| record.manifest.data_version()),
            keys, bytes, platform_keys, platform_bytes, oversized: keys > plugin_data::MAX_KEYS || bytes > plugin_data::MAX_BYTES || platform_keys > 10_000 || platform_bytes > crate::platform_store::MAX_BYTES, issue, history_snapshots,
            native_data_path: directory.join("data").to_string_lossy().into_owned(), native_data_present: directory.join("data").exists(), cache_present: directory.join("cache").exists() || data_dir.join("webviews").join(&id).exists(), id })
    }).collect()
}

#[tauri::command]
pub async fn choose_backup(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
) -> Result<Option<backup::Preview>> {
    commands::host(&webview)?;
    state.pending_restore.lock().unwrap().take();
    if state.dialog_open.swap(true, Ordering::SeqCst) {
        return Err("已有文件对话框打开".into());
    }
    let _guard = commands::DialogGuard(&state.dialog_open);
    let parent = webview.window();
    let _hold = crate::windows::sessions::hold(&app, parent.label(), "dialog");
    let selected = rfd::AsyncFileDialog::new()
        .set_parent(&parent)
        .set_title("选择设置与 SDK 数据备份")
        .add_filter("JSON 备份", &["json"])
        .pick_file()
        .await;
    let Some(file) = selected else {
        return Ok(None);
    };
    if fs::metadata(file.path()).map_err(|e| e.to_string())?.len() > backup::MAX_BYTES as u64 {
        return Err("备份超过 256 MiB".into());
    }
    let mut backup = backup::parse(&fs::read(file.path()).map_err(|e| e.to_string())?)?;
    for data in &mut backup.plugin_data {
        data.platform.entries.remove("grants");
        for kind in ["schedules", "tools"] {
            if let Some(entries) = data.platform.entries.get_mut(kind) {
                for value in entries.values_mut() {
                    value["enabled"] = serde_json::json!(false);
                    if kind == "schedules" {
                        value["approved"] = serde_json::json!(false);
                        value["next"] = serde_json::Value::Null;
                    }
                }
            }
        }
    }
    let token = uuid::Uuid::new_v4().to_string();
    let preview = state
        .store
        .lock()
        .unwrap()
        .preview_backup(&backup, token.clone())?;
    *state.pending_restore.lock().unwrap() = Some(PendingRestore { token, backup });
    Ok(Some(preview))
}

#[tauri::command]
pub fn cancel_backup_restore(
    webview: Webview,
    state: State<'_, AppState>,
    token: String,
) -> Result<()> {
    commands::host(&webview)?;
    let mut pending = state.pending_restore.lock().unwrap();
    if pending
        .as_ref()
        .is_some_and(|preview| preview.token == token)
    {
        pending.take();
    }
    Ok(())
}

fn restore(
    app: &AppHandle,
    state: &AppState,
    backup: Backup,
    selection: Selection,
    consumed: Option<&str>,
) -> Result<RestoreResult> {
    let _mutation = state.plugin_mutation.lock().unwrap();
    // Revalidate before disturbing running pages, then validate again in the transaction.
    let preview = state
        .store
        .lock()
        .unwrap()
        .preview_backup(&backup, String::new())?;
    for id in &selection.plugin_ids {
        crate::system_plugins::mutable(id)?;
        if !preview
            .items
            .iter()
            .any(|item| &item.id == id && item.eligible)
        {
            return Err(format!("插件 {id} 当前不可恢复，请重新预览"));
        }
    }
    for id in &selection.plugin_ids {
        commands::close_if_active(app, id)?;
    }
    let (previous, checkpoint_id) = {
        let mut store = state.store.lock().unwrap();
        let previous = store.settings.clone();
        let checkpoint_id = store.restore_backup(&backup, &selection, consumed)?;
        (previous, checkpoint_id)
    };
    let warnings = if selection.settings {
        commands::apply_restored_settings(app, state, Some(&previous))
    } else {
        crate::routing::refresh(app).err().into_iter().collect()
    };
    let _ = app.emit_to("main", "catalog-changed", ());
    Ok(RestoreResult {
        snapshot: commands::snapshot(state)?,
        checkpoint_id,
        warnings,
    })
}

#[tauri::command]
pub async fn restore_backup(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    token: String,
    selection: Selection,
) -> Result<RestoreResult> {
    commands::host(&webview)?;
    let preview = {
        let mut pending = state.pending_restore.lock().unwrap();
        if pending
            .as_ref()
            .is_none_or(|preview| preview.token != token)
        {
            return Err("备份预览已失效，请重新选择".into());
        }
        pending.take().expect("validated restore token")
    };
    restore(&app, &state, preview.backup, selection, None)
}

#[tauri::command]
pub fn get_restore_points(
    webview: Webview,
    state: State<'_, AppState>,
) -> Result<Vec<backup::RestorePoint>> {
    commands::host(&webview)?;
    state.store.lock().unwrap().restore_points()
}

#[tauri::command]
pub async fn undo_restore(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
) -> Result<RestoreResult> {
    commands::host(&webview)?;
    let backup = state.store.lock().unwrap().restore_point(&id)?;
    let selection = Selection {
        settings: backup.settings.is_some(),
        pins: backup.pinned_ids.is_some(),
        plugin_ids: backup
            .plugin_data
            .iter()
            .map(|data| data.plugin_id.clone())
            .collect(),
    };
    restore(&app, &state, backup, selection, Some(&id))
}

#[tauri::command]
pub async fn retry_system_settings(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
) -> Result<Vec<String>> {
    commands::host(&webview)?;
    Ok(commands::apply_restored_settings(&app, &state, None))
}

#[tauri::command]
pub async fn export_plugin_data(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
    raw: bool,
) -> Result<Option<String>> {
    commands::host(&webview)?;
    if state.dialog_open.swap(true, Ordering::SeqCst) {
        return Err("已有文件对话框打开".into());
    }
    let _guard = commands::DialogGuard(&state.dialog_open);
    let parent = webview.window();
    let _hold = crate::windows::sessions::hold(&app, parent.label(), "dialog");
    let selected = rfd::AsyncFileDialog::new()
        .set_parent(&parent)
        .set_title(if raw {
            "导出原始 SDK 数据（不能直接恢复）"
        } else {
            "导出插件 SDK 数据备份"
        })
        .set_file_name("plugin-data.json")
        .save_file()
        .await;
    let Some(file) = selected else {
        return Ok(None);
    };
    let store = state.store.lock().unwrap();
    if raw {
        let mut stmt = store
            .db
            .prepare("SELECT key,value FROM plugin_kv WHERE plugin_id=?1 ORDER BY key")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([&id], |row| {
                Ok(json!({"key":row.get::<_,String>(0)?,"rawJson":row.get::<_,String>(1)?}))
            })
            .map_err(|e| e.to_string())?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let bytes = serde_json::to_vec_pretty(
            &json!({"format":"bbar-raw-plugin-data","restorable":false,"pluginId":id,"rows":rows}),
        )
        .map_err(|e| e.to_string())?;
        backup::atomic_write(file.path(), &bytes)?;
    } else {
        let backup = store.backup(Some(&Selection {
            settings: false,
            pins: false,
            plugin_ids: vec![id],
        }))?;
        backup::write(file.path(), &backup)?;
    }
    Ok(Some(file.path().to_string_lossy().into_owned()))
}

#[tauri::command]
pub async fn clear_plugin_data(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
    scope: String,
) -> Result<Snapshot> {
    commands::host(&webview)?;
    crate::system_plugins::mutable(&id)?;
    if !matches!(scope.as_str(), "kv" | "cache" | "native" | "all") {
        return Err("未知清理范围".into());
    }
    if !plugins::identifier(&id) || id.starts_with('.') {
        return Err("无效插件 ID".into());
    }
    let _mutation = state.plugin_mutation.lock().unwrap();
    let records = state.store.lock().unwrap().plugins()?;
    if scope != "kv" {
        state
            .store
            .lock()
            .unwrap()
            .check_identity(&id)
            .map_err(|_| "存在大小写冲突登记或数据，不能删除共用的受管目录".to_string())?;
    }
    commands::close_if_active(&app, &id)?;
    let store = state.store.lock().unwrap();
    if scope == "kv" || scope == "all" {
        let target = records
            .iter()
            .find(|record| record.manifest.id == id)
            .map(|record| record.manifest.data_version());
        store.delete_plugin_data(&id, target, scope == "all")?;
    }
    drop(store);
    if scope == "all" || scope == "cache" {
        state.store.lock().unwrap().retire_webview_profile(&id)?;
        let handle = app.clone();
        tauri::async_runtime::spawn_blocking(move || crate::browser_profiles::cleanup(&handle));
    }
    // SDK data includes instruction bindings. Reconcile immediately after the
    // database commit, even if subsequent native/cache directory cleanup fails.
    let routing_result = if scope == "kv" || scope == "all" {
        crate::routing::refresh(&app)
    } else {
        Ok(())
    };
    let _ = app.emit_to("main", "catalog-changed", ());
    if scope != "kv" {
        let base = state.data_dir.join("plugin-data");
        let paths = match scope.as_str() {
            "cache" => vec![
                (base.clone(), base.join(&id).join("cache")),
                (
                    state.data_dir.join("webviews"),
                    state.data_dir.join("webviews").join(&id),
                ),
            ],
            "native" => vec![(base.clone(), base.join(&id).join("data"))],
            _ => vec![
                (base.clone(), base.join(&id)),
                (
                    state.data_dir.join("webviews"),
                    state.data_dir.join("webviews").join(&id),
                ),
            ],
        };
        for (root, path) in paths {
            plugins::remove_managed_directory(&root, &path).map_err(|error| {
                format!(
                    "{}；目录 {} 暂未清理：{error}",
                    if scope == "all" {
                        "SDK 数据及其副本已清理"
                    } else {
                        "已停止插件；此前已清理的目录不会回滚"
                    },
                    path.display()
                )
            })?;
        }
    }
    routing_result.map_err(|error| format!("数据已清理，但快捷键更新失败：{error}"))?;
    commands::snapshot(&state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_over_kv_item_limit_remain_exportable_with_separate_quotas() {
        let temporary = tempfile::tempdir().unwrap();
        let store = Store::open(&temporary.path().join("bbar.db")).unwrap();
        store
            .platform_update("test.documents", None, |snapshot| {
                let docs = snapshot.entries.entry("documents".into()).or_default();
                for index in 0..1100 {
                    docs.insert(format!("note:{index}"), json!({"text":"content"}));
                }
                Ok(())
            })
            .unwrap();
        let items = data_overview(&store, temporary.path()).unwrap();
        let item = items
            .iter()
            .find(|item| item.id == "test.documents")
            .unwrap();
        assert_eq!(item.keys, 0);
        assert_eq!(item.platform_keys, 1100);
        assert!(!item.oversized);
    }

    #[test]
    fn filesystem_only_leftovers_remain_manageable_without_sdk_rows() {
        let temporary = tempfile::tempdir().unwrap();
        let data_dir = temporary.path();
        let store = Store::open(&data_dir.join("bbar.db")).unwrap();
        for relative in [
            "webviews/test.web-only/Default",
            "plugin-data/test.native-only/data",
            "plugin-data/test.cache-only/cache",
            "webviews/test.shared/Default",
            "plugin-data/test.shared/cache",
            "webviews/.hidden",
            "plugin-data/invalid id",
        ] {
            fs::create_dir_all(data_dir.join(relative)).unwrap();
        }
        fs::write(data_dir.join("webviews/test.file"), b"not a directory").unwrap();

        let items = data_overview(&store, data_dir).unwrap();
        assert_eq!(items.len(), 4);
        assert!(items.iter().all(|item| !item.installed && item.keys == 0));
        let web = items
            .iter()
            .find(|item| item.id == "test.web-only")
            .unwrap();
        assert!(web.cache_present);
        assert!(!web.native_data_present);
        let native = items
            .iter()
            .find(|item| item.id == "test.native-only")
            .unwrap();
        assert!(native.native_data_present);
        assert!(!native.cache_present);
        assert!(
            items
                .iter()
                .find(|item| item.id == "test.cache-only")
                .unwrap()
                .cache_present
        );

        store
            .db
            .execute(
                "INSERT INTO plugin_data_meta VALUES(?1,'existing-data',0)",
                ["Test.Shared"],
            )
            .unwrap();
        let items = data_overview(&store, data_dir).unwrap();
        assert_eq!(items.len(), 4);
        assert!(items.iter().any(|item| item.id == "Test.Shared"));
        assert!(!items.iter().any(|item| item.id == "test.shared"));

        plugins::remove_managed_directory(
            &data_dir.join("webviews"),
            &data_dir.join("webviews/test.web-only"),
        )
        .unwrap();
        assert!(
            data_overview(&store, data_dir)
                .unwrap()
                .iter()
                .all(|item| item.id != "test.web-only")
        );
    }
}
