use crate::storage::Result;
use std::sync::Mutex;
use tauri::{AppHandle, Manager, Webview, Window, WindowEvent};

#[derive(Default)]
struct Capture {
    owner: Option<String>,
    window: Option<String>,
    active: bool,
    #[cfg(any(windows, test))]
    space_held: bool,
    #[cfg(any(windows, test))]
    suppress_alt_up: bool,
}

#[cfg(any(windows, test))]
impl Capture {
    fn key(&mut self, key: u32, down: bool, repeat: bool, alt: bool) -> (bool, bool) {
        if matches!(key, 0x12 | 0xa4 | 0xa5) {
            if !down {
                let handled = self.suppress_alt_up;
                self.suppress_alt_up = false;
                return (handled, false);
            }
            if !repeat {
                self.suppress_alt_up = false;
            }
        }
        if key != 0x20 {
            return (false, false);
        }
        if !down {
            let handled = self.space_held;
            self.space_held = false;
            return (handled, false);
        }
        if !repeat {
            self.space_held = self.active && alt;
            if self.space_held {
                // Swallowing Space makes Alt look like a standalone menu gesture to Windows.
                self.suppress_alt_up = true;
            }
        }
        (self.space_held, self.space_held && !repeat)
    }
}

#[derive(Default)]
pub struct Recorder(Mutex<Capture>);

#[cfg(windows)]
pub fn is_recording(app: &AppHandle, token: &str) -> bool {
    let recorder = app.state::<Recorder>();
    let capture = recorder.0.lock().unwrap();
    capture.active && capture.owner.as_deref() == Some(token)
}

#[tauri::command]
pub fn set_shortcut_recording(app: AppHandle, webview: Webview, active: bool) -> Result<()> {
    crate::commands::host(&webview)?;
    let focused = webview
        .window()
        .is_focused()
        .map_err(|error| error.to_string())?;
    let recorder = app.state::<Recorder>();
    let mut capture = recorder.0.lock().unwrap();
    if active && focused {
        capture.active = true;
        capture.owner = Some(webview.label().into());
        capture.window = Some(webview.window().label().into());
    } else if capture.owner.as_deref() == Some(webview.label()) {
        capture.active = false;
        capture.owner = None;
    }
    Ok(())
}

pub fn release(app: &AppHandle, token: &str) {
    let recorder = app.state::<Recorder>();
    let mut capture = recorder.0.lock().unwrap();
    if capture.owner.as_deref() == Some(token) {
        *capture = Capture::default();
    }
}

pub fn on_window_event(window: &Window, event: &WindowEvent) {
    if matches!(event, WindowEvent::Focused(false) | WindowEvent::Destroyed)
        && let Some(recorder) = window.try_state::<Recorder>()
    {
        let mut capture = recorder.0.lock().unwrap();
        if capture.window.as_deref() == Some(window.label()) {
            *capture = Capture::default();
        }
    }
}

