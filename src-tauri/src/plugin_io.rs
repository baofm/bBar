use crate::sdk::{Error, Result};
use reqwest::{
    Client, Method, Url,
    header::{HeaderMap, HeaderName, HeaderValue},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Write},
    path::Path,
    sync::OnceLock,
    time::Duration,
};

pub const MAX_TEXT_BYTES: usize = 512 * 1024;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileDialogOptions {
    #[serde(default)]
    pub filters: Vec<FileFilter>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveTextOptions {
    #[serde(default)]
    pub filters: Vec<FileFilter>,
    pub suggested_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileFilter {
    pub name: String,
    pub extensions: Vec<String>,
}

pub fn validate_filters(filters: &[FileFilter]) -> Result<()> {
    if filters.len() > 10 {
        return Err(Error::limit("文件筛选最多 10 组"));
    }
    for filter in filters {
        if filter.name.trim().is_empty()
            || filter.name.len() > 100
            || filter.name.chars().any(char::is_control)
            || filter.extensions.is_empty()
            || filter.extensions.len() > 20
            || filter.extensions.iter().any(|extension| {
                extension != "*"
                    && (extension.is_empty()
                        || extension.len() > 16
                        || !extension.bytes().all(|c| c.is_ascii_alphanumeric()))
            })
        {
            return Err("文件筛选需要名称和有效扩展名（不含点，或使用 *）".into());
        }
    }
    Ok(())
}

pub fn validate_suggested_name(name: &str) -> Result<()> {
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    if name.is_empty()
        || name.len() > 200
        || name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|c| c.is_control() || "\\/:*?\"<>|".contains(c))
        || ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
    {
        return Err("suggestedName 必须是有效文件名，不能包含路径".into());
    }
    Ok(())
}

pub fn read_text(path: &Path) -> Result<String> {
    let file = File::open(path)?;
    if !file.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("请选择普通文本文件".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_TEXT_BYTES as u64 + 4)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let text = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    if text.len() > MAX_TEXT_BYTES {
        return Err(Error::limit("文本文件超过 512 KiB"));
    }
    String::from_utf8(text.to_vec()).map_err(|_| "文件不是 UTF-8 文本，请先转换编码".into())
}

pub fn save_text(
    path: &Path,
    text: &str,
    cancellation: &tokio_util::sync::CancellationToken,
) -> Result<()> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(Error::limit("文本内容超过 512 KiB"));
    }
    save_bytes(path, text.as_bytes(), cancellation)
}

pub fn save_bytes(
    path: &Path,
    bytes: &[u8],
    cancellation: &tokio_util::sync::CancellationToken,
) -> Result<()> {
    let parent = path.parent().ok_or("无法确定保存目录")?;
    let mut file =
        tempfile::NamedTempFile::new_in(parent).map_err(|e| format!("无法创建文件：{e}"))?;
    file.write_all(bytes)
        .map_err(|e| format!("无法保存文件：{e}"))?;
    file.as_file().sync_all().map_err(|e| e.to_string())?;
    if cancellation.is_cancelled() {
        return Err(Error::cancelled());
    }
    file.persist(path)
        .map_err(|e| format!("无法保存所选文件：{e}"))?;
    Ok(())
}

#[cfg(test)]
pub fn validate_http_permission(permission: &str) -> Result<()> {
    bbar_plugin_protocol::http::validate_http_permission(permission).map_err(Into::into)
}

