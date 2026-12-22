use crate::{commands::AppState, storage::Result, windows};
use serde::Deserialize;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, Webview, WebviewUrl,
    WebviewWindowBuilder, Window, WindowEvent,
};

#[cfg(windows)]
pub mod native;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Popup {
    Tray,
    Ball,
}

#[derive(Default)]
pub struct MenuState {
    tray: PopupState,
    ball: PopupState,
    left_click: Mutex<TrayClickToggle>,
}

#[derive(Default)]
struct TrayClickToggle {
    visible_on_down: Option<bool>,
}

impl TrayClickToggle {
    fn record_down(&mut self, visible: bool) {
        self.visible_on_down = Some(visible);
    }

    // Taskbar clicks focus the shell on button-down, which can auto-hide the
    // launcher before button-up arrives. Decide from the button-down snapshot
    // when available so clicking the tray icon while open closes it reliably.
    fn should_hide_on_up(&mut self, currently_visible: bool) -> bool {
        self.visible_on_down.take().unwrap_or(currently_visible)
    }

    fn clear(&mut self) {
        self.visible_on_down = None;
    }
}

impl MenuState {
    pub fn record_left_down(&self, visible: bool) {
        self.left_click.lock().unwrap().record_down(visible);
    }

    pub fn should_hide_on_left_up(&self, currently_visible: bool) -> bool {
        self.left_click
            .lock()
            .unwrap()
            .should_hide_on_up(currently_visible)
    }

    pub fn clear_left_click(&self) {
        self.left_click.lock().unwrap().clear();
    }
}

#[derive(Default)]
struct PopupState {
    position: Mutex<Option<PhysicalPosition<f64>>>,
    generation: AtomicU64,
    creating: AtomicBool,
}

impl Popup {
    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "tray-menu" => Some(Self::Tray),
            "floating-ball-menu" => Some(Self::Ball),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Tray => "tray-menu",
            Self::Ball => "floating-ball-menu",
        }
    }

    fn size(self) -> (f64, f64) {
        match self {
            Self::Tray => (112.0, 218.0),
            Self::Ball => (64.0, 126.0),
        }
    }

    fn state(self, app: &AppHandle) -> &PopupState {
        let menus = app.state::<MenuState>().inner();
        match self {
            Self::Tray => &menus.tray,
            Self::Ball => &menus.ball,
        }
    }

    pub fn open(self, app: &AppHandle, position: PhysicalPosition<f64>) -> Result<()> {
        let other = if self == Self::Tray {
            Self::Ball
        } else {
            Self::Tray
        };
        other.hide(app)?;
        let state = self.state(app);
        state.generation.fetch_add(1, Ordering::SeqCst);
        *state.position.lock().unwrap() = Some(position);
        if app.get_webview_window(self.label()).is_some() {
            app.emit_to(self.label(), "tray-menu-opening", ())
                .map_err(|e| e.to_string())?;
        } else if !state.creating.swap(true, Ordering::SeqCst) {
            let app = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let result = create(&app, self);
                self.state(&app).creating.store(false, Ordering::SeqCst);
                if let Err(error) = result {
                    crate::host_error!("创建菜单失败（{}）：{error}", self.label());
                }
            });
        }
        Ok(())
    }

    pub fn hide(self, app: &AppHandle) -> Result<()> {
        let state = self.state(app);
        state.generation.fetch_add(1, Ordering::SeqCst);
        *state.position.lock().unwrap() = None;
        if let Some(window) = app.get_window(self.label()) {
            window.hide().map_err(|e| e.to_string())?;
            #[cfg(windows)]
            windows::visibility::sync(&window);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Updates,
    Settings,
    Show,
    Restart,
    Quit,
    Hide,
    Dismiss,
}

#[cfg(windows)]
pub fn native_menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use ::windows::Win32::UI::WindowsAndMessaging::{
        GetMenuInfo, HMENU, MENUINFO, MIM_STYLE, MNS_NOCHECK, SetMenuInfo,
    };
    use tauri::menu::{ContextMenu, Menu, MenuItem, PredefinedMenuItem};

    // A real menu enters the Win32 menu loop. Explorer then keeps the hidden
    // tray icons open while the pointer moves outside their overflow window.
    let menu = Menu::new(app)?;
    menu.append(&MenuItem::new(
        app,
        format!("版本(V{})", app.package_info().version),
        false,
        None::<&str>,
    )?)?;
    for (id, text) in [
        ("updates", "检查更新"),
        ("settings", "设置"),
        ("show", "显示"),
        ("restart", "重启"),
        ("quit", "退出"),
    ] {
        if matches!(id, "settings" | "restart") {
            menu.append(&PredefinedMenuItem::separator(app)?)?;
        }
        menu.append(&MenuItem::with_id(
            app,
            format!("tray-{id}"),
            text,
            true,
            None::<&str>,
        )?)?;
    }
    // These text-only entries have no checkmarks or icons. Do not reserve the
    // native menu's empty checkmark column beside every label.
    let handle = HMENU(menu.hpopupmenu()? as *mut _);
    let mut info = MENUINFO {
        cbSize: std::mem::size_of::<MENUINFO>() as u32,
        fMask: MIM_STYLE,
        ..Default::default()
    };
    unsafe {
        GetMenuInfo(handle, &mut info).map_err(std::io::Error::other)?;
        info.dwStyle |= MNS_NOCHECK;
        SetMenuInfo(handle, &info).map_err(std::io::Error::other)?;
    }
    Ok(menu)
}

