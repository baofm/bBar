use crate::{
    commands::AppState,
    models::ActivePlugin,
    sdk::{Error, Result},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::{AppHandle, Manager};
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    UI::Notifications::{
        NotificationSetting, ToastActivatedEventArgs, ToastNotification, ToastNotificationManager,
        ToastNotifier,
    },
    core::{HRESULT, HSTRING, IInspectable, Interface, PCWSTR, w},
};
struct Owned {
    token: String,
    toast: ToastNotification,
    notifier: ToastNotifier,
}
#[derive(Default)]
pub struct Notifications {
    items: Mutex<HashMap<String, Owned>>,
    registered: Mutex<bool>,
}
impl Notifications {
    fn identity(&self, app: &AppHandle) -> Result<()> {
        let mut registered = self.registered.lock().unwrap();
        if !*registered {
            let icon = notification_icon(&app.path().app_local_data_dir().map_err(io)?)?;
            register_identity(
                &app.config().identifier,
                &std::env::current_exe().map_err(io)?,
                &icon,
            )?;
            *registered = true;
        }
        Ok(())
    }

    pub fn close_session(&self, token: &str) {
        self.items.lock().unwrap().retain(|_, item| {
            if item.token == token {
                let _ = item.notifier.Hide(&item.toast);
                false
            } else {
                true
            }
        });
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Action {
    id: String,
    label: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    title: String,
    body: String,
    #[serde(default)]
    actions: Vec<Action>,
}
fn io(error: impl std::fmt::Display) -> Error {
    Error::new("IO_ERROR", error.to_string())
}
fn xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
struct ComApartment(bool);
impl ComApartment {
    fn new() -> Result<Self> {
        use windows::Win32::{
            Foundation::RPC_E_CHANGED_MODE,
            System::Com::{COINIT_MULTITHREADED, CoInitializeEx},
        };
        let status = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if status.is_err() && status != RPC_E_CHANGED_MODE {
            return Err(io(windows::core::Error::from_hresult(status)));
        }
        Ok(Self(status.is_ok()))
    }
}
impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { windows::Win32::System::Com::CoUninitialize() };
        }
    }
}

fn notification_icon(directory: &Path) -> Result<PathBuf> {
    use sha2::{Digest, Sha256};
    let bytes = include_bytes!("../icons/128x128.png");
    let digest = format!("{:x}", Sha256::digest(bytes));
    let directory = directory.join("notifications");
    std::fs::create_dir_all(&directory).map_err(io)?;
    // Keep the asset available after exit. A content-based filename also avoids
    // Windows reusing a cached icon when the application artwork changes.
    let path = directory.join(format!("bbar-{}.png", &digest[..16]));
    if std::fs::read(&path).ok().as_deref() != Some(bytes.as_slice()) {
        std::fs::write(&path, bytes).map_err(io)?;
    }
    Ok(path)
}

