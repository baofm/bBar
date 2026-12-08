use crate::{
    commands::AppState,
    models::ActivePlugin,
    sdk::{Error, Result},
    storage,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{
    AppHandle, LogicalPosition, LogicalSize, Manager, State, Webview, WebviewBuilder, WebviewUrl,
    Window,
};
use tokio::{
    io::AsyncWriteExt,
    sync::Semaphore,
    time::{Instant, sleep, timeout},
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserInfo {
    pub id: String,
    pub plugin_id: String,
    pub owner: String,
    pub url: String,
    pub state: String,
    pub step: usize,
    pub completed_steps: usize,
    pub message: String,
    pub reuse: Option<String>,
}

#[derive(Clone)]
struct Browser {
    info: Arc<Mutex<BrowserInfo>>,
    window: String,
    view: String,
    lifetime: CancellationToken,
    operation: Arc<Mutex<Option<CancellationToken>>>,
    slot: Arc<Semaphore>,
    proxy: Option<String>,
}

#[derive(Default)]
pub struct BrowserManager {
    pages: Mutex<HashMap<String, Browser>>,
}

impl BrowserManager {
    pub fn has_session(&self, owner: &str) -> bool {
        self.pages
            .lock()
            .unwrap()
            .values()
            .any(|page| page.info.lock().unwrap().owner == owner)
    }
    pub fn close_session(&self, app: &AppHandle, owner: &str) {
        let ids: Vec<_> = self
            .pages
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, page)| page.info.lock().unwrap().owner == owner)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            let _ = close(app, &id);
        }
    }
}

