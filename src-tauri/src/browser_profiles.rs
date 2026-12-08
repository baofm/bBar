//! Host-selected WebView2 environments. A profile is data separation, not a
//! browser-process crash boundary. No profile name is accepted from plugin IPC.
use crate::{
    commands::AppState,
    models::PluginRecord,
    storage::{Result, Store},
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    Inherit,
    Shared,
    Isolated,
}
impl Mode {
    pub fn shared(self, global: bool) -> bool {
        match self {
            Self::Inherit => global,
            Self::Shared => true,
            Self::Isolated => false,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Selection {
    pub shared: bool,
    pub profile: Option<String>,
    pub reason: Option<String>,
}

pub struct Profiles {
    pub capability: Mutex<Result<()>>,
    cleaning: AtomicBool,
}
impl Default for Profiles {
    fn default() -> Self {
        Self {
            capability: Mutex::new(Err("此运行时尚未确认支持独立浏览器配置".into())),
            cleaning: AtomicBool::new(false),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub global: bool,
    pub desired_shared: bool,
    pub actual_shared: Option<bool>,
    pub pending: bool,
    pub supported: bool,
    pub reason: Option<String>,
    pub cleanup_pending: u32,
    pub cleanup_error: Option<String>,
}

impl Store {
    pub fn webview_profile(&self, id: &str) -> Result<String> {
        let existing: Option<String> = self
            .db
            .query_row(
                "SELECT profile FROM plugin_webview_profiles WHERE plugin_id=?1",
                [id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(profile) = existing {
            validate_profile(&profile)?;
            return Ok(profile);
        }
        let profile = format!("plugin_{}", uuid::Uuid::new_v4().simple());
        self.db
            .execute(
                "INSERT INTO plugin_webview_profiles(plugin_id,profile) VALUES(?1,?2)",
                [id, &profile],
            )
            .map_err(|e| e.to_string())?;
        Ok(profile)
    }

    pub fn retire_webview_profile(&mut self, id: &str) -> Result<()> {
        let tx = self.db.transaction().map_err(|e| e.to_string())?;
        retire_in(&tx, id)?;
        tx.commit().map_err(|e| e.to_string())
    }
}

pub fn retire_in(db: &rusqlite::Connection, id: &str) -> Result<()> {
    db.execute("INSERT OR IGNORE INTO plugin_webview_cleanup(profile) SELECT profile FROM plugin_webview_profiles WHERE plugin_id=?1", [id]).map_err(|e| e.to_string())?;
    db.execute(
        "DELETE FROM plugin_webview_profiles WHERE plugin_id=?1",
        [id],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn validate_profile(profile: &str) -> Result<()> {
    if profile.len() == 39
        && profile.starts_with("plugin_")
        && profile[7..].bytes().all(|c| c.is_ascii_hexdigit())
    {
        Ok(())
    } else {
        Err("插件浏览器配置标识无效".into())
    }
}

pub fn status(app: &AppHandle, id: &str) -> Result<Status> {
    let state = app.state::<AppState>();
    let (global, mode, cleanup_pending, cleanup_error) = {
        let store = state.store.lock().unwrap();
        (
            store.settings.share_plugin_browser,
            store.plugin_runtime_settings(id)?.browser_process_mode,
            store
                .db
                .query_row("SELECT COUNT(*) FROM plugin_webview_cleanup", [], |r| {
                    r.get::<_, u32>(0)
                })
                .map_err(|e| e.to_string())?,
            store
                .db
                .query_row(
                    "SELECT error FROM plugin_webview_cleanup WHERE error IS NOT NULL LIMIT 1",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(|e| e.to_string())?,
        )
    };
    let capability = app.state::<Profiles>().capability.lock().unwrap().clone();
    let selection = state
        .active
        .lock()
        .unwrap()
        .values()
        .find(|a| a.plugin_id == id && !a.cancellation.is_cancelled())
        .map(|a| a.instance.browser.clone());
    let desired = if crate::system_plugins::reserved(id) {
        cfg!(windows)
    } else {
        mode.shared(global)
    };
    let actual = selection.as_ref().map(|s| s.shared);
    Ok(Status {
        global,
        desired_shared: desired,
        actual_shared: actual,
        pending: actual.is_some_and(|actual| actual != desired),
        supported: capability.is_ok(),
        reason: selection
            .and_then(|s| s.reason)
            .or_else(|| capability.err()),
        cleanup_pending,
        cleanup_error,
    })
}

/// Called under the host's plugin mutation/transition serialization, before
/// inserting the new instance. Existing pages pin a plugin's actual mode.
pub fn select(app: &AppHandle, record: &PluginRecord) -> Result<(Selection, bool)> {
    let state = app.state::<AppState>();
    if let Some(existing) = state
        .active
        .lock()
        .unwrap()
        .values()
        .find(|a| a.plugin_id == record.manifest.id && !a.cancellation.is_cancelled())
    {
        return Ok((existing.instance.browser.clone(), false));
    }
    if cfg!(windows) && crate::system_plugins::trusted_record(record) {
        return Ok((
            Selection {
                shared: true,
                ..Default::default()
            },
            false,
        ));
    }
    let store = state.store.lock().unwrap();
    if !store
        .plugin_runtime_settings(&record.manifest.id)?
        .browser_process_mode
        .shared(store.settings.share_plugin_browser)
    {
        return Ok((Selection::default(), false));
    }
    if let Err(reason) = app.state::<Profiles>().capability.lock().unwrap().clone() {
        return Ok((
            Selection {
                reason: Some(reason),
                ..Default::default()
            },
            false,
        ));
    }
    #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
    if crate::acceptance::browser_fault("unsupported", &record.manifest.id) {
        return Ok((
            Selection {
                reason: Some("测试：Profile 接口不支持".into()),
                ..Default::default()
            },
            false,
        ));
    }
    Ok((
        Selection {
            shared: true,
            profile: Some(store.webview_profile(&record.manifest.id)?),
            reason: None,
        },
        true,
    ))
}

pub fn initialize(app: &AppHandle) {
    #[cfg(windows)]
    if let Some(main) = app.get_webview("main") {
        let handle = app.clone();
        let scheduled = main.with_webview(move |view| {
            use webview2_com::Microsoft::Web::WebView2::Win32::*;
            use windows_core::Interface;
            let capability = (|| unsafe {
                view.environment().cast::<ICoreWebView2Environment10>()?;
                view.controller()
                    .CoreWebView2()?
                    .cast::<ICoreWebView2_13>()?
                    .Profile()?
                    .cast::<ICoreWebView2Profile8>()?;
                Ok::<_, windows_core::Error>(())
            })()
            .map_err(|_| "当前 WebView2 不支持独立 Profile 创建与删除，请更新运行时".into());
            *handle.state::<Profiles>().capability.lock().unwrap() = capability;
            crate::plugin_runtime::start(handle);
        });
        if let Err(error) = scheduled {
            *app.state::<Profiles>().capability.lock().unwrap() =
                Err(format!("浏览器能力检查失败：{error}"));
            crate::plugin_runtime::start(app.clone());
        }
    } else {
        crate::plugin_runtime::start(app.clone());
    }
    #[cfg(not(windows))]
    {
        *app.state::<Profiles>().capability.lock().unwrap() =
            Err("此功能仅支持 Windows WebView2".into());
        crate::plugin_runtime::start(app.clone());
    }
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let app = handle.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || cleanup(&app)).await;
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        }
    });
}

/// All disk removal is performed by WebView2. The journal survives uninstall,
/// restart, failed deletion, and immediate reinstall with a new profile name.
pub fn cleanup(app: &AppHandle) {
    let profiles = app.state::<Profiles>();
    if profiles.capability.lock().unwrap().is_err()
        || profiles.cleaning.swap(true, Ordering::SeqCst)
    {
        return;
    }
    struct Guard<'a>(&'a AtomicBool);
    impl Drop for Guard<'_> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::SeqCst);
        }
    }
    let _guard = Guard(&profiles.cleaning);
    let pending = (|| {
        let state = app.state::<AppState>();
        let store = state.store.lock().unwrap();
        let mut stmt = store
            .db
            .prepare("SELECT profile,path,requested FROM plugin_webview_cleanup")
            .map_err(|e| e.to_string())?;
        stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, bool>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
    })();
    let pending = match pending {
        Ok(pending) => pending,
        Err(error) => {
            crate::host_error!("读取插件浏览器待清理记录失败：{error}");
            return;
        }
    };
    let changed = !pending.is_empty();
    for (profile, path, requested) in pending {
        let state = app.state::<AppState>();
        // Never retire a profile still owned by a registered mapping/page.
        let owned = state
            .store
            .lock()
            .unwrap()
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM plugin_webview_profiles WHERE profile=?1)",
                [&profile],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(true);
        if owned
            || state
                .active
                .lock()
                .unwrap()
                .values()
                .any(|a| a.instance.browser.profile.as_deref() == Some(&profile))
        {
            continue;
        }
        if path.as_ref().is_some_and(
            |p| matches!(std::fs::metadata(p), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
        ) {
            let _ = state.store.lock().unwrap().db.execute(
                "DELETE FROM plugin_webview_cleanup WHERE profile=?1",
                [&profile],
            );
            continue;
        }
        if requested {
            continue;
        }
        let outcome = delete_profile(app, &profile);
        let store = state.store.lock().unwrap();
        match outcome {
            Ok(path) => {
                let _ = store.db.execute("UPDATE plugin_webview_cleanup SET path=?2,requested=1,error=NULL WHERE profile=?1", [&profile, &path]);
            }
            Err(error) => {
                let _ = store.db.execute(
                    "UPDATE plugin_webview_cleanup SET error=?2 WHERE profile=?1",
                    [&profile, &error],
                );
            }
        }
    }
    if changed {
        let _ = app.emit_to("main", "browser-cleanup-changed", ());
    }
}

#[cfg(windows)]
fn delete_profile(app: &AppHandle, profile: &str) -> Result<String> {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use windows_core::Interface;
    validate_profile(profile)?;
    #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
    if crate::acceptance::browser_fault("delete", profile) {
        return Err("测试：Profile 删除失败，等待重试".into());
    }
    let main = app.get_window("main").ok_or("主窗口不可用")?;
    let label = format!("profile-cleanup-{}", uuid::Uuid::new_v4().simple());
    let view = main
        .add_child(
            tauri::WebviewBuilder::new(
                &label,
                tauri::WebviewUrl::External("about:blank".parse().unwrap()),
            )
            .focused(false)
            .devtools(false)
            .profile_name(profile)
            .on_navigation(|url| url.as_str() == "about:blank")
            .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny),
            tauri::LogicalPosition::new(-10000.0, -10000.0),
            tauri::LogicalSize::new(1.0, 1.0),
        )
        .map_err(|e| e.to_string())?;
    let (tx, rx) = std::sync::mpsc::channel();
    let expected = profile.to_string();
    let handle = app.clone();
    let scheduled = view.with_webview(move |platform| {
        let result = (|| unsafe {
            let profile = platform
                .controller()
                .CoreWebView2()?
                .cast::<ICoreWebView2_13>()?
                .Profile()?;
            let read = |value: windows_core::PWSTR| {
                let result = value.to_string().map_err(|_| {
                    windows_core::Error::from_hresult(windows_core::HRESULT(0x80070057u32 as i32))
                });
                windows::Win32::System::Com::CoTaskMemFree(Some(value.0.cast()));
                result
            };
            let mut name = windows_core::PWSTR::null();
            profile.ProfileName(&mut name)?;
            if read(name)? != expected {
                return Err(windows_core::Error::from_hresult(windows_core::HRESULT(
                    0x80070005u32 as i32,
                )));
            }
            let mut path = windows_core::PWSTR::null();
            profile.ProfilePath(&mut path)?;
            let path = read(path)?;
            // Persist the path before Delete: a crash or failed acknowledgement
            // must still let the next launch recognize completed disk deletion.
            handle
                .state::<AppState>()
                .store
                .lock()
                .unwrap()
                .db
                .execute(
                    "UPDATE plugin_webview_cleanup SET path=?2 WHERE profile=?1",
                    [&expected, &path],
                )
                .map_err(|error| {
                    windows_core::Error::new(
                        windows_core::HRESULT(0x80004005u32 as i32),
                        error.to_string(),
                    )
                })?;
            profile.cast::<ICoreWebView2Profile8>()?.Delete()?;
            Ok::<_, windows_core::Error>(path)
        })()
        .map_err(|e| e.to_string());
        let _ = tx.send(result);
    });
    let outcome = scheduled.map_err(|e| e.to_string()).and_then(|_| {
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .map_err(|e| e.to_string())
            .and_then(|r| r)
    });
    let _ = view.close();
    outcome
}

#[cfg(not(windows))]
fn delete_profile(_: &AppHandle, _: &str) -> Result<String> {
    Err("此功能仅支持 Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn override_matrix_and_defaults() {
        for global in [false, true] {
            assert_eq!(Mode::Inherit.shared(global), global);
            assert!(Mode::Shared.shared(global));
            assert!(!Mode::Isolated.shared(global));
        }
        let old: crate::plugin_runtime::Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(old.browser_process_mode, Mode::Inherit);
        assert!(serde_json::from_str::<Mode>("\"invalid\"").is_err());
    }
    #[test]
    fn retained_profile_and_pending_delete_get_distinct_names() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("test.db")).unwrap();
        let one = store.webview_profile("one").unwrap();
        assert_eq!(one, store.webview_profile("one").unwrap());
        assert_ne!(one, store.webview_profile("two").unwrap());
        store.retire_webview_profile("one").unwrap();
        assert_ne!(one, store.webview_profile("one").unwrap());
        assert!(validate_profile("Default").is_err());
        assert!(validate_profile("../Default").is_err());
        assert_eq!(
            store
                .db
                .query_row("SELECT COUNT(*) FROM plugin_webview_cleanup", [], |r| r
                    .get::<_, u32>(0))
                .unwrap(),
            1
        );
    }
}
