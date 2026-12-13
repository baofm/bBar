use crate::{
    commands::AppState,
    models::{ActivePlugin, InstanceState},
    plugins,
    sdk::{Error, Result},
};
use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, Window};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WindowOptions {
    title: Option<String>,
    width: Option<f64>,
    height: Option<f64>,
    x: Option<f64>,
    y: Option<f64>,
    decorations: Option<bool>,
    always_on_top: Option<bool>,
    skip_taskbar: Option<bool>,
    resizable: Option<bool>,
    fullscreen: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CreateOptions {
    page: String,
    #[serde(default)]
    options: WindowOptions,
    #[serde(default)]
    transparent: bool,
    #[serde(default = "yes")]
    visible: bool,
    #[serde(default = "yes")]
    focus: bool,
    #[serde(default)]
    data: Value,
}
fn yes() -> bool {
    true
}
fn io(error: tauri::Error) -> Error {
    Error::new("IO_ERROR", error.to_string())
}

fn validate(options: &WindowOptions) -> Result<()> {
    if options
        .title
        .as_ref()
        .is_some_and(|title| title.len() > 500 || title.contains('\0'))
    {
        return Err(Error::invalid("窗口标题过长或含无效字符"));
    }
    for value in [options.width, options.height].into_iter().flatten() {
        if !value.is_finite() || !(64.0..=4096.0).contains(&value) {
            return Err(Error::invalid("窗口尺寸需为 64～4096 之间的有限数值"));
        }
    }
    if options.x.is_some() != options.y.is_some() {
        return Err(Error::invalid("窗口位置需要同时提供 x 和 y"));
    }
    if [options.x, options.y]
        .into_iter()
        .flatten()
        .any(|value| !value.is_finite() || value.abs() > 100_000.0)
    {
        return Err(Error::invalid("窗口位置无效"));
    }
    Ok(())
}

fn authorized(app: &AppHandle, caller: &str, target: &str) -> Result<ActivePlugin> {
    let state = app.state::<AppState>();
    let pages = state.active.lock().unwrap();
    let source = pages.get(caller).ok_or_else(Error::closed)?;
    if source.cancellation.is_cancelled() {
        return Err(Error::closed());
    }
    if source.instance.api_version < 2 {
        return Err(Error::new("UNSUPPORTED", "自定义窗口需要插件协议 2"));
    }
    if !source
        .permissions
        .iter()
        .any(|permission| permission == "windows:create")
    {
        return Err(Error::denied());
    }
    let destination = pages.get(target).ok_or_else(Error::closed)?;
    if destination.plugin_id != source.plugin_id {
        return Err(Error::denied());
    }
    if destination.cancellation.is_cancelled() {
        return Err(Error::closed());
    }
    Ok(destination.clone())
}

fn info(app: &AppHandle, token: &str, active: &ActivePlugin) -> Result<Value> {
    let window = super::sessions::window_for(app, token)?;
    let scale = window.scale_factor().map_err(io)?;
    let size: LogicalSize<f64> = window.inner_size().map_err(io)?.to_logical(scale);
    let position: LogicalPosition<f64> = window.outer_position().map_err(io)?.to_logical(scale);
    Ok(json!({
        "id":token,"parentId":active.instance.parent_token,"type":super::sessions::window_type(app, token)?,
        "title":window.title().map_err(io)?,"width":size.width,"height":size.height,"x":position.x,"y":position.y,
        "visible":active.visible,"focused":window.is_focused().map_err(io)? && !active.instance.background,
        "minimized":window.is_minimized().map_err(io)?,"maximized":window.is_maximized().map_err(io)?,
        "fullscreen":window.is_fullscreen().map_err(io)?,"alwaysOnTop":window.is_always_on_top().map_err(io)?,
        "transparent":active.instance.transparent,
        "ready":active.instance.initialized && !active.preparing && active.health.state == crate::runtime::RuntimeStatus::Ready
    }))
}

fn create(app: &AppHandle, caller: &str, payload: Value) -> Result<Value> {
    let options: CreateOptions =
        serde_json::from_value(payload).map_err(|e| Error::invalid(e.to_string()))?;
    validate(&options.options)?;
    if options.data.to_string().len() > 65536 {
        return Err(Error::limit("窗口初始数据不能超过 64 KiB"));
    }
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    let active = authorized(app, caller, caller)?;
    if state
        .active
        .lock()
        .unwrap()
        .values()
        .filter(|page| page.plugin_id == active.plugin_id && page.instance.parent_token.is_some())
        .count()
        >= 8
    {
        return Err(Error::limit("每个插件最多打开 8 个自定义窗口"));
    }
    let mut record = state
        .store
        .lock()
        .unwrap()
        .plugins()?
        .iter()
        .find(|plugin| plugin.manifest.id == active.plugin_id && plugin.runnable())
        .cloned()
        .ok_or_else(Error::closed)?;
    let path = plugins::resource_path(&record.root, &options.page)?;
    if !path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("html"))
    {
        return Err(Error::invalid("自定义窗口入口必须为包内 HTML 页面"));
    }
    let feature = record
        .features()
        .find(|feature| feature.code == active.feature_code)
        .cloned()
        .ok_or_else(|| Error::new("NOT_FOUND", "父页面功能已移除"))?;
    record.manifest.main = options.page;
    let label = format!("custom-{}", uuid::Uuid::new_v4().simple());
    let mut builder = Window::builder(app, &label)
        .icon(super::identity::icon(
            &record.root,
            record.manifest.icon.as_deref(),
        ))
        .map_err(io)?
        .title(options.options.title.as_deref().unwrap_or(&active.name))
        .inner_size(
            options.options.width.unwrap_or(640.0),
            options.options.height.unwrap_or(480.0),
        )
        .transparent(options.transparent)
        .decorations(options.options.decorations.unwrap_or(true))
        .always_on_top(options.options.always_on_top.unwrap_or(false))
        .skip_taskbar(options.options.skip_taskbar.unwrap_or(false))
        .resizable(options.options.resizable.unwrap_or(true))
        .fullscreen(options.options.fullscreen.unwrap_or(false))
        .visible(false)
        .focused(false);
    builder = if let (Some(x), Some(y)) = (options.options.x, options.options.y) {
        builder.position(x, y)
    } else {
        builder.center()
    };
    let window = builder.build().map_err(io)?;
    #[cfg(windows)]
    if let Err(error) = super::taskbar::assign(&window, &app.config().identifier, &active.plugin_id)
    {
        let _ = window.destroy();
        return Err(error.into());
    }
    let mut instance = InstanceState::new(2);
    instance.parent_token = Some(caller.into());
    instance.from = "window".into();
    instance.instruction = active.instance.instruction.clone();
    instance.sub_input_visible = false;
    instance.transparent = options.transparent;
    instance.context = json!({"windowData":options.data});
    let created = super::create_plugin_instance(
        app,
        &record,
        &feature,
        (&active.query, ""),
        false,
        active.input,
        (&label, &label),
        instance,
    );
    let session = match created {
        Ok(session) => session,
        Err(error) => {
            let _ = window.destroy();
            return Err(error.into());
        }
    };
    // The transition lock also guards show_ready, so registration precedes first display.
    state
        .window_state
        .prepare_custom(&label, options.visible, options.focus);
    info(
        app,
        &session.token,
        &authorized(app, caller, &session.token)?,
    )
}

