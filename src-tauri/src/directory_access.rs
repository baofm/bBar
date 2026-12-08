use crate::{
    commands::AppState,
    models::ActivePlugin,
    sdk::{Error, Result},
    storage,
};
use notify::Watcher;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Mutex};
use tauri::{AppHandle, Manager, State, Webview};

#[derive(Default)]
pub struct DirectoryAccess {
    watchers: Mutex<HashMap<String, (String, notify::RecommendedWatcher)>>,
}
impl DirectoryAccess {
    pub fn close_session(&self, token: &str) {
        self.watchers
            .lock()
            .unwrap()
            .retain(|_, (owner, _)| owner != token);
    }
}
fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    value
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::invalid(format!("缺少{name}")))
}
pub fn request(
    app: &AppHandle,
    token: &str,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
) -> Result<Value> {
    if !active.permissions.iter().any(|p| p == "files:directory") {
        return Err(Error::denied());
    }
    let state = app.state::<AppState>();
    let _mutation =
        crate::runtime::lock_session_mutation(&state.plugin_mutation, &active.cancellation)?;
    match method {
        "directory.watch" => {
            let root = active.files.directory(
                field(&payload, "directory")?,
                payload.get("path").and_then(Value::as_str).unwrap_or(""),
                true,
            )?;
            let mut watchers = state.directory_access.watchers.lock().unwrap();
            if watchers
                .values()
                .filter(|(owner, _)| owner == token)
                .count()
                >= 8
            {
                return Err(Error::limit("每个实例最多8个目录监听"));
            }
            let id = uuid::Uuid::new_v4().to_string();
            let watched_id = id.clone();
            let owner = token.to_string();
            let app = app.clone();
            let cancelled = active.cancellation.clone();
            let watched_root = root.clone();
            let mut watcher=notify::recommended_watcher(move|event:notify::Result<notify::Event>|{
                if cancelled.is_cancelled(){return;}
                let value=match event{Ok(event)=>json!({"id":watched_id,"kind":format!("{:?}",event.kind),"paths":event.paths.iter().filter_map(|path|path.strip_prefix(&watched_root).ok().map(|path|path.to_string_lossy().into_owned())).take(200).collect::<Vec<_>>()}),Err(error)=>json!({"id":watched_id,"error":error.to_string()})};
                if let Some(page)=app.get_webview(&owner){let _=page.eval(format!("window.__bbarDirectoryChange?.({value})"));}
            }).map_err(|e|Error::new("IO_ERROR",e.to_string()))?;
            watcher
                .watch(&root, notify::RecursiveMode::NonRecursive)
                .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
            watchers.insert(id.clone(), (token.into(), watcher));
            Ok(json!({"id":id}))
        }
        "directory.unwatch" => {
            let id = field(&payload, "id")?;
            let mut watchers = state.directory_access.watchers.lock().unwrap();
            if !watchers.get(id).is_some_and(|(owner, _)| owner == token) {
                return Err(Error::denied());
            }
            watchers.remove(id);
            Ok(Value::Null)
        }
        "directory.remember" => {
            let id = field(&payload, "directory")?;
            let path = active.files.directory(id, "", true)?;
            let name = payload
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("已授权目录");
            if name.len() > 200 {
                return Err(Error::invalid("名称过长"));
            }
            let grant = uuid::Uuid::new_v4().to_string();
            state
                .store
                .lock()
                .unwrap()
                .platform_update(&active.plugin_id, None, |snapshot| {
                    let grants = snapshot.entries.entry("grants".into()).or_default();
                    if grants.len() >= 64 {
                        return Err(Error::limit("每个插件最多64个持久目录授权"));
                    }
                    grants.insert(
                        grant.clone(),
                        json!({"id":grant,"path":path.to_string_lossy(),"name":name}),
                    );
                    Ok(())
                })?;
            Ok(json!({"id":grant,"name":name}))
        }
        "directory.grants" => {
            let snapshot = state
                .store
                .lock()
                .unwrap()
                .platform_snapshot(&active.plugin_id)?;
            Ok(json!(
                snapshot
                    .entries
                    .get("grants")
                    .into_iter()
                    .flat_map(|items| items.values())
                    .map(|value| json!({"id":value["id"],"name":value["name"]}))
                    .collect::<Vec<_>>()
            ))
        }
        "directory.restore" => {
            let snapshot = state
                .store
                .lock()
                .unwrap()
                .platform_snapshot(&active.plugin_id)?;
            let grant = snapshot
                .entries
                .get("grants")
                .and_then(|items| items.get(field(&payload, "id").ok()?))
                .ok_or_else(|| Error::new("NOT_FOUND", "目录授权已撤销"))?;
            let path = std::path::PathBuf::from(field(grant, "path")?);
            if !path.is_dir() {
                return Err(Error::new("NOT_FOUND", "已授权目录已移动或删除"));
            }
            Ok(json!(active.files.open_path(path)?))
        }
        _ => Err(Error::new("UNSUPPORTED", "未知目录授权操作")),
    }
}
#[tauri::command]
pub fn get_directory_grants(
    webview: Webview,
    state: State<'_, AppState>,
) -> storage::Result<Vec<Value>> {
    crate::commands::host(&webview)?;
    let store = state.store.lock().unwrap();
    let mut grants = vec![];
    for plugin in store.plugins()?.iter() {
        for value in store
            .platform_snapshot(&plugin.manifest.id)
            .map_err(|e| e.to_string())?
            .entries
            .get("grants")
            .into_iter()
            .flat_map(|items| items.values())
        {
            grants.push(json!({"pluginId":plugin.manifest.id,"pluginName":plugin.manifest.name,"grant":value}));
        }
    }
    Ok(grants)
}
#[tauri::command]
pub async fn revoke_directory_grant(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    plugin_id: String,
    id: String,
) -> storage::Result<()> {
    crate::commands::host(&webview)?;
    let _mutation = state.plugin_mutation.lock().unwrap();
    state
        .store
        .lock()
        .unwrap()
        .platform_update(&plugin_id, None, |snapshot| {
            snapshot
                .entries
                .entry("grants".into())
                .or_default()
                .remove(&id);
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    crate::commands::close_if_active(&app, &plugin_id)?;
    Ok(())
}