fn register_identity(identifier: &str, executable: &Path, icon: &Path) -> Result<()> {
    use windows::Win32::System::Registry::*;
    use windows::Win32::{
        Foundation::PROPERTYKEY,
        System::Com::{
            CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile,
            StructuredStorage::PROPVARIANT,
        },
        UI::Shell::{
            FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT,
            PropertiesSystem::{IPropertyStore, PSGetPropertyKeyFromName},
            SHGetKnownFolderPath, SetCurrentProcessExplicitAppUserModelID, ShellLink,
        },
    };
    let _apartment = ComApartment::new()?;
    unsafe {
        SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(identifier)).map_err(io)?;
        let folder = SHGetKnownFolderPath(&FOLDERID_Programs, KF_FLAG_DEFAULT, None).map_err(io)?;
        let programs = folder.to_string().map(PathBuf::from);
        CoTaskMemFree(Some(folder.0.cast()));
        let programs = programs.map_err(io)?;
        std::fs::create_dir_all(&programs).map_err(io)?;
        // Each review/release identifier owns its shortcut; never overwrite the user's bBar.lnk.
        let shortcut = programs.join(format!("bBar ({identifier}).lnk"));
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(io)?;
        link.SetPath(&HSTRING::from(executable)).map_err(io)?;
        link.SetDescription(w!("bBar 桌面工具与插件平台"))
            .map_err(io)?;
        link.SetIconLocation(&HSTRING::from(executable), 0)
            .map_err(io)?;
        let properties: IPropertyStore = link.cast().map_err(io)?;
        let mut app_id = PROPERTYKEY::default();
        PSGetPropertyKeyFromName(w!("System.AppUserModel.ID"), &mut app_id).map_err(io)?;
        properties
            .SetValue(&app_id, &PROPVARIANT::from(identifier))
            .map_err(io)?;
        properties.Commit().map_err(io)?;
        let file: IPersistFile = link.cast().map_err(io)?;
        file.Save(&HSTRING::from(shortcut.as_path()), true)
            .map_err(io)?;
    }
    let path: Vec<_> = format!("Software\\Classes\\AppUserModelId\\{identifier}")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    unsafe {
        let mut key = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(path.as_ptr()),
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
        .ok()
        .map_err(io)?;
        // The small icon beside the sender name comes from this identity,
        // independently of the shortcut icon and toast body images.
        let result = [
            ("DisplayName", "bBar".to_owned()),
            ("IconUri", icon.to_string_lossy().into_owned()),
        ]
        .into_iter()
        .try_for_each(|(name, value)| {
            let name: Vec<_> = name.encode_utf16().chain(Some(0)).collect();
            let value: Vec<_> = value
                .encode_utf16()
                .chain(Some(0))
                .flat_map(u16::to_le_bytes)
                .collect();
            RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(&value))
                .ok()
                .map_err(io)
        });
        let _ = RegCloseKey(key);
        result
    }
}

fn setting_allowed(setting: windows::core::Result<NotificationSetting>) -> Result<()> {
    match setting {
        Ok(NotificationSetting::Enabled) => Ok(()),
        Ok(_) => Err(Error::new(
            "PERMISSION_DENIED",
            "系统已关闭 bBar 通知，请在 Windows 通知设置中开启",
        )),
        // Windows creates a new identity's notification-settings entry only after its first Show.
        Err(error)
            if error.code()
                == HRESULT::from_win32(windows::Win32::Foundation::ERROR_NOT_FOUND.0) =>
        {
            Ok(())
        }
        Err(error) => Err(io(error)),
    }
}

/// A host notification has no plugin session or action that could reopen the launcher.
pub fn show_host(app: &AppHandle, title: &str, body: &str) -> Result<()> {
    let _apartment = ComApartment::new()?;
    app.state::<AppState>().notifications.identity(app)?;
    let document = XmlDocument::new().map_err(io)?;
    document
        .LoadXml(&HSTRING::from(format!(
            "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual><audio silent=\"true\"/></toast>",
            xml(title), xml(body)
        )))
        .map_err(io)?;
    let toast = ToastNotification::CreateToastNotification(&document).map_err(io)?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(
        &app.config().identifier,
    ))
    .map_err(io)?;
    setting_allowed(notifier.Setting())?;
    notifier.Show(&toast).map_err(io)
}