#[cfg(windows)]
pub fn on_native_menu_event(app: &AppHandle, event: tauri::menu::MenuEvent) {
    let action = match event.id().as_ref() {
        "tray-updates" => Action::Updates,
        "tray-settings" => Action::Settings,
        "tray-show" => Action::Show,
        "tray-restart" => Action::Restart,
        "tray-quit" => Action::Quit,
        _ => return,
    };
    if let Err(error) = dispatch(app, action) {
        crate::host_error!("托盘菜单操作失败：{error}");
    }
}

pub fn open_ball_menu(app: &AppHandle, ball: &Window) -> Result<()> {
    let pos = ball.outer_position().map_err(|e| e.to_string())?;
    let size = ball.outer_size().map_err(|e| e.to_string())?;
    Popup::Ball.open(
        app,
        PhysicalPosition::new(
            f64::from(pos.x) + f64::from(size.width) / 2.0,
            f64::from(pos.y) + f64::from(size.height) / 2.0,
        ),
    )
}

fn create(app: &AppHandle, popup: Popup) -> Result<()> {
    let label = popup.label();
    let (width, height) = popup.size();
    let window = WebviewWindowBuilder::new(
        app,
        label,
        WebviewUrl::App(format!("index.html?window={label}").into()),
    )
    .title(if popup == Popup::Ball {
        "bBar 悬浮球菜单"
    } else {
        "bBar 托盘菜单"
    })
    .inner_size(width, height)
    .decorations(false)
    .shadow(false)
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .visible(false)
    .focused(false)
    .transparent(true)
    .background_color(tauri::window::Color(0, 0, 0, 0))
    .disable_drag_drop_handler()
    .build()
    .map_err(|e| e.to_string())?;
    let theme = app
        .state::<AppState>()
        .store
        .lock()
        .unwrap()
        .settings
        .theme
        .clone();
    windows::appearance::prepare(&window.as_ref().window(), &theme)
}

#[tauri::command]
pub fn tray_menu_ready(app: AppHandle, webview: Webview) -> Result<()> {
    let popup = authorize(&webview)?;
    let position = popup.state(&app).position.lock().unwrap().take();
    let Some(position) = position else {
        return Ok(());
    };
    let monitor = app
        .monitor_from_point(position.x, position.y)
        .map_err(|e| e.to_string())?
        .ok_or("显示器不可用")?;
    let scale = monitor.scale_factor();
    let area = monitor.work_area();
    let (width, height) = popup.size();
    let size = PhysicalSize::new(
        (width * scale).round() as u32,
        (height * scale).round() as u32,
    );
    let left = area.position.x;
    let top = area.position.y;
    let right = left + area.size.width.saturating_sub(size.width) as i32;
    let bottom = top + area.size.height.saturating_sub(size.height) as i32;
    let x = (position.x - f64::from(size.width) / 2.0).round() as i32;
    let gap = if popup == Popup::Ball {
        crate::wake::SIZE / 2.0 + 2.0
    } else {
        4.0
    } * scale;
    let above = position.y - f64::from(size.height) - gap;
    let below = position.y + gap;
    let y = match popup {
        Popup::Ball if below <= f64::from(bottom) => below,
        Popup::Tray if above < f64::from(top) => below,
        _ => above,
    };
    let window = webview.window();
    window
        .set_position(PhysicalPosition::new(
            x.clamp(left, right),
            (y.round() as i32).clamp(top, bottom),
        ))
        .map_err(|e| e.to_string())?;
    window.set_size(size).map_err(|e| e.to_string())?;
    window.show().map_err(|e| e.to_string())?;
    #[cfg(windows)]
    windows::visibility::sync(&window);
    window.set_focus().map_err(|e| e.to_string())?;
    webview.set_focus().map_err(|e| e.to_string())
}

