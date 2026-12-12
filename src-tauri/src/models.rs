use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub share_plugin_browser: bool,
    pub node_path: Option<String>,
    pub theme: String,
    pub theme_color: String,
    pub topbar_accent_line: bool,
    pub show_search_icon: bool,
    pub show_selected_indicator: bool,
    pub plugin_loading_animation: String,
    // None preserves each theme's original acrylic tint.
    pub acrylic_transparency: Option<u8>,
    // Independent of Windows acrylic, including when restoring cross-platform backups.
    pub macos_transparency: Option<u8>,
    pub shortcut: String,
    pub launch_at_login: bool,
    pub hide_on_blur: bool,
    pub local_launch_enabled: bool,
    pub custom_launches: Vec<crate::host_catalog::CustomLaunch>,
    pub command_preferences: std::collections::BTreeMap<String, crate::instructions::Preference>,
    pub auto_paste_seconds: i32,
    pub auto_clear_seconds: u32,
    pub show_recent: bool,
    pub search_mode: String,
    pub space_to_open: bool,
    pub detach_shortcut: String,
    pub double_ctrl: bool,
    pub floating_ball: bool,
    #[serde(default)]
    pub super_panel: crate::super_panel::PanelSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            share_plugin_browser: false,
            node_path: None,
            theme: "dark".into(),
            theme_color: "ocean".into(),
            topbar_accent_line: true,
            show_search_icon: true,
            show_selected_indicator: true,
            plugin_loading_animation: "orbit".into(),
            acrylic_transparency: None,
            macos_transparency: None,
            shortcut: "Alt+Shift+Space".into(),
            launch_at_login: false,
            hide_on_blur: true,
            local_launch_enabled: true,
            custom_launches: vec![],
            command_preferences: Default::default(),
            auto_paste_seconds: 0,
            auto_clear_seconds: 0,
            show_recent: true,
            search_mode: "aggregate".into(),
            space_to_open: false,
            detach_shortcut: if cfg!(target_os = "macos") {
                "Super+D"
            } else {
                "Ctrl+D"
            }
            .into(),
            double_ctrl: false,
            floating_ball: false,
            super_panel: Default::default(),
        }
    }
}