pub fn request(
    app: &AppHandle,
    token: &str,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
) -> Result<Value> {
    if !active.permissions.iter().any(|p| p == "system:notify") {
        return Err(Error::denied());
    }
    let state = app.state::<AppState>();
    if method == "desktop.dismissNotification" {
        let id = payload
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::invalid("缺少通知 ID"))?;
        let mut items = state.notifications.items.lock().unwrap();
        if let Some(item) = items.get(id) {
            if item.token != token {
                return Err(Error::denied());
            }
            item.notifier.Hide(&item.toast).map_err(io)?;
        }
        items.remove(id);
        return Ok(Value::Null);
    }
    let options: Options =
        serde_json::from_value(payload).map_err(|e| Error::invalid(e.to_string()))?;
    if options.title.trim().is_empty()
        || options.title.len() > 200
        || options.body.len() > 4000
        || options.actions.len() > 3
        || options.actions.iter().any(|a| {
            a.id.is_empty() || a.id.len() > 64 || a.label.is_empty() || a.label.len() > 100
        })
    {
        return Err(Error::invalid("通知标题、正文或动作无效"));
    }
    let mut items = state.notifications.items.lock().unwrap();
    if items.values().filter(|item| item.token == token).count() >= 8 {
        return Err(Error::limit("每个实例最多8条未结束通知"));
    }
    state.notifications.identity(app)?;
    let id = uuid::Uuid::new_v4().to_string();
    let actions = options
        .actions
        .iter()
        .map(|action| {
            format!(
                "<action content=\"{}\" arguments=\"{}\" activationType=\"foreground\"/>",
                xml(&action.label),
                xml(&action.id)
            )
        })
        .collect::<String>();
    let document = XmlDocument::new().map_err(io)?;
    document.LoadXml(&HSTRING::from(format!("<toast launch=\"default\"><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text><text placement=\"attribution\">{}</text></binding></visual><actions>{actions}</actions><audio silent=\"true\"/></toast>",xml(&options.title),xml(&options.body),xml(&active.name)))).map_err(io)?;
    let toast = ToastNotification::CreateToastNotification(&document).map_err(io)?;
    let notify_app = app.clone();
    let notify_token = token.to_string();
    let notify_id = id.clone();
    toast
        .Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
            move |_, args| {
                let action = args
                    .as_ref()
                    .and_then(|args| args.cast::<ToastActivatedEventArgs>().ok())
                    .and_then(|args| args.Arguments().ok())
                    .map(|args| args.to_string())
                    .unwrap_or_else(|| "default".into());
                let app = notify_app.clone();
                let token = notify_token.clone();
                let id = notify_id.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    if let Some(page) = app.get_webview(&token) {
                        let event = json!({"id":id,"action":action});
                        let _ = page.eval(format!("window.__bbarNotification?.({event})"));
                    }
                    app.state::<AppState>()
                        .notifications
                        .items
                        .lock()
                        .unwrap()
                        .remove(&id);
                });
                Ok(())
            },
        ))
        .map_err(io)?;
    let dismiss_app = app.clone();
    let dismiss_id = id.clone();
    toast
        .Dismissed(&TypedEventHandler::new(move |_, _| {
            let app = dismiss_app.clone();
            let id = dismiss_id.clone();
            tauri::async_runtime::spawn_blocking(move || {
                app.state::<AppState>()
                    .notifications
                    .items
                    .lock()
                    .unwrap()
                    .remove(&id);
            });
            Ok(())
        }))
        .map_err(io)?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(
        &app.config().identifier,
    ))
    .map_err(io)?;
    setting_allowed(notifier.Setting())?;
    let failure_app = app.clone();
    let failure_id = id.clone();
    let plugin = active.plugin_id.clone();
    toast
        .Failed(&TypedEventHandler::<
            ToastNotification,
            windows::UI::Notifications::ToastFailedEventArgs,
        >::new(move |_, args| {
            let message = args
                .as_ref()
                .and_then(|args| args.ErrorCode().ok())
                .map(|code| format!("通知显示失败：{code:?}"))
                .unwrap_or_else(|| "通知显示失败".into());
            let app = failure_app.clone();
            let id = failure_id.clone();
            let plugin = plugin.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let state = app.state::<AppState>();
                state.notifications.items.lock().unwrap().remove(&id);
                let _ = state.store.lock().unwrap().append_plugin_log(
                    &plugin,
                    "error",
                    "notification",
                    &message,
                );
            });
            Ok(())
        }))
        .map_err(io)?;
    notifier.Show(&toast).map_err(io)?;
    items.insert(
        id.clone(),
        Owned {
            token: token.into(),
            toast,
            notifier,
        },
    );
    Ok(json!({"id":id}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_use_settings_are_distinct_from_disabled_or_failed() {
        assert!(setting_allowed(Ok(NotificationSetting::Enabled)).is_ok());
        assert!(
            setting_allowed(Err(windows::core::Error::from_hresult(
                HRESULT::from_win32(1168)
            )))
            .is_ok()
        );
        for setting in [
            NotificationSetting::DisabledForApplication,
            NotificationSetting::DisabledForUser,
            NotificationSetting::DisabledByGroupPolicy,
            NotificationSetting::DisabledByManifest,
        ] {
            assert_eq!(
                setting_allowed(Ok(setting)).unwrap_err().code,
                "PERMISSION_DENIED"
            );
        }
        assert_eq!(
            setting_allowed(Err(windows::core::Error::from_hresult(HRESULT(
                0x80070005u32 as i32
            ))))
            .unwrap_err()
            .code,
            "IO_ERROR"
        );
    }
}
