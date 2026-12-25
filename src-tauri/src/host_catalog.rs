use crate::{
    commands::AppState,
    instructions::{Preference, Trigger},
    models::*,
    storage::Result,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, Manager, State, Webview};
use tauri_plugin_global_shortcut::Shortcut;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomLaunch {
    pub id: String,
    pub name: String,
    pub path: String,
    pub icon: Option<String>,
}

impl CustomLaunch {
    fn command(&self) -> CommandItem {
        CommandItem {
            id: self.id.clone(),
            title: self.name.clone(),
            subtitle: self.path.clone(),
            kind: "app".into(),
            icon: self.icon.as_deref().map(Into::into),
            keywords: vec![],
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedCommand {
    pub command: CommandItem,
    pub source: String,
    pub plugin_id: Option<String>,
    pub available: bool,
    pub trigger: Trigger,
    pub preference: Preference,
}

pub fn raw_commands(state: &AppState, settings: &Settings) -> Vec<CommandItem> {
    let mut commands = crate::commands::builtins();
    commands.extend(crate::host_tools::commands());
    commands.extend(crate::system_settings::commands());
    commands.extend(
        state
            .apps
            .lock()
            .unwrap()
            .iter()
            .map(|entry| entry.command.clone()),
    );
    commands.extend(settings.custom_launches.iter().map(CustomLaunch::command));
    commands
}

pub fn local_command(command: &CommandItem) -> bool {
    command.kind == "app" || command.id.starts_with("system:settings:")
}

pub fn catalog(state: &AppState, settings: &Settings) -> Vec<CommandItem> {
    raw_commands(state, settings)
        .into_iter()
        .filter_map(|mut command| {
            if !settings.local_launch_enabled && local_command(&command) {
                return None;
            }
            if let Some(preference) = settings.command_preferences.get(&command.id) {
                if !preference.enabled {
                    return None;
                }
                command.keywords.extend(preference.aliases.clone());
            }
            Some(command)
        })
        .collect()
}

pub fn launch_path(state: &AppState, id: &str) -> Option<PathBuf> {
    if let Some(entry) = state
        .store
        .lock()
        .unwrap()
        .settings
        .custom_launches
        .iter()
        .find(|entry| entry.id == id)
    {
        return Some(PathBuf::from(&entry.path));
    }
    state
        .apps
        .lock()
        .unwrap()
        .iter()
        .find(|entry| entry.command.id == id)
        .map(|entry| entry.path.clone())
}

pub fn validate_settings(settings: &Settings) -> Result<()> {
    if !["orbit", "pulse", "sweep", "line"].contains(&settings.plugin_loading_animation.as_str()) {
        return Err("插件加载动画无效".into());
    }
    if settings.macos_transparency.is_some_and(|value| value > 100) {
        return Err("macOS 背景通透度应在 0% 到 100% 之间".into());
    }
    if settings
        .acrylic_transparency
        .is_some_and(|value| value > 100)
    {
        return Err("亚克力背景透明度应在 0% 到 100% 之间".into());
    }
    if ![-1, 0, 5, 10, 30, 60].contains(&settings.auto_paste_seconds)
        || ![0, 30, 60, 180, 300, 600].contains(&settings.auto_clear_seconds)
        || !["aggregate", "list"].contains(&settings.search_mode.as_str())
    {
        return Err("搜索偏好设置无效".into());
    }
    shortcut_id(&settings.detach_shortcut)?;
    for preference in settings.command_preferences.values() {
        validate_preference(preference)?;
    }
    let mut ids = std::collections::HashSet::new();
    for entry in &settings.custom_launches {
        if !entry.id.starts_with("app:custom-")
            || !ids.insert(&entry.id)
            || entry.name.trim().is_empty()
            || !Path::new(&entry.path).is_absolute()
        {
            return Err("自定义启动项无效".into());
        }
    }
    Ok(())
}

pub fn shortcut_id(value: &str) -> Result<u32> {
    if value.len() > 100 || !value.contains('+') {
        return Err("请使用带修饰键的组合快捷键".into());
    }
    value
        .parse::<Shortcut>()
        .map(|key| key.id())
        .map_err(|e| format!("快捷键格式无效：{e}"))
}

pub fn validate_preference(preference: &Preference) -> Result<()> {
    if preference.aliases.len() > 20
        || preference
            .aliases
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 200)
    {
        return Err("最多 20 个别名，每项为 1～200 字节".into());
    }
    if !["clipboard", "selection", "none"].contains(&preference.input_mode.as_str()) {
        return Err("内容来源无效".into());
    }
    if let Some(key) = &preference.shortcut {
        shortcut_id(key)?;
    }
    Ok(())
}

pub fn check_shortcut(
    settings: &Settings,
    records: &[PluginRecord],
    id: &str,
    key: &str,
) -> Result<()> {
    let key = shortcut_id(key)?;
    let reserved = [
        ("host:launcher", &settings.shortcut),
        ("host:detach", &settings.detach_shortcut),
    ]
    .into_iter()
    .chain(
        settings
            .super_panel
            .master_enabled
            .then_some(("host:panel", &settings.super_panel.shortcut)),
    )
    .filter(|(other, _)| *other != id)
    .map(|(_, key)| key);
    let used = settings
        .command_preferences
        .iter()
        .chain(records.iter().flat_map(|r| r.preferences.iter()))
        .filter(|(other, _)| other.as_str() != id)
        .filter_map(|(_, p)| p.shortcut.as_ref());
    if reserved
        .chain(used)
        .any(|value| shortcut_id(value).ok() == Some(key))
    {
        return Err("快捷键已被 bBar 的其他功能使用".into());
    }
    Ok(())
}

#[tauri::command]
pub fn get_host_catalog(
    webview: Webview,
    state: State<'_, AppState>,
) -> Result<Vec<ManagedCommand>> {
    crate::commands::host(&webview)?;
    let store = state.store.lock().unwrap();
    let mut result: Vec<_> = raw_commands(&state, &store.settings)
        .into_iter()
        .map(|command| {
            let available = store.settings.local_launch_enabled || !local_command(&command);
            let source = if command.id.starts_with("app:custom-") {
                "自定义启动"
            } else if command.kind == "app" {
                "本地应用"
            } else if command.id.starts_with("system:settings:") {
                "系统设置"
            } else {
                "内置功能"
            };
            let preference = store
                .settings
                .command_preferences
                .get(&command.id)
                .cloned()
                .unwrap_or_default();
            ManagedCommand {
                command,
                source: source.into(),
                available,
                preference,
                plugin_id: None,
                trigger: Trigger::Command,
            }
        })
        .collect();
    for record in store.plugins()?.iter() {
        if crate::system_plugins::trusted_record(record) {
            continue;
        }
        for feature in record.features() {
            for instruction in crate::instructions::declarations(feature) {
                result.push(ManagedCommand {
                    command: crate::instructions::command(record, feature, &instruction),
                    source: record.manifest.name.clone(),
                    plugin_id: Some(record.manifest.id.clone()),
                    available: record.runnable(),
                    preference: crate::instructions::preference(record, feature, &instruction),
                    trigger: instruction.trigger,
                });
            }
        }
    }
    Ok(result)
}

#[tauri::command]
pub async fn save_command_preferences(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
    mut preference: Preference,
) -> Result<()> {
    crate::commands::host(&webview)?;
    preference.aliases = preference
        .aliases
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    preference.shortcut = preference.shortcut.filter(|s| !s.trim().is_empty());
    validate_preference(&preference)?;
    let _mutation = state.plugin_mutation.lock().unwrap();
    let panel = app.state::<crate::super_panel::PanelState>();
    let _settings_mutation = panel.mutation.lock().unwrap();
    let store = state.store.lock().unwrap();
    let records = store.plugins()?;
    let plugin = records.iter().find(|r| {
        r.features().any(|f| {
            crate::instructions::declarations(f)
                .iter()
                .any(|i| crate::instructions::command_id(r, f, i) == id)
        })
    });
    let host = raw_commands(&state, &store.settings)
        .into_iter()
        .find(|c| c.id == id);
    if plugin.is_none() && host.is_none() {
        return Err("功能已不存在，请刷新列表".into());
    }
    if let Some(key) = &preference.shortcut {
        check_shortcut(&store.settings, &records, &id, key)?;
    }
    let current = plugin
        .and_then(|p| p.preferences.get(&id))
        .or_else(|| store.settings.command_preferences.get(&id))
        .cloned()
        .unwrap_or_default();
    let available = plugin.map_or_else(
        || store.settings.local_launch_enabled || host.as_ref().is_some_and(|c| !local_command(c)),
        |p| p.runnable(),
    );
    let next_key = (available && preference.enabled)
        .then_some(preference.shortcut.as_deref())
        .flatten();
    let plugin_id = plugin.map(|plugin| plugin.manifest.id.clone());
    let mut settings = store.settings.clone();
    drop(store);
    crate::routing::change_binding(&app, &id, next_key)?;
    let mut store = state.store.lock().unwrap();
    let saved = if let Some(plugin_id) = plugin_id {
        store.set_instruction_preferences(&plugin_id, &id, &preference)
    } else {
        settings.command_preferences.insert(id.clone(), preference);
        store.save_settings(settings)
    };
    if let Err(error) = saved {
        drop(store);
        let old_key = (available && current.enabled)
            .then_some(current.shortcut.as_deref())
            .flatten();
        let _ = crate::routing::change_binding(&app, &id, old_key);
        return Err(error);
    }
    drop(store);
    crate::commands::catalog_changed(&app);
    Ok(())
}

fn make_entry(path: PathBuf) -> Result<CustomLaunch> {
    use sha2::{Digest, Sha256};
    let path = path
        .canonicalize()
        .map_err(|e| format!("无法访问 {}：{e}", path.display()))?;
    let raw = path.to_string_lossy();
    let path_text = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        raw.trim_start_matches(r"\\?\").to_string()
    };
    let name = (if path.is_dir() {
        path.file_name()
    } else {
        path.file_stem()
    })
    .unwrap_or(path.as_os_str())
    .to_string_lossy()
    .into_owned();
    #[cfg(target_os = "macos")]
    let name = crate::apps::application_name(&path).unwrap_or(name);
    #[cfg(windows)]
    let identity_path = path_text.to_lowercase();
    #[cfg(not(windows))]
    let identity_path = path_text.clone();
    let hash = format!("{:x}", Sha256::digest(identity_path.as_bytes()));
    Ok(CustomLaunch {
        id: format!("app:custom-{}", &hash[..24]),
        name,
        path: path_text,
        icon: crate::apps::icon(&path),
    })
}

#[tauri::command]
pub async fn add_custom_launches(
    app: AppHandle,
    webview: Webview,
    paths: Option<Vec<PathBuf>>,
    folder: Option<bool>,
    input_id: Option<String>,
) -> Result<()> {
    crate::commands::host(&webview)?;
    let state = app.state::<AppState>();
    let paths = if let Some(id) = input_id {
        crate::commands::selected_input(&state, &id)?
            .files
            .iter()
            .filter_map(|file| file.path.clone())
            .collect()
    } else if let Some(paths) = paths {
        paths
    } else {
        use std::sync::atomic::Ordering;
        if state.dialog_open.swap(true, Ordering::SeqCst) {
            return Err("已有文件对话框打开".into());
        }
        let _guard = crate::commands::DialogGuard(&state.dialog_open);
        let window = app.get_window("main").ok_or("主窗口不存在")?;
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(&window)
            .set_title("添加自定义启动项");
        let selected = if folder.unwrap_or(false) {
            dialog.pick_folders().await
        } else {
            dialog.pick_files().await
        };
        let _ = window.set_focus();
        let Some(selected) = selected else {
            return Ok(());
        };
        selected
            .into_iter()
            .map(|f| f.path().to_path_buf())
            .collect()
    };
    add_paths(&app, paths).await
}

pub(crate) async fn add_paths(app: &AppHandle, paths: Vec<PathBuf>) -> Result<()> {
    let state = app.state::<AppState>();
    let entries = tauri::async_runtime::spawn_blocking(move || {
        paths
            .into_iter()
            .map(make_entry)
            .collect::<Result<Vec<_>>>()
    })
    .await
    .map_err(|e| e.to_string())??;
    {
        let panel = app.state::<crate::super_panel::PanelState>();
        let _mutation = panel.mutation.lock().unwrap();
        let mut store = state.store.lock().unwrap();
        let mut settings = store.settings.clone();
        for entry in entries {
            if !settings.custom_launches.iter().any(|e| e.id == entry.id) {
                settings.custom_launches.push(entry);
            }
        }
        store.save_settings(settings)?;
    }
    crate::commands::catalog_changed(app);
    Ok(())
}

#[tauri::command]
pub fn edit_custom_launch(
    app: AppHandle,
    webview: Webview,
    id: String,
    name: Option<String>,
) -> Result<()> {
    crate::commands::host(&webview)?;
    let state = app.state::<AppState>();
    {
        let panel = app.state::<crate::super_panel::PanelState>();
        let _mutation = panel.mutation.lock().unwrap();
        let mut store = state.store.lock().unwrap();
        let mut settings = store.settings.clone();
        let entry = settings
            .custom_launches
            .iter_mut()
            .find(|e| e.id == id)
            .ok_or("启动项不存在")?;
        if let Some(name) = name {
            if name.trim().is_empty() || name.len() > 200 {
                return Err("名称不能为空且最多 200 字节".into());
            }
            entry.name = name.trim().into();
        } else {
            settings.custom_launches.retain(|e| e.id != id);
            settings.command_preferences.remove(&id);
            store.set_pinned(&id, false)?;
        }
        store.save_settings(settings)?;
    }
    crate::commands::catalog_changed(&app);
    Ok(())
}

pub async fn invoke_host(app: &AppHandle, id: &str) -> Result<ExecuteResult> {
    let result = crate::commands::execute_command(
        app.clone(),
        app.get_webview("main").ok_or("主界面不存在")?,
        app.state::<AppState>(),
        id.into(),
        String::new(),
        None,
    )
    .await?;
    if result.kind == "navigate" {
        crate::windows::show(app)?;
        app.emit_to("main", "host-navigate", &result)
            .map_err(|e| e.to_string())?;
    } else if let Some(message) = &result.message {
        app.emit_to("main", "host-notice", message)
            .map_err(|e| e.to_string())?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_settings_keep_search_and_launcher_behavior() {
        let settings: Settings = serde_json::from_str(
            r#"{"theme":"dark","shortcut":"Alt+Space","launchAtLogin":false,"hideOnBlur":true}"#,
        )
        .unwrap();
        assert!(settings.local_launch_enabled && settings.show_recent);
        assert_eq!(settings.auto_paste_seconds, 0);
        assert_eq!(settings.auto_clear_seconds, 0);
        assert_eq!(
            settings.detach_shortcut,
            if cfg!(target_os = "macos") {
                "Super+D"
            } else {
                "Ctrl+D"
            }
        );
        assert_eq!(settings.acrylic_transparency, None);
        validate_settings(&settings).unwrap();
    }
    #[test]
    fn macos_transparency_does_not_reuse_or_overwrite_windows_acrylic() {
        let mut settings: Settings = serde_json::from_str(r#"{"acrylicTransparency":42}"#).unwrap();
        assert_eq!(settings.macos_transparency, None);
        settings.macos_transparency = Some(82);
        let saved = serde_json::to_string(&settings).unwrap();
        let restored: Settings = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored.acrylic_transparency, Some(42));
        assert_eq!(restored.macos_transparency, Some(82));
        assert_eq!(
            restored.background_transparency(),
            Some(if cfg!(target_os = "macos") { 82 } else { 42 })
        );
        validate_settings(&restored).unwrap();
        settings.macos_transparency = Some(101);
        assert!(validate_settings(&settings).is_err());
    }
    #[test]
    fn aliases_and_shortcut_collisions_are_validated() {
        let mut settings = Settings::default();
        settings.command_preferences.insert(
            "builtin:one".into(),
            Preference {
                shortcut: Some("Ctrl+Shift+J".into()),
                ..Default::default()
            },
        );
        assert!(check_shortcut(&settings, &[], "builtin:two", "Control+Shift+J").is_err());
        assert!(check_shortcut(&settings, &[], "builtin:one", "Control+Shift+J").is_ok());
        assert!(check_shortcut(&settings, &[], "builtin:two", &settings.shortcut).is_err());
        assert!(check_shortcut(&settings, &[], "host:launcher", &settings.shortcut).is_ok());
        assert!(check_shortcut(&settings, &[], "host:detach", "Ctrl+Shift+J").is_err());
        assert!(
            check_shortcut(
                &settings,
                &[],
                "builtin:two",
                if cfg!(target_os = "macos") {
                    "Super+D"
                } else {
                    "Control+D"
                }
            )
            .is_err()
        );
    }
    #[test]
    fn custom_launch_identity_survives_rename_and_duplicate_import() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("测试 file.txt");
        std::fs::write(&file, "fixture").unwrap();
        let first = make_entry(file.clone()).unwrap();
        let second = make_entry(file).unwrap();
        assert_eq!(first.id, second.id);
        assert!(first.path.contains("测试 file.txt"));
        assert!(make_entry(dir.path().join("missing")).is_err());
    }
}
