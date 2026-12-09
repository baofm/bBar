use crate::{
    commands::AppState,
    models::ActivePlugin,
    sdk::{Error, Result},
};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};
use windows::{
    Win32::{
        Foundation::HWND,
        System::Com::{
            CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance,
            CoInitializeEx, CoUninitialize,
        },
    },
    core::{Interface, PCWSTR},
};

struct Apartment(bool);
impl Apartment {
    fn new() -> Self {
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}
fn io(error: impl std::fmt::Display) -> Error {
    Error::new("IO_ERROR", error.to_string())
}
fn field<'a>(payload: &'a Value, name: &str) -> Result<&'a str> {
    payload
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::invalid(format!("缺少 {name}")))
}
fn target() -> Result<crate::system_context::WindowContext> {
    crate::system_context::current().ok_or_else(|| Error::new("NOT_FOUND", "原活动窗口已关闭"))
}

pub fn request(
    app: &AppHandle,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
) -> Result<Value> {
    if !active.permissions.iter().any(|p| p == "system:context") {
        return Err(Error::denied());
    }
    match method {
        "desktop.deviceId" => {
            use rusqlite::OptionalExtension;
            use sha2::{Digest, Sha256};
            let state = app.state::<AppState>();
            let store = state.store.lock().unwrap();
            let id: Option<String> = store
                .db
                .query_row(
                    "SELECT value FROM metadata WHERE key='installation.id'",
                    [],
                    |row| row.get(0),
                )
                .optional()
                .map_err(io)?;
            let id = match id {
                Some(id) => id,
                None => {
                    let id = uuid::Uuid::new_v4().to_string();
                    store
                        .db
                        .execute(
                            "INSERT INTO metadata(key,value) VALUES('installation.id',?1)",
                            [&id],
                        )
                        .map_err(io)?;
                    id
                }
            };
            Ok(json!(format!(
                "{:x}",
                Sha256::digest(format!("{id}:{}", active.plugin_id))
            )))
        }
        "desktop.fileIcon" => Ok(json!(crate::apps::icon(
            &active.files.path(field(&payload, "id")?)?
        ))),
        "desktop.explorerDirectory" => explorer_directory(&target()?),
        "desktop.browserUrl" => browser_url(&target()?),
        "desktop.focusWindow" | "desktop.moveWindow" => {
            if !active.permissions.iter().any(|p| p == "input:simulate") {
                return Err(Error::denied());
            }
            let context = target()?;
            if method == "desktop.focusWindow" {
                crate::desktop_services::restore(&context)?;
            } else {
                use windows::Win32::UI::WindowsAndMessaging::{
                    SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos,
                };
                let number = |key| {
                    payload
                        .get(key)
                        .and_then(Value::as_i64)
                        .and_then(|v| i32::try_from(v).ok())
                        .ok_or_else(|| Error::invalid(format!("缺少整数 {key}")))
                };
                let width = number("width")?;
                let height = number("height")?;
                if width < 64 || height < 64 || width > 32768 || height > 32768 {
                    return Err(Error::invalid("窗口尺寸无效"));
                }
                let hwnd = HWND(context.handle.parse::<isize>().map_err(io)? as *mut _);
                unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        number("x")?,
                        number("y")?,
                        width,
                        height,
                        SWP_NOACTIVATE | SWP_NOZORDER,
                    )
                }
                .map_err(io)?;
            }
            Ok(Value::Null)
        }
        _ => Err(Error::new("UNSUPPORTED", "未知系统上下文服务")),
    }
}
pub(crate) fn explorer_directory(context: &crate::system_context::WindowContext) -> Result<Value> {
    use windows::Win32::{
        System::Variant::VARIANT,
        UI::Shell::{IShellWindows, IWebBrowserApp, ShellWindows},
    };
    if !context.app.eq_ignore_ascii_case("explorer.exe") {
        return Err(Error::new("UNSUPPORTED", "原活动窗口不是资源管理器"));
    }
    let _com = Apartment::new();
    unsafe {
        let shell: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).map_err(io)?;
        for index in 0..shell.Count().map_err(io)? {
            let browser = shell
                .Item(&VARIANT::from(index))
                .and_then(|item| item.cast::<IWebBrowserApp>());
            let Ok(browser) = browser else { continue };
            if browser.HWND().map_err(io)?.0.to_string() != context.handle {
                continue;
            }
            let location = browser.LocationURL().map_err(io)?.to_string();
            let url = tauri::Url::parse(&location)
                .map_err(|_| Error::new("UNSUPPORTED", "资源管理器当前显示的是虚拟目录"))?;
            let path = url
                .to_file_path()
                .map_err(|_| Error::new("UNSUPPORTED", "资源管理器当前显示的是虚拟目录"))?;
            return Ok(json!(path.to_string_lossy()));
        }
    }
    Err(Error::new("NOT_FOUND", "没有找到对应资源管理器目录"))
}
fn browser_url(context: &crate::system_context::WindowContext) -> Result<Value> {
    use windows::Win32::{System::Variant::VARIANT, UI::Accessibility::*};
    if !["msedge.exe", "chrome.exe", "brave.exe", "firefox.exe"]
        .contains(&context.app.to_ascii_lowercase().as_str())
    {
        return Err(Error::new(
            "UNSUPPORTED",
            "当前仅支持 Edge、Chrome、Brave、Firefox 的地址栏",
        ));
    }
    let _com = Apartment::new();
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).map_err(io)?;
        let hwnd = HWND(context.handle.parse::<isize>().map_err(io)? as *mut _);
        let root = automation.ElementFromHandle(hwnd).map_err(io)?;
        let condition = automation
            .CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_EditControlTypeId.0),
            )
            .map_err(io)?;
        let edits = root.FindAll(TreeScope_Subtree, &condition).map_err(io)?;
        for index in 0..edits.Length().map_err(io)?.min(256) {
            let edit = edits.GetElement(index).map_err(io)?;
            let name = edit.CurrentName().map_err(io)?.to_string().to_lowercase();
            let id = edit.CurrentAutomationId().map_err(io)?.to_string();
            if !(name.contains("address")
                || name.contains("地址")
                || name.contains("搜索或输入网址")
                || id == "urlbar-input")
            {
                continue;
            }
            if let Ok(value) =
                edit.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            {
                let value = value.CurrentValue().map_err(io)?.to_string();
                if value.trim().is_empty() {
                    return Ok(Value::Null);
                }
                return Ok(json!(value));
            }
        }
    }
    Err(Error::new(
        "UNSUPPORTED",
        "该浏览器未向系统辅助功能提供地址栏",
    ))
}

