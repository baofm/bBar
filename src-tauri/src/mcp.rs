mod http;
use crate::{
    commands::AppState,
    models::ActivePlugin,
    sdk::{Error, Result},
    storage,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Mutex, time::Duration};
use tauri::{AppHandle, Manager, State, Webview};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_util::sync::CancellationToken;
pub mod configuration;
pub use configuration::start;

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Tool {
    pub name: String,
    pub title: String,
    pub description: String,
    pub command_id: String,
    pub input_schema: Value,
    pub output_schema: Option<Value>,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_manifest: bool,
}
#[derive(Default)]
pub struct Mcp {
    control: tokio::sync::Mutex<()>,
    listener: Mutex<Option<CancellationToken>>,
    port: Mutex<Option<u16>>,
    secret: Mutex<Option<String>>,
    error: Mutex<Option<String>>,
    requests: Mutex<HashMap<String, ToolRequest>>,
    sessions: Mutex<HashMap<String, (CancellationToken, std::time::Instant)>>,
}
struct ToolRequest {
    plugin: String,
    tool: String,
    cancel: CancellationToken,
}
impl Mcp {
    fn cancel_tool(&self, plugin: &str, tool: &str) {
        for request in self
            .requests
            .lock()
            .unwrap()
            .values()
            .filter(|r| r.plugin == plugin && r.tool == tool)
        {
            request.cancel.cancel();
        }
    }
}
fn schemas(schemas: &[&Value]) -> Result<()> {
    crate::schema_validation::schemas(schemas)
        .map_err(|e| Error::invalid(format!("工具Schema无效：{e}")))
}
fn tools_for(store: &storage::Store, record: &crate::models::PluginRecord) -> Result<Vec<Tool>> {
    let snapshot = store.platform_snapshot(&record.manifest.id)?;
    let saved: Vec<Tool> = snapshot
        .entries
        .get("tools")
        .into_iter()
        .flat_map(|values| values.values())
        .map(|value| {
            serde_json::from_value(value.clone()).map_err(|e| Error::invalid(e.to_string()))
        })
        .collect::<Result<_>>()?;
    let mut tools: Vec<Tool> = saved
        .iter()
        .filter(|tool| {
            !tool.from_manifest
                && !record
                    .manifest
                    .tools
                    .iter()
                    .any(|item| item.name == tool.name)
        })
        .cloned()
        .collect();
    for declaration in &record.manifest.tools {
        let mut tool: Tool = serde_json::from_value(json!(declaration))
            .map_err(|e| Error::invalid(e.to_string()))?;
        tool.from_manifest = true;
        tool.enabled = saved.iter().any(|previous| {
            let mut previous = previous.clone();
            let enabled = previous.enabled;
            previous.enabled = false;
            enabled && previous == tool
        });
        tools.push(tool);
    }
    tools.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(tools)
}
fn tool_available(record: &crate::models::PluginRecord, tool: &Tool) -> bool {
    tool.enabled
        && record.runnable()
        && record
            .manifest
            .permissions
            .iter()
            .any(|permission| permission == "tools:register")
        && crate::instructions::resolve(record, &tool.command_id).is_some()
}
pub fn request(
    app: &AppHandle,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
) -> Result<Value> {
    if !active.permissions.iter().any(|p| p == "tools:register") {
        return Err(Error::denied());
    }
    let state = app.state::<AppState>();
    let _mutation =
        crate::runtime::lock_session_mutation(&state.plugin_mutation, &active.cancellation)?;
    let store = state.store.lock().unwrap();
    match method {
        "tools.list" => {
            let records = store.plugins()?;
            let record = records
                .iter()
                .find(|r| r.manifest.id == active.plugin_id)
                .ok_or_else(Error::closed)?;
            Ok(json!(tools_for(&store, record)?))
        }
        "tools.register" => {
            let mut tool: Tool =
                serde_json::from_value(payload).map_err(|e| Error::invalid(e.to_string()))?;
            tool.from_manifest = false;
            if store
                .plugins()?
                .iter()
                .find(|p| p.manifest.id == active.plugin_id)
                .is_some_and(|p| p.manifest.tools.iter().any(|t| t.name == tool.name))
            {
                return Err(Error::invalid(
                    "此工具已由 manifest 声明，只需注册 tools.onCall 处理器",
                ));
            }
            if !crate::plugins::identifier(&tool.name)
                || tool.title.is_empty()
                || tool.description.len() > 4000
                || !tool
                    .command_id
                    .starts_with(&format!("plugin:{}:", active.plugin_id))
            {
                return Err(Error::invalid("工具声明无效"));
            }
            if tool.input_schema.get("type").and_then(Value::as_str) != Some("object") {
                return Err(Error::invalid("工具输入 Schema 必须为 object"));
            }
            if let Some(output) = &tool.output_schema
                && output.get("type").and_then(Value::as_str) != Some("object")
            {
                return Err(Error::invalid("工具输出 Schema 必须为 object"));
            }
            schemas(
                &std::iter::once(&tool.input_schema)
                    .chain(tool.output_schema.iter())
                    .collect::<Vec<_>>(),
            )?;
            tool.enabled = false;
            let records = store.plugins()?;
            let record = records
                .iter()
                .find(|r| r.manifest.id == active.plugin_id)
                .ok_or_else(Error::closed)?;
            let current = tools_for(&store, record)?;
            if current.len() >= 50 && !current.iter().any(|item| item.name == tool.name) {
                return Err(Error::limit("每插件最多50个工具（含静态声明）"));
            }
            if let Some(previous) = store
                .platform_snapshot(&active.plugin_id)?
                .entries
                .get("tools")
                .and_then(|tools| tools.get(&tool.name))
            {
                let mut declaration = previous.clone();
                declaration["enabled"] = json!(false);
                if declaration == json!(tool) {
                    tool.enabled = previous["enabled"].as_bool().unwrap_or(false);
                }
            }
            store.platform_update(&active.plugin_id, None, |snapshot| {
                let tools = snapshot.entries.entry("tools".into()).or_default();
                if tools.len() >= 50 && !tools.contains_key(&tool.name) {
                    return Err(Error::limit("每插件最多50个工具"));
                }
                tools.insert(tool.name.clone(), json!(tool));
                Ok(())
            })?;
            if !tool.enabled {
                state.mcp.cancel_tool(&active.plugin_id, &tool.name);
            }
            Ok(json!(tool))
        }
        "tools.remove" => {
            let name = payload
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::invalid("缺少name"))?;
            if store
                .plugins()?
                .iter()
                .find(|p| p.manifest.id == active.plugin_id)
                .is_some_and(|p| p.manifest.tools.iter().any(|t| t.name == name))
            {
                return Err(Error::invalid("静态工具请在 manifest 中修改或移除"));
            }
            store.platform_update(&active.plugin_id, None, |snapshot| {
                snapshot
                    .entries
                    .entry("tools".into())
                    .or_default()
                    .remove(name);
                Ok(())
            })?;
            state.mcp.cancel_tool(&active.plugin_id, name);
            Ok(Value::Null)
        }
        _ => Err(Error::new("UNSUPPORTED", "未知工具操作")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn static_tools_are_discoverable_but_changes_and_removal_never_reuse_approval() {
        let dir = tempfile::tempdir().unwrap();
        let store = storage::Store::open(&dir.path().join("test.db")).unwrap();
        let mut manifest: crate::models::Manifest =
            serde_json::from_str(include_str!("../../tests/fixtures/ui-probe/bbar.json"))
                .unwrap();
        manifest.tools.push(serde_json::from_value(json!({"name":"echo","title":"回显","description":"返回文字","commandId":"plugin:test.bbar.ui-probe:main:open","inputSchema":{"type":"object"}})).unwrap());
        let mut record = crate::models::PluginRecord {
            manifest,
            root: dir.path().into(),
            enabled: true,
            preferences: Default::default(),
            dynamic_features: vec![],
            source_type: "package".into(),
            development_path: None,
            auto_reload: false,
            issue: None,
        };
        let mut tool = tools_for(&store, &record).unwrap().remove(0);
        assert!(!tool.enabled);
        assert!(tool.from_manifest);
        tool.enabled = true;
        store
            .platform_update(&record.manifest.id, None, |snapshot| {
                snapshot
                    .entries
                    .entry("tools".into())
                    .or_default()
                    .insert(tool.name.clone(), json!(tool));
                Ok(())
            })
            .unwrap();
        assert!(tools_for(&store, &record).unwrap()[0].enabled);
        record.manifest.tools[0].description = "新描述需重新授权".into();
        assert!(!tools_for(&store, &record).unwrap()[0].enabled);
        record.manifest.tools.clear();
        assert!(tools_for(&store, &record).unwrap().is_empty());
    }
}
#[tauri::command]
pub fn get_mcp_status(webview: Webview, state: State<'_, AppState>) -> storage::Result<Value> {
    crate::commands::host(&webview)?;
    configuration::status(&state)
}
#[tauri::command]
pub fn get_tools(webview: Webview, state: State<'_, AppState>) -> storage::Result<Vec<Value>> {
    crate::commands::host(&webview)?;
    let store = state.store.lock().unwrap();
    let mut tools = vec![];
    for record in store.plugins()?.iter() {
        for tool in tools_for(&store, record).map_err(|e| e.to_string())? {
            tools.push(json!({"pluginId":record.manifest.id,"pluginName":record.manifest.name,"runnable":record.runnable(),"available":tool_available(record, &tool),"tool":tool}));
        }
    }
    Ok(tools)
}
#[tauri::command]
pub async fn set_tool_enabled(
    webview: Webview,
    state: State<'_, AppState>,
    plugin_id: String,
    name: String,
    enabled: bool,
) -> storage::Result<()> {
    crate::commands::host(&webview)?;
    let _mutation = state.plugin_mutation.lock().unwrap();
    let store = state.store.lock().unwrap();
    let records = store.plugins()?;
    let record = records
        .iter()
        .find(|r| r.manifest.id == plugin_id)
        .ok_or("插件不存在")?;
    let mut tool = tools_for(&store, record)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|t| t.name == name)
        .ok_or("工具不存在")?;
    tool.enabled = enabled;
    store
        .platform_update(&plugin_id, None, |snapshot| {
            snapshot
                .entries
                .entry("tools".into())
                .or_default()
                .insert(name.clone(), json!(tool));
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    if !enabled {
        state.mcp.cancel_tool(&plugin_id, &name);
    }
    Ok(())
}
#[tauri::command]
pub async fn set_plugin_tools_enabled(
    webview: Webview,
    state: State<'_, AppState>,
    plugin_id: String,
    enabled: bool,
) -> storage::Result<()> {
    crate::commands::host(&webview)?;
    let _mutation = state.plugin_mutation.lock().unwrap();
    let store = state.store.lock().unwrap();
    let records = store.plugins()?;
    let record = records
        .iter()
        .find(|r| r.manifest.id == plugin_id)
        .ok_or("插件不存在")?;
    let tools = tools_for(&store, record).map_err(|e| e.to_string())?;
    store
        .platform_update(&plugin_id, None, |snapshot| {
            let saved = snapshot.entries.entry("tools".into()).or_default();
            for mut tool in tools {
                tool.enabled = enabled;
                saved.insert(tool.name.clone(), json!(tool));
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    if !enabled {
        for request in state
            .mcp
            .requests
            .lock()
            .unwrap()
            .values()
            .filter(|r| r.plugin == plugin_id)
        {
            request.cancel.cancel();
        }
    }
    Ok(())
}
#[tauri::command]
pub async fn set_mcp_server(
    app: AppHandle,
    webview: Webview,
    enabled: bool,
    port: Option<u16>,
) -> storage::Result<Value> {
    crate::commands::host(&webview)?;
    configuration::set(&app, enabled, port).await
}
fn stop(state: &AppState) {
    if let Some(cancel) = state.mcp.listener.lock().unwrap().take() {
        cancel.cancel();
    }
    for request in state.mcp.requests.lock().unwrap().values() {
        request.cancel.cancel();
    }
    state.mcp.sessions.lock().unwrap().clear();
    *state.mcp.port.lock().unwrap() = None;
}
fn listen(app: AppHandle, port: u16) -> storage::Result<u16> {
    let state = app.state::<AppState>();
    let mut running = state.mcp.listener.lock().unwrap();
    if running.is_some() {
        return Err("MCP服务已运行，请先停止".into());
    }
    let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
        .map_err(|e| e.to_string())?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let listener = TcpListener::from_std(listener).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let cancel = CancellationToken::new();
    *running = Some(cancel.clone());
    *state.mcp.port.lock().unwrap() = Some(port);
    drop(running);
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::select! {_=cancel.cancelled()=>break,connection=listener.accept()=>{if let Ok((connection,_))=connection{let app=app.clone();let cancel=cancel.clone();tokio::spawn(async move{let _=tokio::time::timeout(Duration::from_secs(310),serve(app,connection,cancel)).await;});}}}
        }
    });
    Ok(port)
}

async fn serve(app: AppHandle, mut stream: TcpStream, cancel: CancellationToken) -> Result<()> {
    let Some((mut buffer, split)) =
        http::read_headers(&mut stream, &cancel, http::HEADER_TIMEOUT).await?
    else {
        return Ok(());
    };
    let header = std::str::from_utf8(&buffer[..split]).map_err(|_| Error::invalid("请求头无效"))?;
    let mut lines = header.lines();
    let first = lines.next().unwrap_or("");
    let mut length = 0;
    let mut origin = false;
    let mut valid_host = false;
    let mut session_id = None;
    let mut authorization = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            match name.to_ascii_lowercase().as_str() {
                "content-length" => {
                    length = value
                        .trim()
                        .parse::<usize>()
                        .map_err(|_| Error::invalid("无效请求长度"))?
                }
                "origin" => origin = true,
                "host" => {
                    let port = app
                        .state::<AppState>()
                        .mcp
                        .port
                        .lock()
                        .unwrap()
                        .unwrap_or(0);
                    valid_host = value.trim() == format!("127.0.0.1:{port}")
                        || value.trim() == format!("localhost:{port}");
                }
                "mcp-session-id" => session_id = Some(value.trim().to_string()),
                "authorization" => authorization = Some(value.trim().to_string()),
                "transfer-encoding" => {
                    return respond(&mut stream, 400, json!({"error":"不接受Transfer-Encoding"}))
                        .await;
                }
                _ => (),
            }
        }
    }
    if !valid_host || origin {
        return respond(
            &mut stream,
            403,
            json!({"error":"仅接受本机MCP客户端，浏览器来源被拒绝"}),
        )
        .await;
    }
    let authorized = app
        .state::<AppState>()
        .mcp
        .secret
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|secret| http::authorized(authorization.as_deref(), secret));
    if !authorized {
        return respond(
            &mut stream,
            401,
            json!({"error":"MCP访问密钥无效，请重新复制连接配置"}),
        )
        .await;
    }
    if first.starts_with("GET /mcp ") {
        return respond(
            &mut stream,
            405,
            json!({"error":"服务不提供独立SSE订阅，请使用Streamable HTTP POST"}),
        )
        .await;
    }
    if first.starts_with("DELETE /mcp ") {
        if let Some(id) = session_id
            && let Some((cancel, _)) = app
                .state::<AppState>()
                .mcp
                .sessions
                .lock()
                .unwrap()
                .remove(&id)
        {
            cancel.cancel();
        }
        return respond(&mut stream, 200, json!({})).await;
    }
    if first.starts_with("GET ") {
        return respond(
            &mut stream,
            405,
            json!({"error":"该服务使用 Streamable HTTP POST，不提供独立事件流"}),
        )
        .await;
    }
    if !first.starts_with("POST /mcp ") || length > 1024 * 1024 {
        return respond(&mut stream, 400, json!({"error":"无效MCP请求"})).await;
    }
    while buffer.len() - split < length {
        let mut bytes = [0; 8192];
        let read = stream.read(&mut bytes).await?;
        if read == 0 {
            return Err(Error::invalid("请求不完整"));
        }
        buffer.extend_from_slice(&bytes[..read]);
        if buffer.len() - split > 1024 * 1024 {
            return Err(Error::limit("请求超限"));
        }
    }
    let request: Value = serde_json::from_slice(&buffer[split..split + length])
        .map_err(|e| Error::invalid(e.to_string()))?;
    let id = request.get("id").cloned();
    let method = request["method"].as_str().unwrap_or("");
    if request["jsonrpc"] != "2.0" {
        return respond(&mut stream, 400, json!({"error":"需要JSON-RPC 2.0"})).await;
    }
    if method == "initialize" {
        let session = uuid::Uuid::new_v4().to_string();
        {
            let state = app.state::<AppState>();
            let mut sessions = state.mcp.sessions.lock().unwrap();
            sessions.retain(|_, (cancel, last)| {
                if last.elapsed() > Duration::from_secs(1800) {
                    cancel.cancel();
                    false
                } else {
                    true
                }
            });
            if sessions.len() >= 16 {
                return Err(Error::limit("MCP客户端会话最多16个"));
            }
            sessions.insert(
                session.clone(),
                (cancel.child_token(), std::time::Instant::now()),
            );
        }
        let version = match request["params"]["protocolVersion"].as_str() {
            Some("2025-03-26") => "2025-03-26",
            Some("2025-06-18") => "2025-06-18",
            _ => "2025-11-25",
        };
        let value = json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":version,"capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"bBar","version":env!("CARGO_PKG_VERSION")}}});
        return respond_session(&mut stream, 200, value, Some(&session)).await;
    }
    let session = match session_id {
        Some(session) => session,
        None => {
            return respond(
                &mut stream,
                400,
                json!({"error":"缺少MCP-Session-Id，请先初始化"}),
            )
            .await;
        }
    };
    let session_cancel = {
        let state = app.state::<AppState>();
        let mut sessions = state.mcp.sessions.lock().unwrap();
        if let Some((token, last)) = sessions.get_mut(&session) {
            *last = std::time::Instant::now();
            Some(token.clone())
        } else {
            None
        }
    };
    let Some(cancel) = session_cancel else {
        return respond(
            &mut stream,
            404,
            json!({"error":"MCP会话已失效，请重新初始化"}),
        )
        .await;
    };
    if id.is_none() {
        if method == "notifications/cancelled"
            && let Some(id) = request["params"].get("requestId")
            && let Some(cancel) = app
                .state::<AppState>()
                .mcp
                .requests
                .lock()
                .unwrap()
                .get(&format!("{session}:{id}"))
        {
            cancel.cancel.cancel();
        }
        return respond(&mut stream, 202, Value::Null).await;
    }
    let id = id.unwrap();
    let response = match method {
        "initialize" => Ok(
            json!({"protocolVersion":"2025-03-26","capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"bBar","version":env!("CARGO_PKG_VERSION")}}),
        ),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(
            json!({"tools":available(&app)?.iter().map(|(plugin,tool)|{let mut value=json!({"name":format!("{plugin}__{}",tool.name),"title":tool.title,"description":tool.description,"inputSchema":tool.input_schema});if let Some(output)=&tool.output_schema{value["outputSchema"]=output.clone();}value}).collect::<Vec<_>>()}),
        ),
        "tools/call" => {
            if let Some(progress_token) = request["params"]["_meta"].get("progressToken") {
                stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n").await?;
                let (sender, mut receiver) = tokio::sync::mpsc::channel(32);
                let operation = call(
                    &app,
                    &session,
                    &id,
                    &request["params"],
                    &cancel,
                    Some(sender),
                );
                tokio::pin!(operation);
                let mut heartbeat = tokio::time::interval(Duration::from_secs(5));
                let result = loop {
                    tokio::select! {
                        result=&mut operation=>break result,
                        Some(mut progress)=receiver.recv()=>{progress["progressToken"]=progress_token.clone();let event=json!({"jsonrpc":"2.0","method":"notifications/progress","params":progress});stream.write_all(format!("event: message\ndata: {event}\n\n").as_bytes()).await?;},
                        _=heartbeat.tick()=>stream.write_all(b": keepalive\n\n").await?,
                    }
                };
                let event = match result {
                    Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
                    Err(error) => {
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":error.message}})
                    }
                };
                stream
                    .write_all(format!("event: message\ndata: {event}\n\n").as_bytes())
                    .await?;
                return Ok(());
            }
            call(&app, &session, &id, &request["params"], &cancel, None).await
        }
        _ => Err(Error::new("UNSUPPORTED", "不支持此MCP方法")),
    };
    let response = match response {
        Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
        Err(error) => {
            json!({"jsonrpc":"2.0","id":id,"error":{"code":if error.code=="UNSUPPORTED"{-32601}else{-32602},"message":error.message}})
        }
    };
    respond(&mut stream, 200, response).await
}
async fn respond(stream: &mut TcpStream, status: u16, value: Value) -> Result<()> {
    respond_session(stream, status, value, None).await
}
async fn respond_session(
    stream: &mut TcpStream,
    status: u16,
    value: Value,
    session: Option<&str>,
) -> Result<()> {
    let bytes = if status == 202 {
        Vec::new()
    } else {
        serde_json::to_vec(&value).map_err(|e| Error::invalid(e.to_string()))?
    };
    let session_header = session
        .map(|session| format!("Mcp-Session-Id: {session}\r\n"))
        .unwrap_or_default();
    let header = format!(
        "HTTP/1.1 {status} {}\r\n{session_header}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        if status == 200 { "OK" } else { "Response" },
        bytes.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(&bytes).await?;
    Ok(())
}
fn available(app: &AppHandle) -> Result<Vec<(String, Tool)>> {
    let state = app.state::<AppState>();
    let store = state.store.lock().unwrap();
    let mut tools = vec![];
    for record in store.plugins()?.iter() {
        for tool in tools_for(&store, record)? {
            if tool_available(record, &tool) {
                tools.push((record.manifest.id.clone(), tool));
            }
        }
    }
    Ok(tools)
}
async fn call(
    app: &AppHandle,
    session: &str,
    id: &Value,
    params: &Value,
    parent: &CancellationToken,
    progress: Option<tokio::sync::mpsc::Sender<Value>>,
) -> Result<Value> {
    let name = params["name"]
        .as_str()
        .ok_or_else(|| Error::invalid("缺少工具名称"))?;
    let (plugin, tool) = available(app)?
        .into_iter()
        .find(|(plugin, tool)| format!("{plugin}__{}", tool.name) == name)
        .ok_or_else(|| Error::new("NOT_FOUND", "工具不存在或未获准开放"))?;
    let arguments = params.get("arguments").cloned().unwrap_or(json!({}));
    let state = app.state::<AppState>();
    let cancel = parent.child_token();
    let request_key = format!("{session}:{id}");
    {
        let mut requests = state.mcp.requests.lock().unwrap();
        if requests.len() >= 8 || requests.contains_key(&request_key) {
            return Err(Error::new("BUSY", "工具请求过多或ID重复"));
        }
        requests.insert(
            request_key.clone(),
            ToolRequest {
                plugin: plugin.clone(),
                tool: tool.name.clone(),
                cancel: cancel.clone(),
            },
        );
    }
    struct RequestGuard {
        app: AppHandle,
        id: String,
        cancel: CancellationToken,
    }
    impl Drop for RequestGuard {
        fn drop(&mut self) {
            self.cancel.cancel();
            self.app
                .state::<AppState>()
                .mcp
                .requests
                .lock()
                .unwrap()
                .remove(&self.id);
        }
    }
    let _guard = RequestGuard {
        app: app.clone(),
        id: request_key.clone(),
        cancel: cancel.clone(),
    };
    crate::schema_validation::instance(
        tool.input_schema.clone(),
        arguments.clone(),
        cancel.clone(),
    )
    .await
    .map_err(Error::invalid)?;
    let result = async {
        let session = {
            let _mutation = state.plugin_mutation.lock().unwrap();
            if cancel.is_cancelled() {
                return Err(Error::cancelled());
            }
            if !available(app)?
                .iter()
                .any(|(owner, current)| owner == &plugin && current == &tool)
            {
                return Err(Error::new("STATE_CONFLICT", "工具声明或授权已变化"));
            }
            let records = state.store.lock().unwrap().plugins()?;
            let record = records
                .iter()
                .find(|r| r.manifest.id == plugin && r.runnable())
                .ok_or_else(Error::closed)?;
            let (feature, instruction) =
                crate::instructions::resolve(record, &tool.command_id).ok_or_else(Error::closed)?;
            crate::instructions::validate_invocation(&instruction, "", None)
                .map_err(Error::invalid)?;
            crate::windows::open_background_instruction(
                app,
                record,
                feature,
                &instruction,
                "",
                None,
                "tool",
            )?
        };
        let value = crate::dynamic_search::dispatch_with_progress(
            app,
            &session.token,
            "tool",
            json!({"name":tool.name,"arguments":arguments}),
            &cancel,
            Duration::from_secs(300),
            progress,
        )
        .await?;
        if let Some(output) = &tool.output_schema {
            crate::schema_validation::instance(output.clone(), value.clone(), cancel.clone())
                .await
                .map_err(|e| Error::invalid(format!("工具输出不符合Schema：{e}")))?;
        }
        Ok::<_, Error>(value)
    }
    .await;
    let _ = state.store.lock().unwrap().append_plugin_log(
        &plugin,
        if result.is_ok() { "info" } else { "error" },
        "mcp",
        &format!(
            "工具{}：{}",
            tool.name,
            if result.is_ok() {
                "completed"
            } else {
                "failed"
            }
        ),
    );
    match result {
        Ok(value) => {
            let mut response =
                json!({"content":[{"type":"text","text":value.to_string()}],"isError":false});
            if value.is_object() {
                response["structuredContent"] = value;
            }
            Ok(response)
        }
        Err(error) => {
            Ok(json!({"content":[{"type":"text","text":error.to_string()}],"isError":true}))
        }
    }
}
