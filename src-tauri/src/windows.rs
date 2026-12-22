use crate::{commands::AppState, models::*, plugins, runtime, storage::Result};
use serde_json::json;
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, PhysicalPosition, WebviewBuilder,
    WebviewUrl,
};

pub mod appearance;
pub mod browser;
pub mod custom;
mod development_server;
#[cfg(windows)]
pub mod focus;
mod identity;
#[cfg(windows)]
pub mod memory;
pub mod sessions;
#[cfg(windows)]
mod taskbar;
#[cfg(windows)]
pub mod visibility;
pub use sessions::WindowState;

#[cfg(windows)]
pub fn cleanup_taskbar(app: &AppHandle) {
    if let Err(error) = taskbar::clear_all(app) {
        crate::host_error!("清理插件任务栏属性失败：{error}");
    }
}

pub fn show(app: &AppHandle) -> Result<()> {
    show_launcher(app, false)
}

fn resolve_launcher_monitor<T>(
    cursor: impl FnOnce() -> Option<(f64, f64)>,
    monitor_at: impl FnOnce(f64, f64) -> Result<Option<T>>,
    primary: impl FnOnce() -> Result<Option<T>>,
) -> Result<Option<T>> {
    // Cursor lookup can fail on locked or secure desktops; fall back to primary.
    if let Some((x, y)) = cursor()
        && let Some(monitor) = monitor_at(x, y)?
    {
        return Ok(Some(monitor));
    }
    primary()
}

fn show_launcher(app: &AppHandle, clipboard: bool) -> Result<()> {
    crate::system_context::capture();
    let window = app.get_window("main").ok_or("主窗口不存在")?;
    // Returning from a plugin only restores focus; keep the visible window where it was dragged.
    if !window.is_visible().map_err(|e| e.to_string())?
        && let Some(monitor) = resolve_launcher_monitor(
            || {
                app.cursor_position()
                    .ok()
                    .map(|cursor| (cursor.x, cursor.y))
            },
            |x, y| app.monitor_from_point(x, y).map_err(|e| e.to_string()),
            || app.primary_monitor().map_err(|e| e.to_string()),
        )?
    {
        let area = monitor.work_area();
        let size = window.outer_size().map_err(|e| e.to_string())?;
        let x = area.position.x + (area.size.width as i32 - size.width as i32).max(0) / 2;
        let y = area.position.y
            + ((area.size.height as i32 - size.height as i32).max(0) as f64 * 0.3) as i32;
        window
            .set_position(PhysicalPosition::new(x, y))
            .map_err(|e| e.to_string())?;
    }
    #[cfg(windows)]
    memory::visibility(app, true);
    window.show().map_err(|e| e.to_string())?;
    window.unminimize().map_err(|e| e.to_string())?;
    #[cfg(windows)]
    visibility::sync(&window);
    window.set_focus().map_err(|e| e.to_string())?;
    if let Some(view) = app.get_webview("main") {
        view.set_focus().map_err(|e| e.to_string())?;
    }
    visibility(app, true);
    app.emit_to("main", "launcher-shown", json!({ "clipboard": clipboard }))
        .map_err(|e| e.to_string())
}

pub fn toggle(app: &AppHandle, clipboard: bool) -> Result<()> {
    let window = app.get_window("main").ok_or("主窗口不存在")?;
    if window.is_visible().map_err(|e| e.to_string())? {
        hide(app)
    } else {
        show_launcher(app, clipboard)
    }
}

pub fn hide(app: &AppHandle) -> Result<()> {
    visibility(app, false);
    app.get_window("main")
        .ok_or("主窗口不存在")?
        .hide()
        .map_err(|e| e.to_string())?;
    #[cfg(windows)]
    {
        memory::visibility(app, false);
        if let Some(window) = app.get_window("main") {
            visibility::sync(&window);
        }
    }
    app.state::<AppState>()
        .window_state
        .set("main", "manual", false);
    app.emit_to("main", "launcher-hidden", ())
        .map_err(|e| e.to_string())
}

pub fn visibility(app: &AppHandle, visible: bool) {
    sessions::visibility(app, "main", visible);
}

pub fn emit_runtime(app: &AppHandle, update: &runtime::PluginRuntimeState) {
    let shell = app
        .state::<AppState>()
        .active
        .lock()
        .unwrap()
        .get(&update.token)
        .map(|active| active.shell_label.clone());
    if let Some(shell) = shell {
        let _ = app.emit_to(shell, "plugin-runtime", update);
    }
    sessions::changed(app);
}