fn io(error: impl std::fmt::Display) -> Error {
    Error::new("IO_ERROR", error.to_string())
}
fn url(value: &str) -> Result<tauri::Url> {
    let url = tauri::Url::parse(value).map_err(|e| Error::invalid(e.to_string()))?;
    if !["http", "https"].contains(&url.scheme())
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(Error::invalid("浏览器只支持无凭据的 HTTP(S) 地址"));
    }
    Ok(url)
}
fn proxy_url(value: &str) -> Result<tauri::Url> {
    let proxy = url(value)?;
    if proxy.scheme() != "http"
        || proxy.path() != "/"
        || proxy.query().is_some()
        || proxy.fragment().is_some()
    {
        return Err(Error::invalid("代理需要无凭据、路径及查询参数的 HTTP 地址"));
    }
    Ok(proxy)
}
fn page(app: &AppHandle, plugin: &str, id: &str) -> Result<Browser> {
    let state = app.state::<AppState>();
    let page = state
        .browsers
        .pages
        .lock()
        .unwrap()
        .get(id)
        .cloned()
        .ok_or_else(|| Error::new("NOT_FOUND", "浏览器会话已关闭"))?;
    if page.info.lock().unwrap().plugin_id != plugin {
        return Err(Error::denied());
    }
    if page.lifetime.is_cancelled() {
        return Err(Error::closed());
    }
    Ok(page)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateOptions {
    url: String,
    #[serde(default = "default_width")]
    width: f64,
    #[serde(default = "default_height")]
    height: f64,
    #[serde(default = "yes")]
    visible: bool,
    reuse: Option<String>,
    proxy: Option<String>,
}
fn default_width() -> f64 {
    1024.0
}
fn default_height() -> f64 {
    720.0
}
fn yes() -> bool {
    true
}

fn create(app: &AppHandle, owner: &str, active: &ActivePlugin, payload: Value) -> Result<Value> {
    let options: CreateOptions =
        serde_json::from_value(payload).map_err(|e| Error::invalid(e.to_string()))?;
    let destination = url(&options.url)?;
    let proxy = options.proxy.as_deref().map(proxy_url).transpose()?;
    if options
        .reuse
        .as_ref()
        .is_some_and(|name| name.is_empty() || name.len() > 100 || name.contains('\0'))
    {
        return Err(Error::invalid("复用名称需要 1～100 字节"));
    }
    if !options.width.is_finite()
        || !options.height.is_finite()
        || !(240.0..=4096.0).contains(&options.width)
        || !(180.0..=4096.0).contains(&options.height)
    {
        return Err(Error::invalid("浏览器尺寸超出允许范围"));
    }
    let state = app.state::<AppState>();
    let _mutation = state.plugin_mutation.lock().unwrap();
    if active.cancellation.is_cancelled() {
        return Err(Error::closed());
    }
    let existing = options.reuse.as_ref().and_then(|name| {
        state
            .browsers
            .pages
            .lock()
            .unwrap()
            .values()
            .find(|page| {
                let info = page.info.lock().unwrap();
                info.plugin_id == active.plugin_id
                    && info.reuse.as_ref() == Some(name)
                    && !page.lifetime.is_cancelled()
            })
            .cloned()
    });
    if let Some(existing) = existing {
        if existing.proxy != proxy.as_ref().map(ToString::to_string) {
            return Err(Error::new(
                "STATE_CONFLICT",
                "已有浏览器使用不同代理，请关闭后重新创建",
            ));
        }
        if options.visible {
            focus(app, &existing)?;
        }
        return Ok(json!(*existing.info.lock().unwrap()));
    }
    if state
        .browsers
        .pages
        .lock()
        .unwrap()
        .values()
        .filter(|page| page.info.lock().unwrap().plugin_id == active.plugin_id)
        .count()
        >= 4
    {
        return Err(Error::limit("每个插件最多 4 个浏览器会话"));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let label = format!("browser-{id}");
    let view_label = format!("browser-view-{id}");
    let window = Window::builder(app, &label)
        .title(format!("{} · 浏览器", active.name))
        .inner_size(options.width, options.height)
        .min_inner_size(240.0, 180.0)
        .visible(false)
        .center()
        .build()
        .map_err(io)?;
    let browser = Browser {
        info: Arc::new(Mutex::new(BrowserInfo {
            id: id.clone(),
            plugin_id: active.plugin_id.clone(),
            owner: owner.into(),
            url: options.url,
            state: "ready".into(),
            step: 0,
            completed_steps: 0,
            message: String::new(),
            reuse: options.reuse,
        })),
        window: label,
        view: view_label.clone(),
        lifetime: active.cancellation.child_token(),
        operation: Arc::new(Mutex::new(None)),
        slot: Arc::new(Semaphore::new(1)),
        proxy: proxy.as_ref().map(ToString::to_string),
    };
    let info = browser.info.clone();
    let mut builder = WebviewBuilder::new(&view_label, WebviewUrl::External(destination))
        .data_directory(
            state
                .data_dir
                .join("browser-profiles")
                .join(&active.plugin_id)
                .join(&id),
        )
        .devtools(active.development)
        .auto_resize()
        .on_navigation(move |target| {
            let valid = url(target.as_str()).is_ok();
            if valid {
                info.lock().unwrap().url = target.to_string();
            }
            valid
        })
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .on_download(|_, _| false);
    if let Some(proxy) = proxy {
        builder = builder.proxy_url(proxy);
    }
    if let Err(error) = window.add_child(
        builder,
        LogicalPosition::new(0.0, 0.0),
        LogicalSize::new(options.width, options.height),
    ) {
        let _ = window.destroy();
        return Err(io(error));
    }
    state
        .browsers
        .pages
        .lock()
        .unwrap()
        .insert(id.clone(), browser.clone());
    if options.visible {
        window.show().map_err(io)?;
    }
    let value = json!(*browser.info.lock().unwrap());
    Ok(value)
}

pub fn close(app: &AppHandle, id: &str) -> Result<()> {
    let state = app.state::<AppState>();
    let Some(page) = state.browsers.pages.lock().unwrap().remove(id) else {
        return Ok(());
    };
    page.lifetime.cancel();
    if let Some(view) = app.get_webview(&page.view) {
        let _ = view.close();
    }
    if let Some(window) = app.get_window(&page.window) {
        window.destroy().map_err(io)?;
    }
    let profiles = state.data_dir.join("browser-profiles");
    let profile = profiles.join(&page.info.lock().unwrap().plugin_id).join(id);
    if let Err(error) = crate::plugins::remove_managed_directory(&profiles, &profile) {
        let _ = state.store.lock().unwrap().append_plugin_log(
            &page.info.lock().unwrap().plugin_id,
            "warn",
            "browser",
            &format!("浏览器缓存等待下次清理：{error}"),
        );
    }
    Ok(())
}

fn stop(page: &Browser) {
    if let Some(operation) = page.operation.lock().unwrap().as_ref() {
        operation.cancel();
    }
    let mut info = page.info.lock().unwrap();
    info.state = "cancelled".into();
    info.message = "用户已停止自动操作".into();
}

#[cfg(windows)]
async fn cdp(
    app: &AppHandle,
    page: &Browser,
    method: &str,
    parameters: Value,
    cancellation: &CancellationToken,
) -> Result<Value> {
    use webview2_com::{CallDevToolsProtocolMethodCompletedHandler, CoTaskMemPWSTR};
    let view = app.get_webview(&page.view).ok_or_else(Error::closed)?;
    let method = method.to_string();
    let parameters = parameters.to_string();
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let sender = Arc::new(Mutex::new(Some(sender)));
    view.with_webview(move |platform| {
        let completion_sender = sender.clone();
        let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
            move |status, response| {
                let result = status
                    .map_err(io)
                    .and_then(|_| serde_json::from_str::<Value>(&response).map_err(io));
                if let Some(sender) = completion_sender.lock().unwrap().take() {
                    let _ = sender.send(result);
                }
                Ok(())
            },
        ));
        let method = CoTaskMemPWSTR::from(method.as_str());
        let parameters = CoTaskMemPWSTR::from(parameters.as_str());
        let result = unsafe {
            platform.controller().CoreWebView2().and_then(|core| {
                core.CallDevToolsProtocolMethod(
                    *method.as_ref().as_pcwstr(),
                    *parameters.as_ref().as_pcwstr(),
                    &handler,
                )
            })
        };
        if let Err(error) = result
            && let Some(sender) = sender.lock().unwrap().take()
        {
            let _ = sender.send(Err(io(error)));
        }
    })
    .map_err(io)?;
    tokio::select! {
        _ = cancellation.cancelled() => Err(Error::cancelled()),
        _ = page.lifetime.cancelled() => Err(Error::closed()),
        result = timeout(Duration::from_secs(60), receiver) => result.map_err(|_| Error::new("TIMEOUT", "浏览器操作超时"))?.map_err(|_| Error::closed())?,
    }
}
#[cfg(not(windows))]
async fn cdp(
    _app: &AppHandle,
    _page: &Browser,
    _method: &str,
    _parameters: Value,
    _cancellation: &CancellationToken,
) -> Result<Value> {
    Err(Error::new(
        "UNSUPPORTED",
        "浏览器自动操作当前需要 Windows WebView2",
    ))
}

