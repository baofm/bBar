use crate::{commands::AppState, models::*, plugin_input, runtime, storage::Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{collections::HashMap, path::PathBuf, sync::Mutex, time::Duration};
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Webview, WebviewBuilder, WebviewUrl,
    Window,
};

#[derive(Default)]
pub struct WindowState {
    pub(super) transition: Mutex<()>,
    reasons: Mutex<HashMap<String, HashMap<String, usize>>>,
    // Keep native windows hidden until their child WebViews can fill the client area.
    pending: Mutex<HashMap<String, PendingWindow>>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum InitialVisibility {
    Hidden,
    Minimized,
    Show,
    #[default]
    Focus,
}

#[derive(Default)]
struct PendingWindow {
    shell_ready: bool,
    visibility: InitialVisibility,
    maximized: bool,
    #[cfg(windows)]
    paint_token: Option<String>,
}

impl PendingWindow {
    fn custom(visible: bool, focus: bool) -> Self {
        Self {
            // Custom windows have no separate host toolbar to wait for.
            shell_ready: true,
            visibility: if !visible {
                InitialVisibility::Hidden
            } else if focus {
                InitialVisibility::Focus
            } else {
                InitialVisibility::Show
            },
            ..Self::default()
        }
    }

    fn apply(&mut self, action: &str) -> bool {
        use InitialVisibility::*;
        match action {
            "focus" => self.visibility = Focus,
            "show" => {
                if self.visibility != Focus {
                    self.visibility = Show;
                }
            }
            "hide" => self.visibility = Hidden,
            "minimize" => self.visibility = Minimized,
            "maximize" | "restore" => {
                self.maximized = action == "maximize";
                if self.visibility == Minimized {
                    self.visibility = Show;
                }
            }
            _ => return false,
        }
        true
    }
}

impl WindowState {
    pub(super) fn prepare_custom(&self, label: &str, visible: bool, focus: bool) {
        self.pending
            .lock()
            .unwrap()
            .insert(label.into(), PendingWindow::custom(visible, focus));
    }

    // Called under transition, including for a parent's immediate focus after create.
    pub(super) fn defer_action(&self, label: &str, action: &str) -> bool {
        self.pending
            .lock()
            .unwrap()
            .get_mut(label)
            .is_some_and(|pending| pending.apply(action))
    }

    pub fn blocked(&self, window: &str) -> bool {
        self.reasons
            .lock()
            .unwrap()
            .get(window)
            .is_some_and(|reasons| !reasons.is_empty())
    }

    pub fn dialog_open(&self, window: &str) -> bool {
        self.reasons
            .lock()
            .unwrap()
            .get(window)
            .is_some_and(|reasons| reasons.contains_key("dialog"))
    }

