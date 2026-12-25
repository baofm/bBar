//! Non-Windows desktop services; unsupported operations never report success.
use crate::{
    models::ActivePlugin,
    sdk::{Error, Result},
};
use serde_json::Value;
use tauri::AppHandle;

pub fn request(
    app: &AppHandle,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
) -> Result<Value> {
    if !active.permissions.iter().any(|p| p == "system:context") {
        return Err(Error::denied());
    }
    if method == "desktop.fileIcon" {
        let id = payload
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::invalid("缺少 id"))?;
        return Ok(serde_json::json!(crate::apps::icon(
            &active.files.path(id)?
        )));
    }
    if method == "desktop.deviceId" {
        use rusqlite::OptionalExtension;
        use sha2::{Digest, Sha256};
        use tauri::Manager;
        let state = app.state::<crate::commands::AppState>();
        let store = state.store.lock().unwrap();
        let id: Option<String> = store
            .db
            .query_row(
                "SELECT value FROM metadata WHERE key='installation.id'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
        let id = if let Some(id) = id {
            id
        } else {
            let id = uuid::Uuid::new_v4().to_string();
            store
                .db
                .execute(
                    "INSERT INTO metadata(key,value) VALUES('installation.id',?1)",
                    [&id],
                )
                .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
            id
        };
        return Ok(serde_json::json!(format!(
            "{:x}",
            Sha256::digest(format!("{id}:{}", active.plugin_id))
        )));
    }
    #[cfg(target_os = "macos")]
    if matches!(method, "desktop.explorerDirectory" | "desktop.browserUrl") {
        crate::platform::accessibility::require()?;
        let target = crate::system_context::current()
            .ok_or_else(|| Error::new("NOT_FOUND", "原活动窗口已关闭或已变化"))?;
        return if method == "desktop.explorerDirectory" {
            explorer_directory(&target)
        } else {
            crate::platform::accessibility::browser_url(&target).map(Value::from)
        };
    }
    #[cfg(target_os = "macos")]
    if ["desktop.focusWindow", "desktop.moveWindow"].contains(&method) {
        if !active.permissions.iter().any(|p| p == "input:simulate") {
            return Err(Error::denied());
        }
        crate::platform::accessibility::require()?;
        let target = crate::system_context::current()
            .ok_or_else(|| Error::new("NOT_FOUND", "原活动窗口已关闭"))?;
        if method == "desktop.focusWindow" {
            crate::platform::accessibility::restore(&target)?;
        } else {
            crate::platform::accessibility::move_window(&target, &payload)?;
        }
        return Ok(Value::Null);
    }
    Err(Error::new(
        "UNSUPPORTED",
        "当前平台尚未实现此桌面上下文服务",
    ))
}
#[cfg(target_os = "macos")]
pub(crate) fn explorer_directory(context: &crate::system_context::WindowContext) -> Result<Value> {
    crate::platform::accessibility::finder_directory(context).map(Value::String)
}
pub fn locale() -> String {
    #[cfg(target_os = "macos")]
    return objc2_foundation::NSLocale::currentLocale()
        .localeIdentifier()
        .to_string()
        .replace('_', "-");
    #[cfg(not(target_os = "macos"))]
    "und".into()
}
pub fn beep() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        objc2_app_kit::NSBeep();
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    Err(Error::new("UNSUPPORTED", "当前平台尚未实现系统提示音"))
}
fn validate_url(url: &str) -> Result<tauri::Url> {
    let parsed = tauri::Url::parse(url).map_err(|e| Error::invalid(e.to_string()))?;
    if !["http", "https", "mailto"].contains(&parsed.scheme())
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(Error::invalid("允许不含登录凭据的 http/https/mailto 链接"));
    }
    Ok(parsed)
}
pub fn open_url(url: &str) -> Result<()> {
    let parsed = validate_url(url)?;
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::{NSString, NSURL};
        let native = NSURL::URLWithString(&NSString::from_str(parsed.as_str()))
            .ok_or_else(|| Error::invalid("链接无效"))?;
        if objc2_app_kit::NSWorkspace::sharedWorkspace().openURL(&native) {
            Ok(())
        } else {
            Err(Error::new("IO_ERROR", "macOS 未能打开此链接"))
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = parsed;
        Err(Error::new("UNSUPPORTED", "当前平台尚未实现链接打开"))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn external_links_reject_local_files_scripts_and_embedded_credentials() {
        for url in ["https://example.com", "mailto:hello@example.com"] {
            assert!(validate_url(url).is_ok());
        }
        for url in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://user:secret@example.com",
            "ms-settings:display",
            "relative/path",
        ] {
            assert!(validate_url(url).is_err(), "{url}");
        }
    }
}
