//! Explicit fallback until a platform notification backend implements the full SDK contract.
use crate::{
    models::ActivePlugin,
    sdk::{Error, Result},
};
use serde_json::Value;
use tauri::AppHandle;

#[derive(Default)]
pub struct Notifications;
impl Notifications {
    pub fn close_session(&self, _token: &str) {}
}
pub fn show_host(_app: &AppHandle, _title: &str, _body: &str) -> Result<()> {
    Err(Error::new("UNSUPPORTED", "当前平台尚未实现系统通知"))
}
pub fn request(
    _app: &AppHandle,
    _token: &str,
    active: &ActivePlugin,
    _method: &str,
    _payload: Value,
) -> Result<Value> {
    if !active.permissions.iter().any(|p| p == "system:notify") {
        return Err(Error::denied());
    }
    Err(Error::new("UNSUPPORTED", "当前平台尚未实现系统通知"))
}