    pub fn set(&self, window: &str, reason: &str, enabled: bool) {
        let mut windows = self.reasons.lock().unwrap();
        if enabled {
            windows
                .entry(window.into())
                .or_default()
                .insert(reason.into(), 1);
        } else if let Some(reasons) = windows.get_mut(window) {
            reasons.remove(reason);
            if reasons.is_empty() {
                windows.remove(window);
            }
        }
    }
}

pub struct WindowHold {
    app: AppHandle,
    window: String,
    reason: String,
}

pub fn hold(app: &AppHandle, window: &str, reason: &str) -> WindowHold {
    *app.state::<AppState>()
        .window_state
        .reasons
        .lock()
        .unwrap()
        .entry(window.into())
        .or_default()
        .entry(reason.into())
        .or_default() += 1;
    WindowHold {
        app: app.clone(),
        window: window.into(),
        reason: reason.into(),
    }
}

impl Drop for WindowHold {
    fn drop(&mut self) {
        let state = self.app.state::<AppState>();
        let mut windows = state.window_state.reasons.lock().unwrap();
        if let Some(reasons) = windows.get_mut(&self.window) {
            if let Some(count) = reasons.get_mut(&self.reason) {
                *count -= 1;
                if *count == 0 {
                    reasons.remove(&self.reason);
                }
            }
            if reasons.is_empty() {
                windows.remove(&self.window);
            }
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub session: PluginSession,
    pub instruction_label: String,
    pub icon: Option<std::sync::Arc<str>>,
    pub runtime: runtime::PluginRuntimeState,
    pub sub_input: String,
    pub theme: String,
    pub theme_color: String,
    pub development: bool,
    pub accepts_files: bool,
    pub visible: bool,
    pub minimized: bool,
    pub pinned: bool,
    pub lifecycle: String,
    pub api_version: u32,
    pub sub_input_visible: bool,
    pub sub_input_placeholder: String,
    pub sub_input_forward_keys: Vec<SubInputShortcut>,
    pub toolbar_visible: bool,
    pub toolbar_title: String,
}

pub fn attached(app: &AppHandle) -> Option<String> {
    app.state::<AppState>()
        .active
        .lock()
        .unwrap()
        .iter()
        .find(|(_, active)| active.window_label == "main" && !active.instance.background)
        .map(|(token, _)| token.clone())
}

pub fn has_valid_page(app: &AppHandle, plugin: &str) -> bool {
    app.state::<AppState>()
        .active
        .lock()
        .unwrap()
        .values()
        .any(|active| active.plugin_id == plugin && !active.cancellation.is_cancelled())
}

pub fn window_for(app: &AppHandle, token: &str) -> Result<Window> {
    let label = app
        .state::<AppState>()
        .active
        .lock()
        .unwrap()
        .get(token)
        .map(|active| active.window_label.clone())
        .ok_or("插件页面已关闭")?;
    app.get_window(&label)
        .ok_or_else(|| "插件所属窗口已关闭".into())
}

pub fn dialog_owner(app: &AppHandle, token: &str) -> Result<(Window, WindowHold)> {
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    let window = window_for(app, token)?;
    let guard = hold(app, window.label(), "dialog");
    Ok((window, guard))
}

pub fn changed(app: &AppHandle) {
    let shells: Vec<_> = app
        .state::<AppState>()
        .active
        .lock()
        .unwrap()
        .values()
        .filter(|active| active.shell_label != "main")
        .map(|active| active.shell_label.clone())
        .collect();
    let _ = app.emit_to("main", "sessions-changed", ());
    for shell in shells {
        let _ = app.emit_to(shell, "session-changed", ());
    }
}

pub fn visibility(app: &AppHandle, label: &str, visible: bool) {
    super::visibility_for_window(app, label, visible);
}

pub fn refresh_visibility(app: &AppHandle, label: &str) {
    let visible = app.get_window(label).is_some_and(|window| {
        window.is_visible().unwrap_or(false) && !window.is_minimized().unwrap_or(false)
    });
    #[cfg(windows)]
    if label == "main" {
        super::memory::visibility(app, visible);
        if let Some(window) = app.get_window(label) {
            super::visibility::sync(&window);
        }
    }
    let differs = app
        .state::<AppState>()
        .active
        .lock()
        .unwrap()
        .values()
        .any(|active| {
            active.window_label == label
                && active.visible != (visible && !active.reviewing && !active.instance.background)
        });
    visibility(app, label, visible);
    if differs {
        changed(app);
    }
}

pub fn layout(app: &AppHandle, label: &str) -> Result<()> {
    let Some(window) = app.get_window(label) else {
        return Ok(());
    };
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let size: LogicalSize<f64> = window
        .inner_size()
        .map_err(|e| e.to_string())?
        .to_logical(scale);
    let pages: Vec<_> = app
        .state::<AppState>()
        .active
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, active)| active.window_label == label && !active.instance.background)
        .map(|(token, active)| {
            let loading_height = (label == "main"
                && active.health.snapshot(token, active).state == runtime::RuntimeStatus::Loading)
                .then_some(active.instance.main_height);
            (
                token.clone(),
                active.instance.content_inset(label),
                loading_height,
            )
        })
        .collect();
    for (token, inset, loading_height) in pages {
        if let Some(view) = app.get_webview(&token) {
            let size = if let Some(height) = loading_height {
                super::main_size(&window, height)?
            } else {
                size
            };
            let position = LogicalPosition::new(0.0, inset).to_physical::<i32>(scale);
            let size = LogicalSize::new(size.width, (size.height - inset).max(1.0))
                .to_physical::<u32>(scale);
            if view.position().map_err(|e| e.to_string())? != position
                || view.size().map_err(|e| e.to_string())? != size
            {
                view.set_bounds(tauri::Rect {
                    position: position.into(),
                    size: size.into(),
                })
                .map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}

pub fn close(app: &AppHandle, token: &str, notify: bool) -> Result<()> {
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    close_locked(app, token, notify, true)
}

pub(super) fn leave_locked(app: &AppHandle, token: &str, notify: bool) -> Result<()> {
    let state = app.state::<AppState>();
    let active = state
        .active
        .lock()
        .unwrap()
        .get(token)
        .cloned()
        .ok_or("插件页面已关闭")?;
    if active.instance.api_version == 1 || active.cancellation.is_cancelled() {
        return close_locked(app, token, notify, true);
    }
    if active.instance.background {
        return Ok(());
    }
    if active.window_label != "main" {
        return hide_locked(app, token);
    }
    let terminate = state
        .store
        .lock()
        .unwrap()
        .plugin_runtime_settings(&active.plugin_id)?
        .terminate_on_exit;
    if terminate {
        close_locked(app, token, notify, true)?;
        return Ok(());
    }
    if let Some(current) = state.active.lock().unwrap().get_mut(token) {
        current.instance.background = true;
        current.instance.idle_since = std::time::Instant::now();
        current.visible = false;
        current.reviewing = false;
    }
    state.window_state.set("main", "review", false);
    if let Some(page) = app.get_webview(token) {
        page.eval("window.__bbarExit?.({reason:'background'});window.__bbarWindowType?.('background');window.__bbarVisibility?.(false)").map_err(|e| e.to_string())?;
        page.hide().map_err(|e| e.to_string())?;
    }
    if notify {
        let _ = app.emit_to("main", "plugin-backgrounded", json!({"token":token}));
    }
    changed(app);
    Ok(())
}

pub(super) fn activate_locked(app: &AppHandle, token: &str) -> Result<()> {
    if let Some(previous) = attached(app)
        && previous != token
    {
        leave_locked(app, &previous, true)?;
    }
    let state = app.state::<AppState>();
    let visible = app
        .get_window("main")
        .is_some_and(|window| window.is_visible().unwrap_or(false));
    {
        let mut pages = state.active.lock().unwrap();
        let active = pages.get_mut(token).ok_or("插件页面已关闭")?;
        active.instance.background = false;
        active.instance.idle_since = std::time::Instant::now();
        active.visible = visible;
    }
    if let Some(page) = app.get_webview(token) {
        page.eval(format!(
            "window.__bbarWindowType?.('main');window.__bbarVisibility?.({visible})"
        ))
        .map_err(|e| e.to_string())?;
    }
    show_ready_locked(app, token)
}

pub fn show_ready(app: &AppHandle, token: &str) -> Result<()> {
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    show_ready_locked(app, token)
}

fn show_ready_locked(app: &AppHandle, token: &str) -> Result<()> {
    let (label, height, plugin_id) = {
        let state = app.state::<AppState>();
        let pages = state.active.lock().unwrap();
        let active = pages.get(token).ok_or("插件页面已关闭")?;
        if active.health.state != runtime::RuntimeStatus::Ready
            || !active.instance.initialized
            || active.preparing
            || active.reviewing
            || active.instance.background
        {
            drop(pages);
            return present_attached_shell_locked(app, token);
        }
        (
            active.window_label.clone(),
            active.instance.main_height,
            active.plugin_id.clone(),
        )
    };
    if label == "main" {
        let auto_detach = app
            .state::<AppState>()
            .store
            .lock()
            .unwrap()
            .plugin_runtime_settings(&plugin_id)?
            .auto_detach;
        if auto_detach {
            match detach_locked(app, token) {
                Ok(_) => {
                    if let Some(page) = app.get_webview(token) {
                        page.show().map_err(|e| e.to_string())?;
                    }
                    return Ok(());
                }
                Err(error) => {
                    let _ = app
                        .state::<AppState>()
                        .store
                        .lock()
                        .unwrap()
                        .append_plugin_log(
                            &plugin_id,
                            "warn",
                            "host",
                            &format!("自动分离失败，保留主窗口页面：{error}"),
                        );
                }
            }
        }
        super::resize(app, height)?;
    } else if state_pending(app, &label) {
        return present_pending_locked(app, &label);
    } else {
        layout(app, &label)?;
    }
    if let Some(page) = app.get_webview(token) {
        page.show().map_err(|e| e.to_string())?;
    }
    Ok(())
}

// Keep loading feedback in the toolbar; only ready content or an actionable failure
// needs the full main window. Background/reviewed pages must not resize another view.
pub(super) fn present_attached_shell_locked(app: &AppHandle, token: &str) -> Result<()> {
    let presentation = {
        let state = app.state::<AppState>();
        let pages = state.active.lock().unwrap();
        pages
            .get(token)
            .filter(|active| {
                active.window_label == "main" && !active.instance.background && !active.reviewing
            })
            .map(|active| {
                (
                    active.health.snapshot(token, active).state,
                    active.instance.main_height,
                )
            })
    };
    match presentation {
        Some((runtime::RuntimeStatus::Loading, _)) => super::resize_loading(app),
        Some((runtime::RuntimeStatus::Failed, height)) => super::resize(app, height.max(420.0)),
        Some((runtime::RuntimeStatus::Ready, height)) => super::resize(app, height),
        None => Ok(()),
    }
}

#[tauri::command]
pub async fn plugin_window_ready(app: AppHandle, webview: Webview) -> Result<()> {
    if !webview.label().starts_with("shell-") || !webview.window().label().starts_with("detached-")
    {
        return Err("仅独立插件操作栏可完成窗口呈现".into());
    }
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    let label = webview.window().label().to_string();
    if let Some(pending) = state.window_state.pending.lock().unwrap().get_mut(&label) {
        pending.shell_ready = true;
    }
    present_pending_locked(&app, &label)
}

fn present_pending_locked(app: &AppHandle, label: &str) -> Result<()> {
    let state = app.state::<AppState>();
    if !state
        .window_state
        .pending
        .lock()
        .unwrap()
        .get(label)
        .is_some_and(|pending| pending.shell_ready)
    {
        return Ok(());
    }
    let active = state
        .active
        .lock()
        .unwrap()
        .iter()
        .find(|(_, active)| active.window_label == label)
        .map(|(token, active)| (token.clone(), active.clone()));
    let Some((token, active)) = active else {
        return Ok(());
    };
    let failed = active.health.state == runtime::RuntimeStatus::Failed;
    // Only a detached shell has a host error page. A failed custom child has no content.
    if failed && active.instance.parent_token.is_some() {
        return Ok(());
    }
    if !failed
        && (active.health.state != runtime::RuntimeStatus::Ready
            || !active.instance.initialized
            || active.preparing
            || active.reviewing)
    {
        return Ok(());
    }
    let window = app.get_window(label).ok_or("插件窗口已关闭")?;
    layout(app, label)?;
    if !failed {
        let page = app.get_webview(&token).ok_or("插件页面已关闭")?;
        page.show().map_err(|e| e.to_string())?;
        #[cfg(windows)]
        if window.is_fullscreen().map_err(|e| e.to_string())? && wait_for_first_paint(&page, label)
        {
            return Ok(());
        }
    }
    reveal_locked(&window, &token)
}

// WebView2 can paint with its controller visible inside a hidden HWND. Initialization
// can finish well before Chromium composites the first full-screen frame.
#[cfg(windows)]
fn wait_for_first_paint(page: &Webview, label: &str) -> bool {
    let app = page.app_handle().clone();
    let token = page.label().to_string();
    {
        let state = app.state::<AppState>();
        let mut windows = state.window_state.pending.lock().unwrap();
        let Some(pending) = windows.get_mut(label) else {
            return false;
        };
        // Even an initially hidden child may be focused by its parent on "ready".
        if pending.paint_token.as_ref() == Some(&token) {
            return true;
        }
        pending.paint_token = Some(token.clone());
    }
    if page.eval(include_str!("first_paint.js")).is_err() {
        return false;
    }
    // An empty document or a suspended renderer may never report a paint.
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if let Err(error) = first_paint(&app, &token) {
            crate::host_error!("显示全屏插件窗口失败：{error}");
        }
    });
    true
}

#[cfg(windows)]
pub fn first_paint(app: &AppHandle, token: &str) -> Result<()> {
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    // Both the page callback and timeout are scoped to the original session. A
    // late callback must never reveal a replacement page or re-show a hidden one.
    let label = state
        .active
        .lock()
        .unwrap()
        .get(token)
        .filter(|active| !active.cancellation.is_cancelled())
        .map(|active| active.window_label.clone());
    let Some(label) = label else { return Ok(()) };
    let waiting = state
        .window_state
        .pending
        .lock()
        .unwrap()
        .get(&label)
        .is_some_and(|pending| pending.paint_token.as_deref() == Some(token));
    if waiting && let Some(window) = app.get_window(&label) {
        reveal_locked(&window, token)?;
    }
    Ok(())
}

fn reveal_locked(window: &Window, token: &str) -> Result<()> {
    let app = window.app_handle();
    let label = window.label();
    let state = app.state::<AppState>();
    let Some(pending) = state.window_state.pending.lock().unwrap().remove(label) else {
        return Ok(());
    };
    if pending.visibility == InitialVisibility::Hidden {
        return Ok(());
    }
    if pending.maximized {
        window.maximize().map_err(|e| e.to_string())?;
    }
    window.show().map_err(|e| e.to_string())?;
    match pending.visibility {
        InitialVisibility::Focus => {
            window.set_focus().map_err(|e| e.to_string())?;
            // Foreground activation alone doesn't give WebView2 keyboard focus.
            // A visible detached toolbar retains control of its own input focus.
            let focus_page = state
                .active
                .lock()
                .unwrap()
                .get(token)
                .is_some_and(|active| {
                    active.instance.parent_token.is_some()
                        || !active.instance.detached_toolbar_visible
                });
            if focus_page && let Some(page) = app.get_webview(token) {
                page.set_focus().map_err(|e| e.to_string())?;
            }
        }
        InitialVisibility::Minimized => window.minimize().map_err(|e| e.to_string())?,
        _ => {}
    }
    refresh_visibility(app, label);
    changed(app);
    Ok(())
}

fn state_pending(app: &AppHandle, label: &str) -> bool {
    app.state::<AppState>()
        .window_state
        .pending
        .lock()
        .unwrap()
        .contains_key(label)
}

pub fn present_failed(app: &AppHandle, token: &str) {
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    let label = state
        .active
        .lock()
        .unwrap()
        .get(token)
        .map(|active| active.window_label.clone());
    if let Some(label) = label {
        let _ = present_attached_shell_locked(app, token);
        let _ = present_pending_locked(app, &label);
    }
}

pub fn session(app: &AppHandle, token: &str) -> Result<PluginSession> {
    let state = app.state::<AppState>();
    let pages = state.active.lock().unwrap();
    let active = pages.get(token).ok_or("插件页面已关闭")?;
    Ok(PluginSession {
        id: active.plugin_id.clone(),
        token: token.into(),
        name: active.name.clone(),
        feature_title: active.feature_title.clone(),
        window_label: active.window_label.clone(),
    })
}

pub fn window_type(app: &AppHandle, token: &str) -> Result<&'static str> {
    let state = app.state::<AppState>();
    let pages = state.active.lock().unwrap();
    let active = pages.get(token).ok_or("插件页面已关闭")?;
    Ok(if active.instance.parent_token.is_some() {
        "custom"
    } else if active.instance.background {
        "background"
    } else if active.window_label == "main" {
        "main"
    } else {
        "detached"
    })
}

pub(super) fn close_locked(
    app: &AppHandle,
    token: &str,
    notify: bool,
    destroy_window: bool,
) -> Result<()> {
    let state = app.state::<AppState>();
    let Some(active) = state.active.lock().unwrap().remove(token) else {
        return Ok(());
    };
    state.window_state.set(&active.window_label, token, false);
    crate::shortcut_recording::release(app, token);
    if active.system {
        crate::commands::clear_management_previews(&state);
        let transparency = state
            .store
            .lock()
            .unwrap()
            .settings
            .background_transparency();
        super::appearance::update_transparency(app, transparency);
    }
    let children: Vec<_> = state
        .active
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, page)| page.instance.parent_token.as_deref() == Some(token))
        .map(|(token, _)| token.clone())
        .collect();
    if destroy_window {
        for child in children {
            close_locked(app, &child, true, true)?;
        }
    }
    #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
    let observed_resources = crate::acceptance::resource_counts(&active);
    active.cancellation.cancel();
    state.network.close_session(token);
    state.media.close_session(token);
    state.notifications.close_session(token);
    state.directory_access.close_session(token);
    state.browsers.close_session(app, token);
    active.requests.clear();
    state.migrations.release(token);
    active.files.clear();
    let temporary = state.data_dir.join("plugin-temp");
    if let Err(error) = crate::plugins::remove_managed_directory(&temporary, &temporary.join(token))
    {
        let _ = state.store.lock().unwrap().append_plugin_log(
            &active.plugin_id,
            "warn",
            "host",
            &format!("临时目录清理失败：{error}"),
        );
    }
    if active.reviewing {
        state
            .window_state
            .set(&active.window_label, "review", false);
    }
    let mut failure = None;
    if let Some(view) = app.get_webview(token) {
        let _ = view.eval("window.__bbarExit?.({reason:'terminate'})");
        let _ = view.hide();
        if let Err(error) = view.close() {
            failure = Some(error.to_string());
        }
    }
    if !has_valid_page(app, &active.plugin_id) {
        let terminate = state
            .store
            .lock()
            .unwrap()
            .plugin_runtime_settings(&active.plugin_id)?
            .terminate_on_exit;
        if terminate {
            state.native.stop(&active.plugin_id);
        } else {
            state.native.close_page(&active.plugin_id);
        }
    }
    if active.window_label != "main" && destroy_window {
        state
            .window_state
            .reasons
            .lock()
            .unwrap()
            .remove(&active.window_label);
        if let Some(window) = app.get_window(&active.window_label)
            && let Err(error) = window.destroy()
        {
            failure = Some(error.to_string());
        }
    }
    if notify {
        let _ = app.emit_to(&active.shell_label, "plugin-closed", json!({"token":token}));
    }
    super::custom::emit_closed(app, &active.plugin_id, token);
    changed(app);
    #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
    crate::acceptance::observe_closed_session(token, &active, observed_resources)?;
    failure.map_or(Ok(()), Err)
}

