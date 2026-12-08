use crate::{
    commands::AppState,
    models::ActivePlugin,
    sdk::{Error, Result},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{AppHandle, Manager};
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

type SocketStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
type Message = tokio_tungstenite::tungstenite::Message;
type Budgets = Arc<Mutex<HashMap<(String, &'static str), usize>>>;
struct Permit {
    budgets: Budgets,
    key: (String, &'static str),
}
impl Drop for Permit {
    fn drop(&mut self) {
        let mut budgets = self.budgets.lock().unwrap();
        if let Some(count) = budgets.get_mut(&self.key) {
            *count -= 1;
            if *count == 0 {
                budgets.remove(&self.key);
            }
        }
    }
}
struct Stream {
    response: reqwest::Response,
    buffered: Vec<u8>,
    offset: usize,
    received: u64,
    done: bool,
}
struct Socket {
    read: AsyncMutex<futures_util::stream::SplitStream<SocketStream>>,
    write: AsyncMutex<futures_util::stream::SplitSink<SocketStream, Message>>,
}
struct Owned<T> {
    owner: String,
    value: T,
    cancellation: CancellationToken,
    _permit: Permit,
}
type Resources<T> = Mutex<HashMap<String, Arc<Owned<T>>>>;
#[derive(Default)]
pub struct Network {
    streams: Resources<AsyncMutex<Stream>>,
    sockets: Resources<Socket>,
    budgets: Budgets,
}
impl Network {
    pub fn close_session(&self, token: &str) {
        self.streams.lock().unwrap().retain(|_, resource| {
            if resource.owner == token {
                resource.cancellation.cancel();
                false
            } else {
                true
            }
        });
        self.sockets.lock().unwrap().retain(|_, resource| {
            if resource.owner == token {
                resource.cancellation.cancel();
                false
            } else {
                true
            }
        });
    }
    fn reserve(&self, token: &str, kind: &'static str) -> Result<Permit> {
        let key = (token.to_string(), kind);
        let mut budgets = self.budgets.lock().unwrap();
        let count = budgets.entry(key.clone()).or_default();
        if *count >= 4 {
            return Err(Error::limit(
                "每个实例最多4个同类网络连接（包括正在连接的请求）",
            ));
        }
        *count += 1;
        Ok(Permit {
            budgets: self.budgets.clone(),
            key,
        })
    }
}
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Options {
    method: Option<String>,
    #[serde(default)]
    headers: std::collections::BTreeMap<String, String>,
    body: Option<String>,
    body_file: Option<String>,
    progress_id: Option<String>,
    timeout_ms: Option<u64>,
}
fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    value
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::invalid(format!("缺少 {name}")))
}
fn error(error: impl std::fmt::Display) -> Error {
    Error::new("NETWORK_ERROR", error.to_string())
}
fn origin(url: &reqwest::Url, permissions: &[String]) -> Result<()> {
    if !["http", "https"].contains(&url.scheme())
        || !url.username().is_empty()
        || url.password().is_some()
        || !permissions.contains(&format!("http:{}", url.origin().ascii_serialization()))
    {
        return Err(Error::denied());
    }
    Ok(())
}
fn owned<T>(map: &Resources<T>, id: &str, token: &str) -> Result<Arc<Owned<T>>> {
    map.lock()
        .unwrap()
        .get(id)
        .filter(|resource| resource.owner == token)
        .cloned()
        .ok_or_else(|| Error::new("PERMISSION_DENIED", "连接句柄未授权或已关闭"))
}
fn close<T>(map: &Resources<T>, id: &str, token: &str) -> Result<()> {
    let mut resources = map.lock().unwrap();
    let resource = resources
        .get(id)
        .filter(|resource| resource.owner == token)
        .ok_or_else(|| Error::new("PERMISSION_DENIED", "连接句柄未授权或已关闭"))?;
    resource.cancellation.cancel();
    resources.remove(id);
    Ok(())
}
fn progress(
    app: &AppHandle,
    token: &str,
    id: &Option<String>,
    direction: &str,
    transferred: u64,
    total: Option<u64>,
) {
    if let Some(id) = id
        && let Some(page) = app.get_webview(token)
    {
        let event = json!({"id":id,"direction":direction,"transferred":transferred,"total":total});
        let _ = page.eval(format!("window.__bbarNetworkProgress?.({event})"));
    }
}
async fn send(
    app: &AppHandle,
    token: &str,
    active: &ActivePlugin,
    payload: &Value,
) -> Result<reqwest::Response> {
    let url = reqwest::Url::parse(field(payload, "url")?).map_err(error)?;
    origin(&url, &active.permissions)?;
    let options: Options =
        serde_json::from_value(payload.get("options").cloned().unwrap_or(json!({})))
            .map_err(|e| Error::invalid(e.to_string()))?;
    let timeout = options.timeout_ms.unwrap_or(30000);
    if !(1000..=300000).contains(&timeout) {
        return Err(Error::invalid("timeoutMs 应为1000～300000"));
    }
    if options
        .progress_id
        .as_ref()
        .is_some_and(|id| id.is_empty() || id.len() > 128)
    {
        return Err(Error::invalid("progressId 应为1～128字节"));
    }
    let method = options.method.as_deref().unwrap_or("GET");
    if !["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"].contains(&method) {
        return Err(Error::invalid("不支持的 HTTP 方法"));
    }
    if options.headers.len() > 50 {
        return Err(Error::limit("最多50个请求头"));
    }
    let mut headers = reqwest::header::HeaderMap::new();
    for (name, value) in options.headers {
        let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|e| Error::invalid(e.to_string()))?;
        if [
            "host",
            "connection",
            "content-length",
            "transfer-encoding",
            "upgrade",
            "trailer",
            "te",
        ]
        .contains(&name.as_str())
            || name.as_str().starts_with("proxy-")
            || name.as_str().starts_with("sec-")
        {
            return Err(Error::invalid("不允许覆盖连接与路由请求头"));
        }
        headers.insert(
            name,
            reqwest::header::HeaderValue::from_str(&value)
                .map_err(|e| Error::invalid(e.to_string()))?,
        );
    }
    let client = crate::http_client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .no_proxy()
        .timeout(Duration::from_millis(timeout))
        .build()
        .map_err(error)?;
    let mut request = client
        .request(
            reqwest::Method::from_bytes(method.as_bytes()).map_err(error)?,
            url,
        )
        .headers(headers);
    if options.body.is_some() && options.body_file.is_some() {
        return Err(Error::invalid("body 和 bodyFile 不能同时设置"));
    }
    if let Some(body) = options.body {
        let bytes = STANDARD
            .decode(body)
            .map_err(|_| Error::invalid("请求体编码无效"))?;
        if bytes.len() > 8 * 1024 * 1024 {
            return Err(Error::limit("内存请求体最多8MiB；大文件使用 bodyFile"));
        }
        request = request.body(bytes);
    }
    if let Some(id) = options.body_file {
        if !active.permissions.iter().any(|p| p == "files:binary") {
            return Err(Error::denied());
        }
        let file = tokio::fs::File::open(active.files.path(&id)?).await?;
        let total = file.metadata().await?.len();
        let mut transferred = 0;
        let mut last = std::time::Instant::now();
        let app = app.clone();
        let token = token.to_string();
        let stream =
            tokio_util::io::ReaderStream::with_capacity(file, 65536).inspect(move |chunk| {
                if let Ok(chunk) = chunk {
                    transferred += chunk.len() as u64;
                    if last.elapsed() >= Duration::from_millis(100) || transferred == total {
                        progress(
                            &app,
                            &token,
                            &options.progress_id,
                            "upload",
                            transferred,
                            Some(total),
                        );
                        last = std::time::Instant::now();
                    }
                }
            });
        request = request
            .header(reqwest::header::CONTENT_LENGTH, total)
            .body(reqwest::Body::wrap_stream(stream));
    }
    request.send().await.map_err(error)
}