pub fn visibility_for_window(app: &AppHandle, window_label: &str, visible: bool) {
    let tokens: Vec<_> = app
        .state::<AppState>()
        .active
        .lock()
        .unwrap()
        .iter_mut()
        .filter(|(_, active)| active.window_label == window_label)
        .filter_map(|(token, active)| {
            let visible = visible && !active.reviewing && !active.instance.background;
            if active.visible == visible {
                None
            } else {
                active.visible = visible;
                Some((token.clone(), visible))
            }
        })
        .collect();
    for (token, visible) in tokens {
        if let Some(view) = app.get_webview(&token) {
            let _ = view.eval(format!("window.__bbarVisibility?.({visible})"));
        }
    }
}

#[cfg(windows)]
pub fn start_right_drag(app: &AppHandle) -> Result<()> {
    use std::{sync::atomic::Ordering, thread, time::Duration};
    use windows::Win32::{
        Foundation::{HWND, POINT, RECT},
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON},
            WindowsAndMessaging::{
                GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowRect,
                IsWindowVisible, SM_SWAPBUTTON, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
                SetWindowPos,
            },
        },
    };

    let window = app.get_window("main").ok_or("主窗口不存在")?;
    let hwnd = HWND(window.hwnd().map_err(|error| error.to_string())?.0);
    let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) != 0 };
    let button = if swapped {
        VK_LBUTTON.0 as i32
    } else {
        VK_RBUTTON.0 as i32
    };
    let pressed = unsafe { GetAsyncKeyState(button) as u16 & 0x8000 != 0 };
    if !pressed
        || unsafe { GetForegroundWindow() } != hwnd
        || !unsafe { IsWindowVisible(hwnd) }.as_bool()
    {
        return Ok(());
    }
    let mut cursor = POINT::default();
    let mut rect = RECT::default();
    unsafe { GetCursorPos(&mut cursor) }.map_err(|error| error.to_string())?;
    unsafe { GetWindowRect(hwnd, &mut rect) }.map_err(|error| error.to_string())?;
    if app
        .state::<AppState>()
        .right_drag_active
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return Ok(());
    }

    let offset = (rect.left - cursor.x, rect.top - cursor.y);
    let hwnd_value = hwnd.0 as isize;
    let app = app.clone();
    thread::spawn(move || {
        let hwnd = HWND(hwnd_value as *mut _);
        let mut previous = (cursor.x, cursor.y);
        loop {
            if unsafe { GetAsyncKeyState(button) as u16 & 0x8000 == 0 }
                || unsafe { GetForegroundWindow() } != hwnd
                || !unsafe { IsWindowVisible(hwnd) }.as_bool()
            {
                break;
            }
            let mut current = POINT::default();
            if unsafe { GetCursorPos(&mut current) }.is_err() {
                break;
            }
            if (current.x, current.y) != previous {
                let position = (current.x + offset.0, current.y + offset.1);
                if unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        position.0,
                        position.1,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                }
                .is_err()
                {
                    break;
                }
                previous = (current.x, current.y);
            }
            thread::sleep(Duration::from_millis(8));
        }
        app.state::<AppState>()
            .right_drag_active
            .store(false, Ordering::Release);
    });
    Ok(())
}

#[cfg(not(windows))]
pub fn start_right_drag(_app: &AppHandle) -> Result<()> {
    Err("当前版本仅支持 Windows 右键拖动".into())
}

pub fn resize_launcher(app: &AppHandle, height: f64) -> Result<()> {
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    if state.active.lock().unwrap().values().any(|active| {
        active.window_label == "main" && !active.instance.background && !active.reviewing
    }) {
        return Ok(());
    }
    if state.store.lock().unwrap().settings.search_mode == "list" {
        let window = app.get_window("main").ok_or("主窗口不存在")?;
        let mut size = main_size(&window, height)?;
        size.height = size.height.min(height.max(64.0));
        resize_main(app, size)
    } else {
        resize(app, height)
    }
}

pub fn resize(app: &AppHandle, height: f64) -> Result<()> {
    let window = app.get_window("main").ok_or("主窗口不存在")?;
    resize_main(app, main_size(&window, height)?)
}

pub(super) fn resize_loading(app: &AppHandle) -> Result<()> {
    let window = app.get_window("main").ok_or("主窗口不存在")?;
    let size: LogicalSize<f64> = window
        .inner_size()
        .map_err(|e| e.to_string())?
        .to_logical(window.scale_factor().map_err(|e| e.to_string())?);
    resize_main(app, LogicalSize::new(size.width, 64.0))
}

