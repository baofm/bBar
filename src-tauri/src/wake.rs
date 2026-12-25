use crate::{commands::AppState, storage::Result, windows};
use rusqlite::OptionalExtension;
use serde::Deserialize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use tauri::{
    AppHandle, DragDropEvent, Emitter, LogicalSize, Manager, PhysicalPosition, Webview,
    WebviewEvent, WebviewUrl, WebviewWindowBuilder, Window, WindowEvent,
};

#[cfg(any(windows, test))]
mod gesture;
#[cfg(windows)]
mod keyboard;

pub const LABEL: &str = "floating-ball";
pub(super) const SIZE: f64 = 56.0;
const POSITION_KEY: &str = "floating-ball-position";

#[derive(Default)]
struct WakeState {
    enabled: AtomicBool,
    creating: AtomicBool,
    ready: AtomicBool,
    suspended: AtomicBool,
    position_revision: AtomicU64,
}

pub fn start(app: &AppHandle) -> Result<()> {
    app.manage(WakeState::default());
    configure(app)
}

pub fn configure(app: &AppHandle) -> Result<()> {
    let (double_ctrl, enabled, theme) = {
        let state = app.state::<AppState>();
        let store = state.store.lock().unwrap();
        (
            store.settings.double_ctrl,
            store.settings.floating_ball,
            store.settings.theme.clone(),
        )
    };
    #[cfg(windows)]
    keyboard::configure(app, double_ctrl)?;
    // Keep the Windows preference when restoring a backup on macOS.
    #[cfg(target_os = "macos")]
    let _ = double_ctrl;
    #[cfg(not(any(windows, target_os = "macos")))]
    if double_ctrl {
        return Err("双击 Ctrl 唤起目前仅支持 Windows".into());
    }
    let state = app.state::<WakeState>();
    let changed = state.enabled.swap(enabled, Ordering::SeqCst) != enabled;
    if let Some(window) = app.get_window(LABEL) {
        let _ = app.emit_to(LABEL, "floating-ball-theme", theme);
        if changed {
            let _ = app.emit_to(LABEL, "floating-ball-reset", ());
        }
        if enabled && state.ready.load(Ordering::SeqCst) && !state.suspended.load(Ordering::SeqCst)
        {
            set_ball_visible(&window, true)?;
        } else if !enabled {
            set_ball_visible(&window, false)?;
            crate::tray_menu::Popup::Ball.hide(app)?;
        }
    } else if enabled && !state.creating.swap(true, Ordering::SeqCst) {
        let app = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let result = create_ball(&app);
            app.state::<WakeState>()
                .creating
                .store(false, Ordering::SeqCst);
            if let Err(error) = result {
                let _ = app.emit_to("main", "input-error", format!("悬浮球无法打开：{error}"));
            }
        });
    }
    Ok(())
}

fn create_ball(app: &AppHandle) -> Result<()> {
    let window = WebviewWindowBuilder::new(
        app,
        LABEL,
        WebviewUrl::App("index.html?window=floating-ball".into()),
    )
    .title("bBar 悬浮球")
    .inner_size(SIZE, SIZE)
    .decorations(false)
    .shadow(false)
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .visible(false)
    .focused(false)
    .focusable(false)
    .transparent(true)
    .background_color(tauri::window::Color(0, 0, 0, 0))
    .build()
    .map_err(|error| error.to_string())?;
    #[cfg(windows)]
    windows::focus::watch_activation(&window.as_ref().window())?;
    attach_keyboard(window.as_ref())?;
    Ok(())
}

pub fn attach_keyboard(webview: &Webview) -> Result<()> {
    #[cfg(windows)]
    return keyboard::attach(webview);
    #[cfg(not(windows))]
    {
        let _ = webview;
        Ok(())
    }
}

fn set_ball_visible(window: &Window, visible: bool) -> Result<()> {
    #[cfg(windows)]
    {
        use ::windows::Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow},
        };
        let handle = window.hwnd().map_err(|error| error.to_string())?.0 as usize;
        let (sender, receiver) = std::sync::mpsc::channel();
        window
            .run_on_main_thread(move || {
                // Tao's subsequent show() calls activate even a non-focusable window.
                unsafe {
                    let _ = ShowWindow(
                        HWND(handle as *mut _),
                        if visible { SW_SHOWNOACTIVATE } else { SW_HIDE },
                    );
                }
                let _ = sender.send(());
            })
            .map_err(|error| error.to_string())?;
        receiver.recv().map_err(|error| error.to_string())?;
        windows::visibility::sync(window);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        if visible {
            window.show()
        } else {
            window.hide()
        }
        .map_err(|error| error.to_string())
    }
}

