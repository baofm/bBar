use super::gesture::KeyboardGesture;
use crate::storage::Result;
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicBool, AtomicU32, Ordering},
};
use tauri::{AppHandle, Webview};
use windows::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, GetKeyState, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
        },
        WindowsAndMessaging::{
            CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageTime, GetMessageW,
            KBDLLHOOKSTRUCT, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
            TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN,
            WM_KEYUP, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_QUIT, WM_RBUTTONDOWN, WM_SYSKEYDOWN,
            WM_SYSKEYUP, WM_XBUTTONDOWN,
        },
    },
};

static APP: OnceLock<AppHandle> = OnceLock::new();
static THREAD: AtomicU32 = AtomicU32::new(0);
static ENABLED: AtomicBool = AtomicBool::new(false);
static TRACE: AtomicBool = AtomicBool::new(false);
static WORKER: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
static GESTURE: Mutex<Option<KeyboardGesture>> = Mutex::new(None);
const WAKE_MESSAGE: u32 = 0x8002;

unsafe extern "system" fn key_hook(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0 && ENABLED.load(Ordering::Relaxed) {
        let kind = message.0 as u32;
        if matches!(kind, WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP) {
            let event = unsafe { &*(data.0 as *const KBDLLHOOKSTRUCT) };
            let down = matches!(kind, WM_KEYDOWN | WM_SYSKEYDOWN);
            input(event.vkCode, down, event.time, true);
        }
    }
    unsafe { CallNextHookEx(None, code, message, data) }
}

pub fn attach(webview: &Webview) -> Result<()> {
    use webview2_com::{AcceleratorKeyPressedEventHandler, Microsoft::Web::WebView2::Win32::*};

    let (sender, receiver) = std::sync::mpsc::channel();
    webview
        .with_webview(move |platform| {
            let handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                if !ENABLED.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                let mut key = 0;
                let mut status = COREWEBVIEW2_PHYSICAL_KEY_STATUS::default();
                unsafe {
                    args.KeyEventKind(&mut kind)?;
                    args.VirtualKey(&mut key)?;
                    args.PhysicalKeyStatus(&mut status)?;
                }
                local_key(
                    key,
                    kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                        || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN,
                    status.IsExtendedKey.as_bool(),
                );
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

fn local_key(key: u32, down: bool, extended: bool) {
    if ENABLED.load(Ordering::Relaxed) {
        let key = if key == 0x11 {
            if extended { 0xa3 } else { 0xa2 }
        } else {
            key
        };
        input(key, down, unsafe { GetMessageTime() } as u32, false);
    }
}

fn input(key: u32, down: bool, time: u32, global: bool) {
    let control = matches!(key, 0x11 | 0xa2 | 0xa3);
    let foreground = unsafe { GetForegroundWindow() }.0 as isize;
    let modifier_held = down
        && control
        && [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
            .iter()
            .any(|key| unsafe {
                (if global {
                    GetAsyncKeyState(key.0 as i32)
                } else {
                    GetKeyState(key.0 as i32)
                }) < 0
            });
    let fired = GESTURE
        .lock()
        .unwrap()
        .get_or_insert_with(KeyboardGesture::default)
        .key(key, down, time, foreground, global, modifier_held);
    if TRACE.load(Ordering::Relaxed) {
        crate::host_error!(
            "[wake] input global={global} control={control} down={down} foreground={foreground:x} time={time} fired={fired}"
        );
    }
    if fired {
        let _ = unsafe {
            PostThreadMessageW(
                THREAD.load(Ordering::Relaxed),
                WAKE_MESSAGE,
                WPARAM(0),
                LPARAM(0),
            )
        };
    }
}

unsafe extern "system" fn mouse_hook(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code >= 0
        && ENABLED.load(Ordering::Relaxed)
        && matches!(
            message.0 as u32,
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
        )
        && let Some(gesture) = GESTURE.lock().unwrap().as_mut()
    {
        if TRACE.load(Ordering::Relaxed) {
            crate::host_error!("[wake] mouse interrupted gesture");
        }
        gesture.interrupt();
    }
    unsafe { CallNextHookEx(None, code, message, data) }
}

pub fn configure(app: &AppHandle, enabled: bool) -> Result<()> {
    TRACE.store(
        cfg!(debug_assertions) && std::env::var_os("BBAR_TRACE_WAKE").is_some(),
        Ordering::Relaxed,
    );
    if enabled {
        start(app)?;
    }
    ENABLED.store(enabled, Ordering::SeqCst);
    *GESTURE.lock().unwrap() = Some(KeyboardGesture::default());
    if TRACE.load(Ordering::Relaxed) {
        crate::host_error!(
            "[wake] configured enabled={enabled} thread={}",
            THREAD.load(Ordering::SeqCst)
        );
    }
    Ok(())
}

fn start(app: &AppHandle) -> Result<()> {
    let mut worker = WORKER.lock().unwrap();
    if worker.is_some() {
        return Ok(());
    }
    APP.get_or_init(|| app.clone());
    let (sender, receiver) = std::sync::mpsc::channel();
    let handle = std::thread::Builder::new()
        .name("bbar-double-ctrl".into())
        .spawn(move || unsafe {
            let mut message = MSG::default();
            let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
            THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
            let key = match SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook), None, 0) {
                Ok(hook) => hook,
                Err(error) => {
                    THREAD.store(0, Ordering::SeqCst);
                    let _ = sender.send(Err(format!("无法启用双击 Ctrl：{error}")));
                    return;
                }
            };
            let mouse = match SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), None, 0) {
                Ok(hook) => hook,
                Err(error) => {
                    let _ = UnhookWindowsHookEx(key);
                    THREAD.store(0, Ordering::SeqCst);
                    let _ = sender.send(Err(format!("无法启用双击 Ctrl：{error}")));
                    return;
                }
            };
            let _ = sender.send(Ok(()));
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                if message.message == WAKE_MESSAGE && ENABLED.load(Ordering::SeqCst) {
                    if TRACE.load(Ordering::Relaxed) {
                        crate::host_error!("[wake] dispatch wake message");
                    }
                    let app = APP.get().unwrap();
                    let target = app.clone();
                    let _ = app.run_on_main_thread(move || {
                        if !ENABLED.load(Ordering::SeqCst) {
                            return;
                        }
                        let result = crate::windows::toggle(&target, true);
                        if TRACE.load(Ordering::Relaxed) {
                            crate::host_error!("[wake] main-thread toggle result={result:?}");
                        }
                        if let Err(error) = result {
                            crate::host_error!("双击 Ctrl 唤起失败：{error}");
                        }
                    });
                }
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            let _ = UnhookWindowsHookEx(mouse);
            let _ = UnhookWindowsHookEx(key);
            THREAD.store(0, Ordering::SeqCst);
        })
        .map_err(|error| error.to_string())?;
    match receiver.recv().map_err(|error| error.to_string())? {
        Ok(()) => {
            *worker = Some(handle);
            Ok(())
        }
        Err(error) => {
            let _ = handle.join();
            Err(error)
        }
    }
}

pub fn stop() {
    ENABLED.store(false, Ordering::SeqCst);
    let thread = THREAD.load(Ordering::SeqCst);
    if thread != 0 {
        let _ = unsafe { PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
    if let Some(worker) = WORKER.lock().unwrap().take() {
        let _ = worker.join();
    }
}