fn http_url(value: &str) -> Result<Url> {
    bbar_plugin_protocol::http::http_url(value).map_err(Into::into)
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HttpOptions {
    pub method: Option<String>,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    pub body: Option<String>,
    pub timeout_ms: Option<u64>,
}

#[derive(Serialize)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

pub struct HttpRequest {
    url: Url,
    method: Method,
    headers: HeaderMap,
    body: Option<String>,
    timeout: Duration,
}

impl HttpRequest {
    pub fn new(address: &str, options: HttpOptions, permissions: &[String]) -> Result<Self> {
        let url = http_url(address)?;
        let permission = format!("http:{}", url.origin().ascii_serialization());
        if !permissions.contains(&permission) {
            return Err(Error::new(
                "PERMISSION_DENIED",
                "插件未获准请求此 HTTP 来源",
            ));
        }
        let method = options.method.as_deref().unwrap_or("GET");
        if !["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"].contains(&method) {
            return Err("HTTP 方法不受支持".into());
        }
        if options
            .body
            .as_ref()
            .is_some_and(|body| body.len() > MAX_TEXT_BYTES)
        {
            return Err(Error::limit("HTTP 请求内容超过 512 KiB"));
        }
        if ["GET", "HEAD"].contains(&method) && options.body.is_some() {
            return Err("GET 和 HEAD 请求不能携带 body".into());
        }
        let timeout_ms = options.timeout_ms.unwrap_or(30_000);
        if !(1_000..=60_000).contains(&timeout_ms) {
            return Err("timeoutMs 应为 1000～60000".into());
        }
        if options.headers.len() > 50 {
            return Err(Error::limit("HTTP 请求头最多 50 项"));
        }
        let mut headers = HeaderMap::new();
        for (name, value) in options.headers {
            let name = HeaderName::try_from(name).map_err(|_| "HTTP 请求头名称无效")?;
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
                return Err("不允许覆盖 HTTP 连接与路由请求头".into());
            }
            let value = HeaderValue::try_from(value).map_err(|_| "HTTP 请求头值无效")?;
            headers.insert(name, value);
        }
        Ok(Self {
            url,
            method: Method::from_bytes(method.as_bytes()).expect("validated method"),
            headers,
            body: options.body,
            timeout: Duration::from_millis(timeout_ms),
        })
    }

    pub async fn send(
        self,
        cancellation: &tokio_util::sync::CancellationToken,
    ) -> Result<HttpResponse> {
        static CLIENT: OnceLock<Result<Client>> = OnceLock::new();
        let client = CLIENT
            .get_or_init(|| {
                crate::http_client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .referer(false)
                    .no_proxy()
                    .build()
                    .map_err(|_| "HTTP 客户端初始化失败".into())
            })
            .as_ref()
            .map_err(Clone::clone)?;
        let operation = async {
            let mut request = client
                .request(self.method, self.url)
                .headers(self.headers)
                .timeout(self.timeout);
            if let Some(body) = self.body {
                request = request.body(body);
            }
            let mut response = request.send().await.map_err(http_error)?;
            let status = response.status().as_u16();
            let headers = response
                .headers()
                .iter()
                .filter_map(|(name, value)| {
                    value
                        .to_str()
                        .ok()
                        .map(|value| (name.as_str().to_string(), value.to_string()))
                })
                .collect();
            if response
                .content_length()
                .is_some_and(|size| size > MAX_TEXT_BYTES as u64)
            {
                return Err(Error::limit("HTTP 响应超过 512 KiB"));
            }
            let mut bytes = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(http_error)? {
                if bytes.len() + chunk.len() > MAX_TEXT_BYTES {
                    return Err(Error::limit("HTTP 响应超过 512 KiB"));
                }
                bytes.extend_from_slice(&chunk);
            }
            let body = String::from_utf8(bytes).map_err(|_| "HTTP 响应不是 UTF-8 文本")?;
            Ok(HttpResponse {
                status,
                headers,
                body,
            })
        };
        tokio::select! {
            biased;
            _ = cancellation.cancelled() => Err(Error::cancelled()),
            result = operation => result,
        }
    }
}