fn resize_main(app: &AppHandle, size: LogicalSize<f64>) -> Result<()> {
    let window = app.get_window("main").ok_or("主窗口不存在")?;
    let requested = size.to_physical::<u32>(window.scale_factor().map_err(|e| e.to_string())?);
    if window.inner_size().map_err(|e| e.to_string())? != requested {
        window.set_size(requested).map_err(|e| e.to_string())?;
    }
    if let Some(monitor) = window.current_monitor().map_err(|e| e.to_string())? {
        let area = monitor.work_area();
        let size = window.outer_size().map_err(|e| e.to_string())?;
        let position = window.outer_position().map_err(|e| e.to_string())?;
        let right = area.position.x + (area.size.width as i32 - size.width as i32).max(0);
        let bottom = area.position.y + (area.size.height as i32 - size.height as i32).max(0);
        let bounded = PhysicalPosition::new(
            position.x.clamp(area.position.x, right),
            position.y.clamp(area.position.y, bottom),
        );
        if bounded != position {
            window.set_position(bounded).map_err(|e| e.to_string())?;
        }
    }
    resize_plugin(app)
}

pub(super) fn main_size(window: &tauri::Window, height: f64) -> Result<LogicalSize<f64>> {
    let mut height = height.clamp(200.0, 800.0);
    let mut width: f64 = 800.0;
    let monitor = window.current_monitor().map_err(|e| e.to_string())?;
    if let Some(monitor) = &monitor {
        let area = monitor.work_area();
        height = height.min(area.size.height as f64 / monitor.scale_factor() - 32.0);
        width = width.min(area.size.width as f64 / monitor.scale_factor() - 32.0);
    }
    Ok(LogicalSize::new(width, height))
}

pub fn resize_plugin(app: &AppHandle) -> Result<()> {
    sessions::layout(app, "main")
}

pub fn close_plugin(app: &AppHandle, notify: bool) -> Result<()> {
    close_plugin_with_focus(app, notify, true)
}

pub fn debugging(app: &AppHandle) -> Vec<String> {
    app.state::<AppState>()
        .active
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, active)| active.debugging)
        .map(|(token, _)| token.clone())
        .collect()
}