pub async fn request(
    app: &AppHandle,
    token: &str,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
    request_id: Option<&str>,
) -> Result<Value> {
    let cancel = match request_id {
        Some(id) => active.requests.start(id)?,
        None => active.cancellation.child_token(),
    };
    request_with_cancel(app, token, active, method, payload, &cancel).await
}
pub async fn request_with_cancel(
    app: &AppHandle,
    token: &str,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
    cancel: &CancellationToken,
) -> Result<Value> {
    let state = app.state::<AppState>();
    let operation = async {
        match method {
            "net.open" => {
                let permit = state.network.reserve(token, "http")?;
                let response = send(app, token, active, &payload).await?;
                let id = uuid::Uuid::new_v4().to_string();
                let value = json!({"id":id,"status":response.status().as_u16(),"length":response.content_length(),"headers":response.headers().iter().filter_map(|(name,value)|value.to_str().ok().map(|value|(name.as_str().to_string(),value.to_string()))).collect::<std::collections::BTreeMap<_,_>>()});
                state.network.streams.lock().unwrap().insert(
                    id,
                    Arc::new(Owned {
                        owner: token.into(),
                        value: AsyncMutex::new(Stream {
                            response,
                            buffered: vec![],
                            offset: 0,
                            received: 0,
                            done: false,
                        }),
                        cancellation: active.cancellation.child_token(),
                        _permit: permit,
                    }),
                );
                Ok(value)
            }
            "net.download" => {
                use tokio::io::AsyncWriteExt;
                if !["files:write", "files:directory"]
                    .iter()
                    .all(|permission| active.permissions.iter().any(|p| p == permission))
                {
                    return Err(Error::denied());
                }
                let _permit = state.network.reserve(token, "http")?;
                let directory = field(&payload, "directory")?;
                let path = field(&payload, "path")?;
                let target = active.files.directory(directory, path, false)?;
                if target.exists() {
                    return Err(Error::new("STATE_CONFLICT", "下载目标已存在"));
                }
                let mut response = send(app, token, active, &payload).await?;
                if !response.status().is_success() {
                    return Err(error(format!("下载返回 HTTP {}", response.status())));
                }
                let total = response.content_length();
                let temporary = tempfile::NamedTempFile::new_in(
                    target
                        .parent()
                        .ok_or_else(|| Error::invalid("目标目录无效"))?,
                )?;
                let mut file = tokio::fs::File::from_std(temporary.reopen()?);
                let progress_id = payload
                    .get("options")
                    .and_then(|o| o.get("progressId"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let mut transferred = 0;
                let mut last = std::time::Instant::now();
                while let Some(chunk) = response.chunk().await.map_err(error)? {
                    file.write_all(&chunk).await?;
                    transferred += chunk.len() as u64;
                    if last.elapsed() >= Duration::from_millis(100) {
                        progress(app, token, &progress_id, "download", transferred, total);
                        last = std::time::Instant::now();
                    }
                }
                file.sync_all().await?;
                drop(file);
                if active.files.directory(directory, path, false)? != target {
                    return Err(Error::new("STATE_CONFLICT", "下载期间目标目录发生变化"));
                }
                temporary
                    .persist_noclobber(&target)
                    .map_err(|e| Error::from(e.error))?;
                progress(app, token, &progress_id, "download", transferred, total);
                let selection = crate::plugin_input::Selection::from_paths(vec![target])?;
                Ok(
                    json!({"bytes":transferred,"file":active.files.grant(&selection.files)?.remove(0)}),
                )
            }
            "net.read" => {
                let id = field(&payload, "id")?;
                let resource = owned(&state.network.streams, id, token)?;
                let operation = async {
                    let mut stream = resource
                        .value
                        .try_lock()
                        .map_err(|_| Error::new("BUSY", "该流正在读取"))?;
                    if stream.offset == stream.buffered.len() && !stream.done {
                        match stream.response.chunk().await.map_err(error)? {
                            Some(chunk) => {
                                stream.buffered = chunk.to_vec();
                                stream.offset = 0;
                            }
                            None => stream.done = true,
                        }
                    }
                    let end = (stream.offset + crate::plugin_input::CHUNK_BYTES)
                        .min(stream.buffered.len());
                    let encoded = STANDARD.encode(&stream.buffered[stream.offset..end]);
                    stream.received += (end - stream.offset) as u64;
                    stream.offset = end;
                    let value =
                        json!({"data":encoded,"received":stream.received,"done":stream.done});
                    if stream.done {
                        state.network.streams.lock().unwrap().remove(id);
                    }
                    Ok(value)
                };
                tokio::select! { biased; _ = resource.cancellation.cancelled() => Err(Error::cancelled()), result = operation => result }
            }
            "net.close" => {
                close(&state.network.streams, field(&payload, "id")?, token)?;
                Ok(Value::Null)
            }
            "net.socketOpen" => {
                let permit = state.network.reserve(token, "websocket")?;
                let address = field(&payload, "url")?;
                let mut url = reqwest::Url::parse(address).map_err(error)?;
                let scheme = match url.scheme() {
                    "ws" => "http",
                    "wss" => "https",
                    _ => return Err(Error::invalid("需要 ws/wss URL")),
                };
                url.set_scheme(scheme)
                    .map_err(|_| Error::invalid("无效URL"))?;
                origin(&url, &active.permissions)?;
                let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
                    .max_message_size(Some(1024 * 1024))
                    .max_frame_size(Some(1024 * 1024));
                let (socket, _) = tokio::time::timeout(
                    Duration::from_secs(30),
                    tokio_tungstenite::connect_async_with_config(address, Some(config), false),
                )
                .await
                .map_err(|_| Error::new("TIMEOUT", "WebSocket连接超时"))?
                .map_err(error)?;
                let (write, read) = socket.split();
                let id = uuid::Uuid::new_v4().to_string();
                state.network.sockets.lock().unwrap().insert(
                    id.clone(),
                    Arc::new(Owned {
                        owner: token.into(),
                        value: Socket {
                            read: AsyncMutex::new(read),
                            write: AsyncMutex::new(write),
                        },
                        cancellation: active.cancellation.child_token(),
                        _permit: permit,
                    }),
                );
                Ok(json!({"id":id}))
            }
            "net.socketSend" => {
                let resource = owned(&state.network.sockets, field(&payload, "id")?, token)?;
                let message = if let Some(text) = payload.get("text").and_then(Value::as_str) {
                    if text.len() > 1024 * 1024 {
                        return Err(Error::limit("WebSocket消息最多1MiB"));
                    }
                    Message::Text(text.into())
                } else {
                    let data = STANDARD
                        .decode(field(&payload, "data")?)
                        .map_err(|_| Error::invalid("二进制消息编码无效"))?;
                    if data.len() > 1024 * 1024 {
                        return Err(Error::limit("WebSocket消息最多1MiB"));
                    }
                    Message::Binary(data.into())
                };
                let operation = async {
                    resource
                        .value
                        .write
                        .try_lock()
                        .map_err(|_| Error::new("BUSY", "连接正在发送"))?
                        .send(message)
                        .await
                        .map_err(error)?;
                    Ok(Value::Null)
                };
                tokio::select! { biased; _ = resource.cancellation.cancelled() => Err(Error::cancelled()), result = operation => result }
            }
            "net.socketRead" => {
                let id = field(&payload, "id")?;
                let resource = owned(&state.network.sockets, id, token)?;
                let operation = async {
                    let mut socket = resource
                        .value
                        .read
                        .try_lock()
                        .map_err(|_| Error::new("BUSY", "连接正在读取"))?;
                    loop {
                        match socket.next().await.transpose().map_err(error)? {
                            Some(Message::Text(text)) => {
                                return Ok(json!({"type":"text","text":text.as_str()}));
                            }
                            Some(Message::Binary(data)) => {
                                return Ok(json!({"type":"binary","data":STANDARD.encode(data)}));
                            }
                            None | Some(Message::Close(_)) => {
                                state.network.sockets.lock().unwrap().remove(id);
                                return Ok(json!({"type":"close"}));
                            }
                            _ => (),
                        }
                    }
                };
                tokio::select! { biased; _ = resource.cancellation.cancelled() => Err(Error::cancelled()), result = operation => result }
            }
            "net.socketClose" => {
                close(&state.network.sockets, field(&payload, "id")?, token)?;
                Ok(Value::Null)
            }
            _ => Err(Error::new("UNSUPPORTED", "未知网络操作")),
        }
    };
    tokio::select! { biased; _ = cancel.cancelled() => Err(Error::cancelled()), result = operation => result }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn connection_reservations_include_pending_requests_and_release_on_drop() {
        let network = Network::default();
        let mut permits = (0..4)
            .map(|_| network.reserve("a", "http").unwrap())
            .collect::<Vec<_>>();
        assert!(network.reserve("a", "http").is_err());
        assert!(network.reserve("b", "http").is_ok());
        assert!(network.reserve("a", "websocket").is_ok());
        permits.pop();
        assert!(network.reserve("a", "http").is_ok());
        drop(permits);
        assert!(network.budgets.lock().unwrap().is_empty());
    }
}
