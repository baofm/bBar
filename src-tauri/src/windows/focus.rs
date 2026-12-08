use crate::storage::Result;
use tauri::{AppHandle, Manager, Window};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            GA_ROOT, GetAncestor, GetForegroundWindow, WA_INACTIVE, WM_ACTIVATE, WM_NCDESTROY,
        },
    },
};

const SUBCLASS_ID: usize = 0x42544643;

unsafe extern "system" fn activation(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    if message == WM_ACTIVATE && wparam.0 & 0xffff == WA_INACTIVE as usize {
        // WebView focus events can be spurious during creation, or missing when
        // no child has focus. WM_ACTIVATE tracks the actual top-level window.
        let app = unsafe { &*(data as *const AppHandle) };
        super::sessions::hide_after_blur(app);
    } else if message == WM_NCDESTROY {
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(activation), id);
            drop(Box::from_raw(data as *mut AppHandle));
        }
    }
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

pub(super) fn outside_launcher(main: &Window) -> bool {
    let foreground = unsafe { GetAncestor(GetForegroundWindow(), GA_ROOT) };
    // A tap can activate the ball before its pointerup toggles the launcher.
    !foreground.is_invalid()
        && main.hwnd().is_ok_and(|hwnd| hwnd.0 != foreground.0)
        && main
            .app_handle()
            .get_window(crate::wake::LABEL)
            .and_then(|ball| ball.hwnd().ok())
            .is_none_or(|hwnd| hwnd.0 != foreground.0)
}

pub fn watch_activation(window: &Window) -> Result<()> {
    let handle = window.hwnd().map_err(|error| error.to_string())?.0 as usize;
    let app = window.app_handle().clone();
    let (sender, receiver) = std::sync::mpsc::channel();
    window
        .run_on_main_thread(move || {
            let data = Box::into_raw(Box::new(app));
            let installed = unsafe {
                SetWindowSubclass(
                    HWND(handle as *mut _),
                    Some(activation),
                    SUBCLASS_ID,
                    data as usize,
                )
            }
            .as_bool();
            let result = if installed {
                Ok(())
            } else {
                unsafe { drop(Box::from_raw(data)) };
                Err("无法监听窗口激活状态".into())
            };
            let _ = sender.send(result);
        })
        .map_err(|error| error.to_string())?;
    receiver.recv().map_err(|error| error.to_string())?
}