pub fn close_plugin_with_focus(app: &AppHandle, notify: bool, focus: bool) -> Result<()> {
    let token = sessions::attached(app);
    if let Some(token) = token {
        sessions::close(app, &token, notify)?;
    }
    if focus && let Some(webview) = app.get_webview("main") {
        webview.set_focus().map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn open_instruction(
    app: &AppHandle,
    record: &PluginRecord,
    feature: &Feature,
    instruction: &crate::instructions::Instruction,
    query: &str,
    input: Option<crate::plugin_input::Selection>,
    from: &str,
) -> Result<PluginSession> {
    let auto_detach = app
        .state::<AppState>()
        .store
        .lock()
        .unwrap()
        .plugin_runtime_settings(&record.manifest.id)?
        .auto_detach;
    let was_visible = app
        .get_window("main")
        .is_some_and(|window| window.is_visible().unwrap_or(false));
    if auto_detach {
        hide(app)?;
    }
    let result = activate_instruction(app, record, feature, instruction, query, input, from, false);
    if result.is_err() && auto_detach && was_visible {
        let _ = show(app);
    }
    result
}

pub fn open_background_instruction(
    app: &AppHandle,
    record: &PluginRecord,
    feature: &Feature,
    instruction: &crate::instructions::Instruction,
    query: &str,
    input: Option<crate::plugin_input::Selection>,
    from: &str,
) -> Result<PluginSession> {
    if record.manifest.schema_version < 2 {
        return Err("后台激活需要插件协议 2".into());
    }
    activate_instruction(app, record, feature, instruction, query, input, from, true)
}

pub fn start_plugin(
    app: &AppHandle,
    record: &PluginRecord,
    feature: &Feature,
    instruction: &crate::instructions::Instruction,
) -> Result<PluginSession> {
    activate_instruction(app, record, feature, instruction, "", None, "startup", true)
}

#[allow(clippy::too_many_arguments)] // Tauri IPC / window lifecycle arguments are kept explicit.
fn activate_instruction(
    app: &AppHandle,
    record: &PluginRecord,
    feature: &Feature,
    instruction: &crate::instructions::Instruction,
    query: &str,
    input: Option<crate::plugin_input::Selection>,
    from: &str,
    background: bool,
) -> Result<PluginSession> {
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    let api_version = record.manifest.schema_version;
    let single = api_version >= 2
        && record
            .manifest
            .instance
            .as_ref()
            .is_none_or(|policy| policy.mode == "single");
    let existing = single
        .then(|| {
            state
                .active
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, active)| {
                    active.plugin_id == record.manifest.id && active.instance.parent_token.is_none()
                })
                .max_by_key(|(_, active)| active.instance.idle_since)
                .map(|(token, active)| (token.clone(), active.clone()))
        })
        .flatten();
    if let Some((token, active)) = existing {
        if active.cancellation.is_cancelled() {
            sessions::close_locked(app, &token, false, true)?;
        } else {
            if active.preparing || !active.instance.initialized {
                if background {
                    return sessions::session(app, &token);
                }
                return Err("插件正在初始化，请等待完成后再次调用".into());
            }
            if !background && active.window_label == "main" {
                sessions::activate_locked(app, &token)?;
            }
            let active = state
                .active
                .lock()
                .unwrap()
                .get(&token)
                .cloned()
                .ok_or("插件页面已关闭")?;
            let visible = if !background && active.window_label == "main" {
                app.get_window("main")
                    .is_some_and(|window| window.is_visible().unwrap_or(false))
            } else {
                active.visible
            };
            let context = instruction_context(
                app,
                record,
                feature,
                Some(instruction),
                query,
                input.as_ref(),
                &active.files,
                from,
                visible,
            )?;
            {
                let mut pages = state.active.lock().unwrap();
                let current = pages.get_mut(&token).ok_or("插件页面已关闭")?;
                current.feature_code = feature.code.clone();
                current.feature_title = feature.title.clone();
                current.query = query.into();
                current.input = input;
                current.instance.instruction = Some(instruction.clone());
                current.instance.context = context.clone();
                current.instance.from = from.into();
                current.instance.idle_since = std::time::Instant::now();
            }
            app.get_webview(&token)
                .ok_or("插件页面已关闭")?
                .eval(format!("window.__bbarEnter?.({context})"))
                .map_err(|e| e.to_string())?;
            if !background && active.window_label != "main" {
                sessions::focus_existing(app, &token)?;
                hide(app)?;
            }
            sessions::changed(app);
            return sessions::session(app, &token);
        }
    }
    if state.active.lock().unwrap().iter().any(|(token, active)| {
        active.plugin_id == record.manifest.id && state.migrations.pending(token)
    }) {
        return Err("正在准备此插件的数据，请等待完成后再次调用".into());
    }
    if !background && let Some(token) = sessions::attached(app) {
        sessions::leave_locked(app, &token, true)?;
    }
    let mut instance = InstanceState::new(api_version);
    instance.background = background;
    instance.instruction = Some(instruction.clone());
    instance.from = from.into();
    create_plugin_instance(
        app,
        record,
        feature,
        (query, ""),
        !background,
        input,
        ("main", "main"),
        instance,
    )
}

#[allow(clippy::too_many_arguments)] // Tauri IPC / window lifecycle arguments are kept explicit.
fn instruction_context(
    app: &AppHandle,
    record: &PluginRecord,
    feature: &Feature,
    instruction: Option<&crate::instructions::Instruction>,
    query: &str,
    input: Option<&crate::plugin_input::Selection>,
    files: &crate::plugin_input::Grants,
    from: &str,
    visible: bool,
) -> Result<serde_json::Value> {
    let mut kind = if record.manifest.schema_version >= 2 {
        instruction.map_or("command", |item| item.trigger.kind())
    } else {
        "text"
    };
    let payload = if let Some(input) = input {
        if !record
            .manifest
            .permissions
            .iter()
            .any(|p| p == "files:binary")
            || !input.matches(feature)
        {
            return Err("此功能未获准接收该类型输入".into());
        }
        let granted = files.grant(&input.files).map_err(|e| e.to_string())?;
        kind = if input.kind == "image" {
            "image"
        } else {
            "files"
        };
        if kind == "image" {
            json!(granted[0])
        } else {
            json!(granted)
        }
    } else if kind == "window" {
        json!(crate::system_context::current().ok_or("原活动窗口已关闭，请重新呼出")?)
    } else if record.manifest.schema_version == 1
        && feature
            .commands
            .iter()
            .any(|command| command.eq_ignore_ascii_case(query.trim()))
    {
        json!("")
    } else {
        json!(query)
    };
    let theme = app
        .state::<AppState>()
        .store
        .lock()
        .unwrap()
        .settings
        .theme
        .clone();
    let mut context =
        json!({"code":feature.code,"type":kind,"payload":payload,"theme":theme,"visible":visible});
    if record.manifest.schema_version >= 2 {
        context["instructionId"] = json!(instruction.map(|item| item.id.as_str()).unwrap_or(""));
        context["requestId"] = json!(uuid::Uuid::new_v4().to_string());
        context["from"] = json!(from);
        if let Some(window) = crate::system_context::current() {
            context["window"] = json!(window);
        }
    }
    Ok(context)
}

