use crate::storage::Result;
use std::{
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::Path,
    sync::{
        LazyLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tauri::{AppHandle, Manager, Window};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, MODULEENTRY32W, Module32FirstW, Module32NextW, TH32CS_SNAPMODULE,
    },
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            DefWindowProcW, GA_ROOT, GetAncestor, GetForegroundWindow, IsWindowVisible,
            PostMessageW, RegisterWindowMessageW, WA_INACTIVE, WM_ACTIVATE, WM_NCACTIVATE,
            WM_NCDESTROY, WM_SHOWWINDOW,
        },
    },
};
use windows::core::w;

const SUBCLASS_ID: usize = 0x42544643;
static RELEASE_ACTIVE_FRAME: LazyLock<u32> =
    LazyLock::new(|| unsafe { RegisterWindowMessageW(w!("bBar.ReleaseActiveFrame")) });

// DWM draws desktop acrylic as a solid fill while a window is inactive. Keep the
// active frame while the blur-hide check decides whether the launcher hides.
// Only the single main window installs this subclass, so one shared state is enough.
static ACTIVE_FRAME: ActiveFrame = ActiveFrame {
    epoch: AtomicU64::new(0),
    held: AtomicBool::new(false),
};

#[derive(Default)]
struct ActiveFrame {
    epoch: AtomicU64,
    held: AtomicBool,
}

impl ActiveFrame {
    // Marks the frame as held after WM_NCACTIVATE(FALSE).
    fn hold(&self) {
        self.held.store(true, Ordering::Release);
    }

    // Starts a blur-hide decision; the returned epoch is passed to its release.
    fn begin_blur(&self) -> u64 {
        let epoch = self.epoch.fetch_add(1, Ordering::AcqRel) + 1;
        self.held.store(true, Ordering::Release);
        epoch
    }

    fn activated(&self) {
        self.held.store(false, Ordering::Release);
    }

    // Consumes the hold only when no newer deactivation replaced it.
    fn release(&self, epoch: u64) -> bool {
        if self.epoch.load(Ordering::Acquire) != epoch {
            return false;
        }
        self.held.swap(false, Ordering::AcqRel)
    }
}

// Called from hide_after_blur at the start of a blur-hide decision.
pub(super) fn begin_blur() -> u64 {
    ACTIVE_FRAME.begin_blur()
}

// Called from the blur-hide task once the launcher stays visible and inactive.
pub(super) fn release_active_frame(app: &AppHandle, epoch: u64) {
    let Some(window) = app.get_window("main") else {
        return;
    };
    let Ok(handle) = window.hwnd() else {
        return;
    };
    if *RELEASE_ACTIVE_FRAME != 0 {
        let _ = unsafe {
            PostMessageW(
                Some(HWND(handle.0)),
                *RELEASE_ACTIVE_FRAME,
                WPARAM(epoch as usize),
                LPARAM(0),
            )
        };
    }
}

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
    } else if message == WM_NCACTIVATE {
        if wparam.0 != 0 {
            ACTIVE_FRAME.activated();
            return unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
        }
        // Forward the real deactivation to Tao so focus tracking and
        // Focused(false) events stay correct, then restore the active frame:
        // DWM otherwise fades the acrylic to a solid fill while the blur-hide
        // check is pending. The launcher is hidden before that pause ends.
        let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
        ACTIVE_FRAME.hold();
        return unsafe {
            let _ = DefWindowProcW(hwnd, WM_NCACTIVATE, WPARAM(1), LPARAM(-1));
            result
        };
    } else if message == WM_SHOWWINDOW {
        // Hiding ends the visible period: drop any hold so the next show starts
        // with the real activation state instead of a stale active frame.
        if wparam.0 == 0 {
            ACTIVE_FRAME.activated();
        }
    } else if message == *RELEASE_ACTIVE_FRAME {
        if ACTIVE_FRAME.release(wparam.0 as u64) {
            let foreground = unsafe { GetAncestor(GetForegroundWindow(), GA_ROOT) };
            let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
            if visible && foreground != hwnd {
                // The blur-hide check kept the launcher visible, so draw the
                // normal inactive appearance now that no auto-hide is pending.
                unsafe {
                    let _ = DefWindowProcW(hwnd, WM_NCACTIVATE, WPARAM(0), LPARAM(-1));
                }
            }
        }
        return LRESULT(0);
    } else if message == WM_NCDESTROY {
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(activation), id);
            drop(Box::from_raw(data as *mut AppHandle));
        }
    }
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

