//! System plugins are compiled resources, never installed from user packages.
use crate::{commands::AppState, models::*, storage::Result};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Listener, Manager, Webview};

pub const SETTINGS_ID: &str = "bbar.settings";
const ROOT: &str = "__bbar_system_settings__";
include!(concat!(env!("OUT_DIR"), "/settings_assets.rs"));

pub fn reserved(id: &str) -> bool {
    id.eq_ignore_ascii_case(SETTINGS_ID)
}

pub fn mutable(id: &str) -> Result<()> {
    if reserved(id) {
        Err("内置设置由 bBar 管理，不可停用、卸载、替换或清理".into())
    } else {
        Ok(())
    }
}

pub fn settings() -> PluginRecord {
    let mut manifest: Manifest =
        serde_json::from_str(include_str!("../../builtin-plugins/settings/bbar.json"))
            .expect("valid built-in settings manifest");
    manifest.version = env!("CARGO_PKG_VERSION").into();
    PluginRecord {
        manifest,
        root: ROOT.into(),
        enabled: true,
        source_type: "system".into(),
        preferences: Default::default(),
        dynamic_features: vec![],
        development_path: None,
        auto_reload: false,
        issue: None,
    }
}

pub fn trusted_record(record: &PluginRecord) -> bool {
    record.manifest.id == SETTINGS_ID
        && record.source_type == "system"
        && record.root == std::path::Path::new(ROOT)
}

pub fn authorized(webview: &Webview) -> bool {
    let state = webview.app_handle().state::<AppState>();
    state
        .active
        .lock()
        .unwrap()
        .get(webview.label())
        .is_some_and(|active| {
            active.system
                && active.instance.parent_token.is_none()
                && active.plugin_id == SETTINGS_ID
                && !active.cancellation.is_cancelled()
        })
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Destination {
    #[serde(default = "default_page")]
    pub page: String,
    pub plugin_id: Option<String>,
    pub tab: Option<String>,
    pub action: Option<String>,
}
fn default_page() -> String {
    "settings".into()
}
impl Default for Destination {
    fn default() -> Self {
        Self {
            page: default_page(),
            plugin_id: None,
            tab: None,
            action: None,
        }
    }
}

impl Destination {
    pub fn validate(&self) -> Result<()> {
        if self.action.as_deref().is_some_and(|action| match action {
            "reload" => self.plugin_id.is_none() || self.page != "plugins",
            "check" => self.page != "updates" || self.plugin_id.is_some() || self.tab.is_some(),
            _ => true,
        }) {
            return Err("未知设置页面操作".into());
        }
        if ![
            "plugins",
            "apps",
            "functions",
            "running",
            "schedules",
            "settings",
            "shortcuts",
            "panel-settings",
            "data",
            "updates",
        ]
        .contains(&self.page.as_str())
        {
            return Err("未知设置页面".into());
        }
        if self
            .tab
            .as_deref()
            .is_some_and(|tab| !["details", "logs", "history"].contains(&tab))
        {
            return Err("未知插件详情栏目".into());
        }
        Ok(())
    }
}

#[tauri::command]
pub async fn open_settings(
    app: AppHandle,
    webview: Webview,
    destination: Destination,
) -> Result<PluginSession> {
    crate::commands::host(&webview)?;
    destination.validate()?;
    prepare_entry(&app, &destination).await?;
    let record = settings();
    let feature = &record.manifest.features[0];
    let instruction = crate::instructions::declarations(feature).remove(0);
    let session = crate::windows::open_instruction(
        &app,
        &record,
        feature,
        &instruction,
        &serde_json::to_string(&destination).map_err(|e| e.to_string())?,
        None,
        "settings",
    )?;
    Ok(session)
}

// A resident settings WebView still contains its previous page. Let Vue commit
// the destination before the normal plugin activation makes that view visible.
async fn prepare_entry(app: &AppHandle, destination: &Destination) -> Result<()> {
    let existing = app
        .state::<AppState>()
        .active
        .lock()
        .unwrap()
        .iter()
        .find(|(_, active)| {
            active.system
                && active.instance.parent_token.is_none()
                && active.instance.initialized
                && !active.cancellation.is_cancelled()
        })
        .map(|(token, active)| (token.clone(), active.clone()));
    let Some((token, active)) = existing else {
        return Ok(());
    };
    let _work = crate::runtime::WorkGuard::new(&active);
    let request_id = uuid::Uuid::new_v4().to_string();
    let event = format!("settings-entry-{token}-{request_id}");
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let listener = app.once(event, move |event| {
        let _ = sender.send(event.payload() == "true");
    });
    crate::management::emit(
        app,
        "settings-entry",
        serde_json::json!({"destination":destination,"requestId":request_id}),
    );
    let result = tokio::select! {
        _ = active.cancellation.cancelled() => Err("设置会话已关闭".into()),
        result = tokio::time::timeout(std::time::Duration::from_secs(10), receiver) => match result {
            Ok(Ok(true)) => Ok(()),
            Ok(Ok(false)) => Err("设置导航已被更新的请求替代".into()),
            _ => Err("设置页面暂时无法切换，请结束当前操作后重试".into()),
        }
    };
    app.unlisten(listener);
    if result.is_err() {
        crate::management::emit(
            app,
            "settings-entry-cancelled",
            serde_json::json!({"requestId":request_id}),
        );
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reserved_identity_is_case_insensitive_and_not_a_manifest_permission() {
        for id in [SETTINGS_ID, "BBAR.SETTINGS", "BBar.Settings"] {
            assert!(mutable(id).is_err());
        }
        assert!(mutable("user.settings").is_ok());
        let mut record = settings();
        assert!(trusted_record(&record));
        record.source_type = "package".into();
        assert!(!trusted_record(&record));
        assert!(record.manifest.permissions.is_empty());
    }
    #[test]
    fn bundled_entry_and_route_are_valid() {
        assert!(asset("index.html").is_some());
        assert!(asset("../index.html").is_none());
        let route: Destination = serde_json::from_str("{}").unwrap();
        assert!(route.validate().is_ok());
        assert!(
            Destination {
                page: "home".into(),
                ..route
            }
            .validate()
            .is_err()
        );
    }
}