pub fn open_plugin_content(
    app: &AppHandle,
    record: &PluginRecord,
    feature: &Feature,
    payload: &str,
    sub_input: &str,
    focus: bool,
    input: Option<crate::plugin_input::Selection>,
) -> Result<PluginSession> {
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    if state.active.lock().unwrap().iter().any(|(token, active)| {
        active.plugin_id == record.manifest.id && state.migrations.pending(token)
    }) {
        return Err("正在准备此插件的数据，请从运行中页面定位已有窗口".into());
    }
    if let Some(token) = sessions::attached(app) {
        sessions::leave_locked(app, &token, false)?;
    }
    create_plugin_content(
        app,
        record,
        feature,
        (payload, sub_input),
        focus,
        input,
        ("main", "main"),
    )
}

pub(super) fn create_plugin_content(
    app: &AppHandle,
    record: &PluginRecord,
    feature: &Feature,
    text: (&str, &str),
    focus: bool,
    input: Option<crate::plugin_input::Selection>,
    owner: (&str, &str),
) -> Result<PluginSession> {
    let mut instance = InstanceState::new(record.manifest.schema_version);
    instance.instruction = crate::instructions::declarations(feature)
        .into_iter()
        .next();
    create_plugin_instance(app, record, feature, text, focus, input, owner, instance)
}

#[allow(clippy::too_many_arguments)] // Tauri IPC / window lifecycle arguments are kept explicit.
pub(super) fn create_plugin_instance(
    app: &AppHandle,
    record: &PluginRecord,
    feature: &Feature,
    text: (&str, &str),
    focus: bool,
    input: Option<crate::plugin_input::Selection>,
    owner: (&str, &str),
    instance: InstanceState,
) -> Result<PluginSession> {
    let token = format!("plugin-{}", uuid::Uuid::new_v4().simple());
    #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
    crate::acceptance::pause_concurrency("plugin-open", &record.manifest.id)?;
    let auto_detach = owner.0 == "main"
        && !instance.background
        && instance.parent_token.is_none()
        && app
            .state::<AppState>()
            .store
            .lock()
            .unwrap()
            .plugin_runtime_settings(&record.manifest.id)?
            .auto_detach;
    if !auto_detach {
        return create_plugin_instance_in_window(
            app, record, feature, text, focus, input, owner, instance, token,
        );
    }
    let window_label = format!("detached-{}", &token[7..]);
    let shell_label = format!("shell-{}", &token[7..]);
    let source = app.get_window("main").ok_or("主窗口不存在")?;
    let size = main_size(&source, instance.main_height)?;
    let window = sessions::create_detached_window(
        app,
        &window_label,
        &shell_label,
        &record.manifest.id,
        &record.root,
        record.manifest.icon.as_deref(),
        &format!("{} · {}", record.manifest.name, feature.title),
        size,
    )?;
    let result = create_plugin_instance_in_window(
        app,
        record,
        feature,
        text,
        focus,
        input,
        (&window_label, &shell_label),
        instance,
        token,
    );
    match result {
        Ok(session) => {
            hide(app)?;
            sessions::changed(app);
            Ok(session)
        }
        Err(error) => {
            let _ = window.destroy();
            Err(error)
        }
    }
}