async fn evaluate(
    app: &AppHandle,
    page: &Browser,
    script: String,
    context: Option<i64>,
    cancellation: &CancellationToken,
) -> Result<Value> {
    let mut params =
        json!({"expression":script,"returnByValue":true,"awaitPromise":true,"userGesture":true});
    if let Some(context) = context {
        params["contextId"] = json!(context);
    }
    let result = cdp(app, page, "Runtime.evaluate", params, cancellation).await?;
    if let Some(error) = result.get("exceptionDetails") {
        return Err(io(error
            .get("exception")
            .and_then(|e| e.get("description"))
            .or_else(|| error.get("text"))
            .unwrap_or(error)));
    }
    let value = result
        .get("result")
        .and_then(|value| value.get("value"))
        .cloned()
        .unwrap_or(Value::Null);
    if value.to_string().len() > 32 * 1024 * 1024 {
        return Err(Error::limit("浏览器返回内容超过 32 MiB"));
    }
    Ok(value)
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum Step {
    Navigate {
        url: String,
    },
    Wait {
        selector: String,
        #[serde(default = "default_timeout", rename = "timeoutMs")]
        timeout_ms: u64,
    },
    Delay {
        milliseconds: u64,
    },
    Click {
        selector: String,
    },
    Input {
        selector: String,
        text: String,
    },
    Select {
        selector: String,
        value: String,
    },
    Keyboard {
        key: String,
        #[serde(default)]
        modifiers: Vec<String>,
    },
    Upload {
        selector: String,
        files: Vec<String>,
    },
    Download {
        url: String,
        directory: String,
        path: String,
    },
    Extract {
        selector: String,
        #[serde(default)]
        all: bool,
        attribute: Option<String>,
    },
    Script {
        code: String,
    },
    Iframe {
        selector: String,
    },
    MainFrame,
    Screenshot {
        #[serde(default, rename = "fullPage")]
        full_page: bool,
    },
    Pdf,
}
fn default_timeout() -> u64 {
    10_000
}

fn keyboard_parameters(key: &str, modifiers: &[String]) -> Result<Value> {
    let mut flags = 0;
    for modifier in modifiers {
        flags |= match modifier.as_str() {
            "Alt" => 1,
            "Control" => 2,
            "Meta" => 4,
            "Shift" => 8,
            _ => return Err(Error::invalid("键盘修饰键只支持 Alt、Control、Meta、Shift")),
        };
    }
    let virtual_key = match key {
        "Backspace" => 8,
        "Tab" => 9,
        "Enter" => 13,
        "Escape" => 27,
        "PageUp" => 33,
        "PageDown" => 34,
        "End" => 35,
        "Home" => 36,
        "ArrowLeft" => 37,
        "ArrowUp" => 38,
        "ArrowRight" => 39,
        "ArrowDown" => 40,
        "Insert" => 45,
        "Delete" => 46,
        value
            if value.starts_with('F')
                && value[1..]
                    .parse::<u32>()
                    .is_ok_and(|number| (1..=12).contains(&number)) =>
        {
            111 + value[1..].parse::<u32>().unwrap()
        }
        value if value.chars().count() == 1 => {
            let character = value.chars().next().unwrap();
            if character.is_ascii() {
                u32::from(character.to_ascii_uppercase())
            } else {
                0
            }
        }
        _ => {
            return Err(Error::invalid(
                "不支持的按键名称，请使用单个字符或标准导航键、F1～F12",
            ));
        }
    };
    let mut parameters = json!({"key":key,"modifiers":flags,"windowsVirtualKeyCode":virtual_key});
    if flags & 7 == 0 {
        if key == "Enter" {
            parameters["text"] = json!("\r");
        } else if key.chars().count() == 1 {
            parameters["text"] = json!(key);
        }
    }
    Ok(parameters)
}

async fn download(
    app: &AppHandle,
    page: &Browser,
    active: &ActivePlugin,
    address: &str,
    directory: &str,
    path: &str,
    cancel: &CancellationToken,
) -> Result<Value> {
    if !["files:directory", "files:write"].iter().all(|permission| {
        active
            .permissions
            .iter()
            .any(|granted| granted == *permission)
    }) {
        return Err(Error::denied());
    }
    if path.is_empty() {
        return Err(Error::invalid("请提供下载文件的相对路径"));
    }
    let destination = active.files.directory(directory, path, false)?;
    if destination.exists() {
        return Err(Error::new("STATE_CONFLICT", "下载目标已存在"));
    }
    if active.files.count() >= crate::plugin_input::MAX_FILES {
        return Err(Error::limit("当前会话文件句柄已满，请先释放文件"));
    }
    let mut target = url(address)?;
    let operation = async {
        let agent = evaluate(app, page, "navigator.userAgent".into(), None, cancel).await?;
        let mut builder = crate::http_client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .timeout(Duration::from_secs(120));
        if let Some(proxy) = &page.proxy {
            builder = builder.proxy(reqwest::Proxy::all(proxy).map_err(io)?);
        }
        let client = builder.build().map_err(io)?;
        let mut redirects = 0;
        let mut response = loop {
            let cookies = cdp(
                app,
                page,
                "Network.getCookies",
                json!({"urls":[target.as_str()]}),
                cancel,
            )
            .await?;
            let cookie = cookies
                .get("cookies")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|cookie| {
                    Some(format!(
                        "{}={}",
                        cookie.get("name")?.as_str()?,
                        cookie.get("value")?.as_str()?
                    ))
                })
                .collect::<Vec<_>>()
                .join("; ");
            let mut request = client.get(target.clone());
            if !cookie.is_empty() {
                request = request.header(reqwest::header::COOKIE, cookie);
            }
            if let Some(agent) = agent.as_str() {
                request = request.header(reqwest::header::USER_AGENT, agent);
            }
            let response = request
                .send()
                .await
                .map_err(|error| Error::new("NETWORK_ERROR", error.to_string()))?;
            if response.status().is_redirection() {
                if redirects >= 5 {
                    return Err(Error::new("NETWORK_ERROR", "下载重定向次数超过 5 次"));
                }
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or_else(|| Error::new("NETWORK_ERROR", "下载重定向缺少目标地址"))?;
                target = url(target.join(location).map_err(io)?.as_str())?;
                redirects += 1;
                continue;
            }
            if !response.status().is_success() {
                return Err(Error::new(
                    "NETWORK_ERROR",
                    format!("下载返回 {}", response.status()),
                ));
            }
            break response;
        };
        const MAX_DOWNLOAD: u64 = 256 * 1024 * 1024;
        if response
            .content_length()
            .is_some_and(|length| length > MAX_DOWNLOAD)
        {
            return Err(Error::limit("浏览器单次下载最多 256 MiB"));
        }
        let temporary = tempfile::NamedTempFile::new_in(
            destination
                .parent()
                .ok_or_else(|| Error::invalid("下载目标缺少父目录"))?,
        )?;
        let mut output = tokio::fs::File::from_std(temporary.as_file().try_clone()?);
        let mut received = 0;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| Error::new("NETWORK_ERROR", error.to_string()))?
        {
            received += chunk.len() as u64;
            if received > MAX_DOWNLOAD {
                return Err(Error::limit("浏览器单次下载最多 256 MiB"));
            }
            output.write_all(&chunk).await?;
            page.info.lock().unwrap().message = format!("已下载 {received} 字节");
        }
        output.sync_all().await?;
        drop(output);
        if cancel.is_cancelled() || active.cancellation.is_cancelled() {
            return Err(Error::cancelled());
        }
        temporary
            .persist_noclobber(&destination)
            .map_err(|error| io(error.error))?;
        Ok(json!(active.files.open_path(destination)?))
    };
    tokio::select! { _ = cancel.cancelled() => Err(Error::cancelled()), result = operation => result }
}

