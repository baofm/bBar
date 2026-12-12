use super::{PanelState, request_open_with_source};
use crate::{storage::Result, system_context::WindowContext};
use std::{
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager};
use windows::Win32::{
    Foundation::{LPARAM, LRESULT, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP,
        MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT,
        SendInput,
    },
    UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageW, KillTimer, MSG,
        MSLLHOOKSTRUCT, PostThreadMessageW, SetTimer, SetWindowsHookExW, TranslateMessage,
        UnhookWindowsHookEx, WH_MOUSE_LL, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE, WM_QUIT,
        WM_RBUTTONDOWN, WM_RBUTTONUP, WM_TIMER, WM_XBUTTONDOWN, WM_XBUTTONUP,
    },
};

static APP: OnceLock<AppHandle> = OnceLock::new();
static THREAD: AtomicU32 = AtomicU32::new(0);
static TIMER: AtomicUsize = AtomicUsize::new(0);
static TRACKING: AtomicBool = AtomicBool::new(false);
static GESTURE: Mutex<Option<Gesture>> = Mutex::new(None);
const REPLAY: usize = 0x4254504C;
const REPLAY_MESSAGE: u32 = 0x8001;

struct Gesture {
    button: u32,
    started: Instant,
    position: (i32, i32),
    window: isize,
    source: WindowContext,
    hold: bool,
    hold_delay: Duration,
    cancelled: bool,
    fired: bool,
    forwarded: bool,
}