pub(super) fn outside_launcher(main: &Window) -> Option<isize> {
    let foreground = unsafe { GetAncestor(GetForegroundWindow(), GA_ROOT) };
    // A tap can activate the ball before its pointerup toggles the launcher.
    (!foreground.is_invalid()
        && main.hwnd().is_ok_and(|hwnd| hwnd.0 != foreground.0)
        && main
            .app_handle()
            .get_window(crate::wake::LABEL)
            .and_then(|ball| ball.hwnd().ok())
            .is_none_or(|hwnd| hwnd.0 != foreground.0))
    .then_some(foreground.0 as isize)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Blur {
    Hide,
    Keep,
    Wait,
}

#[derive(Default)]
pub(super) struct PromptWait(Option<(isize, String)>);

impl PromptWait {
    pub(super) fn check(
        &mut self,
        foreground: Option<isize>,
        session: Option<String>,
        is_prompt: impl FnOnce(isize) -> bool,
    ) -> Blur {
        let Some(hwnd) = foreground else {
            return Blur::Keep;
        };
        if let Some((dialog, token)) = &self.0 {
            if session.as_ref() != Some(token) {
                return Blur::Keep;
            }
            if hwnd == *dialog {
                return Blur::Wait;
            }
        }
        if let Some(token) = session
            && is_prompt(hwnd)
        {
            self.0 = Some((hwnd, token));
            Blur::Wait
        } else {
            Blur::Hide
        }
    }
}

// The Windows firewall UI can appear after the native request has returned.
// Its COM host is shared with other dialogs, and the caption is localized.
pub(super) fn firewall_prompt(hwnd: isize) -> bool {
    let Some(context) = crate::system_context::foreground() else {
        return false;
    };
    let Some(root) = std::env::var_os("SystemRoot") else {
        return false;
    };
    let system = Path::new(&root).join("System32");
    if context.handle != hwnd.to_string()
        || !Path::new(&context.path)
            .parent()
            .is_some_and(|dir| dir.as_os_str().eq_ignore_ascii_case(system.as_os_str()))
    {
        return false;
    }
    has_firewall_ui(context.pid, &system)
}

fn has_firewall_ui(pid: u32, system: &Path) -> bool {
    let expected = system.join("FirewallUX.dll");
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, pid) else {
            return false;
        };
        let _owned = OwnedHandle::from_raw_handle(snapshot.0);
        let mut entry = MODULEENTRY32W {
            dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32,
            ..Default::default()
        };
        let mut next = Module32FirstW(snapshot, &mut entry);
        while next.is_ok() {
            let end = entry
                .szExePath
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(entry.szExePath.len());
            if Path::new(&String::from_utf16_lossy(&entry.szExePath[..end]))
                .as_os_str()
                .eq_ignore_ascii_case(expected.as_os_str())
            {
                return true;
            }
            next = Module32NextW(snapshot, &mut entry);
        }
        false
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn page() -> Option<String> {
        Some("page".into())
    }

    #[test]
    fn normal_blur_does_not_defer_hiding() {
        let mut wait = PromptWait::default();
        assert_eq!(wait.check(Some(1), None, |_| unreachable!()), Blur::Hide);
        assert_eq!(wait.check(Some(1), page(), |_| false), Blur::Hide);
        assert_eq!(wait.check(None, page(), |_| unreachable!()), Blur::Keep);
    }

    #[test]
    fn prompt_keeps_page_visible_until_focus_returns_or_user_switches() {
        let mut wait = PromptWait::default();
        assert_eq!(wait.check(Some(1), page(), |_| true), Blur::Wait);
        assert_eq!(wait.check(Some(1), page(), |_| unreachable!()), Blur::Wait);
        assert_eq!(wait.check(Some(2), page(), |_| false), Blur::Hide);
        assert_eq!(wait.check(None, page(), |_| unreachable!()), Blur::Keep);
    }

    #[test]
    fn pending_blur_cannot_hide_a_different_session() {
        let mut wait = PromptWait::default();
        assert_eq!(wait.check(Some(1), page(), |_| true), Blur::Wait);
        assert_eq!(wait.check(Some(2), None, |_| unreachable!()), Blur::Keep);
        assert_eq!(
            wait.check(Some(2), Some("new".into()), |_| unreachable!()),
            Blur::Keep
        );
    }

    #[test]
    fn stale_blur_task_cannot_release_a_newer_hold() {
        let frame = ActiveFrame::default();
        let first = frame.begin_blur();
        let second = frame.begin_blur();
        assert!(
            !frame.release(first),
            "stale task must not release the hold"
        );
        assert!(frame.held.load(Ordering::Acquire));
        assert!(frame.release(second));
        assert!(!frame.held.load(Ordering::Acquire));
    }

    #[test]
    fn activation_drops_the_hold_and_skips_the_release() {
        let frame = ActiveFrame::default();
        let epoch = frame.begin_blur();
        frame.activated();
        assert!(!frame.held.load(Ordering::Acquire));
        assert!(!frame.release(epoch));
    }

    #[test]
    fn held_frame_is_released_only_once() {
        let frame = ActiveFrame::default();
        let epoch = frame.begin_blur();
        assert!(frame.release(epoch));
        assert!(!frame.release(epoch));
        assert!(!frame.held.load(Ordering::Acquire));
    }
}
