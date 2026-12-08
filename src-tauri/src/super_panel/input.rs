use super::Payload;
use crate::{plugin_input::Selection, storage::Result, system_context::WindowContext};

pub fn clipboard() -> Result<Payload> {
    let selection = Selection::clipboard().map_err(|e| e.to_string())?;
    let text = if selection.is_none() {
        arboard::Clipboard::new()
            .map_err(|e| e.to_string())?
            .get_text()
            .unwrap_or_default()
    } else {
        String::new()
    };
    if text.len() > 1024 * 1024 {
        return Err("选中文字超过 1 MB，请在插件中打开".into());
    }
    Ok(Payload { text, selection })
}

#[cfg(windows)]
pub async fn capture(source: &WindowContext) -> Result<Payload> {
    use windows::Win32::{
        System::DataExchange::{GetClipboardOwner, GetClipboardSequenceNumber},
        UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
        },
        UI::WindowsAndMessaging::GetWindowThreadProcessId,
    };
    let modifiers_released = || {
        [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN]
            .iter()
            .all(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } >= 0)
    };
    let source_active = || {
        crate::system_context::foreground().is_some_and(|current| current.handle == source.handle)
    };
    let source_owns_clipboard = || unsafe {
        let mut owner = 0;
        if let Ok(window) = GetClipboardOwner() {
            GetWindowThreadProcessId(window, Some(&mut owner));
        }
        owner == source.pid
    };
    // Wait for a global shortcut chord to be released before sending Ctrl+C.
    for _ in 0..40 {
        if modifiers_released() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    if !source_active() {
        return Ok(Payload::default());
    }
    if !modifiers_released() {
        return Err("请释放快捷键后重新呼出面板".into());
    }
    let before_snapshot = unsafe { GetClipboardSequenceNumber() };
    let original = crate::routing::snapshot_clipboard().map_err(|e| e.to_string())?;
    let before = unsafe { GetClipboardSequenceNumber() };
    if before != before_snapshot {
        return Err("剪贴板正在变化，请重新呼出面板".into());
    }
    crate::desktop_services::simulate(&serde_json::json!({"type":"keys","keys":["CTRL","C"]}))
        .map_err(|e| e.to_string())?;
    let mut copied = before;
    for _ in 0..16 {
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        copied = unsafe { GetClipboardSequenceNumber() };
        if copied != before {
            break;
        }
    }
    if copied == before {
        return Ok(Payload::default());
    }
    if !source_active() || !source_owns_clipboard() {
        return Err("来源窗口或剪贴板发生变化，已保留当前内容".into());
    }
    let payload = clipboard();
    let _clipboard = clipboard_win::Clipboard::new_attempts(10).map_err(|e| e.to_string())?;
    if unsafe { GetClipboardSequenceNumber() } != copied
        || !source_active()
        || !source_owns_clipboard()
    {
        return Err("剪贴板在采集期间发生变化，已保留新内容".into());
    }
    clipboard_win::raw::empty().map_err(|e| e.to_string())?;
    for (format, bytes) in original {
        clipboard_win::raw::set_without_clear(format, &bytes).map_err(|e| e.to_string())?;
    }
    payload
}

#[cfg(not(any(windows, target_os = "macos")))]
pub async fn capture(_: &WindowContext) -> Result<Payload> {
    Err("当前系统不支持选中内容采集".into())
}

#[cfg(target_os = "macos")]
pub async fn capture(source: &WindowContext) -> Result<Payload> {
    let source = source.clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::platform::accessibility::selected_text(&source)
            .map(|text| Payload {
                text,
                selection: None,
            })
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}