pub fn locale() -> String {
    let mut buffer = [0u16; 85];
    let count = unsafe { windows::Win32::Globalization::GetUserDefaultLocaleName(&mut buffer) };
    if count > 0 {
        String::from_utf16_lossy(&buffer[..count as usize - 1])
    } else {
        "und".into()
    }
}
pub fn beep() -> Result<()> {
    unsafe {
        windows::Win32::System::Diagnostics::Debug::MessageBeep(
            windows::Win32::UI::WindowsAndMessaging::MB_OK,
        )
    }
    .map_err(io)
}
pub fn open_url(url: &str) -> Result<()> {
    let parsed = tauri::Url::parse(url).map_err(|e| Error::invalid(e.to_string()))?;
    if !["http", "https", "mailto", "ms-settings", "calculator"].contains(&parsed.scheme())
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(Error::invalid(
            "允许 http/https/mailto/ms-settings/calculator 协议",
        ));
    }
    if crate::apps::shell_execute_via_explorer(
        url,
        None,
        None,
        None,
        windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL.0,
    )
    .is_ok()
    {
        return Ok(());
    }
    let wide: Vec<_> = url.encode_utf16().chain(Some(0)).collect();
    let result = unsafe {
        windows::Win32::UI::Shell::ShellExecuteW(
            None,
            PCWSTR::null(),
            PCWSTR(wide.as_ptr()),
            None,
            None,
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        )
    };
    if result.0 as isize <= 32 {
        return Err(Error::new("IO_ERROR", "系统未能打开该链接"));
    }
    Ok(())
}