fn stored_position(app: &AppHandle) -> Result<Option<(i32, i32)>> {
    let value = app
        .state::<AppState>()
        .store
        .lock()
        .unwrap()
        .db
        .query_row(
            "SELECT value FROM metadata WHERE key=?1",
            [POSITION_KEY],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    value
        .map(|value| serde_json::from_str(&value).map_err(|error| error.to_string()))
        .transpose()
}

fn resolve_ball_monitor<T>(
    position: Option<(i32, i32)>,
    mut monitor_at: impl FnMut(f64, f64) -> Result<Option<T>>,
    cursor: impl FnOnce() -> Option<(f64, f64)>,
    primary: impl FnOnce() -> Result<Option<T>>,
) -> Result<Option<T>> {
    let candidate = if let Some((x, y)) = position {
        monitor_at(f64::from(x) + SIZE / 2.0, f64::from(y) + SIZE / 2.0)?
    } else if let Some((x, y)) = cursor() {
        // Cursor lookup can fail on locked or secure desktops; fall back to primary.
        monitor_at(x, y)?
    } else {
        None
    };
    match candidate {
        Some(monitor) => Ok(Some(monitor)),
        None => primary(),
    }
}

fn place_ball(app: &AppHandle, window: &Window, position: Option<(i32, i32)>) -> Result<()> {
    let monitor = resolve_ball_monitor(
        position,
        |x, y| {
            app.monitor_from_point(x, y)
                .map_err(|error| error.to_string())
        },
        || {
            app.cursor_position()
                .ok()
                .map(|cursor| (cursor.x, cursor.y))
        },
        || app.primary_monitor().map_err(|error| error.to_string()),
    )?
    .ok_or("找不到可用显示器")?;
    let area = monitor.work_area();
    let size = (SIZE * monitor.scale_factor()).round() as u32;
    let min_x = area.position.x;
    let min_y = area.position.y;
    let max_x = min_x + area.size.width.saturating_sub(size) as i32;
    let max_y = min_y + area.size.height.saturating_sub(size) as i32;
    let (x, y) = position.unwrap_or((
        max_x - (12.0 * monitor.scale_factor()).round() as i32,
        min_y + area.size.height.saturating_sub(size) as i32 / 2,
    ));
    let target = PhysicalPosition::new(x.clamp(min_x, max_x), y.clamp(min_y, max_y));
    if window.outer_position().map_err(|error| error.to_string())? != target {
        window
            .set_position(target)
            .map_err(|error| error.to_string())?;
    }
    let current_size = window.inner_size().map_err(|error| error.to_string())?;
    if current_size.width != size || current_size.height != size {
        window
            .set_size(LogicalSize::new(SIZE, SIZE))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn authorize(webview: &Webview) -> Result<()> {
    if webview.label() != LABEL {
        return Err("此操作仅允许悬浮球调用".into());
    }
    Ok(())
}

#[tauri::command]
pub fn floating_ball_ready(app: AppHandle, webview: Webview) -> Result<u32> {
    authorize(&webview)?;
    let state = app.state::<WakeState>();
    if !state.ready.load(Ordering::SeqCst) {
        place_ball(&app, &webview.window(), stored_position(&app)?)?;
        state.ready.store(true, Ordering::SeqCst);
    }
    if state.enabled.load(Ordering::SeqCst) && !state.suspended.load(Ordering::SeqCst) {
        set_ball_visible(&webview.window(), true)?;
    }
    #[cfg(windows)]
    return Ok(unsafe { ::windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() });
    #[cfg(not(windows))]
    Ok(500)
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Show,
    Reset,
    Screenshot,
    Menu,
}

#[tauri::command]
pub async fn floating_ball_action(app: AppHandle, webview: Webview, action: Action) -> Result<()> {
    authorize(&webview)?;
    if !app.state::<WakeState>().enabled.load(Ordering::SeqCst) {
        return Err("悬浮球已关闭".into());
    }
    match action {
        Action::Show => windows::toggle(&app, true),
        Action::Reset => {
            windows::show(&app)?;
            app.emit_to("main", "launcher-reset", ())
                .map_err(|error| error.to_string())
        }
        Action::Screenshot => {
            crate::host_tools::capture(&app, "screenshot").await?;
            Ok(())
        }
        Action::Menu => crate::tray_menu::open_ball_menu(&app, &webview.window()),
    }
}

pub fn disable_ball(app: &AppHandle) -> Result<()> {
    let panel = app.state::<crate::super_panel::PanelState>();
    let _mutation = panel.mutation.lock().unwrap();
    let state = app.state::<AppState>();
    let previous = {
        let mut store = state.store.lock().unwrap();
        let previous = store.settings.clone();
        let mut settings = previous.clone();
        settings.floating_ball = false;
        store.save_settings(settings)?;
        previous
    };
    if let Err(error) = configure(app) {
        state.store.lock().unwrap().save_settings(previous)?;
        let _ = configure(app);
        return Err(error);
    }
    app.emit_to("main", "catalog-changed", ())
        .map_err(|error| error.to_string())
}

pub fn suspend_ball(app: &AppHandle) -> Result<()> {
    app.state::<WakeState>()
        .suspended
        .store(true, Ordering::SeqCst);
    if let Some(window) = app.get_window(LABEL) {
        set_ball_visible(&window, false)?;
        crate::tray_menu::Popup::Ball.hide(app)?;
    }
    Ok(())
}

pub fn restore_ball(app: &AppHandle) -> Result<()> {
    let state = app.state::<WakeState>();
    state.suspended.store(false, Ordering::SeqCst);
    if state.enabled.load(Ordering::SeqCst)
        && state.ready.load(Ordering::SeqCst)
        && let Some(window) = app.get_window(LABEL)
    {
        set_ball_visible(&window, true)?;
    }
    Ok(())
}

pub fn on_webview_event(webview: &Webview, event: &WebviewEvent) -> bool {
    if webview.label() != LABEL {
        return false;
    }
    if let WebviewEvent::DragDrop(event) = event {
        dropped(webview.app_handle(), event);
    }
    true
}

fn dropped(app: &AppHandle, event: &DragDropEvent) {
    let hovering = matches!(
        event,
        DragDropEvent::Enter { .. } | DragDropEvent::Over { .. }
    );
    let _ = app.emit_to(LABEL, "floating-ball-drop", hovering);
    if let DragDropEvent::Drop { paths, .. } = event
        && app.state::<WakeState>().enabled.load(Ordering::SeqCst)
    {
        if let Err(error) = windows::show(app) {
            let _ = app.emit_to("main", "input-error", error);
        } else {
            let _ = app.emit_to(
                "main",
                "host-navigate",
                serde_json::json!({"kind":"navigate","view":"home"}),
            );
            crate::commands::capture_dropped_input(app, paths.clone());
        }
    }
}

pub fn on_window_event(window: &Window, event: &WindowEvent) -> bool {
    if window.label() != LABEL {
        return false;
    }
    match event {
        // WebviewWindow sends native drops as window events; child Webviews use webview events.
        WindowEvent::DragDrop(event) => dropped(window.app_handle(), event),
        WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. } => {
            let state = window.app_handle().state::<WakeState>();
            if !state.ready.load(Ordering::SeqCst) {
                return true;
            }
            let revision = state.position_revision.fetch_add(1, Ordering::SeqCst) + 1;
            let window = window.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                let app = window.app_handle();
                if app
                    .state::<WakeState>()
                    .position_revision
                    .load(Ordering::SeqCst)
                    != revision
                {
                    return;
                }
                let result = (|| {
                    let position = window.outer_position().map_err(|error| error.to_string())?;
                    place_ball(app, &window, Some((position.x, position.y)))?;
                    let position = window.outer_position().map_err(|error| error.to_string())?;
                    app.state::<AppState>()
                        .store
                        .lock()
                        .unwrap()
                        .db
                        .execute(
                            "INSERT INTO metadata(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                            [POSITION_KEY, &serde_json::to_string(&(position.x, position.y)).map_err(|error| error.to_string())?],
                        )
                        .map_err(|error| error.to_string())?;
                    Ok::<_, String>(())
                })();
                if let Err(error) = result {
                    crate::host_error!("保存悬浮球位置失败：{error}");
                }
            });
        }
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
        }
        WindowEvent::Destroyed => {
            window
                .app_handle()
                .state::<WakeState>()
                .ready
                .store(false, Ordering::SeqCst);
        }
        _ => (),
    }
    true
}

