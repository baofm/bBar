use crate::storage::Result;
use std::{
    os::windows::io::{FromRawHandle, OwnedHandle},
    path::Path,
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
}