fn authorize(webview: &Webview) -> Result<Popup> {
    Popup::from_label(webview.label()).ok_or_else(|| "此操作仅允许宿主菜单调用".into())
}

#[tauri::command]
pub async fn tray_menu_action(app: AppHandle, webview: Webview, action: Action) -> Result<()> {
    let popup = authorize(&webview)?;
    if matches!(
        (popup, &action),
        (Popup::Ball, Action::Updates | Action::Show | Action::Quit) | (Popup::Tray, Action::Hide)
    ) {
        return Err("当前菜单不支持此操作".into());
    }
    popup.hide(&app)?;
    dispatch(&app, action)
}

fn dispatch(app: &AppHandle, action: Action) -> Result<()> {
    match action {
        Action::Settings | Action::Updates => {
            let destination = if matches!(action, Action::Updates) {
                serde_json::json!({ "page": "updates", "action": "check" })
            } else {
                serde_json::json!({ "page": "settings" })
            };
            windows::show(app)?;
            app.emit_to("main", "open-settings", destination)
                .map_err(|e| e.to_string())?;
        }
        Action::Show => windows::show(app)?,
        Action::Hide => crate::wake::disable_ball(app)?,
        Action::Restart | Action::Quit => {
            app.state::<AppState>()
                .quitting
                .store(true, Ordering::SeqCst);
            if matches!(action, Action::Restart) {
                app.request_restart();
            } else {
                app.exit(0);
            }
        }
        Action::Dismiss => (),
    }
    Ok(())
}

pub fn on_window_event(window: &Window, event: &WindowEvent) -> bool {
    let Some(popup) = Popup::from_label(window.label()) else {
        return false;
    };
    match event {
        WindowEvent::Focused(false) if window.is_visible().unwrap_or(false) => {
            let app = window.app_handle().clone();
            let window = window.clone();
            let generation = popup.state(&app).generation.load(Ordering::SeqCst);
            tauri::async_runtime::spawn(async move {
                // WebView2 transfers focus between its native parent and child on show.
                tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                let state = popup.state(&app);
                if state.generation.load(Ordering::SeqCst) == generation
                    && window.is_visible().is_ok_and(|visible| visible)
                    && window.is_focused().is_ok_and(|focused| !focused)
                {
                    let _ = popup.hide(&app);
                }
            });
        }
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            let _ = popup.hide(window.app_handle());
        }
        _ => (),
    }
    true
}

#[cfg(test)]
mod tests {
    use super::TrayClickToggle;

    #[test]
    fn tray_left_click_closes_launcher_even_when_button_down_auto_hid_it() {
        let mut toggle = TrayClickToggle::default();
        // Launcher was visible on button-down, then taskbar activation hid it.
        toggle.record_down(true);
        assert!(toggle.should_hide_on_up(false));
        // Consumed after button-up: an unpaired button-up falls back to current state.
        assert!(!toggle.should_hide_on_up(false));
        assert!(toggle.should_hide_on_up(true));
    }

    #[test]
    fn tray_left_click_opens_launcher_when_hidden_on_button_down() {
        let mut toggle = TrayClickToggle::default();
        toggle.record_down(false);
        assert!(!toggle.should_hide_on_up(false));
    }

    #[test]
    fn clearing_tray_click_drops_stale_down_snapshot() {
        let mut toggle = TrayClickToggle::default();
        toggle.record_down(true);
        toggle.clear();
        assert!(!toggle.should_hide_on_up(false));
    }
}