#[allow(clippy::too_many_arguments)] // Tauri IPC / window lifecycle arguments are kept explicit.
fn create_plugin_instance_in_window(
    app: &AppHandle,
    record: &PluginRecord,
    feature: &Feature,
    text: (&str, &str),
    focus: bool,
    input: Option<crate::plugin_input::Selection>,
    owner: (&str, &str),
    mut instance: InstanceState,
    label: String,
) -> Result<PluginSession> {
    let (payload, sub_input) = text;
    let (window_label, shell_label) = owner;
    let state = app.state::<AppState>();
    let host = label[7..].to_string();
    let mut url =
        tauri::Url::parse(&format!("bbar-plugin://{host}/")).map_err(|e| e.to_string())?;
    url.set_path(&record.manifest.main);
    instance.development_url = record
        .manifest
        .development
        .as_ref()
        .filter(|_| record.source_type == "directory")
        .map(|server| server.url.clone());
    if let Some(server) = &instance.development_url {
        let dev = development_server::validate_url(server)?;
        if instance.parent_token.is_none() {
            url.set_path(dev.path());
            url.set_query(dev.query());
        }
    }
    let files = std::sync::Arc::new(crate::plugin_input::Grants::default());
    let visible = !instance.background
        && app
            .get_window(window_label)
            .is_some_and(|w| w.is_visible().unwrap_or(false));
    let mut context = instruction_context(
        app,
        record,
        feature,
        instance.instruction.as_ref(),
        payload,
        input.as_ref(),
        &files,
        &instance.from,
        visible,
    )?;
    if instance.parent_token.is_some() {
        context["windowData"] = instance
            .context
            .get("windowData")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
    }
    instance.context = context.clone();
    instance.initialized = instance.api_version == 1;
    instance.initializing_for = std::time::Duration::ZERO;
    instance.work_count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    if crate::system_plugins::trusted_record(record) {
        instance.transparent = true;
        instance.sub_input_visible = false;
    }
    let custom = instance.parent_token.is_some();
    let kind = if custom {
        "custom"
    } else if window_label != "main" {
        "detached"
    } else if instance.background {
        "background"
    } else {
        "main"
    };
    let mut script = format!(
        "window.__BBAR_CONTEXT__={context};window.__BBAR_DETACHED__={};window.__BBAR_API_VERSION__={};window.__BBAR_WINDOW_TYPE__={};window.__BBAR_DETACH_SHORTCUT__={};\n{}\n{}\n{}",
        window_label != "main",
        instance.api_version,
        json!(kind),
        json!(state.store.lock().unwrap().settings.detach_shortcut),
        bbar_plugin_sdk::PLATFORM_SCRIPT,
        bbar_plugin_sdk::CORE_SCRIPT,
        include_str!("windows/plugin_shortcuts.js")
    );
    if crate::system_plugins::trusted_record(record) {
        script.push_str("\nwindow.__BBAR_SYSTEM_SETTINGS__ = true;");
    }
    let (browser, may_fallback) = crate::browser_profiles::select(app, record)?;
    instance.browser = browser.clone();
    let transparent = instance.transparent;
    let development = instance.development_url.is_some();
    let build = |selection: &crate::browser_profiles::Selection| {
        let allowed_host = host.clone();
        let mapped_host = format!("bbar-plugin.{host}");
        let navigation_app = app.clone();
        let navigation_token = label.clone();
        let builder = WebviewBuilder::new(&label, WebviewUrl::CustomProtocol(url.clone()))
            .focused(focus)
            .transparent(transparent)
            .devtools(record.source_type == "directory")
            .initialization_script(&script)
            .on_navigation(move |url| {
                #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
                if crate::acceptance::browser_test_url(url) {
                    return true;
                }
                let allowed = (url.scheme() == "bbar-plugin"
                    && url.host_str() == Some(allowed_host.as_str()))
                    || (["http", "https"].contains(&url.scheme())
                        && url.host_str() == Some(mapped_host.as_str()));
                if development
                    && allowed
                    && url.fragment().is_none()
                    && navigation_app
                        .state::<AppState>()
                        .active
                        .lock()
                        .unwrap()
                        .get(&navigation_token)
                        .is_some_and(|active| {
                            active.instance.initialized && !active.cancellation.is_cancelled()
                        })
                {
                    let app = navigation_app.clone();
                    let token = navigation_token.clone();
                    tauri::async_runtime::spawn_blocking(move || {
                        let state = app.state::<AppState>();
                        let _mutation = state.plugin_mutation.lock().unwrap();
                        let _ = sessions::reload(&app, &token);
                    });
                    return false;
                }
                allowed
            })
            .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny);
        if selection.shared {
            #[cfg(windows)]
            if let Some(profile) = &selection.profile {
                #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
                if crate::acceptance::browser_fault("create", &record.manifest.id) {
                    return builder.profile_name("invalid/profile");
                }
                return builder.profile_name(profile);
            }
            builder
        } else {
            builder.data_directory(state.data_dir.join("webviews").join(&record.manifest.id))
        }
    };
    let node_error =
        if crate::node_runtime::is_node(record) && !state.native.running(&record.manifest.id) {
            crate::node_runtime::resolve(app, record).err()
        } else {
            None
        };
    if node_error.is_none() {
        crate::plugin_data::prepare_session(&state, record, &label)?;
    }
    let inset = instance.content_inset(window_label);
    let content_height = instance.main_height;
    state.active.lock().unwrap().insert(
        label.clone(),
        ActivePlugin {
            system: crate::system_plugins::trusted_record(record),
            instance,
            plugin_id: record.manifest.id.clone(),
            name: record.manifest.name.clone(),
            icon: plugins::icon_data(record),
            feature_title: feature.title.clone(),
            window_label: window_label.into(),
            shell_label: shell_label.into(),
            development: record.source_type == "directory",
            preparing: state.migrations.pending(&label),
            migration_completed: false,
            reviewing: false,
            root: record.root.clone(),
            host: host.clone(),
            main: record.manifest.main.clone(),
            permissions: record.manifest.permissions.clone(),
            feature_code: feature.code.clone(),
            query: payload.into(),
            sub_input: sub_input.into(),
            health: node_error
                .as_ref()
                .map_or_else(runtime::SessionHealth::new, |error| {
                    runtime::SessionHealth::failed("node", error)
                }),
            debugging: false,
            cancellation: tokio_util::sync::CancellationToken::new(),
            http_slots: std::sync::Arc::new(tokio::sync::Semaphore::new(4)),
            requests: std::sync::Arc::new(crate::sdk::Requests::default()),
            files,
            input,
            input_revision: 0,
            visible,
        },
    );
    if let Some(error) = node_error {
        if let Some(active) = state.active.lock().unwrap().get_mut(&label) {
            active.cancellation.cancel();
        }
        let _ = state.store.lock().unwrap().append_plugin_log(
            &record.manifest.id,
            "warn",
            "node",
            &error,
        );
        sessions::present_attached_shell_locked(app, &label)?;
        sessions::changed(app);
        return Ok(PluginSession {
            id: record.manifest.id.clone(),
            token: label,
            name: record.manifest.name.clone(),
            feature_title: feature.title.clone(),
            window_label: window_label.into(),
        });
    }
    let window = app.get_window(window_label).ok_or("所属窗口不存在")?;
    let size: LogicalSize<f64> = window
        .inner_size()
        .map_err(|e| e.to_string())?
        .to_logical(window.scale_factor().map_err(|e| e.to_string())?);
    // A compact host must not make plugin initialization observe a one-pixel viewport.
    let size = if window_label == "main" {
        main_size(&window, content_height)?
    } else {
        size
    };
    let create = |selection: &crate::browser_profiles::Selection| {
        window.add_child(
            build(selection),
            LogicalPosition::new(0.0, inset),
            LogicalSize::new(size.width, (size.height - inset).max(1.0)),
        )
    };
    let created = match create(&browser) {
        Err(error) if may_fallback => {
            if let Some(partial) = app.get_webview(&label) {
                let _ = partial.close();
            }
            let reason = format!("共享浏览器创建失败，已使用独立模式：{error}");
            let fallback = crate::browser_profiles::Selection {
                reason: Some(reason.clone()),
                ..Default::default()
            };
            if let Some(active) = state.active.lock().unwrap().get_mut(&label) {
                active.instance.browser = fallback.clone();
            }
            let _ = state.store.lock().unwrap().append_plugin_log(
                &record.manifest.id,
                "warn",
                "browser",
                &reason,
            );
            create(&fallback)
        }
        result => result,
    };
    match created {
        Ok(webview) => {
            #[cfg(all(windows, debug_assertions, feature = "acceptance-tests"))]
            crate::acceptance::observe_browser(&webview);
            webview.hide().map_err(|e| e.to_string())?;
            if crate::system_plugins::trusted_record(record) {
                crate::shortcut_recording::attach(&webview)?;
            }
            if let Err(error) = runtime::attach_native_handlers(&webview) {
                let _ = sessions::close_locked(app, &label, false, false);
                return Err(error);
            }
            let sessions = state.active.lock().unwrap();
            let ready = sessions.get(&label).is_some_and(|active| {
                active.health.state == runtime::RuntimeStatus::Ready
                    && !active.preparing
                    && active.instance.initialized
                    && !active.instance.background
            });
            drop(sessions);
            if focus && ready {
                webview.set_focus().map_err(|e| e.to_string())?;
            }
            let _ = state.store.lock().unwrap().append_plugin_log(
                &record.manifest.id,
                "info",
                "host",
                &format!("打开功能：{} ({})", feature.title, feature.code),
            );
            sessions::present_attached_shell_locked(app, &label)?;
        }
        Err(error) => {
            let _ = sessions::close_locked(app, &label, false, false);
            return Err(format!("插件窗口创建失败：{error}"));
        }
    }
    sessions::changed(app);
    custom::emit(app, &label, "created");
    Ok(PluginSession {
        id: record.manifest.id.clone(),
        token: label,
        name: record.manifest.name.clone(),
        feature_title: feature.title.clone(),
        window_label: window_label.into(),
    })
}

