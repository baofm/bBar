use crate::{models::ActivePlugin, storage::Result};
use std::time::Duration;
use tauri::{
    AppHandle, Url,
    http::{Request, Response},
};

pub(crate) fn validate_url(value: &str) -> Result<Url> {
    let url = Url::parse(value).map_err(|e| e.to_string())?;
    if !["http", "https"].contains(&url.scheme())
        || !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err("开发服务仅允许无凭据的 localhost、127.0.0.1 或 [::1] HTTP(S) 地址".into());
    }
    Ok(url)
}

pub async fn response(
    app: &AppHandle,
    token: &str,
    active: &ActivePlugin,
    request: Request<Vec<u8>>,
) -> Response<Vec<u8>> {
    let get = async {
        if active.cancellation.is_cancelled() { return Err("插件会话已关闭".to_string()); }
        let host = request.uri().host().ok_or("缺少开发资源来源")?;
        if host != active.host && host != format!("bbar-plugin.{}", active.host) { return Err("开发资源来源不属于此会话".into()); }
        if request.method() != "GET" { return Err("开发资源仅接受 GET 请求".into()); }
        let mut url = validate_url(active.instance.development_url.as_ref().ok_or("未配置开发服务")?)?;
        url.set_path(request.uri().path()); url.set_query(request.uri().query());
        let origin = url.origin().ascii_serialization();
        let websocket = origin.replacen("http", "ws", 1);
        let client = crate::http_client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(8)).build().map_err(|e| e.to_string())?;
        let operation = async {
            let mut response = client.get(url).send().await.map_err(|e| format!("开发服务无法连接：{e}"))?;
            if response.status().is_redirection() { return Err("开发服务不允许跨地址重定向".into()); }
            let status = response.status().as_u16();
            let content_type = response.headers().get("content-type").and_then(|value| value.to_str().ok()).unwrap_or("application/octet-stream").to_string();
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
                if body.len() + chunk.len() > crate::plugins::MAX_RESOURCE_BYTES as usize { return Err("开发资源超过单文件大小限制".into()); }
                body.extend_from_slice(&chunk);
            }
            let csp = format!("default-src 'none'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data: blob:; media-src 'self' blob:; connect-src 'self' ipc: http://ipc.localhost {websocket}; worker-src 'self' blob:; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'");
            Response::builder().status(status).header("Content-Type", content_type).header("Cache-Control", "no-store").header("Content-Security-Policy", csp)
                .header("Permissions-Policy", "camera=(), microphone=(), geolocation=(), clipboard-read=(), clipboard-write=()")
                .header("X-Content-Type-Options", "nosniff").body(body).map_err(|e| e.to_string())
        };
        tokio::select! {
            _ = active.cancellation.cancelled() => Err("插件会话已关闭".into()),
            result = operation => result,
        }
    }.await;
    match get {
        Ok(response) => response,
        Err(message) => {
            let entry = validate_url(active.instance.development_url.as_deref().unwrap_or("")).ok();
            if !active.instance.initialized
                && entry
                    .as_ref()
                    .is_some_and(|entry| request.uri().path() == entry.path())
            {
                let app = app.clone();
                let token = token.to_string();
                let detail = message.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    crate::runtime::fail(
                        &app,
                        &token,
                        "load",
                        &format!("{detail}。启动开发服务后可重新加载。"),
                    )
                });
            }
            Response::builder()
                .status(502)
                .header("Content-Type", "text/plain; charset=utf-8")
                .body(message.into_bytes())
                .expect("valid development error response")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn development_service_is_bound_to_an_explicit_loopback_origin() {
        for valid in [
            "http://127.0.0.1:5173/",
            "http://localhost:5174/index.html",
            "http://[::1]:5173/",
        ] {
            assert!(validate_url(valid).is_ok(), "{valid}");
        }
        for invalid in [
            "http://192.168.1.1:5173/",
            "https://example.com/",
            "file:///tmp/index.html",
            "http://user:pass@localhost/",
            "http://localhost/#secret",
        ] {
            assert!(validate_url(invalid).is_err(), "{invalid}");
        }
    }
}