#[cfg(windows)]
pub fn attach(webview: &Webview) -> Result<()> {
    use tauri::Emitter;
    use webview2_com::{AcceleratorKeyPressedEventHandler, Microsoft::Web::WebView2::Win32::*};
    use windows::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        UI::{
            Input::KeyboardAndMouse::{
                GetKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
            },
            Shell::{DefSubclassProc, GetWindowSubclass, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{SC_KEYMENU, WM_NCDESTROY, WM_SYSCOMMAND},
        },
    };

    const SUBCLASS_ID: usize = 0x42545352;
    unsafe extern "system" fn suppress_recording_menu(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        id: usize,
        data: usize,
    ) -> LRESULT {
        let app = unsafe { &*(data as *const AppHandle) };
        if message == WM_SYSCOMMAND && wparam.0 as u32 & 0xfff0 == SC_KEYMENU {
            let recorder = app.state::<Recorder>();
            let capture = recorder.0.lock().unwrap();
            // The native host can receive a system-menu command independently of WebView2.
            if capture.active || capture.space_held || capture.suppress_alt_up {
                return LRESULT(0);
            }
        }
        if message == WM_NCDESTROY {
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(suppress_recording_menu), id);
                drop(Box::from_raw(data as *mut AppHandle));
            }
        }
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }

    let app = webview.app_handle().clone();
    let recording_view = webview.label().to_string();
    let hwnd = webview
        .window()
        .hwnd()
        .map_err(|error| error.to_string())?
        .0 as usize;
    let (sender, receiver) = std::sync::mpsc::channel();
    webview
        .with_webview(move |platform| {
            let mut existing = 0usize;
            if !unsafe {
                GetWindowSubclass(
                    HWND(hwnd as *mut _),
                    Some(suppress_recording_menu),
                    SUBCLASS_ID,
                    Some(&mut existing),
                )
            }
            .as_bool()
            {
                let context = Box::into_raw(Box::new(app.clone()));
                if !unsafe {
                    SetWindowSubclass(
                        HWND(hwnd as *mut _),
                        Some(suppress_recording_menu),
                        SUBCLASS_ID,
                        context as usize,
                    )
                }
                .as_bool()
                {
                    unsafe { drop(Box::from_raw(context)) };
                    let _ = sender.send(Err("无法初始化快捷键录入窗口".into()));
                    return;
                }
            }
            let handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                let mut key = 0;
                let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
                unsafe {
                    args.KeyEventKind(&mut kind)?;
                    args.VirtualKey(&mut key)?;
                    args.PhysicalKeyStatus(&mut status)?;
                }
                let down = kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                    || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN;
                let pressed = |key| unsafe { GetKeyState(key) < 0 };
                let recorder = app.state::<Recorder>();
                let mut capture = recorder.0.lock().unwrap();
                if capture
                    .owner
                    .as_deref()
                    .is_some_and(|owner| owner != recording_view)
                {
                    return Ok(());
                }
                let (handled, record) = capture.key(
                    key,
                    down,
                    status.WasKeyDown.as_bool(),
                    pressed(VK_MENU.0 as i32),
                );
                let owner = capture.owner.clone();
                drop(capture);
                if handled {
                    // WebView2 consumes Alt+Space before DOM keydown, even if JS prevents defaults.
                    unsafe { args.SetHandled(true)? };
                }
                if record {
                    let payload = serde_json::json!({
                        "key":" ","code":"Space","altKey":true,
                        "ctrlKey":pressed(VK_CONTROL.0 as i32),
                        "shiftKey":pressed(VK_SHIFT.0 as i32),
                        "metaKey":pressed(VK_LWIN.0 as i32) || pressed(VK_RWIN.0 as i32),
                    });
                    let target = app.clone();
                    // Leave the synchronous WebView2 accelerator callback before dispatching JS.
                    tauri::async_runtime::spawn(async move {
                        if owner.as_deref() == Some("main") {
                            let _ = target.emit_to("main", "shortcut-recorded", payload);
                        } else {
                            crate::management::emit(&target, "shortcut-recorded", payload);
                        }
                    });
                }
                Ok(())
            }));
            let mut token = 0;
            let result = unsafe {
                platform
                    .controller()
                    .add_AcceleratorKeyPressed(&handler, &mut token)
            };
            let _ = sender.send(result.map_err(|error| error.to_string()));
        })
        .map_err(|error| error.to_string())?;
    receiver.recv().map_err(|error| error.to_string())?
}

#[cfg(not(windows))]
pub fn attach(_webview: &Webview) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alt_space_is_only_intercepted_while_recording() {
        let mut capture = Capture::default();
        assert_eq!(capture.key(0x20, true, false, true), (false, false));
        capture.active = true;
        assert_eq!(capture.key(0x12, true, false, true), (false, false));
        assert_eq!(capture.key(0x41, true, false, true), (false, false));
        assert_eq!(capture.key(0x20, true, false, false), (false, false));
        assert_eq!(capture.key(0x20, true, false, true), (true, true));
    }

    #[test]
    fn repeats_and_key_release_do_not_record_twice_or_open_the_menu_after_blur() {
        let mut capture = Capture {
            active: true,
            ..Capture::default()
        };
        assert_eq!(capture.key(0x20, true, false, true), (true, true));
        capture.active = false;
        assert_eq!(capture.key(0x20, true, true, true), (true, false));
        assert_eq!(capture.key(0x20, false, false, true), (true, false));
        assert_eq!(capture.key(0x12, false, false, false), (true, false));
        assert_eq!(capture.key(0x12, true, false, true), (false, false));
        assert_eq!(capture.key(0x12, false, false, false), (false, false));
        assert_eq!(capture.key(0x20, true, false, true), (false, false));
    }

    #[test]
    fn a_new_press_after_a_missed_release_does_not_swallow_normal_input() {
        let mut capture = Capture {
            active: true,
            ..Capture::default()
        };
        assert_eq!(capture.key(0x20, true, false, true), (true, true));
        capture.active = false;
        assert_eq!(capture.key(0x20, true, false, false), (false, false));
    }
}

#[cfg(all(test, windows, feature = "acceptance-tests"))]
mod native_test;