async fn navigate(
    app: &AppHandle,
    page: &Browser,
    destination: &str,
    cancel: &CancellationToken,
) -> Result<Value> {
    let destination = url(destination)?;
    let result = cdp(
        app,
        page,
        "Page.navigate",
        json!({"url":destination.as_str()}),
        cancel,
    )
    .await?;
    if let Some(error) = result.get("errorText") {
        return Err(io(error));
    }
    if let Some(loader) = result.get("loaderId") {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let frame = cdp(app, page, "Page.getFrameTree", json!({}), cancel).await?;
            if frame.pointer("/frameTree/frame/loaderId") == Some(loader) {
                let ready = evaluate(app, page, "document.readyState".into(), None, cancel).await?;
                if ready == "interactive" || ready == "complete" {
                    break;
                }
            }
            if Instant::now() >= deadline {
                return Err(Error::new("TIMEOUT", "页面导航未在 30 秒内完成"));
            }
            tokio::select! { _ = cancel.cancelled() => return Err(Error::cancelled()), _ = sleep(Duration::from_millis(80)) => () }
        }
    }
    page.info.lock().unwrap().url = destination.to_string();
    Ok(result)
}

async fn step(
    app: &AppHandle,
    page: &Browser,
    active: &ActivePlugin,
    operation: Step,
    context: &mut Option<i64>,
    cancel: &CancellationToken,
) -> Result<Value> {
    match operation {
        Step::Navigate { url } => { *context = None; navigate(app, page, &url, cancel).await },
        Step::Delay { milliseconds } => { if milliseconds > 30_000 { return Err(Error::limit("单步等待最多 30 秒")); } tokio::select! { _ = cancel.cancelled() => Err(Error::cancelled()), _ = sleep(Duration::from_millis(milliseconds)) => Ok(Value::Null) } },
        Step::Wait { selector, timeout_ms } => {
            if !(1..=30_000).contains(&timeout_ms) { return Err(Error::invalid("元素等待范围为 1～30000 毫秒")); }
            let deadline = Instant::now() + Duration::from_millis(timeout_ms);
            loop {
                if evaluate(app, page, format!("!!document.querySelector({})", json!(selector)), *context, cancel).await? == json!(true) { return Ok(Value::Bool(true)); }
                if Instant::now() >= deadline { return Err(Error::new("TIMEOUT", "等待页面元素超时")); }
                tokio::select! { _ = cancel.cancelled() => return Err(Error::cancelled()), _ = sleep(Duration::from_millis(80)) => () }
            }
        },
        Step::Click { selector } => evaluate(app, page, format!("(()=>{{const e=document.querySelector({});if(!e)throw new Error('未找到点击目标');e.scrollIntoView({{block:'center'}});e.click();return true}})()", json!(selector)), *context, cancel).await,
        Step::Input { selector, text } => evaluate(app, page, format!("(()=>{{const e=document.querySelector({});if(!e)throw new Error('未找到输入目标');e.focus();const p=e instanceof HTMLTextAreaElement?HTMLTextAreaElement.prototype:HTMLInputElement.prototype;const set=Object.getOwnPropertyDescriptor(p,'value')?.set;if(set)set.call(e,{});else e.textContent={};e.dispatchEvent(new Event('input',{{bubbles:true}}));e.dispatchEvent(new Event('change',{{bubbles:true}}));return true}})()", json!(selector), json!(text), json!(text)), *context, cancel).await,
        Step::Select { selector, value } => evaluate(app, page, format!("(()=>{{const e=document.querySelector({});if(!(e instanceof HTMLSelectElement))throw new Error('目标不是选择框');e.value={};e.dispatchEvent(new Event('input',{{bubbles:true}}));e.dispatchEvent(new Event('change',{{bubbles:true}}));return e.value}})()", json!(selector), json!(value)), *context, cancel).await,
        Step::Keyboard { key, modifiers } => {
            let mut parameters = keyboard_parameters(&key, &modifiers)?;
            parameters["type"] = json!("keyDown");
            cdp(app, page, "Input.dispatchKeyEvent", parameters.clone(), cancel).await?;
            parameters["type"] = json!("keyUp");
            parameters.as_object_mut().unwrap().remove("text");
            cdp(app, page, "Input.dispatchKeyEvent", parameters, cancel).await
        },
        Step::Upload { selector, files } => {
            if files.is_empty() || files.len() > crate::plugin_input::MAX_FILES { return Err(Error::limit("上传需要 1～64 个已授权文件")); }
            let paths = files.iter().map(|id| {
                let file = active.files.select(id)?;
                if file.info.kind != "file" { return Err(Error::invalid("上传只能使用普通磁盘文件")); }
                active.files.path(id)
            }).collect::<Result<Vec<_>>>()?;
            let mut parameters = json!({"expression":format!("document.querySelector({})", json!(selector)),"returnByValue":false});
            if let Some(context) = context { parameters["contextId"] = json!(context); }
            let node = cdp(app, page, "Runtime.evaluate", parameters, cancel).await?;
            let object = node.pointer("/result/objectId").ok_or_else(|| Error::new("NOT_FOUND", "未找到文件选择框"))?;
            let result = cdp(app, page, "DOM.setFileInputFiles", json!({"objectId":object,"files":paths}), cancel).await;
            let _ = cdp(app, page, "Runtime.releaseObject", json!({"objectId":object}), cancel).await;
            result
        },
        Step::Download { url, directory, path } => download(app, page, active, &url, &directory, &path, cancel).await,
        Step::Extract { selector, all, attribute } => evaluate(app, page, format!("(()=>{{const nodes=[...document.querySelectorAll({})];const values=nodes.map(e=>{}===null?e.textContent:e.getAttribute({}));return {}?values:(values[0]??null)}})()", json!(selector), json!(attribute), json!(attribute), all), *context, cancel).await,
        Step::Script { code } => { if code.len() > 1024 * 1024 { return Err(Error::limit("脚本最多 1 MiB")); } evaluate(app, page, format!("(async()=>{{{code}}})()"), *context, cancel).await },
        Step::Iframe { selector } => {
            let mut parameters = json!({"expression":format!("document.querySelector({})", json!(selector)),"returnByValue":false});
            if let Some(context) = context { parameters["contextId"] = json!(context); }
            let node = cdp(app, page, "Runtime.evaluate", parameters, cancel).await?;
            let object = node.pointer("/result/objectId").ok_or_else(|| Error::new("NOT_FOUND", "未找到 iframe"))?;
            let description = cdp(app, page, "DOM.describeNode", json!({"objectId":object}), cancel).await?;
            let _ = cdp(app, page, "Runtime.releaseObject", json!({"objectId":object}), cancel).await;
            let frame = description.pointer("/node/frameId").ok_or_else(|| Error::invalid("选择器没有指向 iframe"))?;
            let world = cdp(app, page, "Page.createIsolatedWorld", json!({"frameId":frame,"worldName":"bbar-automation","grantUniveralAccess":false}), cancel).await?;
            *context = world.get("executionContextId").and_then(Value::as_i64);
            Ok(world)
        },
        Step::MainFrame => { *context = None; Ok(Value::Null) },
        Step::Screenshot { full_page } => {
            let mut options = json!({"format":"png","captureBeyondViewport":full_page});
            if full_page {
                let metrics = cdp(app, page, "Page.getLayoutMetrics", json!({}), cancel).await?;
                let size = metrics.get("cssContentSize").or_else(|| metrics.get("contentSize")).ok_or_else(|| io("无法取得页面尺寸"))?;
                let width = size["width"].as_f64().unwrap_or(0.0); let height = size["height"].as_f64().unwrap_or(0.0);
                if width * height > 32_000_000.0 { return Err(Error::limit("页面截图最多 3200 万像素")); }
                options["clip"] = json!({"x":0,"y":0,"width":width,"height":height,"scale":1});
            }
            cdp(app, page, "Page.captureScreenshot", options, cancel).await
        },
        Step::Pdf => cdp(app, page, "Page.printToPDF", json!({"printBackground":true,"preferCSSPageSize":true}), cancel).await,
    }
}

