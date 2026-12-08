use crate::{commands::AppState, storage::Result};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Theme, Webview, Window};

#[cfg(windows)]
pub(super) use native::redraw_after_theme_change;

fn host_window(label: &str) -> bool {
    label == "main"
        || label == "floating-ball"
        || label == "super-panel"
        || crate::tray_menu::Popup::from_label(label).is_some()
        || label.starts_with("detached-")
}

fn host_webview(webview: &Webview) -> bool {
    (matches!(webview.label(), "main" | "floating-ball" | "super-panel")
        || crate::tray_menu::Popup::from_label(webview.label()).is_some()
        || webview.label().starts_with("shell-"))
        && host_window(webview.window().label())
}

fn preference(value: &str) -> Option<Theme> {
    match value {
        "dark" => Some(Theme::Dark),
        "light" => Some(Theme::Light),
        _ => None,
    }
}

pub fn prepare(window: &Window, theme: &str) -> Result<()> {
    window
        .set_theme(preference(theme))
        .map_err(|error| error.to_string())?;
    #[cfg(target_os = "macos")]
    crate::platform::window_appearance::prepare(window)?;
    #[cfg(windows)]
    {
        let target = window.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        window
            .run_on_main_thread(move || {
                let _ = sender.send(native::prepare(&target));
            })
            .map_err(|error| error.to_string())?;
        receiver.recv().map_err(|error| error.to_string())??;
    }
    Ok(())
}

pub fn update_theme(app: &AppHandle, theme: &str) {
    for (label, window) in app.windows() {
        if host_window(&label)
            && let Err(error) = window.set_theme(preference(theme))
        {
            crate::host_error!("更新窗口主题失败（{label}）：{error}");
        }
    }
}

pub fn update_transparency(app: &AppHandle, value: Option<u8>) {
    let event = if cfg!(target_os = "macos") {
        "macos-transparency-changed"
    } else {
        "acrylic-transparency-changed"
    };
    let _ = app.emit_to("main", event, value);
    // The settings plugin and shells receive the same preview or persisted value.
    for (label, webview) in app.webviews() {
        if label != "main" && host_webview(&webview) {
            let _ = app.emit_to(label, event, value);
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Appearance {
    material: &'static str,
    theme: String,
    acrylic_transparency: Option<u8>,
    macos_transparency: Option<u8>,
}

#[tauri::command]
pub fn get_window_appearance(app: AppHandle, webview: Webview) -> Result<Appearance> {
    let window = webview.window();
    if !host_webview(&webview) && !crate::system_plugins::authorized(&webview) {
        return Err("仅宿主界面可读取窗口外观".into());
    }
    #[cfg(windows)]
    let acrylic = native::is_acrylic(&window);
    #[cfg(windows)]
    let material = if acrylic { "acrylic" } else { "solid" };
    #[cfg(target_os = "macos")]
    let material = if crate::platform::window_appearance::is_vibrant(&window) {
        "vibrancy"
    } else {
        "solid"
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let material = "solid";
    let state = app.state::<AppState>();
    let store = state.store.lock().unwrap();
    Ok(Appearance {
        material,
        theme: store.settings.theme.clone(),
        acrylic_transparency: store.settings.acrylic_transparency,
        macos_transparency: store.settings.macos_transparency,
    })
}

#[cfg(windows)]
mod native {
    use super::*;
    use windows::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        Graphics::{
            Dwm::{
                DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
                DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
                DwmGetWindowAttribute, DwmSetWindowAttribute,
            },
            Gdi::{
                RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow,
            },
        },
        UI::{
            Controls::MARGINS,
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                GWL_STYLE, GetWindowLongPtrW, STYLESTRUCT, SWP_FRAMECHANGED, SWP_NOACTIVATE,
                SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos,
                WM_NCACTIVATE, WM_NCDESTROY, WM_STYLECHANGING, WS_SYSMENU,
            },
        },
    };

    const FRAMELESS_SUBCLASS_ID: usize = 1;

    pub fn redraw_after_theme_change(window: &Window) -> Result<()> {
        let hwnd = HWND(window.hwnd().map_err(|error| error.to_string())?.0);
        // Tao calls DefWindowProc directly to repaint the title bar on a theme change.
        // Erase that backing surface so the transparent shell does not expose stale chrome.
        unsafe {
            RedrawWindow(
                Some(hwnd),
                None,
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN | RDW_UPDATENOW,
            )
        }
        .ok()
        .map_err(|error| error.to_string())
    }

    unsafe extern "system" fn frameless_subclass(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        id: usize,
        _data: usize,
    ) -> LRESULT {
        // Keep WS_CAPTION for DWM maximize/restore animations, but omit native menu buttons.
        // Tao rewrites these styles on show, maximize and pin, even without decorations.
        if message == WM_STYLECHANGING && wparam.0 as i32 == GWL_STYLE.0 {
            let styles = unsafe { &mut *(lparam.0 as *mut STYLESTRUCT) };
            styles.styleNew &= !WS_SYSMENU.0;
        } else if message == WM_NCACTIVATE {
            // Preserve Tao's focus handling without painting a system title over the shell.
            return unsafe { DefSubclassProc(hwnd, message, wparam, LPARAM(-1)) };
        } else if message == WM_NCDESTROY {
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(frameless_subclass), id);
            }
        }
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }

    pub fn prepare(window: &Window) -> Result<()> {
        let hwnd = HWND(window.hwnd().map_err(|error| error.to_string())?.0);
        unsafe {
            if window.label().starts_with("detached-")
                || crate::tray_menu::Popup::from_label(window.label()).is_some()
            {
                if !SetWindowSubclass(hwnd, Some(frameless_subclass), FRAMELESS_SUBCLASS_ID, 0)
                    .as_bool()
                {
                    return Err("无法初始化独立插件窗口边框".into());
                }
                let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
                SetWindowLongPtrW(hwnd, GWL_STYLE, style & !(WS_SYSMENU.0 as isize));
                SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
                )
                .map_err(|error| error.to_string())?;
            }
            // DWM owns the full client material, rounded outline and shadow.
            // Unsupported systems retain the frontend's opaque surface.
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                std::ptr::from_ref(&DWMWCP_ROUND).cast(),
                std::mem::size_of_val(&DWMWCP_ROUND) as u32,
            );
            if DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                std::ptr::from_ref(&DWMSBT_TRANSIENTWINDOW).cast(),
                std::mem::size_of_val(&DWMSBT_TRANSIENTWINDOW) as u32,
            )
            .is_ok()
                && DwmExtendFrameIntoClientArea(
                    hwnd,
                    &MARGINS {
                        cxLeftWidth: -1,
                        cxRightWidth: -1,
                        cyTopHeight: -1,
                        cyBottomHeight: -1,
                    },
                )
                .is_err()
            {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_SYSTEMBACKDROP_TYPE,
                    std::ptr::from_ref(&DWMSBT_NONE).cast(),
                    std::mem::size_of_val(&DWMSBT_NONE) as u32,
                );
            }
        }
        Ok(())
    }

    pub fn is_acrylic(window: &Window) -> bool {
        let Ok(handle) = window.hwnd() else {
            return false;
        };
        let mut value = DWMSBT_NONE;
        unsafe {
            DwmGetWindowAttribute(
                HWND(handle.0),
                DWMWA_SYSTEMBACKDROP_TYPE,
                std::ptr::from_mut(&mut value).cast(),
                std::mem::size_of_val(&value) as u32,
            )
            .is_ok()
                && value == DWMSBT_TRANSIENTWINDOW
        }
    }
}