pub fn protocol(
    context: tauri::UriSchemeContext<'_, tauri::Wry>,
    request: tauri::http::Request<Vec<u8>>,
    responder: tauri::UriSchemeResponder,
) {
    let app = context.app_handle().clone();
    let token = context.webview_label().to_string();
    let active = app
        .state::<AppState>()
        .active
        .lock()
        .unwrap()
        .get(&token)
        .cloned();
    if let Some(active) = active
        && active.instance.development_url.is_some()
    {
        tauri::async_runtime::spawn(async move {
            let response = development_server::response(&app, &token, &active, request).await;
            responder.respond(response);
        });
    } else {
        responder.respond(package_protocol(context, request));
    }
}

fn package_protocol(
    context: tauri::UriSchemeContext<'_, tauri::Wry>,
    request: tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    let response = || -> Result<(Vec<u8>, String)> {
        let state = context.app_handle().state::<AppState>();
        let active = state
            .active
            .lock()
            .unwrap()
            .get(context.webview_label())
            .cloned()
            .ok_or("未知插件会话")?;
        let host = request.uri().host().ok_or("缺少来源")?;
        if host != active.host && host != format!("bbar-plugin.{}", active.host) {
            return Err("资源来源与插件不一致".into());
        }
        let name =
            percent_encoding::percent_decode_str(request.uri().path().trim_start_matches('/'))
                .decode_utf8()
                .map_err(|e| e.to_string())?;
        if active.system {
            let bytes = crate::system_plugins::asset(&name).ok_or("内置设置资源不存在")?;
            let mime = mime_guess::from_path(name.as_ref())
                .first_or_octet_stream()
                .to_string();
            return Ok((bytes.to_vec(), mime));
        }
        let path = plugins::resource_path(&active.root, &name)?;
        let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
        let content_type = mime_guess::from_path(path)
            .first_or_octet_stream()
            .to_string();
        Ok((bytes, content_type))
    }();
    match response {
        Ok((bytes,content_type)) => tauri::http::Response::builder()
            .header("Content-Type",content_type)
            .header("X-Content-Type-Options","nosniff")
            .header("Cache-Control","no-store")
            .header("Permissions-Policy","camera=(), microphone=(), geolocation=(), clipboard-read=(), clipboard-write=()")
            .header("Content-Security-Policy","default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data: blob:; media-src 'self' blob:; connect-src 'self' ipc: http://ipc.localhost; worker-src 'self' blob:; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'")
            .body(bytes).expect("valid resource response"),
        Err(message) => {
            let app = context.app_handle().clone();
            let token = context.webview_label().to_string();
            let is_main = app.state::<AppState>().active.lock().unwrap().get(&token).is_some_and(|active| {
                percent_encoding::percent_decode_str(request.uri().path().trim_start_matches('/')).decode_utf8().is_ok_and(|path| path == active.main)
            });
            if is_main {
                let detail = format!("插件入口文件无法加载：{message}");
                tauri::async_runtime::spawn_blocking(move || runtime::fail(&app, &token, "load", &detail));
            }
            tauri::http::Response::builder().status(403).header("Content-Type","text/plain; charset=utf-8").body(message.into_bytes()).expect("valid error response")
        },
    }
}

#[cfg(test)]
mod tests {
    use super::resolve_launcher_monitor;

    #[test]
    fn launcher_monitor_uses_cursor_monitor_when_available() {
        let resolved = resolve_launcher_monitor(
            || Some((320.0, 180.0)),
            |x, y| {
                assert_eq!((x, y), (320.0, 180.0));
                Ok(Some("cursor"))
            },
            || unreachable!("primary fallback not needed"),
        )
        .unwrap();
        assert_eq!(resolved, Some("cursor"));
    }

    #[test]
    fn launcher_monitor_falls_back_to_primary_when_cursor_fails_or_has_no_monitor() {
        let locked =
            resolve_launcher_monitor(|| None, |_, _| unreachable!(), || Ok(Some("primary")))
                .unwrap();
        assert_eq!(locked, Some("primary"));

        let unmapped = resolve_launcher_monitor(
            || Some((10.0, 20.0)),
            |_, _| Ok(None),
            || Ok(Some("primary")),
        )
        .unwrap();
        assert_eq!(unmapped, Some("primary"));
    }
}