pub async fn request(
    app: &AppHandle,
    owner: &str,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
) -> Result<Value> {
    if !active
        .permissions
        .iter()
        .any(|permission| permission == "browser:control")
    {
        return Err(Error::denied());
    }
    if method == "browser.create" {
        return create(app, owner, active, payload);
    }
    if method == "browser.list" {
        return Ok(json!(
            app.state::<AppState>()
                .browsers
                .pages
                .lock()
                .unwrap()
                .values()
                .filter(|page| page.info.lock().unwrap().plugin_id == active.plugin_id)
                .map(|page| page.info.lock().unwrap().clone())
                .collect::<Vec<_>>()
        ));
    }
    let id = payload
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::invalid("缺少浏览器会话 ID"))?;
    let page = page(app, &active.plugin_id, id)?;
    if method == "browser.close" {
        close(app, id)?;
        return Ok(Value::Null);
    }
    if method == "browser.stop" {
        stop(&page);
        return Ok(Value::Null);
    }
    if method == "browser.focus" {
        focus(app, &page)?;
        return Ok(Value::Null);
    }
    let _slot = page
        .slot
        .try_acquire()
        .map_err(|_| Error::new("BUSY", "此浏览器已有操作正在执行"))?;
    let cancel = page.lifetime.child_token();
    *page.operation.lock().unwrap() = Some(cancel.clone());
    {
        let mut info = page.info.lock().unwrap();
        info.state = "running".into();
        info.message.clear();
        info.step = 0;
        info.completed_steps = 0;
    }
    let operation = async {
        let steps = if method == "browser.run" {
            serde_json::from_value::<Vec<Step>>(payload.get("steps").cloned().unwrap_or(json!([])))
                .map_err(|e| Error::invalid(e.to_string()))?
        } else {
            let value = match method {
                "browser.navigate" => json!({"type":"navigate","url":payload.get("url")}),
                "browser.evaluate" => json!({"type":"script","code":payload.get("code")}),
                "browser.screenshot" => {
                    json!({"type":"screenshot","fullPage":payload.get("fullPage").and_then(Value::as_bool).unwrap_or(false)})
                }
                "browser.pdf" => json!({"type":"pdf"}),
                "browser.keyboard" => {
                    json!({"type":"keyboard","key":payload.get("key"),"modifiers":payload.get("modifiers").cloned().unwrap_or(json!([]))})
                }
                "browser.upload" => {
                    json!({"type":"upload","selector":payload.get("selector"),"files":payload.get("files")})
                }
                "browser.download" => {
                    json!({"type":"download","url":payload.get("url"),"directory":payload.get("directory"),"path":payload.get("path")})
                }
                _ => return Err(Error::new("UNSUPPORTED", "未知浏览器方法")),
            };
            vec![serde_json::from_value(value).map_err(|e| Error::invalid(e.to_string()))?]
        };
        if steps.is_empty() || steps.len() > 100 {
            return Err(Error::limit("浏览器操作需要 1～100 个步骤"));
        }
        let mut context = None;
        let mut results = vec![];
        for (index, operation) in steps.into_iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(Error::cancelled());
            }
            page.info.lock().unwrap().step = index + 1;
            results.push(step(app, &page, active, operation, &mut context, &cancel).await?);
            page.info.lock().unwrap().completed_steps = index + 1;
        }
        Ok(if method == "browser.run" {
            json!(results)
        } else {
            results.pop().unwrap_or(Value::Null)
        })
    };
    let result = tokio::select! {
        _ = active.cancellation.cancelled() => Err(Error::closed()),
        value = timeout(Duration::from_secs(300), operation) => value.unwrap_or_else(|_| Err(Error::new("TIMEOUT", "浏览器队列超过 5 分钟"))),
    };
    if result.is_err() {
        cancel.cancel();
        let cleanup = async {
            let _ = cdp(
                app,
                &page,
                "Runtime.terminateExecution",
                json!({}),
                &CancellationToken::new(),
            )
            .await;
            let _ = cdp(
                app,
                &page,
                "Page.stopLoading",
                json!({}),
                &CancellationToken::new(),
            )
            .await;
        };
        let _ = timeout(Duration::from_secs(2), cleanup).await;
    }
    *page.operation.lock().unwrap() = None;
    {
        let mut info = page.info.lock().unwrap();
        match &result {
            Ok(_) => info.state = "ready".into(),
            Err(error) => {
                info.state = if ["CANCELLED", "SESSION_CLOSED"].contains(&error.code) {
                    "cancelled"
                } else {
                    "failed"
                }
                .into();
                info.message = error.message.clone();
            }
        }
    }
    result
}