pub fn stop() {
    #[cfg(windows)]
    keyboard::stop();
}

#[cfg(test)]
mod tests {
    use super::resolve_ball_monitor;

    #[test]
    fn ball_monitor_prefers_saved_position_without_querying_cursor() {
        let resolved = resolve_ball_monitor(
            Some((100, 200)),
            |x, y| {
                assert_eq!((x, y), (128.0, 228.0));
                Ok(Some("saved"))
            },
            || unreachable!("cursor must not be queried when saved position exists"),
            || unreachable!("primary fallback not needed"),
        )
        .unwrap();
        assert_eq!(resolved, Some("saved"));
    }

    #[test]
    fn ball_monitor_falls_back_to_primary_when_cursor_is_inaccessible() {
        let resolved = resolve_ball_monitor(
            None,
            |_, _| unreachable!("point lookup skipped when cursor fails"),
            || None,
            || Ok(Some("primary")),
        )
        .unwrap();
        assert_eq!(resolved, Some("primary"));
    }

    #[test]
    fn ball_monitor_falls_back_to_primary_when_offscreen_position_has_no_monitor() {
        let resolved = resolve_ball_monitor(
            Some((-9999, -9999)),
            |_, _| Ok(None),
            || unreachable!(),
            || Ok(Some("primary")),
        )
        .unwrap();
        assert_eq!(resolved, Some("primary"));
    }
}