pub fn close_plugin(app: &AppHandle, id: &str) -> Result<()> {
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    state.scheduler.stop_plugin(id);
    let tokens: Vec<_> = state
        .active
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, active)| active.plugin_id == id)
        .map(|(token, _)| token.clone())
        .collect();
    for token in tokens {
        close_locked(app, &token, true, true)?;
    }
    Ok(())
}

pub fn suspend_plugin(app: &AppHandle, id: &str) -> Result<Vec<ActivePlugin>> {
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    state.scheduler.stop_plugin(id);
    let pages: Vec<_> = state
        .active
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, active)| active.plugin_id == id)
        .map(|(token, active)| (token.clone(), active.clone()))
        .collect();
    for (token, _) in &pages {
        close_locked(app, token, true, false)?;
    }
    Ok(pages.into_iter().map(|(_, active)| active).collect())
}

pub fn reopen_plugin(
    app: &AppHandle,
    record: &PluginRecord,
    mut pages: Vec<ActivePlugin>,
    focus: bool,
) -> Result<Option<PluginSession>> {
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    let mut attached_session = None;
    let mut replacements = HashMap::new();
    // Parents must be reopened before child windows so every parent token stays valid.
    while !pages.is_empty() {
        let Some(index) = pages.iter().position(|active| {
            active
                .instance
                .parent_token
                .as_ref()
                .is_none_or(|parent| replacements.contains_key(parent))
        }) else {
            for active in pages {
                if active.window_label != "main"
                    && let Some(window) = app.get_window(&active.window_label)
                {
                    let _ = window.destroy();
                }
            }
            break;
        };
        let mut active = pages.remove(index);
        let previous_token = format!("plugin-{}", active.host);
        if let Some(parent) = &active.instance.parent_token {
            active.instance.parent_token = replacements.get(parent).cloned();
        }
        let Some(window) = app.get_window(&active.window_label) else {
            continue;
        };
        if active.window_label == "main" && !active.instance.background && attached(app).is_some() {
            continue;
        }
        let feature = record
            .features()
            .find(|feature| feature.code == active.feature_code);
        let Some(feature) = feature else {
            if active.window_label != "main" {
                let _ = window.destroy();
            }
            continue;
        };
        let mut page_record = record.clone();
        if active.instance.parent_token.is_some() {
            page_record.manifest.main = active.main.clone();
        }
        let session = match super::create_plugin_instance(
            app,
            &page_record,
            feature,
            (&active.query, &active.sub_input),
            focus && window.is_focused().unwrap_or(false),
            active.input.clone(),
            (&active.window_label, &active.shell_label),
            active.instance.clone(),
        ) {
            Ok(session) => session,
            Err(error) => failed_replacement(app, &page_record, feature, active.clone(), &error),
        };
        replacements.insert(previous_token, session.token.clone());
        if !active.instance.background && active.instance.parent_token.is_none() {
            let _ = app.emit_to(&active.shell_label, "plugin-replaced", &session);
        }
        if active.window_label == "main" && !active.instance.background {
            attached_session = Some(session);
        }
    }
    changed(app);
    Ok(attached_session)
}