fn focus(app: &AppHandle, page: &Browser) -> Result<()> {
    let window = app.get_window(&page.window).ok_or_else(Error::closed)?;
    window.show().map_err(io)?;
    window.unminimize().map_err(io)?;
    window.set_focus().map_err(io)?;
    Ok(())
}

#[tauri::command]
pub fn get_browser_sessions(
    webview: Webview,
    state: State<'_, AppState>,
) -> storage::Result<Vec<BrowserInfo>> {
    crate::commands::host(&webview)?;
    Ok(state
        .browsers
        .pages
        .lock()
        .unwrap()
        .values()
        .map(|page| page.info.lock().unwrap().clone())
        .collect())
}
#[tauri::command]
pub fn browser_action(
    app: AppHandle,
    webview: Webview,
    id: String,
    action: String,
) -> storage::Result<()> {
    crate::commands::host(&webview)?;
    let state = app.state::<AppState>();
    let page = state
        .browsers
        .pages
        .lock()
        .unwrap()
        .get(&id)
        .cloned()
        .ok_or("浏览器会话已关闭")?;
    match action.as_str() {
        "close" => close(&app, &id).map_err(|e| e.to_string()),
        "focus" => focus(&app, &page).map_err(|e| e.to_string()),
        "stop" => {
            stop(&page);
            Ok(())
        }
        _ => Err("未知浏览器操作".into()),
    }
}