fn update(app: &AppHandle, token: &str, active: &ActivePlugin, payload: Value) -> Result<Value> {
    if active.window_label == "main" {
        return Err(Error::invalid("主面板窗口属性由宿主管理"));
    }
    let options: WindowOptions =
        serde_json::from_value(payload).map_err(|e| Error::invalid(e.to_string()))?;
    validate(&options)?;
    let window = super::sessions::window_for(app, token)?;
    if let Some(title) = options.title {
        window.set_title(&title).map_err(io)?;
    }
    if options.width.is_some() || options.height.is_some() {
        let current: LogicalSize<f64> = window
            .inner_size()
            .map_err(io)?
            .to_logical(window.scale_factor().map_err(io)?);
        window
            .set_size(LogicalSize::new(
                options.width.unwrap_or(current.width),
                options.height.unwrap_or(current.height),
            ))
            .map_err(io)?;
    }
    if let (Some(x), Some(y)) = (options.x, options.y) {
        window
            .set_position(LogicalPosition::new(x, y))
            .map_err(io)?;
    }
    if let Some(value) = options.decorations {
        window.set_decorations(value).map_err(io)?;
    }
    if let Some(value) = options.always_on_top {
        window.set_always_on_top(value).map_err(io)?;
    }
    if let Some(value) = options.skip_taskbar {
        window.set_skip_taskbar(value).map_err(io)?;
    }
    if let Some(value) = options.resizable {
        window.set_resizable(value).map_err(io)?;
    }
    if let Some(value) = options.fullscreen {
        window.set_fullscreen(value).map_err(io)?;
    }
    super::sessions::layout(app, &active.window_label)?;
    emit(app, token, "updated");
    info(app, token, active)
}