fn failed_replacement(
    app: &AppHandle,
    record: &PluginRecord,
    feature: &Feature,
    mut active: ActivePlugin,
    error: &str,
) -> PluginSession {
    let state = app.state::<AppState>();
    let host = uuid::Uuid::new_v4().simple().to_string();
    let token = format!("plugin-{host}");
    active.host = host;
    active.name = record.manifest.name.clone();
    active.icon = crate::plugins::icon_data(record);
    active.feature_title = feature.title.clone();
    active.root = record.root.clone();
    active.main = record.manifest.main.clone();
    active.permissions = record.manifest.permissions.clone();
    active.development = record.source_type == "directory";
    active.preparing = false;
    active.migration_completed = false;
    active.reviewing = false;
    active.debugging = false;
    active.health = runtime::SessionHealth::failed("load", error);
    active.cancellation = tokio_util::sync::CancellationToken::new();
    active.cancellation.cancel();
    active.requests = std::sync::Arc::new(crate::sdk::Requests::default());
    active.files = std::sync::Arc::new(crate::plugin_input::Grants::default());
    active.http_slots = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
    active.input_revision = 0;
    let session = PluginSession {
        id: active.plugin_id.clone(),
        token: token.clone(),
        name: active.name.clone(),
        feature_title: active.feature_title.clone(),
        window_label: active.window_label.clone(),
    };
    let _ = state.store.lock().unwrap().append_plugin_log(
        &active.plugin_id,
        "error",
        "host",
        &format!("页面重开失败：{error}"),
    );
    state.active.lock().unwrap().insert(token.clone(), active);
    let _ = present_attached_shell_locked(app, &token);
    if !has_valid_page(app, &record.manifest.id) {
        state.native.stop(&record.manifest.id);
    }
    session
}

fn authorized(app: &AppHandle, caller: &Webview, token: Option<&str>) -> Result<String> {
    let state = app.state::<AppState>();
    let management = caller.label() == "main" || crate::system_plugins::authorized(caller);
    let sessions = state.active.lock().unwrap();
    if management {
        return match token {
            Some(token) => sessions.get_key_value(token),
            None => sessions
                .iter()
                .find(|(_, active)| active.window_label == "main" && !active.instance.background),
        }
        .map(|(token, _)| token.clone())
        .ok_or_else(|| "插件页面已关闭".into());
    }
    sessions
        .iter()
        .find(|(key, active)| {
            active.shell_label == caller.label() && token.is_none_or(|token| token == key.as_str())
        })
        .map(|(token, _)| token.clone())
        .ok_or_else(|| "此窗口无权操作该页面".into())
}

fn view(app: &AppHandle, token: &str) -> Result<SessionView> {
    let state = app.state::<AppState>();
    let active = state
        .lock_active()?
        .get(token)
        .cloned()
        .ok_or("插件页面已关闭")?;
    let window = app
        .get_window(&active.window_label)
        .ok_or("插件窗口已关闭")?;
    let (theme, theme_color) = {
        let store = state.store.lock().unwrap();
        (
            store.settings.theme.clone(),
            store.settings.theme_color.clone(),
        )
    };
    Ok(SessionView {
        instruction_label: active
            .instance
            .instruction
            .as_ref()
            .map(|instruction| instruction.label.trim())
            .filter(|label| !label.is_empty())
            .unwrap_or(&active.feature_title)
            .to_string(),
        toolbar_visible: active.instance.detached_toolbar_visible,
        toolbar_title: if active.instance.detached_title.is_empty() {
            active.name.clone()
        } else {
            active.instance.detached_title.clone()
        },
        session: PluginSession {
            id: active.plugin_id.clone(),
            token: token.into(),
            name: active.name.clone(),
            feature_title: active.feature_title.clone(),
            window_label: active.window_label.clone(),
        },
        runtime: active.health.snapshot(token, &active),
        icon: active.icon,
        sub_input: active.sub_input,
        theme,
        theme_color,
        development: active.development,
        accepts_files: active
            .permissions
            .iter()
            .any(|permission| permission == "files:binary"),
        visible: active.visible,
        minimized: window.is_minimized().unwrap_or(false),
        pinned: window.is_always_on_top().unwrap_or(false),
        lifecycle: if active.health.state == runtime::RuntimeStatus::Failed {
            "failed"
        } else if active.health.state == runtime::RuntimeStatus::Loading {
            "loading"
        } else if active.preparing || !active.instance.initialized {
            "initializing"
        } else if active.instance.parent_token.is_some() {
            "custom"
        } else if active.instance.background {
            "background"
        } else if active.window_label != "main" {
            "detached"
        } else {
            "foreground"
        }
        .into(),
        api_version: active.instance.api_version,
        sub_input_visible: active.instance.sub_input_visible,
        sub_input_placeholder: active.instance.sub_input_placeholder,
        sub_input_forward_keys: active.instance.sub_input_forward_keys,
    })
}

#[tauri::command(async)]
pub fn get_sessions(app: AppHandle, webview: Webview) -> Result<Vec<SessionView>> {
    if webview.label() != "main" && !crate::system_plugins::authorized(&webview) {
        return Err("仅主界面可查看所有页面".into());
    }
    let tokens: Vec<_> = app
        .state::<AppState>()
        .lock_active()?
        .keys()
        .cloned()
        .collect();
    let mut result: Vec<_> = tokens
        .iter()
        .filter_map(|token| view(&app, token).ok())
        .collect();
    result.sort_by(|a, b| {
        (&a.session.name, &a.session.token).cmp(&(&b.session.name, &b.session.token))
    });
    Ok(result)
}

#[tauri::command]
pub fn get_session(app: AppHandle, webview: Webview, token: Option<String>) -> Result<SessionView> {
    view(&app, &authorized(&app, &webview, token.as_deref())?)
}

#[tauri::command(async)]
pub fn get_session_diagnostics(
    app: AppHandle,
    webview: Webview,
    token: Option<String>,
) -> Result<serde_json::Value> {
    let token = authorized(&app, &webview, token.as_deref())?;
    let state = app.state::<AppState>();
    let id = state
        .lock_active()?
        .get(&token)
        .map(|active| active.plugin_id.clone())
        .ok_or("插件页面已关闭")?;
    let store = state.lock_store()?;
    let logs = store.plugin_logs(&id)?;
    let history: Vec<_> = store.plugin_history(&id)?.into_iter().map(|entry| json!({
        "version":entry.record.manifest.version,"reason":entry.reason,"createdAt":entry.created_at
    })).collect();
    Ok(json!({"logs":logs,"history":history}))
}

#[tauri::command]
pub async fn detach_session(
    app: AppHandle,
    webview: Webview,
    token: String,
) -> Result<PluginSession> {
    let token = authorized(&app, &webview, Some(&token))?;
    detach(&app, &token)
}

pub fn detach(app: &AppHandle, token: &str) -> Result<PluginSession> {
    let state = app.state::<AppState>();
    let _mutation = state.plugin_mutation.lock().unwrap();
    let _transition = state.window_state.transition.lock().unwrap();
    detach_locked(app, token)
}

