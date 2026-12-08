use serde::{Deserialize, Serialize};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowContext {
    pub handle: String,
    pub pid: u32,
    pub app: String,
    pub path: String,
    pub title: String,
    pub class_name: String,
    pub bounds: WindowBounds,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explorer_directory: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct WindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

static LAST: OnceLock<Mutex<Option<WindowContext>>> = OnceLock::new();

pub fn capture() {
    if let Some(context) = foreground() {
        *LAST.get_or_init(Mutex::default).lock().unwrap() = Some(context);
    }
}

pub fn current() -> Option<WindowContext> {
    LAST.get_or_init(Mutex::default)
        .lock()
        .unwrap()
        .clone()
        .filter(valid)
}

pub fn remember(context: Option<WindowContext>) {
    *LAST.get_or_init(Mutex::default).lock().unwrap() = context.filter(valid);
}

#[cfg(windows)]
pub fn valid(context: &WindowContext) -> bool {
    use windows::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsWindow},
    };
    let Ok(handle) = context.handle.parse::<isize>() else {
        return false;
    };
    let hwnd = HWND(handle as *mut _);
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        IsWindow(Some(hwnd)).as_bool() && pid == context.pid
    }
}

#[cfg(windows)]
pub fn foreground() -> Option<WindowContext> {
    use windows::{
        Win32::{
            Foundation::{CloseHandle, RECT},
            System::Threading::{
                GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
            },
            UI::WindowsAndMessaging::{
                GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowTextW,
                GetWindowThreadProcessId,
            },
        },
        core::PWSTR,
    };
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == GetCurrentProcessId() {
            return None;
        }
        let mut title = [0u16; 4096];
        let length = GetWindowTextW(hwnd, &mut title);
        let title = String::from_utf16_lossy(&title[..length.max(0) as usize]);
        let mut class = [0u16; 256];
        let length = GetClassNameW(hwnd, &mut class);
        let class_name = String::from_utf16_lossy(&class[..length.max(0) as usize]);
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = [0u16; 32768];
        let mut length = buffer.len() as u32;
        let result = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        );
        let _ = CloseHandle(process);
        result.ok()?;
        let path = String::from_utf16_lossy(&buffer[..length as usize]);
        let app = std::path::Path::new(&path)
            .file_name()?
            .to_string_lossy()
            .into_owned();
        let mut bounds = RECT::default();
        GetWindowRect(hwnd, &mut bounds).ok()?;
        Some(WindowContext {
            handle: (hwnd.0 as isize).to_string(),
            pid,
            app,
            path,
            title,
            class_name,
            explorer_directory: None,
            bounds: WindowBounds {
                x: bounds.left,
                y: bounds.top,
                width: bounds.right - bounds.left,
                height: bounds.bottom - bounds.top,
            },
        })
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn foreground() -> Option<WindowContext> {
    None
}
#[cfg(not(any(windows, target_os = "macos")))]
pub fn valid(_: &WindowContext) -> bool {
    false
}

#[cfg(target_os = "macos")]
pub use crate::platform::accessibility::{foreground, valid};
