use crate::{
    commands::AppState,
    models::ActivePlugin,
    sdk::{Error, Result},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum Change {
    Put {
        id: String,
        value: Value,
    },
    Remove {
        id: String,
    },
    Attach {
        id: String,
        name: String,
        mime: String,
        data: String,
    },
    Detach {
        id: String,
        name: String,
    },
}

pub fn request(
    app: &AppHandle,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
) -> Result<Value> {
    if !active.permissions.iter().any(|p| p == "storage:plugin") {
        return Err(Error::denied());
    }
    let state = app.state::<AppState>();
    let _mutation =
        crate::runtime::lock_session_mutation(&state.plugin_mutation, &active.cancellation)?;
    let store = state.store.lock().unwrap();
    let snapshot = store.platform_snapshot(&active.plugin_id)?;
    match method {
        "documents.list" => {
            let prefix = payload.get("prefix").and_then(Value::as_str).unwrap_or("");
            let ids = payload
                .get("ids")
                .map(|value| {
                    serde_json::from_value::<Vec<String>>(value.clone())
                        .map_err(|e| Error::invalid(e.to_string()))
                })
                .transpose()?;
            let entries: Vec<Value> = snapshot
                .entries
                .get("documents")
                .into_iter()
                .flatten()
                .filter(|(key, _)| {
                    key.starts_with(prefix) && ids.as_ref().is_none_or(|ids| ids.contains(key))
                })
                .map(|(id, value)| json!({"id":id,"value":value}))
                .collect();
            Ok(json!({"revision":snapshot.revision,"documents":entries}))
        }
        "documents.attachment" => {
            let id = field(&payload, "id")?;
            let name = field(&payload, "name")?;
            let key = attachment_key(id, name);
            snapshot
                .entries
                .get("attachments")
                .and_then(|attachments| attachments.get(&key))
                .cloned()
                .ok_or_else(|| Error::new("NOT_FOUND", "附件不存在"))
        }
        "documents.commit" => {
            let changes: Vec<Change> = serde_json::from_value(
                payload
                    .get("changes")
                    .cloned()
                    .ok_or_else(|| Error::invalid("缺少 changes"))?,
            )
            .map_err(|e| Error::invalid(e.to_string()))?;
            if changes.len() > 1000 {
                return Err(Error::limit("每次最多 1000 项变更"));
            }
            let revision = store.platform_update(&active.plugin_id, Some(field(&payload,"revision")?), |snapshot| {
                for change in changes {
                    match change {
                        Change::Put { id, value } => { validate_id(&id)?; snapshot.entries.entry("documents".into()).or_default().insert(id,value); },
                        Change::Remove { id } => {
                            validate_id(&id)?;
                            snapshot.entries.entry("documents".into()).or_default().remove(&id);
                            snapshot.entries.entry("attachments".into()).or_default().retain(|_,value|value.get("documentId").and_then(Value::as_str)!=Some(&id));
                        },
                        Change::Attach { id, name, mime, data } => {
                            validate_id(&id)?; crate::plugin_io::validate_suggested_name(&name)?;
                            if !snapshot.entries.get("documents").is_some_and(|docs|docs.contains_key(&id)) { return Err(Error::new("NOT_FOUND","需先创建所属文档")); }
                            if mime.len()>200 || mime.contains(['\r','\n']) { return Err(Error::invalid("附件 MIME 无效")); }
                            let bytes = STANDARD.decode(&data).map_err(|_|Error::invalid("附件编码无效"))?;
                            if bytes.len()>8*1024*1024 { return Err(Error::limit("单附件最多 8 MiB")); }
                            snapshot.entries.entry("attachments".into()).or_default().insert(attachment_key(&id,&name),json!({"documentId":id,"name":name,"mime":mime,"size":bytes.len(),"data":data}));
                        },
                        Change::Detach { id, name } => { snapshot.entries.entry("attachments".into()).or_default().remove(&attachment_key(&id,&name)); },
                    }
                }
                Ok(())
            })?;
            drop(store);
            for (token, session) in state
                .active
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, session)| session.plugin_id == active.plugin_id)
            {
                if !session.cancellation.is_cancelled()
                    && let Some(view) = app.get_webview(token)
                {
                    let _ = view.eval(format!(
                        "window.__bbarDocumentChange?.({});",
                        json!({"revision":revision})
                    ));
                }
            }
            Ok(json!({"revision":revision}))
        }
        _ => Err(Error::new("UNSUPPORTED", "未知文档操作")),
    }
}
fn field<'a>(payload: &'a Value, name: &str) -> Result<&'a str> {
    payload
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::invalid(format!("缺少 {name}")))
}
fn validate_id(id: &str) -> Result<()> {
    crate::plugin_data::valid_key(id)
}
pub(crate) fn attachment_key(id: &str, name: &str) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "{:x}",
        Sha256::digest(format!("{}:{id}{name}", id.len()).as_bytes())
    )
}