impl Settings {
    pub fn background_transparency(&self) -> Option<u8> {
        if cfg!(target_os = "macos") {
            self.macos_transparency
        } else {
            self.acrylic_transparency
        }
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CommandItem {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub kind: String,
    pub icon: Option<std::sync::Arc<str>>,
    pub keywords: Vec<String>,
}

#[derive(Clone, Serialize)]
pub struct SearchResult {
    #[serde(flatten)]
    pub command: CommandItem,
    pub source: String,
    pub group: String,
    pub value: Option<String>,
    #[serde(rename = "matchedRanges")]
    pub matched_ranges: Vec<[usize; 2]>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppEntry {
    pub command: CommandItem,
    pub path: PathBuf,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CommandMenuSource {
    Recent,
    Other,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum CommandMenuAction {
    RemoveRecent,
    Pin,
    Unpin,
    PanelPin,
    PanelUnpin,
    Reveal,
    RunAsAdmin,
}

#[derive(Serialize)]
pub struct CommandMenuItem {
    pub action: CommandMenuAction,
    pub label: &'static str,
}

pub use bbar_plugin_protocol::models::*;

#[derive(Clone)]
pub struct PluginRecord {
    pub preferences: std::collections::BTreeMap<String, crate::instructions::Preference>,
    pub dynamic_features: Vec<Feature>,
    pub manifest: Manifest,
    pub root: PathBuf,
    pub enabled: bool,
    pub source_type: String,
    pub development_path: Option<PathBuf>,
    pub auto_reload: bool,
    pub issue: Option<String>,
}

impl PluginRecord {
    pub fn features(&self) -> impl Iterator<Item = &Feature> {
        self.manifest.features.iter().chain(&self.dynamic_features)
    }
    pub fn runnable(&self) -> bool {
        self.enabled && self.issue.is_none()
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    pub enabled: bool,
    pub permissions: Vec<String>,
    pub features: Vec<Feature>,
    pub icon: Option<std::sync::Arc<str>>,
    pub source_type: String,
    pub development_path: Option<String>,
    pub auto_reload: bool,
    pub native: Option<NativeManifest>,
    pub native_running: bool,
    pub issue: Option<String>,
    pub data_version: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginDetails {
    pub browser_runtime: crate::browser_profiles::Status,
    pub runtime_settings: crate::plugin_runtime::Settings,
    pub runtime_capabilities: crate::plugin_runtime::Capabilities,
    pub plugin: PluginInfo,
    pub main: String,
    pub engine_range: String,
    pub api_version: String,
    pub installed_path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginLogEntry {
    pub id: i64,
    pub timestamp: i64,
    pub level: String,
    pub source: String,
    pub message: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginReloadResult {
    pub snapshot: Snapshot,
    pub session: Option<PluginSession>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub has_search_providers: bool,
    pub platform: crate::platform::Info,
    pub version: &'static str,
    pub settings: Settings,
    pub shortcut_error: Option<String>,
    pub autostart_error: Option<String>,
    pub commands: Vec<CommandItem>,
    pub plugins: Vec<PluginInfo>,
    pub pinned_ids: Vec<String>,
    pub recent_ids: Vec<String>,
    pub data_dir: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSession {
    pub id: String,
    pub token: String,
    pub name: String,
    pub feature_title: String,
    pub window_label: String,
}

#[derive(Clone)]
pub struct ActivePlugin {
    pub system: bool,
    pub instance: InstanceState,
    pub plugin_id: String,
    pub name: String,
    pub icon: Option<std::sync::Arc<str>>,
    pub feature_title: String,
    pub window_label: String,
    pub shell_label: String,
    pub development: bool,
    pub preparing: bool,
    pub migration_completed: bool,
    pub reviewing: bool,
    pub root: PathBuf,
    pub host: String,
    pub main: String,
    pub permissions: Vec<String>,
    pub feature_code: String,
    pub query: String,
    pub sub_input: String,
    pub health: crate::runtime::SessionHealth,
    pub debugging: bool,
    pub cancellation: tokio_util::sync::CancellationToken,
    pub http_slots: std::sync::Arc<tokio::sync::Semaphore>,
    pub requests: std::sync::Arc<crate::sdk::Requests>,
    pub files: std::sync::Arc<crate::plugin_input::Grants>,
    pub input: Option<crate::plugin_input::Selection>,
    pub input_revision: u64,
    pub visible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SubInputShortcut {
    ArrowUp,
    ArrowDown,
    PageUp,
    PageDown,
    Enter,
    ContextMenu,
    F5,
    #[serde(rename = "Shift+F10")]
    ShiftF10,
    Tab,
    #[serde(rename = "Shift+Tab")]
    ShiftTab,
    #[serde(rename = "Shift+ArrowUp")]
    ShiftArrowUp,
    #[serde(rename = "Shift+ArrowDown")]
    ShiftArrowDown,
    #[serde(rename = "Shift+PageUp")]
    ShiftPageUp,
    #[serde(rename = "Shift+PageDown")]
    ShiftPageDown,
    ArrowRight,
    #[serde(rename = "Ctrl+C")]
    Copy,
}

pub const DEFAULT_SUB_INPUT_KEYS: [SubInputShortcut; 8] = [
    SubInputShortcut::ArrowUp,
    SubInputShortcut::ArrowDown,
    SubInputShortcut::PageUp,
    SubInputShortcut::PageDown,
    SubInputShortcut::Enter,
    SubInputShortcut::ContextMenu,
    SubInputShortcut::F5,
    SubInputShortcut::ShiftF10,
];

#[derive(Clone)]
pub struct InstanceState {
    pub browser: crate::browser_profiles::Selection,
    pub api_version: u32,
    pub initialized: bool,
    pub background: bool,
    pub main_height: f64,
    pub instruction: Option<crate::instructions::Instruction>,
    pub context: serde_json::Value,
    pub from: String,
    pub sub_input_visible: bool,
    pub sub_input_placeholder: String,
    pub sub_input_forward_keys: Vec<SubInputShortcut>,
    pub detached_toolbar_visible: bool,
    pub detached_title: String,
    pub idle_since: std::time::Instant,
    pub initializing_for: std::time::Duration,
    pub parent_token: Option<String>,
    pub work_count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    pub transparent: bool,
    pub development_url: Option<String>,
}

impl InstanceState {
    pub fn new(api_version: u32) -> Self {
        Self {
            browser: Default::default(),
            api_version,
            initialized: api_version == 1,
            background: false,
            main_height: 600.0,
            instruction: None,
            context: serde_json::Value::Null,
            from: "main".into(),
            sub_input_visible: true,
            sub_input_placeholder: "输入内容，交给当前工具…".into(),
            sub_input_forward_keys: DEFAULT_SUB_INPUT_KEYS.to_vec(),
            detached_toolbar_visible: true,
            detached_title: String::new(),
            idle_since: std::time::Instant::now(),
            initializing_for: std::time::Duration::ZERO,
            parent_token: None,
            work_count: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            transparent: false,
            development_url: None,
        }
    }

    pub fn content_inset(&self, window_label: &str) -> f64 {
        if self.parent_token.is_some() {
            0.0
        } else if window_label == "main" {
            64.0
        } else if self.detached_toolbar_visible {
            56.0
        } else {
            0.0
        }
    }
}

#[derive(Clone)]
pub struct PluginHistory {
    pub id: String,
    pub record: PluginRecord,
    pub created_at: i64,
    pub reason: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginHistoryEntry {
    pub id: String,
    pub version: String,
    pub name: String,
    pub created_at: i64,
    pub reason: String,
    pub source_type: String,
    pub permissions: Vec<String>,
    pub available: bool,
    pub issue: Option<String>,
    pub data_version: Option<u32>,
    pub data_keys: Option<usize>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInspection {
    pub token: Option<String>,
    pub digest: Option<String>,
    pub path: String,
    pub plugin: PluginInfo,
    pub existing_version: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecuteResult {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub view: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin: Option<PluginSession>,
}

impl ExecuteResult {
    pub fn action(kind: &str) -> Self {
        Self {
            kind: kind.into(),
            message: None,
            view: None,
            plugin: None,
        }
    }
}

#[cfg(test)]
mod instance_tests {
    use super::InstanceState;

    #[test]
    fn hiding_detached_toolbar_reclaims_content_without_affecting_main_or_custom_windows() {
        let mut instance = InstanceState::new(2);
        assert_eq!(instance.content_inset("main"), 64.0);
        assert_eq!(instance.content_inset("detached-test"), 56.0);
        instance.detached_toolbar_visible = false;
        assert_eq!(instance.content_inset("detached-test"), 0.0);
        assert_eq!(instance.content_inset("main"), 64.0);
        instance.detached_toolbar_visible = true;
        instance.parent_token = Some("parent".into());
        assert_eq!(instance.content_inset("custom-test"), 0.0);
    }
}

#[cfg(test)]
mod platform_defaults_tests {
    use super::*;
    #[test]
    fn platform_defaults_do_not_override_saved_shortcuts() {
        let default = Settings::default();
        assert_eq!(
            default.detach_shortcut,
            if cfg!(target_os = "macos") {
                "Super+D"
            } else {
                "Ctrl+D"
            }
        );
        let restored: Settings = serde_json::from_str(
            r#"{"detachShortcut":"Ctrl+Alt+D","shortcut":"Ctrl+Shift+Space"}"#,
        )
        .unwrap();
        assert_eq!(restored.detach_shortcut, "Ctrl+Alt+D");
        assert_eq!(restored.shortcut, "Ctrl+Shift+Space");
    }
}