pub(super) fn detach_locked(app: &AppHandle, token: &str) -> Result<PluginSession> {
    let state = app.state::<AppState>();
    let active = state
        .active
        .lock()
        .unwrap()
        .get(token)
        .cloned()
        .ok_or("插件页面已关闭")?;
    if active.window_label != "main" {
        return Err("此页面已经是独立窗口".into());
    }
    if active.health.state != runtime::RuntimeStatus::Ready
        || active.reviewing
        || active.preparing
        || !active.instance.initialized
        || active.instance.background
    {
        return Err("请等待页面加载或审核完成后再分离".into());
    }
    if active.debugging
        || state.window_state.dialog_open("main")
        || state.dialog_open.load(std::sync::atomic::Ordering::SeqCst)
    {
        return Err("请先结束当前对话框或调试，再分离窗口".into());
    }
    let page = app.get_webview(token).ok_or("插件页面已关闭")?;
    if page.is_devtools_open() {
        return Err("请先关闭开发者工具，再分离窗口".into());
    }
    let source = app.get_window("main").ok_or("主窗口不存在")?;
    let suffix = token.strip_prefix("plugin-").ok_or("页面标识无效")?;
    let window_label = format!("detached-{suffix}");
    let shell_label = format!("shell-{suffix}");
    #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
    let window_label = if crate::acceptance::take_window_fault("window-create", token)? {
        "main".to_string()
    } else {
        window_label
    };
    #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
    let shell_label = if crate::acceptance::take_window_fault("shell-create", token)? {
        "main".to_string()
    } else {
        shell_label
    };
    let size = super::main_size(&source, active.instance.main_height)?;
    let icon_name = state
        .store
        .lock()
        .unwrap()
        .plugins()?
        .iter()
        .find(|record| record.manifest.id == active.plugin_id)
        .cloned()
        .and_then(|record| record.manifest.icon);
    let destination = create_detached_window(
        app,
        &window_label,
        &shell_label,
        &active.plugin_id,
        &active.root,
        icon_name.as_deref(),
        &format!("{} · {}", active.name, active.feature_title),
        size,
    )?;
    #[cfg(all(windows, debug_assertions, feature = "acceptance-tests"))]
    if crate::acceptance::take_window_fault("reparent", token)? {
        crate::acceptance::prepare_reparent_failure(&page, &destination)?;
    }
    if let Err(error) = page.reparent(&destination) {
        *page.window_ref() = source;
        let _ = destination.destroy();
        return Err(format!("页面迁移失败，未重新加载页面：{error}"));
    }
    {
        let mut sessions = state.active.lock().unwrap();
        let current = sessions.get_mut(token).ok_or("插件页面已关闭")?;
        current.window_label = window_label.clone();
        current.shell_label = shell_label;
    }
    // Ownership has moved. Keep the detached shell manageable even if layout or focus fails.
    let mut failures = Vec::new();
    for result in [
        page.eval("window.__BBAR_DETACHED__ = true;window.__bbarWindowType?.('detached');window.__bbarDetach?.()")
            .map_err(|e| e.to_string()),
        layout(app, &window_label),
        present_pending_locked(app, &window_label),
    ] {
        if let Err(error) = result { failures.push(error); }
    }
    let _ = app.emit_to("main", "plugin-detached", json!({"token":token}));
    if let Err(error) = super::hide(app) {
        failures.push(error);
    }
    refresh_visibility(app, &window_label);
    changed(app);
    if !failures.is_empty() {
        let message = format!(
            "页面已分离，窗口显示需要重试；可从运行中页面定位：{}",
            failures.join("；")
        );
        let _ = state.store.lock().unwrap().append_plugin_log(
            &active.plugin_id,
            "warn",
            "host",
            &message,
        );
        let _ = app.emit_to("main", "input-error", &message);
        let _ = app.emit_to(format!("shell-{suffix}"), "input-error", &message);
    }
    Ok(view(app, token)?.session)
}

#[allow(clippy::too_many_arguments)] // Tauri IPC / window lifecycle arguments are kept explicit.
pub(super) fn create_detached_window(
    app: &AppHandle,
    window_label: &str,
    shell_label: &str,
    plugin_id: &str,
    root: &std::path::Path,
    icon: Option<&str>,
    title: &str,
    size: LogicalSize<f64>,
) -> Result<Window> {
    let state = app.state::<AppState>();
    let destination = Window::builder(app, window_label)
        .icon(super::identity::icon(root, icon))
        .map_err(|e| e.to_string())?
        .title(title)
        .inner_size(size.width, size.height.max(360.0))
        .min_inner_size(480.0, 260.0)
        .transparent(true)
        .background_color(tauri::window::Color(0, 0, 0, 0))
        .visible(false)
        .resizable(true)
        .decorations(false)
        // DWM appearance owns the shadow; Tao's undecorated shadow adds a white frame.
        .shadow(false)
        .center()
        .build()
        .map_err(|e| e.to_string())?;
    #[cfg(not(windows))]
    let _ = plugin_id;
    #[cfg(windows)]
    if let Err(error) = super::taskbar::assign(&destination, &app.config().identifier, plugin_id) {
        let _ = destination.destroy();
        return Err(format!("独立窗口图标初始化失败，原页面保留：{error}"));
    }
    let theme = state.store.lock().unwrap().settings.theme.clone();
    if let Err(error) = super::appearance::prepare(&destination, &theme) {
        let _ = destination.destroy();
        return Err(format!("独立窗口外观初始化失败，原页面保留：{error}"));
    }
    state
        .window_state
        .pending
        .lock()
        .unwrap()
        .insert(window_label.into(), PendingWindow::default());
    let shell = destination
        .add_child(
            WebviewBuilder::new(
                shell_label,
                WebviewUrl::App("index.html?window=plugin".into()),
            )
            .transparent(true)
            .auto_resize(),
            LogicalPosition::new(0.0, 0.0),
            LogicalSize::new(size.width, size.height.max(360.0)),
        )
        .map_err(|error| error.to_string())
        .and_then(|webview| crate::wake::attach_keyboard(&webview));
    if let Err(error) = shell {
        let _ = destination.destroy();
        return Err(format!("独立窗口创建失败，原页面保留：{error}"));
    }
    Ok(destination)
}

