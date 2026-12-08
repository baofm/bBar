use crate::{
    commands::AppState,
    models::ActivePlugin,
    sdk::{Error, Result},
    storage,
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, State, Webview};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Configuration {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub model: String,
}
pub fn configurations(state: &AppState) -> Result<Vec<Configuration>> {
    let raw: Option<String> = state
        .store
        .lock()
        .unwrap()
        .db
        .query_row(
            "SELECT value FROM metadata WHERE key='ai.providers'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
    raw.map(|raw| serde_json::from_str(&raw).map_err(|e| Error::new("IO_ERROR", e.to_string())))
        .transpose()
        .map(Option::unwrap_or_default)
}
#[tauri::command]
pub fn get_ai_providers(
    webview: Webview,
    state: State<'_, AppState>,
) -> storage::Result<Vec<Configuration>> {
    crate::commands::host(&webview)?;
    configurations(&state).map_err(|e| e.to_string())
}
#[tauri::command]
pub fn save_ai_provider(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    configuration: Configuration,
    token: Option<String>,
) -> storage::Result<()> {
    crate::commands::host(&webview)?;
    let url = reqwest::Url::parse(&configuration.base_url).map_err(|e| e.to_string())?;
    if !crate::plugins::identifier(&configuration.id)
        || configuration.name.trim().is_empty()
        || configuration.model.trim().is_empty()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !(["https"].contains(&url.scheme())
            || (url.scheme() == "http"
                && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))))
    {
        return Err("服务配置无效：远程服务需要 HTTPS，本机服务允许 HTTP".into());
    }
    let mut providers = configurations(&state).map_err(|e| e.to_string())?;
    providers.retain(|provider| provider.id != configuration.id);
    if providers.len() >= 20 {
        return Err("最多20个模型服务".into());
    }
    if let Some(token) = token {
        crate::credentials::host(
            &app.config().identifier,
            &format!("ai/{}", configuration.id),
            "credentials.set",
            Some(&token),
        )
        .map_err(|e| e.to_string())?;
    }
    providers.push(configuration);
    state.store.lock().unwrap().db.execute("INSERT INTO metadata(key,value) VALUES('ai.providers',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[serde_json::to_string(&providers).map_err(|e|e.to_string())?]).map_err(|e|e.to_string())?;
    Ok(())
}
#[tauri::command]
pub fn remove_ai_provider(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
) -> storage::Result<()> {
    crate::commands::host(&webview)?;
    let mut providers = configurations(&state).map_err(|e| e.to_string())?;
    providers.retain(|provider| provider.id != id);
    state.store.lock().unwrap().db.execute("INSERT INTO metadata(key,value) VALUES('ai.providers',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[serde_json::to_string(&providers).map_err(|e|e.to_string())?]).map_err(|e|e.to_string())?;
    let _ = crate::credentials::host(
        &app.config().identifier,
        &format!("ai/{id}"),
        "credentials.remove",
        None,
    );
    Ok(())
}
pub async fn request(
    app: &AppHandle,
    token: &str,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
    request_id: Option<&str>,
) -> Result<Value> {
    if !active.permissions.iter().any(|p| p == "ai:invoke") {
        return Err(Error::denied());
    }
    let cancel = match request_id {
        Some(id) => active.requests.start(id)?,
        None => active.cancellation.child_token(),
    };
    let providers = configurations(&app.state::<AppState>())?;
    if method == "ai.providers" {
        return Ok(json!(providers));
    }
    let id = payload
        .get("provider")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::invalid("缺少 provider"))?;
    let config = providers
        .iter()
        .find(|p| p.id == id)
        .ok_or_else(|| Error::new("NOT_FOUND", "模型服务未配置"))?;
    let url = format!(
        "{}/{}",
        config.base_url.trim_end_matches('/'),
        if method == "ai.models" {
            "models"
        } else {
            "chat/completions"
        }
    );
    let stream = method == "ai.stream";
    let body = if method == "ai.models" {
        None
    } else {
        let messages = payload
            .get("messages")
            .filter(|v| v.is_array())
            .ok_or_else(|| Error::invalid("缺少 messages 数组"))?;
        if messages.to_string().len() > 1024 * 1024 {
            return Err(Error::limit("请求消息超过1MiB"));
        }
        let mut body = json!({"model":config.model,"messages":messages,"stream":stream});
        for key in ["tools", "tool_choice", "temperature", "max_tokens"] {
            if let Some(value) = payload.get(key) {
                body[key] = value.clone();
            }
        }
        use base64::Engine;
        Some(
            base64::engine::general_purpose::STANDARD
                .encode(serde_json::to_vec(&body).map_err(|e| Error::invalid(e.to_string()))?),
        )
    };
    let secret = crate::credentials::host(
        &app.config().identifier,
        &format!("ai/{id}"),
        "credentials.get",
        None,
    )?;
    let mut headers = json!({"content-type":"application/json"});
    if let Some(secret) = secret.as_str() {
        headers["authorization"] = json!(format!("Bearer {secret}"));
    }
    let mut active = active.clone();
    active.permissions.push(format!(
        "http:{}",
        reqwest::Url::parse(&url)
            .map_err(|e| Error::invalid(e.to_string()))?
            .origin()
            .ascii_serialization()
    ));
    let response=crate::network::request_with_cancel(app,token,&active,"net.open",json!({"url":url,"options":{"method":if method=="ai.models"{"GET"}else{"POST"},"body":body,"headers":headers,"timeoutMs":120000}}),&cancel).await?;
    let handle = response["id"]
        .as_str()
        .ok_or_else(|| Error::new("INTERNAL_ERROR", "缺少响应句柄"))?;
    if stream && response["status"].as_u64().is_some_and(|s| s < 400) {
        return Ok(response);
    }
    let operation = async {
        let mut bytes = vec![];
        loop {
            let chunk = crate::network::request_with_cancel(
                app,
                token,
                &active,
                "net.read",
                json!({"id":handle}),
                &cancel,
            )
            .await?;
            use base64::Engine;
            bytes.extend(
                base64::engine::general_purpose::STANDARD
                    .decode(chunk["data"].as_str().unwrap_or(""))
                    .map_err(|_| Error::new("IO_ERROR", "响应编码无效"))?,
            );
            if bytes.len() > 8 * 1024 * 1024 {
                return Err(Error::limit("模型响应超过8MiB"));
            }
            if chunk["done"] == true {
                break;
            }
        }
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|_| Error::new("NETWORK_ERROR", "模型服务未返回JSON"))?;
        if response["status"].as_u64().is_some_and(|s| s >= 400) {
            return Err(Error::new(
                "NETWORK_ERROR",
                format!("模型服务 HTTP {}：{}", response["status"], value),
            ));
        }
        Ok(value)
    }
    .await;
    let _ =
        crate::network::request(app, token, &active, "net.close", json!({"id":handle}), None).await;
    operation
}