fn replay(button: u32, states: &[bool]) {
    let inputs: Vec<_> = states
        .iter()
        .map(|down| {
            let flag = match (button, *down) {
                (1, true) => MOUSEEVENTF_MIDDLEDOWN,
                (1, false) => MOUSEEVENTF_MIDDLEUP,
                (2, true) => MOUSEEVENTF_RIGHTDOWN,
                (2, false) => MOUSEEVENTF_RIGHTUP,
                (_, true) => MOUSEEVENTF_XDOWN,
                (_, false) => MOUSEEVENTF_XUP,
            };
            INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dwFlags: flag,
                        mouseData: if button >= 3 { button - 2 } else { 0 },
                        dwExtraInfo: REPLAY,
                        ..Default::default()
                    },
                },
            }
        })
        .collect();
    unsafe {
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

fn queue_replay(button: u32, click: bool) {
    let _ = unsafe {
        PostThreadMessageW(
            THREAD.load(Ordering::SeqCst),
            REPLAY_MESSAGE,
            WPARAM(button as usize),
            LPARAM(isize::from(click)),
        )
    };
}

fn button(message: u32, data: u32) -> Option<(u32, bool)> {
    match message {
        WM_MBUTTONDOWN => Some((1, true)),
        WM_MBUTTONUP => Some((1, false)),
        WM_RBUTTONDOWN => Some((2, true)),
        WM_RBUTTONUP => Some((2, false)),
        WM_XBUTTONDOWN => Some((if data >> 16 == 1 { 3 } else { 4 }, true)),
        WM_XBUTTONUP => Some((if data >> 16 == 1 { 3 } else { 4 }, false)),
        _ => None,
    }
}

unsafe extern "system" fn hook(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code < 0 {
        return unsafe { CallNextHookEx(None, code, message, data) };
    }
    let event = unsafe { &*(data.0 as *const MSLLHOOKSTRUCT) };
    if event.dwExtraInfo == REPLAY {
        return unsafe { CallNextHookEx(None, code, message, data) };
    }
    let kind = message.0 as u32;
    if kind == WM_MOUSEMOVE {
        if !TRACKING.load(Ordering::Relaxed) {
            return unsafe { CallNextHookEx(None, code, message, data) };
        }
        let mut gesture = GESTURE.lock().unwrap();
        if let Some(gesture) = gesture.as_mut()
            && ((event.pt.x - gesture.position.0).abs() > 10
                || (event.pt.y - gesture.position.1).abs() > 10)
        {
            gesture.cancelled = true;
            if gesture.hold && !gesture.fired && !gesture.forwarded {
                gesture.forwarded = true;
                queue_replay(gesture.button, false);
            }
        }
    } else if let Some((button, down)) = button(kind, event.mouseData) {
        let mut gesture = GESTURE.lock().unwrap();
        if !down {
            if gesture
                .as_ref()
                .is_some_and(|gesture| gesture.button == button)
            {
                let ended = gesture.take().unwrap();
                TRACKING.store(false, Ordering::Release);
                let _ = unsafe { KillTimer(None, TIMER.swap(0, Ordering::SeqCst)) };
                let same_window = unsafe { GetForegroundWindow().0 as isize } == ended.window;
                let suppress = !ended.forwarded;
                if ended.hold && !ended.fired && !ended.forwarded && same_window {
                    queue_replay(button, true);
                }
                if !ended.hold && !ended.cancelled && same_window {
                    let settings = APP
                        .get()
                        .unwrap()
                        .state::<PanelState>()
                        .settings
                        .lock()
                        .unwrap()
                        .clone();
                    if settings.master_enabled && settings.enabled {
                        drop(gesture);
                        request_open_with_source(APP.get().unwrap(), false, Some(ended.source));
                    } else {
                        queue_replay(button, true);
                    }
                }
                if suppress {
                    return LRESULT(1);
                }
            }
        } else {
            let app = APP.get().unwrap();
            let settings = app.state::<PanelState>().settings.lock().unwrap().clone();
            let target = if settings.trigger.starts_with("middle-") {
                1
            } else if settings.trigger.starts_with("right-") {
                2
            } else if settings.trigger.starts_with("back-") {
                3
            } else {
                4
            };
            if settings.master_enabled
                && settings.enabled
                && button == target
                && let Some(source) =
                    crate::system_context::foreground().filter(|source| !settings.blocked(source))
            {
                let hold = settings.trigger.ends_with("hold");
                let window = source.handle.parse().unwrap();
                *gesture = Some(Gesture {
                    button,
                    started: Instant::now(),
                    position: (event.pt.x, event.pt.y),
                    window,
                    source,
                    hold,
                    hold_delay: Duration::from_millis(settings.hold_delay_ms),
                    cancelled: false,
                    fired: false,
                    forwarded: false,
                });
                TRACKING.store(true, Ordering::Release);
                if hold {
                    TIMER.store(unsafe { SetTimer(None, 0, 30, None) }, Ordering::SeqCst);
                }
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, message, data) }
}

fn tick() {
    let mut gesture = GESTURE.lock().unwrap();
    if let Some(gesture) = gesture.as_mut()
        && gesture.hold
        && !gesture.fired
        && !gesture.cancelled
        && gesture.started.elapsed() >= gesture.hold_delay
    {
        if unsafe { GetForegroundWindow().0 as isize } != gesture.window {
            gesture.cancelled = true;
            return;
        }
        let state = APP.get().unwrap().state::<PanelState>();
        let settings = state.settings.lock().unwrap();
        if !settings.master_enabled || !settings.enabled {
            gesture.cancelled = true;
            return;
        }
        drop(settings);
        gesture.fired = true;
        let source = gesture.source.clone();
        request_open_with_source(APP.get().unwrap(), false, Some(source));
    }
}

pub fn start(app: AppHandle) -> Result<()> {
    APP.set(app).map_err(|_| "鼠标触发服务已启动".to_string())?;
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("super-panel-mouse".into())
        .spawn(move || unsafe {
            THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
            let hook = match SetWindowsHookExW(WH_MOUSE_LL, Some(hook), None, 0) {
                Ok(hook) => hook,
                Err(error) => {
                    let _ = sender.send(Err(error.to_string()));
                    return;
                }
            };
            let _ = sender.send(Ok(()));
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                if message.message == REPLAY_MESSAGE {
                    replay(
                        message.wParam.0 as u32,
                        if message.lParam.0 == 1 {
                            &[true, false]
                        } else {
                            &[true]
                        },
                    );
                } else if message.message == WM_TIMER {
                    tick();
                }
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            let _ = KillTimer(None, TIMER.swap(0, Ordering::SeqCst));
            let _ = UnhookWindowsHookEx(hook);
        })
        .map_err(|e| e.to_string())?;
    receiver.recv().map_err(|e| e.to_string())?
}

pub fn stop() {
    let thread = THREAD.swap(0, Ordering::SeqCst);
    if thread != 0 {
        let _ = unsafe { PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
    }
}