pub fn set_input(app: &AppHandle, token: &str, value: &str) -> Result<()> {
    set_input_from(app, token, value, None)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct InputConfiguration {
    visible: Option<bool>,
    placeholder: Option<String>,
    focus: Option<bool>,
    title: Option<String>,
    toolbar_visible: Option<bool>,
    forward_keys: Option<Vec<SubInputShortcut>>,
}

pub fn configure_input(app: &AppHandle, token: &str, value: &serde_json::Value) -> Result<()> {
    let options: InputConfiguration =
        serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
    if options
        .placeholder
        .as_ref()
        .is_some_and(|value| value.chars().count() > 200)
    {
        return Err("子输入占位文字不能超过 200 字".into());
    }
    if options
        .title
        .as_ref()
        .is_some_and(|title| title.chars().count() > 200)
    {
        return Err("独立窗口标题不能超过 200 字".into());
    }
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    let (layout_label, input_available) = {
        let mut sessions = state.active.lock().unwrap();
        let active = sessions.get_mut(token).ok_or("插件页面已关闭")?;
        if active.instance.parent_token.is_some() {
            return Err("自定义窗口没有宿主子输入框".into());
        }
        if options.focus == Some(true)
            && (!options.visible.unwrap_or(active.instance.sub_input_visible)
                || active.instance.background
                || active.window_label != "main"
                    && !options
                        .toolbar_visible
                        .unwrap_or(active.instance.detached_toolbar_visible))
        {
            return Err("当前页面没有可操作的子输入框".into());
        }
        let previous_inset = active.instance.content_inset(&active.window_label);
        if let Some(visible) = options.visible {
            active.instance.sub_input_visible = visible;
        }
        if let Some(placeholder) = options.placeholder {
            active.instance.sub_input_placeholder = placeholder;
        }
        if let Some(keys) = options.forward_keys {
            active.instance.sub_input_forward_keys = keys;
        }
        if let Some(title) = options.title {
            active.instance.detached_title = title.trim().to_string();
        }
        if let Some(visible) = options.toolbar_visible {
            active.instance.detached_toolbar_visible = visible;
        }
        (
            (previous_inset != active.instance.content_inset(&active.window_label))
                .then(|| active.window_label.clone()),
            active.instance.sub_input_visible
                && !active.instance.background
                && (active.window_label == "main" || active.instance.detached_toolbar_visible),
        )
    };
    if let Some(label) = layout_label {
        layout(app, &label)?;
    }
    changed(app);
    if input_available && let Some(focus) = options.focus {
        input_action(app, token, if focus { "focus" } else { "blur" })?;
    }
    Ok(())
}

pub fn input_action(app: &AppHandle, token: &str, action: &str) -> Result<()> {
    if !["focus", "blur", "select"].contains(&action) {
        return Err("不支持的子输入操作".into());
    }
    let state = app.state::<AppState>();
    let shell_label = {
        let pages = state.active.lock().unwrap();
        let active = pages.get(token).ok_or("插件页面已关闭")?;
        if active.instance.parent_token.is_some()
            || active.instance.background
            || !active.instance.sub_input_visible
            || active.window_label != "main" && !active.instance.detached_toolbar_visible
        {
            return Err("当前页面没有可操作的子输入框".into());
        }
        active.shell_label.clone()
    };
    if action != "blur" {
        // DOM focus alone does not move keyboard focus out of the plugin WebView.
        app.get_webview(&shell_label)
            .ok_or("子输入窗口已关闭")?
            .set_focus()
            .map_err(|e| e.to_string())?;
    }
    app.emit_to(
        &shell_label,
        "plugin-input-action",
        json!({"token":token,"action":action}),
    )
    .map_err(|e| e.to_string())
}

fn set_input_from(app: &AppHandle, token: &str, value: &str, source: Option<&str>) -> Result<()> {
    let shell = {
        let state = app.state::<AppState>();
        let mut sessions = state.active.lock().unwrap();
        let active = sessions.get_mut(token).ok_or("插件页面已关闭")?;
        if active.cancellation.is_cancelled() {
            return Err("插件页面已关闭".into());
        }
        if active.sub_input == value {
            return Ok(());
        }
        active.sub_input = value.into();
        active.shell_label.clone()
    };
    if let Some(page) = app.get_webview(token) {
        page.eval(format!("window.__bbarInput?.({})", json!(value)))
            .map_err(|e| e.to_string())?;
    }
    app.emit_to(
        shell,
        "plugin-input",
        json!({"token":token,"value":value,"source":source}),
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn set_session_input(
    app: AppHandle,
    webview: Webview,
    token: Option<String>,
    value: String,
) -> Result<()> {
    let token = authorized(&app, &webview, token.as_deref())?;
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    set_input_from(&app, &token, &value, Some(webview.label()))
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubInputKey {
    key: String,
    ctrl_key: bool,
    shift_key: bool,
    alt_key: bool,
    meta_key: bool,
}

impl SubInputKey {
    fn shortcut(&self) -> Option<SubInputShortcut> {
        if self.alt_key || self.meta_key {
            return None;
        }
        use SubInputShortcut::*;
        Some(match (self.ctrl_key, self.shift_key, self.key.as_str()) {
            (true, false, key) if key.eq_ignore_ascii_case("c") => Copy,
            (false, true, "F10") => ShiftF10,
            (false, true, "Tab") => ShiftTab,
            (false, true, "ArrowUp") => ShiftArrowUp,
            (false, true, "ArrowDown") => ShiftArrowDown,
            (false, true, "PageUp") => ShiftPageUp,
            (false, true, "PageDown") => ShiftPageDown,
            (false, false, "ArrowUp") => ArrowUp,
            (false, false, "ArrowDown") => ArrowDown,
            (false, false, "ArrowRight") => ArrowRight,
            (false, false, "PageUp") => PageUp,
            (false, false, "PageDown") => PageDown,
            (false, false, "Enter") => Enter,
            (false, false, "ContextMenu") => ContextMenu,
            (false, false, "F5") => F5,
            (false, false, "Tab") => Tab,
            _ => return None,
        })
    }
}

#[tauri::command]
pub async fn forward_sub_input_key(
    app: AppHandle,
    webview: Webview,
    token: Option<String>,
    value: String,
    event: SubInputKey,
) -> Result<()> {
    let token = authorized(&app, &webview, token.as_deref())?;
    let shortcut = event.shortcut().ok_or("不支持的子输入按键")?;
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    {
        let pages = state.active.lock().unwrap();
        let active = pages.get(&token).ok_or("插件页面已关闭")?;
        if active.shell_label != webview.label()
            || !active.visible
            || active.instance.background
            || !active.instance.sub_input_visible
            || active.window_label != "main" && !active.instance.detached_toolbar_visible
            || active.health.state != runtime::RuntimeStatus::Ready
        {
            return Err("当前窗口没有可接收按键的插件页面".into());
        }
        if !active.instance.sub_input_forward_keys.contains(&shortcut) {
            return Err("当前插件未接管此子输入按键".into());
        }
    }
    // Flush the current text before the key event, in the same IPC transaction.
    set_input_from(&app, &token, &value, Some(webview.label()))?;
    app.get_webview(&token)
        .ok_or("插件页面已关闭")?
        .eval(format!(
            "(()=>{{const detail={};document.dispatchEvent(new CustomEvent('bbar-sub-input-key',{{detail}}));document.dispatchEvent(new CustomEvent('btools-sub-input-key',{{detail}}));}})()",
            json!(event)
        ))
        .map_err(|e| e.to_string())
}

pub fn focus(app: &AppHandle, token: &str) -> Result<()> {
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    if window_for(app, token)?.label() == "main" {
        activate_locked(app, token)?;
        let current = session(app, token)?;
        app.emit_to("main", "plugin-focused", &current)
            .map_err(|e| e.to_string())?;
    }
    focus_existing(app, token)
}

pub(super) fn focus_existing(app: &AppHandle, token: &str) -> Result<()> {
    let reviewing = app
        .state::<AppState>()
        .active
        .lock()
        .unwrap()
        .get(token)
        .is_some_and(|active| active.reviewing);
    if reviewing {
        review_locked(app, token, false)?;
    }
    let window = window_for(app, token)?;
    if app
        .state::<AppState>()
        .window_state
        .defer_action(window.label(), "focus")
    {
        return Ok(());
    }
    if window.label() == "main" {
        super::show(app)?;
    } else {
        window.show().map_err(|e| e.to_string())?;
        window.unminimize().map_err(|e| e.to_string())?;
        window.set_focus().map_err(|e| e.to_string())?;
        visibility(app, window.label(), true);
    }
    if let Some(page) = app.get_webview(token) {
        page.set_focus().map_err(|e| e.to_string())?;
    }
    changed(app);
    Ok(())
}

pub fn hide(app: &AppHandle, token: &str) -> Result<()> {
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    hide_locked(app, token)
}

fn hide_locked(app: &AppHandle, token: &str) -> Result<()> {
    let window = window_for(app, token)?;
    if window.label() == "main" {
        super::hide(app)
    } else if app
        .state::<AppState>()
        .window_state
        .defer_action(window.label(), "minimize")
    {
        Ok(())
    } else {
        window.minimize().map_err(|e| e.to_string())?;
        visibility(app, window.label(), false);
        changed(app);
        Ok(())
    }
}

pub fn back(app: &AppHandle, token: &str) -> Result<()> {
    {
        let state = app.state::<AppState>();
        let _transition = state.window_state.transition.lock().unwrap();
        leave_locked(app, token, true)?;
    }
    super::show(app)
}

pub fn set_height(app: &AppHandle, token: &str, height: f64) -> Result<()> {
    if !height.is_finite() {
        return Err("窗口高度无效".into());
    }
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    if let Some(active) = state.active.lock().unwrap().get_mut(token) {
        active.instance.main_height = height.clamp(200.0, 800.0);
    }
    let window = window_for(app, token)?;
    if window.label() == "main" {
        let resize = {
            let pages = state.active.lock().unwrap();
            let active = pages.get(token).ok_or("插件页面已关闭")?;
            active.instance.initialized
                && active.health.state == runtime::RuntimeStatus::Ready
                && !active.instance.background
                && !active.preparing
                && !active.reviewing
        };
        if resize {
            return super::resize(app, height);
        }
        // Prepare the hidden page at its final size without resizing the launcher.
        if let Some(page) = app.get_webview(token) {
            let size = super::main_size(&window, height)?;
            page.set_size(LogicalSize::new(size.width, (size.height - 64.0).max(1.0)))
                .map_err(|e| e.to_string())?;
        }
        return Ok(());
    }
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let mut size: LogicalSize<f64> = window
        .inner_size()
        .map_err(|e| e.to_string())?
        .to_logical(scale);
    let max = window
        .current_monitor()
        .map_err(|e| e.to_string())?
        .map(|monitor| monitor.work_area().size.height as f64 / monitor.scale_factor() - 48.0)
        .unwrap_or(1000.0);
    size.height = height.clamp(200.0, max.max(200.0));
    window.set_size(size).map_err(|e| e.to_string())?;
    layout(app, window.label())
}

pub fn reload(app: &AppHandle, token: &str) -> Result<PluginSession> {
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    let active = state
        .active
        .lock()
        .unwrap()
        .get(token)
        .cloned()
        .ok_or("插件页面已关闭")?;
    let mut record = state
        .store
        .lock()
        .unwrap()
        .plugins()?
        .iter()
        .find(|record| record.manifest.id == active.plugin_id && record.runnable())
        .cloned()
        .ok_or("插件已停用、不可兼容或已卸载")?;
    if active.instance.parent_token.is_some() {
        record.manifest.main = active.main.clone();
    }
    let feature = record
        .features()
        .find(|feature| feature.code == active.feature_code)
        .ok_or("当前功能已移除，请重新打开插件")?;
    let children: Vec<_> = state
        .active
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, child)| child.instance.parent_token.as_deref() == Some(token))
        .map(|(token, _)| token.clone())
        .collect();
    for child in children {
        close_locked(app, &child, true, true)?;
    }
    close_locked(app, token, false, false)?;
    let session = match super::create_plugin_instance(
        app,
        &record,
        feature,
        (&active.query, &active.sub_input),
        !active.instance.background,
        active.input.clone(),
        (&active.window_label, &active.shell_label),
        active.instance.clone(),
    ) {
        Ok(session) => session,
        Err(error) => failed_replacement(app, &record, feature, active.clone(), &error),
    };
    if !active.instance.background && active.instance.parent_token.is_none() {
        app.emit_to(&active.shell_label, "plugin-replaced", &session)
            .map_err(|e| e.to_string())?;
    }
    changed(app);
    Ok(session)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionAction {
    Close,
    ClosePlugin,
    Focus,
    Reload,
    Pin,
    Minimize,
    Maximize,
    Back,
    Debug,
    Review,
    Resume,
}

#[tauri::command]
pub async fn session_action(
    app: AppHandle,
    webview: Webview,
    token: Option<String>,
    action: SessionAction,
) -> Result<Option<PluginSession>> {
    let token = authorized(&app, &webview, token.as_deref())?;
    if crate::system_plugins::authorized(&webview)
        && token == webview.label()
        && !matches!(action, SessionAction::Focus)
    {
        return Err("请使用窗口返回或关闭按钮退出设置".into());
    }
    let state = app.state::<AppState>();
    let _mutation = state.plugin_mutation.lock().unwrap();
    match action {
        SessionAction::Review | SessionAction::Resume => {
            if webview.label() != "main" {
                return Err("仅主界面可临时隐藏附着页以审核插件".into());
            }
            review(&app, &token, matches!(action, SessionAction::Review))?;
        }
        SessionAction::Close => close(&app, &token, true)?,
        SessionAction::ClosePlugin => {
            let id = session(&app, &token)?.id;
            close_plugin(&app, &id)?;
            state.native.stop(&id);
        }
        SessionAction::Focus => focus(&app, &token)?,
        SessionAction::Reload => return reload(&app, &token).map(Some),
        SessionAction::Back => back(&app, &token)?,
        SessionAction::Minimize => hide(&app, &token)?,
        SessionAction::Pin => {
            let window = window_for(&app, &token)?;
            window
                .set_always_on_top(!window.is_always_on_top().map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            changed(&app);
        }
        SessionAction::Maximize => {
            let window = window_for(&app, &token)?;
            if window.label() == "main" {
                return Err("主面板不支持最大化".into());
            }
            if window.is_maximized().map_err(|e| e.to_string())? {
                window.unmaximize()
            } else {
                window.maximize()
            }
            .map_err(|e| e.to_string())?;
        }
        SessionAction::Debug => {
            let active = state
                .active
                .lock()
                .unwrap()
                .get(&token)
                .cloned()
                .ok_or("插件页面已关闭")?;
            if !active.development {
                return Err("开发者工具仅供开发目录插件使用".into());
            }
            let page = app.get_webview(&token).ok_or("插件页面已关闭")?;
            runtime::set_debugging(&app, &token, !active.debugging);
            if active.debugging {
                page.close_devtools();
            } else {
                page.open_devtools();
            }
        }
    }
    Ok(None)
}

fn review(app: &AppHandle, token: &str, enabled: bool) -> Result<()> {
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    review_locked(app, token, enabled)
}

fn review_locked(app: &AppHandle, token: &str, enabled: bool) -> Result<()> {
    let state = app.state::<AppState>();
    let ready = {
        let mut sessions = state.active.lock().unwrap();
        let active = sessions.get_mut(token).ok_or("插件页面已关闭")?;
        if active.window_label != "main" || active.instance.background {
            return Err("审核界面只能临时隐藏主面板的附着页".into());
        }
        if active.reviewing == enabled {
            return Ok(());
        }
        active.reviewing = enabled;
        active.health.state == runtime::RuntimeStatus::Ready
            && !active.preparing
            && active.instance.initialized
    };
    state.window_state.set("main", "review", enabled);
    if let Some(page) = app.get_webview(token) {
        let result = if enabled {
            page.hide()
        } else if ready {
            page.show()
        } else {
            Ok(())
        };
        if let Err(error) = result {
            if let Some(active) = state.active.lock().unwrap().get_mut(token) {
                active.reviewing = !enabled;
            }
            state.window_state.set("main", "review", !enabled);
            return Err(error.to_string());
        }
    }
    refresh_visibility(app, "main");
    if !enabled {
        present_attached_shell_locked(app, token)?;
    }
    if enabled && let Some(shell) = app.get_webview("main") {
        let _ = shell.set_focus();
    }
    changed(app);
    Ok(())
}

#[tauri::command]
pub fn set_window_hold(app: AppHandle, webview: Webview, enabled: bool) -> Result<()> {
    if webview.label() != "main" {
        return Err("仅主界面可以设置保持显示".into());
    }
    app.state::<AppState>()
        .window_state
        .set("main", "manual", enabled);
    Ok(())
}

pub fn on_window_event(window: &Window, event: &tauri::WindowEvent) {
    if super::browser::window_event(window, event) {
        return;
    }
    let app = window.app_handle();
    let label = window.label();
    super::custom::window_event(app, label, event);
    match event {
        tauri::WindowEvent::Destroyed => {
            app.state::<AppState>()
                .window_state
                .pending
                .lock()
                .unwrap()
                .remove(label);
        }
        tauri::WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            if label == "main" {
                let _ = super::hide(app);
            } else {
                let token = app
                    .state::<AppState>()
                    .active
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(_, active)| active.window_label == label)
                    .map(|(token, _)| token.clone());
                if let Some(token) = token {
                    let app = app.clone();
                    tauri::async_runtime::spawn_blocking(move || {
                        let state = app.state::<AppState>();
                        let _mutation = state.plugin_mutation.lock().unwrap();
                        let _ = close(&app, &token, true);
                    });
                }
            }
        }
        tauri::WindowEvent::Resized(_) | tauri::WindowEvent::ScaleFactorChanged { .. } => {
            let _ = layout(app, label);
            refresh_visibility(app, label);
        }
        #[cfg(not(windows))]
        tauri::WindowEvent::Focused(false) if label == "main" => hide_after_blur(app),
        _ => (),
    }
}

fn blur_blocked(state: &AppState) -> bool {
    state.window_state.blocked("main")
        || state.dialog_open.load(std::sync::atomic::Ordering::SeqCst)
        || !state.store.lock().unwrap().settings.hide_on_blur
}

#[cfg(not(windows))]
pub(super) fn hide_after_blur(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        // A WKWebView focus hand-off can briefly deactivate the launcher.
        tokio::time::sleep(Duration::from_millis(150)).await;
        let state = app.state::<AppState>();
        if blur_blocked(&state)
            || state
                .active
                .lock()
                .unwrap()
                .values()
                .any(|page| page.window_label == "main" && page.debugging)
        {
            return;
        }
        if let Some(window) = app.get_window("main")
            && window.is_visible().unwrap_or(false)
            && matches!(window.is_focused(), Ok(false))
        {
            let _ = super::hide(&app);
        }
    });
}