pub fn request(app: &AppHandle, caller: &str, method: &str, payload: Value) -> Result<Value> {
    let state = app.state::<AppState>();
    let _mutation = state.plugin_mutation.lock().unwrap();
    let token = payload
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or(caller)
        .to_string();
    let active = authorized(app, caller, &token)?;
    match method {
        "windows.create" => create(app, caller, payload),
        "windows.current" => info(app, caller, &authorized(app, caller, caller)?),
        "windows.list" => {
            let pages: Vec<_> = state
                .active
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, page)| {
                    page.plugin_id == active.plugin_id && !page.cancellation.is_cancelled()
                })
                .map(|(token, page)| (token.clone(), page.clone()))
                .collect();
            Ok(Value::Array(
                pages
                    .iter()
                    .map(|(token, page)| info(app, token, page))
                    .collect::<Result<Vec<_>>>()?,
            ))
        }
        "windows.update" => update(
            app,
            &token,
            &active,
            payload.get("options").cloned().unwrap_or(json!({})),
        ),
        "windows.action" => {
            let action = payload
                .get("action")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::invalid("缺少窗口操作"))?;
            let window = super::sessions::window_for(app, &token)?;
            if active.window_label != "main" && action != "close" {
                let _transition = state.window_state.transition.lock().unwrap();
                if state
                    .window_state
                    .defer_action(&active.window_label, action)
                {
                    return Ok(Value::Null);
                }
            }
            match action {
                "close" => super::sessions::close(app, &token, true)?,
                "focus" => super::sessions::focus(app, &token)?,
                "show" => {
                    if active.instance.background {
                        return Err(Error::invalid("请使用 focus 定位后台实例"));
                    }
                    window.show().map_err(io)?;
                }
                "hide" => {
                    window.hide().map_err(io)?;
                }
                "minimize" if active.window_label != "main" => window.minimize().map_err(io)?,
                "maximize" if active.window_label != "main" => window.maximize().map_err(io)?,
                "restore" if active.window_label != "main" => {
                    window.unminimize().map_err(io)?;
                    window.unmaximize().map_err(io)?;
                }
                _ => return Err(Error::invalid("当前窗口不支持此操作")),
            }
            if action != "close" {
                super::sessions::refresh_visibility(app, &active.window_label);
                emit(app, &token, action);
            }
            Ok(Value::Null)
        }
        "windows.send" => {
            let data = payload.get("data").cloned().unwrap_or(Value::Null);
            if data.to_string().len() > 65536 {
                return Err(Error::limit("窗口消息不能超过 64 KiB"));
            }
            if !active.instance.initialized {
                return Err(Error::new("BUSY", "目标窗口尚未初始化"));
            }
            app.get_webview(&token)
                .ok_or_else(Error::closed)?
                .eval(format!(
                    "window.__bbarWindowMessage?.({});",
                    json!({"from":caller,"data":data})
                ))
                .map_err(io)?;
            Ok(Value::Null)
        }
        "windows.find" => {
            let text = payload
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::invalid("缺少查找内容"))?;
            if text.is_empty() || text.len() > 1000 {
                return Err(Error::invalid("查找内容需为 1～1000 字节"));
            }
            let match_case = payload
                .get("matchCase")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let backwards = payload
                .get("backwards")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            app.get_webview(&token).ok_or_else(Error::closed)?.eval(format!("window.__bbarWindowEvent?.({{type:'findResult',id:{},found:window.find({}, {}, {}, true)}});", json!(token), json!(text), match_case, backwards)).map_err(io)?;
            Ok(Value::Null)
        }
        "windows.stopFind" => {
            app.get_webview(&token)
                .ok_or_else(Error::closed)?
                .eval("window.getSelection()?.removeAllRanges()")
                .map_err(io)?;
            Ok(Value::Null)
        }
        _ => Err(Error::new("UNSUPPORTED", "不支持的窗口方法")),
    }
}

pub fn emit(app: &AppHandle, token: &str, kind: &str) {
    let active = app
        .state::<AppState>()
        .active
        .lock()
        .unwrap()
        .get(token)
        .cloned();
    let Some(active) = active else {
        return;
    };
    let Ok(window) = info(app, token, &active) else {
        return;
    };
    broadcast(
        app,
        &active.plugin_id,
        json!({"id":token,"type":kind,"window":window}),
    );
}

pub fn emit_closed(app: &AppHandle, plugin: &str, token: &str) {
    broadcast(app, plugin, json!({"id":token,"type":"closed"}));
}

fn broadcast(app: &AppHandle, plugin: &str, event: Value) {
    let tokens: Vec<_> = app
        .state::<AppState>()
        .active
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, page)| {
            page.plugin_id == plugin
                && page.instance.api_version >= 2
                && !page.cancellation.is_cancelled()
        })
        .map(|(token, _)| token.clone())
        .collect();
    for token in tokens {
        if let Some(page) = app.get_webview(&token) {
            let _ = page.eval(format!("window.__bbarWindowEvent?.({event})"));
        }
    }
}

pub fn window_event(app: &AppHandle, label: &str, event: &tauri::WindowEvent) {
    let kind = match event {
        tauri::WindowEvent::Resized(_) => "resized",
        tauri::WindowEvent::Moved(_) => "moved",
        tauri::WindowEvent::Focused(true) => "focused",
        tauri::WindowEvent::Focused(false) => "blurred",
        _ => return,
    };
    let tokens: Vec<_> = app
        .state::<AppState>()
        .active
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, page)| page.window_label == label && !page.instance.background)
        .map(|(token, _)| token.clone())
        .collect();
    for token in tokens {
        emit(app, &token, kind);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_window_geometry_before_creating_or_mutating_a_window() {
        assert!(
            validate(&WindowOptions {
                width: Some(f64::INFINITY),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            validate(&WindowOptions {
                x: Some(20.0),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            validate(&WindowOptions {
                height: Some(63.0),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            validate(&WindowOptions {
                width: Some(320.0),
                height: Some(180.0),
                x: Some(-500.0),
                y: Some(0.0),
                ..Default::default()
            })
            .is_ok()
        );
    }
}