fn http_error(error: reqwest::Error) -> Error {
    if error.is_timeout() {
        Error::new("TIMEOUT", "HTTP 请求超时")
    } else if error.is_connect() {
        Error::new("NETWORK_ERROR", "无法连接 HTTP 服务，请检查地址与网络")
    } else {
        Error::new("NETWORK_ERROR", "HTTP 请求或响应读取失败")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_origin_permissions_cannot_expand_to_other_hosts_ports_or_schemes() {
        let permissions = vec!["http:https://api.example.com".into()];
        for origin in [
            "https://api.example.com",
            "http://127.0.0.1:53329",
            "http://[::1]:53329",
        ] {
            validate_http_permission(&format!("http:{origin}")).unwrap();
        }
        for origin in [
            "https://*.example.com",
            "https://example.com/path",
            "https://example.com/",
            "https://user:pass@example.com",
            "file:///C:/test",
            "https://example.com:443",
            "https://example.com#fragment",
        ] {
            assert!(
                validate_http_permission(&format!("http:{origin}")).is_err(),
                "{origin}"
            );
        }
        HttpRequest::new(
            "https://api.example.com/test?q=1",
            HttpOptions::default(),
            &permissions,
        )
        .unwrap();
        for address in [
            "https://api.example.com.evil.test/",
            "https://sub.api.example.com/",
            "http://api.example.com/",
            "https://api.example.com:8080/",
            "https://api.example.com@evil.test/",
            "file:///C:/test",
        ] {
            assert!(
                HttpRequest::new(address, HttpOptions::default(), &permissions).is_err(),
                "{address}"
            );
        }
    }

    #[test]
    fn text_io_handles_bom_limits_encoding_and_cancelled_replacement() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("text.txt");
        std::fs::write(&path, "\u{feff}你好\r\n").unwrap();
        assert_eq!(read_text(&path).unwrap(), "你好\r\n");
        std::fs::write(&path, [0xff, 0xfe]).unwrap();
        assert!(read_text(&path).is_err());
        std::fs::write(&path, vec![b'a'; MAX_TEXT_BYTES + 1]).unwrap();
        assert!(read_text(&path).is_err());
        let token = tokio_util::sync::CancellationToken::new();
        save_text(&path, "original", &token).unwrap();
        token.cancel();
        assert!(save_text(&path, "replacement", &token).is_err());
        assert_eq!(read_text(&path).unwrap(), "original");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
        for name in ["../bad.txt", "C:\\bad.txt", "CON.txt", "bad.", "bad "] {
            assert!(validate_suggested_name(name).is_err());
        }
        validate_suggested_name("导出文件.json").unwrap();
    }

    fn server(response: Vec<u8>) -> (String, std::thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let worker = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            read_headers(&mut socket);
            // A size-limited client can close before consuming the entire test response.
            let _ = socket.write_all(&response);
        });
        (origin, worker)
    }

    fn read_headers(socket: &mut std::net::TcpStream) {
        let mut bytes = Vec::new();
        let mut byte = [0];
        while !bytes.ends_with(b"\r\n\r\n") {
            socket.read_exact(&mut byte).unwrap();
            bytes.push(byte[0]);
            assert!(bytes.len() < 8192);
        }
    }

    #[tokio::test]
    async fn http_preserves_error_status_and_never_follows_redirects() {
        for status in ["418 I'm a teapot", "302 Found"] {
            let (origin, worker) = server(format!("HTTP/1.1 {status}\r\nContent-Length: 5\r\nLocation: http://127.0.0.1:1/private\r\nConnection: close\r\n\r\nhello").into_bytes());
            let response =
                HttpRequest::new(&origin, HttpOptions::default(), &[format!("http:{origin}")])
                    .unwrap()
                    .send(&tokio_util::sync::CancellationToken::new())
                    .await
                    .unwrap();
            assert_eq!(response.status.to_string(), status[..3]);
            assert_eq!(response.body, "hello");
            assert_eq!(response.headers["location"], "http://127.0.0.1:1/private");
            worker.join().unwrap();
        }
    }

    #[tokio::test]
    async fn http_enforces_limits_for_declared_and_streamed_bodies() {
        for chunked in [false, true] {
            let size = MAX_TEXT_BYTES + 1;
            let mut response = if chunked {
                format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{size:x}\r\n").into_bytes()
            } else {
                format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n")
                    .into_bytes()
            };
            response.extend(vec![b'x'; size]);
            if chunked {
                response.extend_from_slice(b"\r\n0\r\n\r\n");
            }
            let (origin, worker) = server(response);
            let error =
                HttpRequest::new(&origin, HttpOptions::default(), &[format!("http:{origin}")])
                    .unwrap()
                    .send(&tokio_util::sync::CancellationToken::new())
                    .await
                    .err()
                    .unwrap();
            assert_eq!(error.code, "LIMIT_EXCEEDED", "{error}");
            worker.join().unwrap();
        }
    }

    #[tokio::test]
    async fn closing_a_session_or_timeout_closes_the_inflight_connection() {
        for cancel in [true, false] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let origin = format!("http://{}", listener.local_addr().unwrap());
            let (connected, ready) = tokio::sync::oneshot::channel();
            let worker = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(4)))
                    .unwrap();
                read_headers(&mut socket);
                connected.send(()).unwrap();
                let result = socket.read(&mut [0]);
                assert!(
                    matches!(result, Ok(0))
                        || result.is_err_and(|e| [
                            std::io::ErrorKind::ConnectionReset,
                            std::io::ErrorKind::ConnectionAborted
                        ]
                        .contains(&e.kind()))
                );
            });
            let token = tokio_util::sync::CancellationToken::new();
            let child = token.clone();
            let request = HttpRequest::new(
                &origin,
                HttpOptions {
                    timeout_ms: Some(1000),
                    ..Default::default()
                },
                &[format!("http:{origin}")],
            )
            .unwrap();
            let operation = tokio::spawn(async move { request.send(&child).await });
            ready.await.unwrap();
            if cancel {
                token.cancel();
            }
            let error = operation.await.unwrap().err().unwrap();
            assert!(
                error.code == if cancel { "CANCELLED" } else { "TIMEOUT" },
                "{error}"
            );
            worker.join().unwrap();
        }
    }
}