#[cfg(windows)]
pub(super) fn hide_after_blur(app: &AppHandle) {
    let app = app.clone();
    let epoch = super::focus::begin_blur();
    tauri::async_runtime::spawn(async move {
        let mut prompt = super::focus::PromptWait::default();
        // A top-level Windows deactivation is enough for the search panel.
        // Keep the grace period for plugin focus changes and native prompts.
        let mut defer = attached(&app).is_some();
        loop {
            if defer {
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
            if !super::focus::current_blur(epoch) {
                return;
            }
            let state = app.state::<AppState>();
            if blur_blocked(&state) {
                break;
            }
            let Some(window) = app
                .get_window("main")
                .filter(|w| w.is_visible().unwrap_or(false))
            else {
                return;
            };
            let active = state.active.lock().unwrap();
            if active
                .values()
                .any(|page| page.window_label == "main" && page.debugging)
            {
                break;
            }
            let session = active
                .iter()
                .find(|(_, page)| {
                    page.window_label == "main"
                        && !page.instance.background
                        && page.permissions.iter().any(|p| p == "native:run")
                })
                .map(|(token, _)| token.clone());
            drop(active);
            {
                let foreground = super::focus::outside_launcher(&window);
                // During WM_ACTIVATE the new foreground window may not be set yet.
                if !defer && foreground.is_none() {
                    defer = true;
                    continue;
                }
                match prompt.check(foreground, session, super::focus::firewall_prompt) {
                    super::focus::Blur::Keep => break,
                    super::focus::Blur::Wait => {
                        defer = true;
                        continue;
                    }
                    // Looking up the foreground window or a prompt may take
                    // long enough for the launcher to become active again.
                    super::focus::Blur::Hide if !super::focus::current_blur(epoch) => return,
                    super::focus::Blur::Hide => {}
                }
            }
            if super::hide(&app).is_ok() {
                return;
            }
            break;
        }
        // The launcher stays visible and inactive, so drop the temporary active
        // frame kept during the blur decision and show the normal inactive look.
        super::focus::release_active_frame(&app, epoch);
    });
}

pub fn drag_drop(app: &AppHandle, label: &str, event: &tauri::DragDropEvent) -> bool {
    let session = app
        .state::<AppState>()
        .active
        .lock()
        .unwrap()
        .iter()
        .find(|(token, active)| {
            !active.instance.background
                && (token.as_str() == label
                    || active.shell_label == label
                    || active.window_label == label)
        })
        .map(|(token, active)| (token.clone(), active.window_label.clone()));
    let window_label = session
        .as_ref()
        .map(|(_, label)| label.as_str())
        .unwrap_or("main");
    match event {
        tauri::DragDropEvent::Enter { .. } | tauri::DragDropEvent::Over { .. } => app
            .state::<AppState>()
            .window_state
            .set(window_label, "drag", true),
        tauri::DragDropEvent::Leave | tauri::DragDropEvent::Drop { .. } => app
            .state::<AppState>()
            .window_state
            .set(window_label, "drag", false),
        _ => (),
    }
    let Some((token, _)) = session else {
        return false;
    };
    if let tauri::DragDropEvent::Drop { paths, .. } = event {
        capture_paths(app, &token, paths.clone());
    }
    true
}

fn capture_paths(app: &AppHandle, token: &str, paths: Vec<PathBuf>) {
    let revision = match begin_selection(app, token) {
        Ok(revision) => revision,
        Err(error) => {
            input_error(app, token, error);
            return;
        }
    };
    let app = app.clone();
    let token = token.to_string();
    tauri::async_runtime::spawn_blocking(move || {
        let result = plugin_input::Selection::from_paths(paths)
            .map_err(|error| error.message)
            .and_then(|selection| deliver_selection(&app, &token, revision, selection));
        if let Err(error) = result {
            input_error(&app, &token, error);
        }
    });
}

fn input_error(app: &AppHandle, token: &str, error: String) {
    let shell = app
        .state::<AppState>()
        .active
        .lock()
        .unwrap()
        .get(token)
        .map(|active| active.shell_label.clone());
    if let Some(shell) = shell {
        let _ = app.emit_to(shell, "input-error", error);
    }
}

fn begin_selection(app: &AppHandle, token: &str) -> Result<u64> {
    let state = app.state::<AppState>();
    let mut sessions = state.active.lock().unwrap();
    let active = sessions.get_mut(token).ok_or("插件页面已关闭")?;
    if active.cancellation.is_cancelled() {
        return Err("插件页面已关闭".into());
    }
    if !active
        .permissions
        .iter()
        .any(|permission| permission == "files:binary")
    {
        return Err("当前插件未获准接收文件或图片".into());
    }
    active.input_revision += 1;
    Ok(active.input_revision)
}

#[tauri::command]
pub async fn capture_session_input(
    app: AppHandle,
    webview: Webview,
    token: Option<String>,
    source: String,
) -> Result<bool> {
    let token = authorized(&app, &webview, token.as_deref())?;
    let revision = begin_selection(&app, &token)?;
    let selection = match source.as_str() {
        "files" => {
            let (parent, _guard) = dialog_owner(&app, &token)?;
            let files = rfd::AsyncFileDialog::new()
                .set_parent(&parent)
                .set_title("选择交给当前插件页面的文件")
                .pick_files()
                .await;
            let Some(files) = files else { return Ok(false) };
            tauri::async_runtime::spawn_blocking(move || {
                plugin_input::Selection::from_paths(
                    files
                        .into_iter()
                        .map(|file| file.path().to_path_buf())
                        .collect(),
                )
                .map(Some)
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.message)?
        }
        "clipboard" => tauri::async_runtime::spawn_blocking(plugin_input::Selection::clipboard)
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.message)?,
        _ => return Err("不支持的输入来源".into()),
    };
    let Some(selection) = selection else {
        return Ok(false);
    };
    deliver_selection(&app, &token, revision, selection)?;
    Ok(true)
}

pub fn deliver_selection(
    app: &AppHandle,
    token: &str,
    revision: u64,
    selection: plugin_input::Selection,
) -> Result<()> {
    let state = app.state::<AppState>();
    let _transition = state.window_state.transition.lock().unwrap();
    let mut sessions = state.active.lock().unwrap();
    let active = sessions.get_mut(token).ok_or("插件页面已关闭")?;
    if active.cancellation.is_cancelled() || revision != active.input_revision {
        return Ok(());
    }
    if !active
        .permissions
        .iter()
        .any(|permission| permission == "files:binary")
    {
        return Err("当前插件未获准接收文件或图片".into());
    }
    let store = state.store.lock().unwrap();
    let record = store
        .plugins()?
        .iter()
        .find(|record| record.manifest.id == active.plugin_id)
        .cloned()
        .ok_or("插件已卸载")?;
    let feature = record
        .features()
        .find(|feature| feature.code == active.feature_code)
        .ok_or("插件功能已移除")?;
    if !selection.matches(feature) {
        return Err("当前功能不支持此文件类型，请从主搜索选择其他工具".into());
    }
    let files = active
        .files
        .grant(&selection.files)
        .map_err(|error| error.message)?;
    let payload = if selection.kind == "image" {
        json!(files[0])
    } else {
        json!(files)
    };
    let mut context = active.instance.context.clone();
    context["type"] = json!(selection.kind);
    context["payload"] = payload;
    context["theme"] = json!(store.settings.theme);
    context["visible"] = json!(active.visible);
    if active.instance.api_version >= 2 {
        context["requestId"] = json!(uuid::Uuid::new_v4().to_string());
    }
    active.instance.context = context.clone();
    active.input = Some(selection);
    drop(store);
    drop(sessions);
    if let Some(page) = app.get_webview(token) {
        page.eval(format!("window.__bbarSelection?.({context})"))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sub_input_key_configuration_distinguishes_omitted_empty_and_invalid_lists() {
        let omitted: InputConfiguration = serde_json::from_value(json!({"visible":true})).unwrap();
        assert!(omitted.forward_keys.is_none());
        let empty: InputConfiguration = serde_json::from_value(json!({"forwardKeys":[]})).unwrap();
        assert_eq!(empty.forward_keys, Some(vec![]));
        let configured: InputConfiguration = serde_json::from_value(json!({
            "forwardKeys":["Tab", "Shift+Tab", "Shift+ArrowDown", "ArrowRight", "Ctrl+C"]
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(configured.forward_keys.unwrap()).unwrap(),
            json!([
                "Tab",
                "Shift+Tab",
                "Shift+ArrowDown",
                "ArrowRight",
                "Ctrl+C"
            ])
        );
        for invalid in [json!(["Escape"]), json!(["Shift+ArrowLeft"]), json!("Tab")] {
            assert!(
                serde_json::from_value::<InputConfiguration>(json!({"forwardKeys":invalid}))
                    .is_err()
            );
        }
    }

    #[test]
    fn sub_input_key_ownership_is_per_instance_and_survives_cloning() {
        let mut search = InstanceState::new(2);
        let ordinary = InstanceState::new(2);
        assert_eq!(ordinary.sub_input_forward_keys, DEFAULT_SUB_INPUT_KEYS);
        assert!(
            !ordinary
                .sub_input_forward_keys
                .contains(&SubInputShortcut::Tab)
        );
        assert!(
            !ordinary
                .sub_input_forward_keys
                .contains(&SubInputShortcut::ShiftArrowDown)
        );
        search.sub_input_forward_keys =
            vec![SubInputShortcut::Tab, SubInputShortcut::ShiftArrowDown];
        let detached = search.clone();
        search.sub_input_forward_keys.clear();
        assert_eq!(
            detached.sub_input_forward_keys,
            vec![SubInputShortcut::Tab, SubInputShortcut::ShiftArrowDown]
        );
        assert_eq!(ordinary.sub_input_forward_keys, DEFAULT_SUB_INPUT_KEYS);
    }

    #[test]
    fn sub_input_event_matches_exact_modifiers() {
        let mut key = SubInputKey {
            key: "Tab".into(),
            ctrl_key: false,
            shift_key: false,
            alt_key: false,
            meta_key: false,
        };
        assert_eq!(key.shortcut(), Some(SubInputShortcut::Tab));
        key.shift_key = true;
        assert_eq!(key.shortcut(), Some(SubInputShortcut::ShiftTab));
        key.ctrl_key = true;
        assert_eq!(key.shortcut(), None);
        key.key = "c".into();
        assert_eq!(key.shortcut(), None);
        key.shift_key = false;
        assert_eq!(key.shortcut(), Some(SubInputShortcut::Copy));
        key.alt_key = true;
        assert_eq!(key.shortcut(), None);
        key.alt_key = false;
        key.meta_key = true;
        assert_eq!(key.shortcut(), None);
    }
}