pub fn window_event(window: &Window, event: &tauri::WindowEvent) -> bool {
    let Some(id) = window.label().strip_prefix("browser-") else {
        return false;
    };
    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
        api.prevent_close();
        let app = window.app_handle().clone();
        let id = id.to_string();
        tauri::async_runtime::spawn_blocking(move || {
            let _ = close(&app, &id);
        });
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browser_destinations_reject_file_script_and_credential_urls() {
        assert!(url("https://example.com/test").is_ok());
        assert!(url("http://127.0.0.1:5173/").is_ok());
        for forbidden in [
            "file:///C:/Windows/System32/config",
            "javascript:alert(1)",
            "https://user:secret@example.com/",
        ] {
            assert!(url(forbidden).is_err());
        }
    }

    #[test]
    fn browser_proxy_and_keyboard_preserve_explicit_routing_and_modifiers() {
        assert!(proxy_url("http://127.0.0.1:7890").is_ok());
        for address in [
            "https://127.0.0.1:7890",
            "http://user:secret@localhost:7890",
            "http://localhost:7890/path",
            "http://localhost:7890/?target=remote",
        ] {
            assert!(proxy_url(address).is_err());
        }
        let enter = keyboard_parameters("Enter", &[]).unwrap();
        assert_eq!(enter["text"], "\r");
        assert_eq!(enter["windowsVirtualKeyCode"], 13);
        let shortcut = keyboard_parameters("a", &["Control".into(), "Shift".into()]).unwrap();
        assert_eq!(shortcut["modifiers"], 10);
        assert!(shortcut.get("text").is_none());
        assert!(keyboard_parameters("Command", &[]).is_err());
        assert!(keyboard_parameters("a", &["unknown".into()]).is_err());
    }
}
