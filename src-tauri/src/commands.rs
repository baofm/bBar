use crate::{
    apps, context_menu, development, image_preview, launcher_clipboard,
    models::*,
    native, paths, plugin_input, plugin_io, plugins, runtime, sdk, search,
    storage::{Result, Store},
    system_settings, windows,
};
use base64::Engine;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tauri::{AppHandle, Emitter, Manager, State, Webview};
use tauri_plugin_autostart::ManagerExt as AutostartExt;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

mod catalog;
#[path = "commands/search.rs"]
mod search_commands_impl;
pub(crate) use search_commands_impl::*;
mod startup;
pub(crate) use catalog::command_exists;
pub(crate) use catalog::snapshot;
pub use startup::run;

pub struct AppState {
    pub directory_access: crate::directory_access::DirectoryAccess,
    pub browsers: windows::browser::BrowserManager,
    pub distribution: crate::distribution::Distribution,
    pub mcp: crate::mcp::Mcp,
    pub media: crate::media::Media,
    pub scheduler: crate::schedules::Scheduler,
    pub shortcuts: crate::routing::Shortcuts,
    pub network: crate::network::Network,
    pub notifications: crate::notifications::Notifications,
    pub dynamic_search: crate::dynamic_search::SearchManager,
    pub store: Mutex<Store>,
    pub apps: Mutex<Vec<AppEntry>>,
    pub search_index: Mutex<search::SearchIndex>,
    pub app_monitor: apps::monitor::Monitor,
    pub active: Mutex<HashMap<String, ActivePlugin>>,
    pub window_state: windows::WindowState,
    pub migrations: crate::plugin_data::MigrationManager,
    pub logs: crate::plugin_logs::PluginLogs,
    pending_install: Mutex<Option<PendingInstall>>,
    pending_reload: Mutex<Option<PendingInstall>>,
    pub pending_restore: Mutex<Option<crate::data_commands::PendingRestore>>,
    pending_diagnostics: Mutex<Option<(String, Value)>>,
    pub plugin_mutation: Mutex<()>,
    pub shortcut_error: Mutex<Option<String>>,
    pub autostart_error: Mutex<Option<String>>,
    pub dialog_open: AtomicBool,
    pub quitting: AtomicBool,
    #[cfg(windows)]
    pub right_drag_active: AtomicBool,
    pub data_dir: PathBuf,
    pub development: development::DevelopmentWatch,
    pub native: native::NativeManager,
    pub input: Mutex<Option<plugin_input::Selection>>,
    input_revision: AtomicU64,
    launcher_clipboard: launcher_clipboard::ClipboardState,
}

impl AppState {
    pub fn lock_store(&self) -> Result<std::sync::MutexGuard<'_, Store>> {
        crate::state_lock::lock(&self.store, "数据库")
    }
    pub fn lock_active(&self) -> Result<std::sync::MutexGuard<'_, HashMap<String, ActivePlugin>>> {
        crate::state_lock::lock(&self.active, "插件会话")
    }
}

struct PendingInstall {
    token: String,
    staged: tempfile::TempDir,
    record: PluginRecord,
    digest: String,
    original_root: Option<PathBuf>,
}

pub(crate) fn host(webview: &Webview) -> Result<()> {
    if webview.label() != "main" && !crate::system_plugins::authorized(webview) {
        return Err("此操作只允许主界面调用".into());
    }
    Ok(())
}

pub(crate) fn builtins() -> Vec<CommandItem> {
    [
        (
            "functions",
            "所有功能",
            "浏览内置功能和插件匹配",
            vec!["功能管理", "functions"],
        ),
        (
            "shortcuts",
            "快捷方式",
            "管理功能快捷键与别名",
            vec!["快捷键", "别名", "shortcuts"],
        ),
        (
            "apps",
            "本地启动",
            "管理自定义文件、文件夹及本地应用",
            vec!["应用管理", "启动项"],
        ),
        (
            "updates",
            "检查更新",
            "检查并安装 bBar 新版本",
            vec!["更新应用", "update"],
        ),
        (
            "plugins",
            "插件管理",
            "安装、启停与管理你的工具",
            vec!["插件", "plugins"],
        ),
        (
            "settings",
            "设置",
            "bBar · 外观、快捷键与使用偏好",
            vec!["bbar设置", "settings", "偏好"],
        ),
        (
            "refresh",
            "刷新应用",
            "重新扫描开始菜单、桌面与 Windows 应用",
            vec!["刷新", "refresh"],
        ),
        (
            "backup",
            "导出本地备份",
            "保存设置、插件清单及插件数据",
            vec!["备份", "backup"],
        ),
    ]
    .into_iter()
    .map(|(id, title, subtitle, keywords)| CommandItem {
        id: format!("builtin:{id}"),
        title: title.into(),
        subtitle: subtitle.into(),
        kind: "builtin".into(),
        icon: None,
        keywords: keywords.into_iter().map(String::from).collect(),
    })
    .collect()
}

pub(crate) fn catalog_changed(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let records = state.store.lock().unwrap().plugins();
        if let Ok(records) = records {
            state.development.refresh(records);
        }
        if let Err(error) = crate::routing::refresh(&app) {
            crate::host_error!("{error}");
        }
        let _ = app.emit_to("main", "catalog-changed", ());
    });
}

#[tauri::command(async)]
pub(crate) fn get_snapshot(webview: Webview, state: State<'_, AppState>) -> Result<Snapshot> {
    host(&webview)?;
    snapshot(&state)
}

pub(crate) fn selected_input(state: &AppState, id: &str) -> Result<plugin_input::Selection> {
    state
        .input
        .lock()
        .unwrap()
        .as_ref()
        .filter(|input| input.id == id)
        .cloned()
        .ok_or_else(|| "文件输入已失效，请重新选择".into())
}

pub(crate) fn begin_input(state: &AppState) -> u64 {
    let _input = state.input.lock().unwrap();
    state.input_revision.fetch_add(1, Ordering::SeqCst) + 1
}

pub(crate) fn accept_input(
    app: &AppHandle,
    selection: plugin_input::Selection,
    revision: u64,
) -> Option<plugin_input::InputSelection> {
    let state = app.state::<AppState>();
    let mut input = state.input.lock().unwrap();
    if state.input_revision.load(Ordering::SeqCst) != revision {
        return None;
    }
    let summary = selection.summary();
    *input = Some(selection);
    Some(summary)
}

pub(crate) fn capture_dropped_input(app: &AppHandle, paths: Vec<PathBuf>) {
    let app = app.clone();
    let revision = begin_input(&app.state::<AppState>());
    tauri::async_runtime::spawn_blocking(move || {
        match plugin_input::Selection::from_paths(paths) {
            Ok(selection) => {
                if let Some(summary) = accept_input(&app, selection, revision) {
                    let _ = app.emit_to("main", "input-captured", summary);
                }
            }
            Err(error) => {
                if app
                    .state::<AppState>()
                    .input_revision
                    .load(Ordering::SeqCst)
                    == revision
                {
                    let _ = app.emit_to("main", "input-error", error.message);
                }
            }
        }
    });
}

#[tauri::command]
async fn capture_input(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    source: String,
) -> Result<Option<plugin_input::InputSelection>> {
    host(&webview)?;
    let revision = begin_input(&state);
    let selection = match source.as_str() {
        "files" => {
            if state.dialog_open.swap(true, Ordering::SeqCst) {
                return Err("已有文件对话框打开".into());
            }
            let _guard = DialogGuard(&state.dialog_open);
            let parent = webview.window();
            let _hold = crate::windows::sessions::hold(&app, parent.label(), "dialog");
            let files = rfd::AsyncFileDialog::new()
                .set_parent(&parent)
                .set_title("选择交给插件处理的文件")
                .pick_files()
                .await;
            let _ = parent.set_focus();
            let Some(files) = files else { return Ok(None) };
            tauri::async_runtime::spawn_blocking(move || {
                plugin_input::Selection::from_paths(
                    files
                        .into_iter()
                        .map(|file| file.path().to_path_buf())
                        .collect(),
                )
                .map(Some)
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?
        }
        "clipboard" => tauri::async_runtime::spawn_blocking(plugin_input::Selection::clipboard)
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?,
        _ => return Err("不支持的输入来源".into()),
    };
    Ok(selection.and_then(|selection| accept_input(&app, selection, revision)))
}

#[tauri::command]
async fn capture_launcher_clipboard(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
) -> Result<Option<LauncherClipboard>> {
    host(&webview)?;
    let revision = begin_input(&state);
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let seconds = state.store.lock().unwrap().settings.auto_paste_seconds;
        let content = state.launcher_clipboard.capture_recent(seconds)?;
        if state.input_revision.load(Ordering::SeqCst) != revision {
            return Ok(None);
        }
        Ok(match content {
            Some(launcher_clipboard::Content::Text { text, path }) => {
                let mut input = state.input.lock().unwrap();
                if state.input_revision.load(Ordering::SeqCst) != revision {
                    return Ok(None);
                }
                *input = None;
                Some(LauncherClipboard::Text { text, path })
            }
            Some(launcher_clipboard::Content::Selection(selection)) => {
                accept_input(&app, selection, revision)
                    .map(|selection| LauncherClipboard::Selection { selection })
            }
            None => None,
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[derive(serde::Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum LauncherClipboard {
    Text {
        text: String,
        path: Option<String>,
    },
    Selection {
        selection: plugin_input::InputSelection,
    },
}

#[tauri::command]
fn clear_input(webview: Webview, state: State<'_, AppState>, id: String) -> Result<()> {
    host(&webview)?;
    let mut input = state.input.lock().unwrap();
    if input.as_ref().is_some_and(|input| input.id == id) {
        *input = None;
        state.input_revision.fetch_add(1, Ordering::SeqCst);
    }
    Ok(())
}

#[tauri::command]
async fn resolve_path(webview: Webview, text: String) -> Result<Option<String>> {
    host(&webview)?;
    if text.len() > 1024 * 1024 {
        return Ok(None);
    }
    tauri::async_runtime::spawn_blocking(move || {
        paths::resolve(&text).map(|target| target.path.to_string_lossy().into_owned())
    })
    .await
    .map_err(|error| error.to_string())
}

async fn launch_external(
    app: &AppHandle,
    open: impl FnOnce() -> Result<()> + Send + 'static,
) -> Result<()> {
    windows::hide(app)?;
    let result = tauri::async_runtime::spawn_blocking(open)
        .await
        .map_err(|error| error.to_string())
        .and_then(|result| result);
    if let Err(error) = result {
        windows::show(app)?;
        return Err(error);
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn execute_command(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
    query: String,
    input_id: Option<String>,
) -> Result<ExecuteResult> {
    host(&webview)?;
    if id.starts_with("dynamic:") {
        return crate::dynamic_search::execute(&app, &id)
            .await
            .map_err(|e| e.to_string());
    }
    {
        let store = state.store.lock().unwrap();
        if ((!store.settings.local_launch_enabled)
            && (id.starts_with("app:") || id.starts_with("system:settings:")))
            || store
                .settings
                .command_preferences
                .get(&id)
                .is_some_and(|preference| !preference.enabled)
        {
            return Err("此功能已停用".into());
        }
    }
    if crate::host_tools::is_tool(&id) {
        let result = crate::host_tools::execute(&app, &id).await?;
        if result.kind != "cancelled" {
            state.store.lock().unwrap().record_use(&id)?;
        }
        return Ok(result);
    }
    let mut result = ExecuteResult::action("launched");
    match id.as_str() {
        "builtin:save-image" => {
            let input = selected_input(&state, input_id.as_deref().ok_or("请先粘贴图片")?)?;
            let image = input.image.ok_or("当前输入不是图片")?;
            let owner = app.get_window("main").ok_or("主窗口不存在")?;
            if image_preview::save(&app, &owner, image).await?.is_none() {
                return Ok(ExecuteResult::action("cancelled"));
            }
            windows::hide(&app)?;
        }
        "builtin:preview-image" => {
            let input = input_id
                .as_deref()
                .map(|id| selected_input(&state, id))
                .transpose()?;
            let image = tauri::async_runtime::spawn_blocking(move || {
                let input = match input {
                    Some(input) => input,
                    None => {
                        let target = paths::resolve(&query).ok_or("请先粘贴图片或图片文件")?;
                        plugin_input::Selection::from_paths(vec![target.path])
                            .map_err(|error| error.to_string())?
                    }
                };
                input.preview_image().map_err(|error| error.to_string())
            })
            .await
            .map_err(|error| error.to_string())??;
            image_preview::open(&app, image)?;
            windows::hide(&app)?;
        }
        "builtin:open-url" => {
            let url = search::web_url(&query).ok_or("请输入有效的网页地址")?;
            launch_external(&app, move || {
                crate::desktop_context::open_url(url.as_str()).map_err(|error| error.message)
            })
            .await?;
            return Ok(result);
        }
        "builtin:open-file" | "builtin:open-directory" => {
            let open_file = id == "builtin:open-file";
            tauri::async_runtime::spawn_blocking(move || {
                let target = paths::resolve(&query).ok_or("文件或文件夹不存在或无法访问")?;
                let launchable = target.is_file || paths::is_application(&target.path);
                if open_file {
                    if !launchable {
                        return Err("目标不是文件".into());
                    }
                    apps::open(&target.path)
                } else if launchable {
                    apps::reveal_file(&target.path)
                } else {
                    apps::open(&target.path)
                }
            })
            .await
            .map_err(|error| error.to_string())??;
            windows::hide(&app)?;
            return Ok(result);
        }
        "builtin:settings" | "builtin:plugins" | "builtin:functions" | "builtin:shortcuts"
        | "builtin:apps" | "builtin:updates" => {
            result.kind = "navigate".into();
            result.view = Some(id.trim_start_matches("builtin:").into());
        }
        "builtin:calculator" => {
            let value = search::calculator(&query).ok_or("无效的计算表达式")?;
            write_clipboard(value)?;
            result.kind = "copied".into();
            result.message = Some("计算结果已复制".into());
        }
        "builtin:refresh" => {
            let handle = app.clone();
            tauri::async_runtime::spawn_blocking(move || apps::monitor::refresh(&handle))
                .await
                .map_err(|e| e.to_string())?;
            result.kind = "copied".into();
            result.message = Some("应用列表已刷新".into());
        }
        "builtin:backup" => {
            let path = export_backup(app.clone(), webview.clone(), state.clone()).await?;
            result.kind = "copied".into();
            result.message = Some(
                if path.is_some() {
                    "备份已导出"
                } else {
                    "已取消导出"
                }
                .into(),
            );
        }
        _ if id.starts_with("system:settings:") => {
            let target = system_settings::target(&id)?;
            #[cfg(target_os = "macos")]
            launch_external(&app, move || system_settings::open(target)).await?;
            #[cfg(not(target_os = "macos"))]
            launch_external(&app, move || apps::open(&target)).await?;
        }
        _ if id.starts_with("app:") => {
            let path = crate::host_catalog::launch_path(&state, &id)
                .ok_or("应用不存在，请刷新应用列表")?;
            launch_external(&app, move || apps::open(&path)).await?;
        }
        _ if id.starts_with("plugin:") => {
            let _mutation = state.plugin_mutation.lock().unwrap();
            let records = state.lock_store()?.recheck_plugins()?;
            let (record, feature, instruction) = records
                .iter()
                .filter(|p| p.runnable())
                .find_map(|record| {
                    crate::instructions::resolve(record, &id)
                        .map(|(feature, instruction)| (record, feature, instruction))
                })
                .ok_or("插件指令不存在或已停用")?;
            result.kind = "plugin".into();
            let mut input = input_id.map(|id| selected_input(&state, &id)).transpose()?;
            if matches!(
                instruction.trigger,
                crate::instructions::Trigger::Files { .. }
            ) && input.is_none()
            {
                let target = paths::resolve(&query).ok_or("此指令需要文件或文件夹输入")?;
                input = Some(
                    plugin_input::Selection::from_paths(vec![target.path])
                        .map_err(|e| e.to_string())?,
                );
            }
            crate::instructions::validate_invocation(&instruction, &query, input.as_ref())?;
            if feature.background && record.manifest.schema_version == 2 {
                windows::open_background_instruction(
                    &app,
                    record,
                    feature,
                    &instruction,
                    &query,
                    input,
                    "main",
                )?;
                state.store.lock().unwrap().record_use(&id)?;
                windows::hide(&app)?;
                return Ok(ExecuteResult::action("launched"));
            }
            let previous = windows::sessions::attached(&app);
            result.plugin = Some(
                match windows::open_instruction(
                    &app,
                    record,
                    feature,
                    &instruction,
                    &query,
                    input,
                    "main",
                ) {
                    Ok(session) => session,
                    Err(error) => {
                        let failed = runtime::current(&app)
                            .filter(|session| {
                                session.id == record.manifest.id
                                    && previous.as_ref() != Some(&session.token)
                            })
                            .ok_or(error)?;
                        PluginSession {
                            window_label: "main".into(),
                            id: record.manifest.id.clone(),
                            token: failed.token,
                            name: record.manifest.name.clone(),
                            feature_title: feature.title.clone(),
                        }
                    }
                },
            );
        }
        _ => return Err("未知命令".into()),
    }
    state.store.lock().unwrap().record_use(&id)?;
    Ok(result)
}

#[tauri::command(async)]
pub(crate) fn set_pinned(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
    pinned: bool,
) -> Result<()> {
    host(&webview)?;
    if pinned && !command_exists(&state, &id)? {
        return Err("不能固定不存在的命令".into());
    }
    state.store.lock().unwrap().set_pinned(&id, pinned)?;
    catalog_changed(&app);
    Ok(())
}

async fn command_menu(
    state: &AppState,
    id: &str,
    source: CommandMenuSource,
) -> Result<(Vec<CommandMenuItem>, Option<PathBuf>)> {
    let snapshot = snapshot(state)?;
    let Some(command) = snapshot
        .commands
        .into_iter()
        .find(|command| command.id == id)
    else {
        return Ok((Vec::new(), None));
    };
    let pinned = snapshot.pinned_ids.iter().any(|item| item == id);
    let recent = snapshot.recent_ids.iter().any(|item| item == id);
    let panel_pinned = snapshot
        .settings
        .super_panel
        .pins
        .iter()
        .any(|item| item == id);
    let path = crate::host_catalog::launch_path(state, id);
    tauri::async_runtime::spawn_blocking(move || {
        let mut items = context_menu::items(&command, source, pinned, recent, path.as_deref());
        if !items.is_empty() {
            let index = usize::from(source == CommandMenuSource::Recent && recent) + 1;
            items.insert(
                index,
                if panel_pinned {
                    CommandMenuItem {
                        action: CommandMenuAction::PanelUnpin,
                        label: "取消固定到超级面板",
                    }
                } else {
                    CommandMenuItem {
                        action: CommandMenuAction::PanelPin,
                        label: "固定到超级面板",
                    }
                },
            );
        }
        (items, path)
    })
    .await
    .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) async fn get_command_menu(
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
    source: CommandMenuSource,
) -> Result<Vec<CommandMenuItem>> {
    host(&webview)?;
    Ok(command_menu(&state, &id, source).await?.0)
}

#[tauri::command]
pub(crate) async fn execute_command_menu(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
    source: CommandMenuSource,
    action: CommandMenuAction,
) -> Result<ExecuteResult> {
    host(&webview)?;
    let (items, path) = command_menu(&state, &id, source).await?;
    if !items.iter().any(|item| item.action == action) {
        return Err("此菜单操作已不可用，请重新打开菜单".into());
    }
    let mut result = ExecuteResult::action("updated");
    match action {
        CommandMenuAction::RemoveRecent => {
            state.store.lock().unwrap().remove_recent(&id)?;
        }
        CommandMenuAction::Pin | CommandMenuAction::Unpin => {
            state
                .store
                .lock()
                .unwrap()
                .set_pinned(&id, action == CommandMenuAction::Pin)?;
        }
        CommandMenuAction::PanelPin | CommandMenuAction::PanelUnpin => {
            crate::super_panel::set_super_panel_pin(
                app.clone(),
                webview,
                id.clone(),
                action == CommandMenuAction::PanelPin,
                None,
            )?;
        }
        CommandMenuAction::Reveal => {
            let path = path.ok_or("应用路径不存在")?;
            tauri::async_runtime::spawn_blocking(move || apps::reveal_file(&path))
                .await
                .map_err(|error| error.to_string())??;
            windows::hide(&app)?;
            result.kind = "launched".into();
        }
        CommandMenuAction::RunAsAdmin => {
            let path = path.ok_or("应用路径不存在")?;
            state.dialog_open.store(true, Ordering::SeqCst);
            let _guard = DialogGuard(&state.dialog_open);
            let started = tauri::async_runtime::spawn_blocking(move || apps::run_as_admin(&path))
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result);
            match started {
                Ok(true) => {
                    state.store.lock().unwrap().record_use(&id)?;
                    windows::hide(&app)?;
                    result.kind = "launched".into();
                }
                Ok(false) => {
                    windows::show(&app)?;
                    result.message = Some("已取消管理员启动".into());
                }
                Err(error) => {
                    windows::show(&app)?;
                    return Err(error);
                }
            }
        }
    }
    Ok(result)
}

fn register_shortcut(app: &AppHandle, shortcut: &str) -> Result<()> {
    app.global_shortcut()
        .on_shortcut(shortcut, |app, _, event| {
            if event.state == ShortcutState::Pressed
                && let Err(error) = windows::toggle(app, true)
            {
                crate::host_error!("{error}");
            }
        })
        .map_err(|e| format!("无法注册快捷键 {shortcut}，可能已被其他应用占用：{e}"))
}

fn autostart(app: &AppHandle, enable: bool) -> Result<()> {
    let result = if enable {
        app.autolaunch().enable()
    } else {
        app.autolaunch().disable()
    }
    .map_err(|e| format!("无法设置开机启动：{e}"));
    *app.state::<AppState>().autostart_error.lock().unwrap() = result.as_ref().err().cloned();
    result
}

pub(crate) fn apply_restored_settings(
    app: &AppHandle,
    state: &AppState,
    previous: Option<&Settings>,
) -> Vec<String> {
    let mut warnings = Vec::new();
    if let Err(error) = state.store.lock().unwrap().migrate_panel_pins() {
        warnings.push(error);
    }
    let settings = state.store.lock().unwrap().settings.clone();
    // A failed restore may leave the previously registered shortcut active while
    // the saved settings already contain the requested one. Reconcile on retry/undo.
    let retry_shortcut = previous.is_none() || state.shortcut_error.lock().unwrap().is_some();
    if retry_shortcut {
        if let Err(error) = crate::routing::clear_registry(app) {
            warnings.push(error);
        }
        crate::super_panel::registry_cleared(app);
    }
    if retry_shortcut || previous.is_some_and(|previous| previous.shortcut != settings.shortcut) {
        match register_shortcut(app, &settings.shortcut) {
            Ok(()) => {
                if !retry_shortcut && let Some(previous) = previous {
                    let _ = app.global_shortcut().unregister(previous.shortcut.as_str());
                }
                *state.shortcut_error.lock().unwrap() = None;
            }
            Err(error) => {
                *state.shortcut_error.lock().unwrap() = Some(error.clone());
                warnings.push(error);
            }
        }
    }
    if let Err(error) = autostart(app, settings.launch_at_login) {
        warnings.push(error);
    }
    if let Err(error) = crate::super_panel::configure(app, &settings.super_panel) {
        *app.state::<crate::super_panel::PanelState>()
            .error
            .lock()
            .unwrap() = Some(error.clone());
        warnings.push(error);
    }
    let theme = json!(settings.theme).to_string();
    let detach_shortcut = json!(settings.detach_shortcut).to_string();
    windows::appearance::update_theme(app, &settings.theme);
    windows::appearance::update_theme_color(app, &settings.theme_color);
    windows::appearance::update_topbar_accent_line(app, settings.topbar_accent_line);
    windows::appearance::update_transparency(app, settings.background_transparency());
    crate::super_panel::changed(app);
    for token in state.active.lock().unwrap().keys() {
        if let Some(view) = app.get_webview(token) {
            let _ = view.eval(format!(
                "window.__bbarTheme({theme});window.__BBAR_DETACH_SHORTCUT__={detach_shortcut}"
            ));
        }
    }
    windows::sessions::changed(app);
    if let Err(error) = crate::routing::refresh(app) {
        warnings.push(error);
    }
    if let Err(error) = crate::wake::configure(app) {
        warnings.push(error);
    }
    warnings
}

#[tauri::command]
pub(crate) async fn save_settings(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    settings: Settings,
    retry_shortcut: Option<bool>,
    retry_autostart: Option<bool>,
    panel_changes: Option<crate::super_panel::SettingsChange>,
) -> Result<Snapshot> {
    host(&webview)?;
    save_settings_inner(
        app,
        state,
        settings,
        retry_shortcut,
        retry_autostart,
        panel_changes,
        None,
    )
}

pub(crate) fn patch_settings(
    app: AppHandle,
    change: serde_json::Map<String, Value>,
) -> Result<Snapshot> {
    let state = app.state::<AppState>();
    let initial = state.store.lock().unwrap().settings.clone();
    let panel = change
        .get("superPanel")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| e.to_string())?;
    save_settings_inner(
        app.clone(),
        state,
        initial,
        Some(change.contains_key("shortcut")),
        Some(change.contains_key("launchAtLogin")),
        panel,
        Some(change),
    )
}

fn save_settings_inner(
    app: AppHandle,
    state: State<'_, AppState>,
    mut settings: Settings,
    retry_shortcut: Option<bool>,
    retry_autostart: Option<bool>,
    panel_changes: Option<crate::super_panel::SettingsChange>,
    patch: Option<serde_json::Map<String, Value>>,
) -> Result<Snapshot> {
    let panel_state = app.state::<crate::super_panel::PanelState>();
    let _mutation = panel_state.mutation.lock().unwrap();
    let previous = state.store.lock().unwrap().settings.clone();
    if let Some(patch) = patch {
        let mut merged = serde_json::to_value(&previous).map_err(|e| e.to_string())?;
        let object = merged.as_object_mut().unwrap();
        for (key, value) in patch {
            if !object.contains_key(&key)
                || ["customLaunches", "commandPreferences", "nodePath"].contains(&key.as_str())
            {
                return Err(format!("不可通过通用设置修改 {key}"));
            }
            if key != "superPanel" {
                object.insert(key, value);
            }
        }
        settings = serde_json::from_value(merged).map_err(|e| e.to_string())?;
    }
    // These collections are edited by their own commands; do not overwrite them
    // with an older snapshot from a concurrent general-settings edit.
    settings.custom_launches = previous.custom_launches.clone();
    settings.node_path = previous.node_path.clone();
    settings.command_preferences = previous.command_preferences.clone();
    if settings.share_plugin_browser && !previous.share_plugin_browser {
        app.state::<crate::browser_profiles::Profiles>()
            .capability
            .lock()
            .unwrap()
            .clone()?;
    }
    crate::host_catalog::validate_settings(&settings)?;
    if let Some(change) = panel_changes {
        settings.super_panel = change.apply(previous.super_panel.clone());
    }
    if !["dark", "light", "system"].contains(&settings.theme.as_str()) {
        return Err("无效的主题".into());
    }
    if !["ocean", "neutral", "emerald", "amber"].contains(&settings.theme_color.as_str()) {
        return Err("无效的主题配色".into());
    }
    if settings.shortcut.len() > 100 || !settings.shortcut.contains('+') {
        return Err("请使用包含修饰键的快捷键，例如 Alt+Shift+Space".into());
    }
    settings.super_panel.validate(&settings.shortcut)?;
    let records = state.store.lock().unwrap().plugins()?;
    if previous.shortcut != settings.shortcut {
        crate::host_catalog::check_shortcut(
            &settings,
            &records,
            "host:launcher",
            &settings.shortcut,
        )?;
    }
    if previous.detach_shortcut != settings.detach_shortcut {
        crate::host_catalog::check_shortcut(
            &settings,
            &records,
            "host:detach",
            &settings.detach_shortcut,
        )?;
    }
    if settings.super_panel.master_enabled
        && (!previous.super_panel.master_enabled
            || previous.super_panel.shortcut != settings.super_panel.shortcut)
    {
        crate::host_catalog::check_shortcut(
            &settings,
            &records,
            "host:panel",
            &settings.super_panel.shortcut,
        )?;
    }
    let change_key = crate::host_catalog::shortcut_id(&previous.shortcut).ok()
        != Some(crate::host_catalog::shortcut_id(&settings.shortcut)?);
    let register_key = change_key
        || (retry_shortcut.unwrap_or(false) && state.shortcut_error.lock().unwrap().is_some());
    let panel_changed = previous.super_panel != settings.super_panel;
    if panel_changed {
        crate::super_panel::configure(&app, &settings.super_panel)?;
    }
    if register_key && let Err(error) = register_shortcut(&app, &settings.shortcut) {
        if panel_changed {
            let _ = crate::super_panel::configure(&app, &previous.super_panel);
        }
        return Err(error);
    }
    let register_autostart =
        previous.launch_at_login != settings.launch_at_login || retry_autostart.unwrap_or(false);
    if register_autostart && let Err(error) = autostart(&app, settings.launch_at_login) {
        if register_key {
            let _ = app.global_shortcut().unregister(settings.shortcut.as_str());
        }
        if panel_changed {
            let _ = crate::super_panel::configure(&app, &previous.super_panel);
        }
        return Err(error);
    }
    if let Err(error) = state.store.lock().unwrap().save_settings(settings.clone()) {
        if register_key {
            let _ = app.global_shortcut().unregister(settings.shortcut.as_str());
        }
        if register_autostart {
            let _ = autostart(&app, previous.launch_at_login);
        }
        if panel_changed {
            let _ = crate::super_panel::configure(&app, &previous.super_panel);
        }
        return Err(error);
    }
    if let Err(error) = crate::wake::configure(&app) {
        state
            .store
            .lock()
            .unwrap()
            .save_settings(previous.clone())?;
        let _ = crate::wake::configure(&app);
        if register_key {
            let _ = app.global_shortcut().unregister(settings.shortcut.as_str());
        }
        if register_autostart {
            let _ = autostart(&app, previous.launch_at_login);
        }
        if panel_changed {
            let _ = crate::super_panel::configure(&app, &previous.super_panel);
        }
        return Err(error);
    }
    if change_key {
        let _ = app.global_shortcut().unregister(previous.shortcut.as_str());
    }
    if register_key {
        *state.shortcut_error.lock().unwrap() = None;
    }
    let theme = serde_json::to_string(&settings.theme).map_err(|e| e.to_string())?;
    let detach_shortcut =
        serde_json::to_string(&settings.detach_shortcut).map_err(|e| e.to_string())?;
    windows::appearance::update_theme(&app, &settings.theme);
    if previous.theme_color != settings.theme_color {
        windows::appearance::update_theme_color(&app, &settings.theme_color);
    }
    if previous.topbar_accent_line != settings.topbar_accent_line {
        windows::appearance::update_topbar_accent_line(&app, settings.topbar_accent_line);
    }
    if previous.background_transparency() != settings.background_transparency() {
        windows::appearance::update_transparency(&app, settings.background_transparency());
    }
    crate::super_panel::changed(&app);
    for label in state.active.lock().unwrap().keys() {
        if let Some(view) = app.get_webview(label) {
            let _ = view.eval(format!(
                "window.__bbarTheme({theme});window.__BBAR_DETACH_SHORTCUT__={detach_shortcut}"
            ));
        }
    }
    windows::sessions::changed(&app);
    let _ = app.emit_to("main", "settings-changed", ());
    if let Err(error) = crate::routing::refresh(&app) {
        let _ = app.emit_to("main", "input-error", error);
    }
    snapshot(&state)
}

#[tauri::command]
pub(crate) async fn refresh_apps(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
) -> Result<Snapshot> {
    host(&webview)?;
    tauri::async_runtime::spawn_blocking(move || apps::monitor::refresh(&app))
        .await
        .map_err(|e| e.to_string())?;
    snapshot(&state)
}

pub(crate) struct DialogGuard<'a>(pub &'a AtomicBool);
impl Drop for DialogGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[tauri::command]
pub(crate) async fn choose_plugin(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    kind: String,
) -> Result<Option<PluginInspection>> {
    host(&webview)?;
    state.pending_install.lock().unwrap().take();
    state.dialog_open.store(true, Ordering::SeqCst);
    let _guard = DialogGuard(&state.dialog_open);
    let parent = webview.window();
    let _hold = crate::windows::sessions::hold(&app, parent.label(), "dialog");
    let dialog = rfd::AsyncFileDialog::new().set_parent(&parent);
    let file = match kind.as_str() {
        "package" => {
            dialog
                .set_title("安装 bBar 插件")
                .add_filter("bBar 插件包", &["bbar", "btool", "zip"])
                .pick_file()
                .await
        }
        "directory" => {
            dialog
                .set_title("选择包含 bbar.json 或 btools.json 的插件目录")
                .pick_folder()
                .await
        }
        _ => return Err("不支持的安装来源".into()),
    };
    let Some(file) = file else { return Ok(None) };
    let path = file.path();
    let staged = plugins::stage(path, &state.data_dir.join("staging"))?;
    let manifest = plugins::read_manifest(staged.path())?;
    let records = state.store.lock().unwrap().plugins()?;
    plugins::check_identity(&manifest.id, &records)?;
    state.store.lock().unwrap().check_identity(&manifest.id)?;
    let original = records.iter().find(|p| p.manifest.id == manifest.id);
    let existing_version = original.map(|p| p.manifest.version.clone());
    let record = PluginRecord {
        preferences: Default::default(),
        dynamic_features: vec![],
        manifest,
        root: staged.path().into(),
        enabled: true,
        source_type: kind,
        development_path: path.is_dir().then(|| path.to_path_buf()),
        auto_reload: false,
        issue: None,
    };
    let token = uuid::Uuid::new_v4().to_string();
    let digest = plugins::content_digest(staged.path())?;
    let result = PluginInspection {
        token: Some(token.clone()),
        digest: Some(digest.clone()),
        path: path.to_string_lossy().into_owned(),
        plugin: plugins::info(&record),
        existing_version,
    };
    parent.set_focus().map_err(|e| e.to_string())?;
    *state.pending_install.lock().unwrap() = Some(PendingInstall {
        token,
        staged,
        record,
        digest,
        original_root: original.map(|p| p.root.clone()),
    });
    Ok(Some(result))
}

#[tauri::command]
pub(crate) fn cancel_plugin_install(
    webview: Webview,
    state: State<'_, AppState>,
    token: String,
) -> Result<()> {
    host(&webview)?;
    let mut pending = state.pending_install.lock().unwrap();
    if pending
        .as_ref()
        .is_some_and(|preview| preview.token == token)
    {
        pending.take();
    }
    let mut reload = state.pending_reload.lock().unwrap();
    if reload
        .as_ref()
        .is_some_and(|preview| preview.token == token)
    {
        reload.take();
    }
    Ok(())
}

pub(crate) fn close_if_active(app: &AppHandle, id: &str) -> Result<()> {
    app.state::<AppState>().native.stop(id);
    windows::sessions::close_plugin(app, id)
}

pub(crate) fn prepare_online_install(
    app: &AppHandle,
    staged: tempfile::TempDir,
    source: &str,
    publisher: &str,
) -> Result<PluginInspection> {
    let state = app.state::<AppState>();
    let _mutation = state.plugin_mutation.lock().unwrap();
    let manifest = plugins::read_manifest(staged.path())?;
    let records = state.store.lock().unwrap().plugins()?;
    plugins::check_identity(&manifest.id, &records)?;
    state.store.lock().unwrap().check_identity(&manifest.id)?;
    let previous = records.iter().find(|p| p.manifest.id == manifest.id);
    let record = PluginRecord {
        preferences: Default::default(),
        dynamic_features: vec![],
        manifest,
        root: staged.path().into(),
        enabled: true,
        source_type: "package".into(),
        development_path: None,
        auto_reload: false,
        issue: None,
    };
    let token = uuid::Uuid::new_v4().to_string();
    let digest = plugins::content_digest(staged.path())?;
    let inspection = PluginInspection {
        token: Some(token.clone()),
        digest: Some(digest.clone()),
        path: format!("{source} · 已验证发布者：{publisher}"),
        plugin: plugins::info(&record),
        existing_version: previous.map(|p| p.manifest.version.clone()),
    };
    *state.pending_install.lock().unwrap() = Some(PendingInstall {
        token,
        staged,
        record,
        digest,
        original_root: previous.map(|p| p.root.clone()),
    });
    Ok(inspection)
}

#[tauri::command]
pub(crate) async fn install_plugin(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    token: String,
    approved_permissions: Vec<String>,
) -> Result<Snapshot> {
    host(&webview)?;
    let _mutation = state.plugin_mutation.lock().unwrap();
    let preview = {
        let mut pending = state.pending_install.lock().unwrap();
        if pending
            .as_ref()
            .is_none_or(|preview| preview.token != token)
        {
            return Err("安装预览已失效，请重新选择插件".into());
        }
        pending.take().expect("validated installation token")
    };
    let records = state.store.lock().unwrap().plugins()?;
    plugins::check_identity(&preview.record.manifest.id, &records)?;
    state
        .store
        .lock()
        .unwrap()
        .check_identity(&preview.record.manifest.id)?;
    let old = records
        .iter()
        .find(|p| p.manifest.id == preview.record.manifest.id);
    if old.as_ref().map(|p| &p.root) != preview.original_root.as_ref() {
        return Err("预览后目标插件已发生变化，请重新确认".into());
    }
    if plugins::content_digest(preview.staged.path())? != preview.digest {
        return Err("暂存快照发生变化，请重新选择插件".into());
    }
    #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
    crate::acceptance::checkpoint("before-publish", &preview.record.manifest.id)?;
    let mut record = plugins::publish(
        preview.staged,
        &state.data_dir,
        &approved_permissions,
        &preview.record.source_type,
    )?;
    #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
    crate::acceptance::checkpoint("after-publish", &record.manifest.id)?;
    record.development_path = preview.record.development_path;
    if let Some(old) = &old {
        record.enabled = old.enabled;
        record.auto_reload = record.development_path.is_some() && old.auto_reload;
    }
    if let Err(error) = close_if_active(&app, &record.manifest.id) {
        let _ = plugins::remove_managed_directory(&state.data_dir.join("plugins"), &record.root);
        return Err(error);
    }
    commit_version(&state, &record, old, "install", None, false)?;
    catalog_changed(&app);
    snapshot(&state)
}

fn installed_plugin(state: &AppState, id: &str) -> Result<PluginRecord> {
    state
        .store
        .lock()
        .unwrap()
        .plugins()?
        .iter()
        .find(|plugin| plugin.manifest.id == id)
        .cloned()
        .ok_or("插件不存在".into())
}

fn commit_version(
    state: &AppState,
    record: &PluginRecord,
    old: Option<&PluginRecord>,
    reason: &str,
    consumed: Option<&str>,
    restore_data: bool,
) -> Result<()> {
    state.native.stop(&record.manifest.id);
    let result = state.store.lock().unwrap().switch_plugin_version(
        record,
        old,
        reason,
        consumed,
        restore_data,
    );
    let obsolete = match result {
        Ok(paths) => paths,
        Err(error) => {
            if old.is_none_or(|old| old.root != record.root) {
                let _ = plugins::remove_managed_directory(
                    &state.data_dir.join("plugins"),
                    &record.root,
                );
            }
            return Err(error);
        }
    };
    for path in obsolete {
        if let Err(error) =
            plugins::remove_managed_directory(&state.data_dir.join("plugins"), &path)
        {
            let _ = state.store.lock().unwrap().append_plugin_log(
                &record.manifest.id,
                "warn",
                "host",
                &format!("过期版本目录暂未清理：{error}"),
            );
        }
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn get_plugin_history(
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<PluginHistoryEntry>> {
    host(&webview)?;
    installed_plugin(&state, &id)?;
    let store = state.store.lock().unwrap();
    store
        .plugin_history(&id)?
        .into_iter()
        .map(|entry| {
            let (data, issue) = match store.version_data(&entry.id) {
                Ok(data) => (data, entry.record.issue),
                Err(error) => (None, Some(format!("回退点数据无法读取：{error}"))),
            };
            Ok(PluginHistoryEntry {
                id: entry.id,
                version: entry.record.manifest.version,
                name: entry.record.manifest.name,
                created_at: entry.created_at,
                reason: entry.reason,
                source_type: entry.record.source_type,
                permissions: entry.record.manifest.permissions,
                available: issue.is_none(),
                issue,
                data_version: data.as_ref().map(|data| data.data_version),
                data_keys: data.as_ref().map(|data| data.entries.len()),
            })
        })
        .collect()
}

#[tauri::command]
pub(crate) async fn rollback_plugin(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
    history_id: String,
    approved_permissions: Vec<String>,
    restore_data: Option<bool>,
) -> Result<Snapshot> {
    host(&webview)?;
    crate::system_plugins::mutable(&id)?;
    let _mutation = state.plugin_mutation.lock().unwrap();
    let old = installed_plugin(&state, &id)?;
    let history = state
        .store
        .lock()
        .unwrap()
        .plugin_history(&id)?
        .into_iter()
        .find(|entry| entry.id == history_id)
        .ok_or("回退点不存在，请刷新版本历史")?;
    if let Some(issue) = &history.record.issue {
        return Err(issue.clone());
    }
    let staged = plugins::stage(&history.record.root, &state.data_dir.join("staging"))?;
    let manifest = plugins::read_manifest(staged.path())?;
    if manifest.id != id
        || serde_json::to_value(&manifest).map_err(|e| e.to_string())?
            != serde_json::to_value(&history.record.manifest).map_err(|e| e.to_string())?
    {
        return Err("历史版本的配置已改变，不能回退到此快照".into());
    }
    let mut record = plugins::publish(
        staged,
        &state.data_dir,
        &approved_permissions,
        &history.record.source_type,
    )?;
    record.enabled = old.enabled;
    record.development_path = history.record.development_path;
    record.auto_reload = false;
    if let Err(error) = close_if_active(&app, &id) {
        let _ = plugins::remove_managed_directory(&state.data_dir.join("plugins"), &record.root);
        return Err(error);
    }
    commit_version(
        &state,
        &record,
        Some(&old),
        "rollback",
        Some(&history_id),
        restore_data == Some(true),
    )?;
    let _ = state.store.lock().unwrap().append_plugin_log(
        &id,
        "info",
        "host",
        &format!(
            "已回退到 {}；{}，自动重载已关闭。",
            record.manifest.version,
            if restore_data == Some(true) {
                "已恢复关联数据，并保存回退前快照"
            } else {
                "保留当前插件数据"
            }
        ),
    );
    catalog_changed(&app);
    snapshot(&state)
}

#[tauri::command]
fn get_plugin_runtime(
    app: AppHandle,
    webview: Webview,
) -> Result<Option<runtime::PluginRuntimeState>> {
    host(&webview)?;
    Ok(runtime::current(&app))
}

#[tauri::command]
async fn restart_plugin(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
) -> Result<PluginReloadResult> {
    host(&webview)?;
    let _mutation = state.plugin_mutation.lock().unwrap();
    let record = installed_plugin(&state, &id)?;
    if !record.enabled {
        return Err("插件已停用".into());
    }
    let active = state
        .active
        .lock()
        .unwrap()
        .values()
        .find(|active| active.plugin_id == id)
        .cloned()
        .ok_or("插件会话已结束")?;
    let feature = record
        .manifest
        .features
        .iter()
        .find(|feature| feature.code == active.feature_code)
        .ok_or("当前功能已不存在，请从详情重新打开")?;
    let session = windows::open_plugin_content(
        &app,
        &record,
        feature,
        &active.query,
        &active.sub_input,
        true,
        active.input.clone(),
    )?;
    Ok(PluginReloadResult {
        snapshot: snapshot(&state)?,
        session: Some(session),
    })
}

#[tauri::command(async)]
pub(crate) fn get_plugin_details(
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
) -> Result<PluginDetails> {
    host(&webview)?;
    let record = installed_plugin(&state, &id)?;
    let mut info = plugins::info(&record);
    info.native_running = state.native.running(&id);
    let browser_runtime = crate::browser_profiles::status(webview.app_handle(), &id)?;
    Ok(PluginDetails {
        browser_runtime,
        runtime_settings: state.store.lock().unwrap().plugin_runtime_settings(&id)?,
        runtime_capabilities: crate::plugin_runtime::capabilities(&record),
        plugin: info,
        main: record.manifest.main,
        engine_range: record.manifest.engines.bbar,
        api_version: record.manifest.engines.api,
        installed_path: record.root.to_string_lossy().into_owned(),
    })
}

#[tauri::command]
async fn set_plugin_debugging(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Result<()> {
    host(&webview)?;
    let _mutation = state.plugin_mutation.lock().unwrap();
    let record = installed_plugin(&state, &id)?;
    if record.source_type != "directory" {
        return Err("开发者工具仅供开发目录插件使用".into());
    }
    let token = state
        .active
        .lock()
        .unwrap()
        .iter()
        .find(|(_, active)| active.plugin_id == id)
        .map(|(token, _)| token.clone())
        .ok_or("请先打开此开发插件")?;
    let plugin = app
        .get_webview(&token)
        .ok_or("插件页面已关闭，请重新打开")?;
    runtime::set_debugging(&app, &token, enabled);
    if enabled {
        plugin.open_devtools();
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn get_native_status(
    webview: Webview,
    state: State<'_, AppState>,
) -> Result<Vec<Value>> {
    host(&webview)?;
    #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
    crate::acceptance::observe_native_status()?;
    Ok(state.native.status())
}

#[tauri::command]
pub(crate) async fn cancel_native_task(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
    task_id: String,
) -> Result<()> {
    host(&webview)?;
    installed_plugin(&state, &id)?;
    state
        .native
        .cancel_task(&id, &task_id)
        .map_err(|error| error.to_string())?;
    let _ = app.emit_to("main", "native-status-changed", ());
    Ok(())
}

#[tauri::command(async)]
pub(crate) fn preview_plugin_diagnostics(
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
    include_logs: bool,
) -> Result<Value> {
    host(&webview)?;
    let record = installed_plugin(&state, &id)?;
    let pages: Vec<_> = state.active.lock().unwrap().iter().filter(|(_, active)| active.plugin_id == id).map(|(token, active)| json!({
        "token":token,"window":active.window_label,"feature":active.feature_code,
        "visible":active.visible,"debugging":active.debugging,"closed":active.cancellation.is_cancelled(),
        "state":active.health.state,"errorCode":active.health.snapshot(token, active).kind,
        "resourceCounts":{"fileHandles":active.files.count(),"requestReservations":active.requests.count()}
    })).collect();
    let mut native = state
        .native
        .status()
        .into_iter()
        .find(|item| item["id"] == id);
    if let Some(native) = native.as_mut()
        && let Some(tasks) = native["tasks"].as_array_mut()
    {
        for task in tasks {
            if let Some(task) = task.as_object_mut() {
                task.remove("result");
                task.remove("message");
                task.remove("error");
            }
        }
    }
    let store = state.store.lock().unwrap();
    let stats = store.db.query_row("SELECT COUNT(*),COALESCE(SUM(length(CAST(value AS BLOB))),0) FROM plugin_kv WHERE plugin_id=?1", [&id], |row| Ok((row.get::<_,i64>(0)?,row.get::<_,i64>(1)?))).map_err(|error| error.to_string())?;
    let logs = if include_logs {
        Some(store.plugin_logs(&id)?)
    } else {
        None
    };
    let report = json!({"formatVersion":1,"appVersion":env!("CARGO_PKG_VERSION"),"createdAt":crate::backup::now(),
        "plugin":plugins::info(&record),"pages":pages,"native":native,
        "dataUsage":{"keys":stats.0,"valueBytes":stats.1},"logs":logs,
        "hostLogs":if include_logs {Some(crate::host_log::preview(&state.data_dir).map_err(|error|error.to_string())?)} else {None},
        "scope":"metadata and runtime status; optional plugin and host logs may contain local paths and plugin IDs; no KV values, clipboard, request bodies or task results"});
    let token = uuid::Uuid::new_v4().to_string();
    *state.pending_diagnostics.lock().unwrap() = Some((token.clone(), report.clone()));
    Ok(json!({"token":token,"report":report}))
}

#[tauri::command]
pub(crate) fn cancel_plugin_diagnostics(
    webview: Webview,
    state: State<'_, AppState>,
    token: String,
) -> Result<()> {
    host(&webview)?;
    let mut pending = state.pending_diagnostics.lock().unwrap();
    if pending
        .as_ref()
        .is_some_and(|(current, _)| current == &token)
    {
        pending.take();
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn export_plugin_diagnostics(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    token: String,
) -> Result<Option<String>> {
    host(&webview)?;
    let report = state
        .pending_diagnostics
        .lock()
        .unwrap()
        .as_ref()
        .filter(|(current, _)| current == &token)
        .map(|(_, report)| report.clone())
        .ok_or("诊断预览已失效，请重新预览")?;
    if state.dialog_open.swap(true, Ordering::SeqCst) {
        return Err("已有文件对话框打开".into());
    }
    let _guard = DialogGuard(&state.dialog_open);
    let parent = webview.window();
    let _hold = crate::windows::sessions::hold(&app, parent.label(), "dialog");
    let selected = rfd::AsyncFileDialog::new()
        .set_parent(&parent)
        .set_title("导出插件诊断")
        .set_file_name("bbar-plugin-diagnostics.json")
        .save_file()
        .await;
    let Some(file) = selected else {
        return Ok(None);
    };
    crate::backup::atomic_write(
        file.path(),
        &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?,
    )?;
    Ok(Some(file.path().to_string_lossy().into_owned()))
}

#[tauri::command]
pub(crate) async fn stop_plugin_native(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
) -> Result<Snapshot> {
    host(&webview)?;
    crate::system_plugins::mutable(&id)?;
    let _mutation = state.plugin_mutation.lock().unwrap();
    installed_plugin(&state, &id)?;
    state.native.stop(&id);
    catalog_changed(&app);
    snapshot(&state)
}

#[tauri::command(async)]
pub(crate) fn get_plugin_logs(
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<PluginLogEntry>> {
    host(&webview)?;
    installed_plugin(&state, &id)?;
    state.store.lock().unwrap().plugin_logs(&id)
}

#[tauri::command]
pub(crate) fn clear_plugin_logs(
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
) -> Result<()> {
    host(&webview)?;
    installed_plugin(&state, &id)?;
    let store = state.store.lock().unwrap();
    state.logs.clear(&id);
    store.clear_plugin_logs(&id)
}

#[tauri::command]
pub(crate) async fn inspect_development_plugin(
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
) -> Result<PluginInspection> {
    host(&webview)?;
    crate::system_plugins::mutable(&id)?;
    state.pending_reload.lock().unwrap().take();
    let record = installed_plugin(&state, &id)?;
    let staged =
        plugins::stage_development(&record, &state.data_dir.join("staging")).map_err(|error| {
            let _ = state.store.lock().unwrap().append_plugin_log(
                &id,
                "error",
                "host",
                &format!("开发目录校验失败：{error}"),
            );
            error
        })?;
    let candidate = PluginRecord {
        preferences: Default::default(),
        dynamic_features: vec![],
        manifest: plugins::read_manifest(staged.path())?,
        root: staged.path().into(),
        issue: None,
        ..record.clone()
    };
    let token = uuid::Uuid::new_v4().to_string();
    let digest = plugins::content_digest(staged.path())?;
    let inspection = PluginInspection {
        token: Some(token.clone()),
        digest: Some(digest.clone()),
        path: record
            .development_path
            .as_ref()
            .expect("validated development source")
            .to_string_lossy()
            .into_owned(),
        plugin: plugins::info(&candidate),
        existing_version: Some(record.manifest.version.clone()),
    };
    *state.pending_reload.lock().unwrap() = Some(PendingInstall {
        token,
        staged,
        record: candidate,
        digest,
        original_root: Some(record.root),
    });
    Ok(inspection)
}

fn reload_plugin_inner(
    app: &AppHandle,
    state: &AppState,
    old: PluginRecord,
    approved: Option<Vec<String>>,
    automatic: bool,
    preview_token: Option<String>,
) -> Result<PluginReloadResult> {
    let mut record = old.clone();
    if old.source_type == "directory" {
        let staged = if automatic {
            plugins::stage_development(&old, &state.data_dir.join("staging"))?
        } else {
            let preview = {
                let mut pending = state.pending_reload.lock().unwrap();
                if pending
                    .as_ref()
                    .is_none_or(|preview| Some(&preview.token) != preview_token.as_ref())
                {
                    return Err("开发目录预览已失效，请重新审核重载".into());
                }
                pending.take().expect("validated reload token")
            };
            if preview.record.manifest.id != old.manifest.id
                || preview.original_root.as_ref() != Some(&old.root)
            {
                return Err("预览后目标插件已发生变化，请重新审核重载".into());
            }
            if plugins::content_digest(preview.staged.path())? != preview.digest {
                return Err("暂存快照发生变化，请重新审核重载".into());
            }
            preview.staged
        };
        let candidate = plugins::read_manifest(staged.path())?;
        if automatic
            && (candidate.data_version() != old.manifest.data_version()
                || candidate
                    .permissions
                    .iter()
                    .any(|permission| !old.manifest.permissions.contains(permission)))
        {
            state
                .store
                .lock()
                .unwrap()
                .set_auto_reload(&old.manifest.id, false)?;
            catalog_changed(app);
            return Err("自动重载已暂停：权限或数据版本发生变化，请审核后手动重载".into());
        }
        let permissions = approved.unwrap_or_else(|| old.manifest.permissions.clone());
        record = plugins::publish(staged, &state.data_dir, &permissions, "directory")?;
        record.enabled = old.enabled;
        record.development_path = old.development_path.clone();
        record.auto_reload = old.auto_reload;
    }
    let pages = match windows::sessions::suspend_plugin(app, &old.manifest.id) {
        Ok(pages) => pages,
        Err(error) => {
            if record.root != old.root {
                let _ = plugins::remove_managed_directory(
                    &state.data_dir.join("plugins"),
                    &record.root,
                );
            }
            return Err(error);
        }
    };
    let committed = commit_version(
        state,
        &record,
        Some(&old),
        if automatic { "automatic" } else { "reload" },
        None,
        false,
    );
    if let Err(error) = committed {
        let _ = windows::sessions::reopen_plugin(app, &old, pages, !automatic);
        return Err(error);
    }
    let session = windows::sessions::reopen_plugin(app, &record, pages, !automatic)?;
    let _ = state.store.lock().unwrap().append_plugin_log(
        &record.manifest.id,
        "info",
        "host",
        "所有已有页面已从程序快照重载；已保存数据和启停偏好保持不变",
    );
    catalog_changed(app);
    Ok(PluginReloadResult {
        snapshot: snapshot(state)?,
        session,
    })
}

pub(crate) fn clear_management_previews(state: &AppState) {
    state.pending_install.lock().unwrap().take();
    state.pending_reload.lock().unwrap().take();
    state.pending_restore.lock().unwrap().take();
    state.pending_diagnostics.lock().unwrap().take();
}

pub(crate) fn automatic_reload(app: &AppHandle, id: &str) -> Result<bool> {
    let state = app.state::<AppState>();
    if state.dialog_open.load(Ordering::SeqCst) || state.window_state.blocked("main") {
        return Ok(false);
    }
    let management_windows: Vec<_> = state
        .active
        .lock()
        .unwrap()
        .values()
        .filter(|page| page.system)
        .map(|page| page.window_label.clone())
        .collect();
    if management_windows
        .iter()
        .any(|window| state.window_state.blocked(window))
    {
        return Ok(false);
    }
    let Ok(_mutation) = state.plugin_mutation.try_lock() else {
        return Ok(false);
    };
    let record = installed_plugin(&state, id)?;
    if !record.enabled || !record.auto_reload {
        return Ok(true);
    }
    if state.active.lock().unwrap().values().any(|active| {
        active.plugin_id == id
            && (active.reviewing
                || active.preparing
                || active.health.state == runtime::RuntimeStatus::Failed)
    }) {
        return Ok(false);
    }
    let result = reload_plugin_inner(app, &state, record, None, true, None)?;
    if let Some(session) = result.session {
        let _ = app.emit_to("main", "plugin-replaced", session);
    }
    Ok(true)
}

#[tauri::command]
pub(crate) async fn reload_plugin(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
    approved_permissions: Option<Vec<String>>,
    automatic: Option<bool>,
    preview_token: Option<String>,
) -> Result<PluginReloadResult> {
    host(&webview)?;
    crate::system_plugins::mutable(&id)?;
    let _mutation = state.plugin_mutation.lock().unwrap();
    let record = installed_plugin(&state, &id)?;
    if automatic == Some(true) && (!record.enabled || !record.auto_reload) {
        return Err("此插件的自动重载已关闭".into());
    }
    let result = reload_plugin_inner(
        &app,
        &state,
        record,
        approved_permissions,
        automatic == Some(true),
        preview_token,
    );
    if let Err(error) = &result {
        let _ = state.store.lock().unwrap().append_plugin_log(
            &id,
            "error",
            "host",
            &format!("重载失败：{error}"),
        );
    }
    result
}

#[tauri::command]
fn get_development_changes(
    webview: Webview,
    state: State<'_, AppState>,
) -> Result<Vec<development::DevelopmentChange>> {
    host(&webview)?;
    Ok(state.development.take_changes())
}

#[tauri::command]
pub(crate) async fn set_plugin_auto_reload(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Result<Snapshot> {
    host(&webview)?;
    crate::system_plugins::mutable(&id)?;
    let _mutation = state.plugin_mutation.lock().unwrap();
    let record = installed_plugin(&state, &id)?;
    let source = record
        .development_path
        .as_ref()
        .ok_or("请先加载并关联开发目录")?;
    if enabled && !source.is_dir() {
        return Err("开发目录不存在或不可访问".into());
    }
    state.store.lock().unwrap().set_auto_reload(&id, enabled)?;
    catalog_changed(&app);
    snapshot(&state)
}

#[tauri::command]
pub(crate) async fn set_plugin_enabled(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
) -> Result<Snapshot> {
    host(&webview)?;
    crate::system_plugins::mutable(&id)?;
    let _mutation = state.plugin_mutation.lock().unwrap();
    if enabled {
        let record = installed_plugin(&state, &id)?;
        if let Some(issue) = record.issue {
            return Err(issue);
        }
    }
    if !enabled {
        close_if_active(&app, &id)?;
    }
    state.store.lock().unwrap().enable_plugin(&id, enabled)?;
    catalog_changed(&app);
    snapshot(&state)
}

#[tauri::command]
pub(crate) async fn uninstall_plugin(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
    remove_data: bool,
) -> Result<Snapshot> {
    host(&webview)?;
    crate::system_plugins::mutable(&id)?;
    let _mutation = state.plugin_mutation.lock().unwrap();
    let _record = state
        .store
        .lock()
        .unwrap()
        .plugins()?
        .iter()
        .find(|p| p.manifest.id == id)
        .cloned()
        .ok_or("插件不存在")?;
    if remove_data {
        state.store.lock().unwrap().check_identity(&id)?;
    }
    close_if_active(&app, &id)?;
    {
        let mut store = state.store.lock().unwrap();
        store.remove_plugin(&id, remove_data)?;
        state.logs.clear(&id);
    }
    if remove_data {
        let handle = app.clone();
        tauri::async_runtime::spawn_blocking(move || crate::browser_profiles::cleanup(&handle));
    }
    state.native.forget(&id);
    catalog_changed(&app);
    let retained = state.store.lock().unwrap().retained_plugin_roots()?;
    plugins::recover_orphans(&state.data_dir, &retained)
        .map_err(|error| format!("插件已卸载，孤立程序目录暂未清理：{error}"))?;
    if remove_data && plugins::identifier(&id) {
        plugins::remove_managed_directory(
            &state.data_dir.join("webviews"),
            &state.data_dir.join("webviews").join(&id),
        )
        .map_err(|error| format!("插件和 SDK 数据已删除，WebView 缓存暂未清理：{error}"))?;
        plugins::remove_managed_directory(
            &state.data_dir.join("plugin-data"),
            &state.data_dir.join("plugin-data").join(&id),
        )
        .map_err(|error| format!("插件和 SDK 数据已删除，受管原生目录暂未清理：{error}"))?;
    }
    snapshot(&state)
}

#[tauri::command]
fn hide_window(app: AppHandle, webview: Webview) -> Result<()> {
    host(&webview)?;
    windows::hide(&app)
}

#[tauri::command]
fn start_right_drag(app: AppHandle, webview: Webview) -> Result<()> {
    host(&webview)?;
    windows::start_right_drag(&app)
}

#[tauri::command]
async fn resize_window(app: AppHandle, webview: Webview, height: f64) -> Result<()> {
    host(&webview)?;
    windows::resize_launcher(&app, height)
}

#[tauri::command]
async fn close_plugin(app: AppHandle, webview: Webview) -> Result<()> {
    host(&webview)?;
    let state = app.state::<AppState>();
    let _mutation = state.plugin_mutation.lock().unwrap();
    windows::close_plugin(&app, false)
}

#[tauri::command]
fn update_plugin_input(app: AppHandle, webview: Webview, value: String) -> Result<()> {
    host(&webview)?;
    if let Some(token) = windows::sessions::attached(&app) {
        windows::sessions::set_input(&app, &token, &value)?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn export_backup(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
) -> Result<Option<String>> {
    host(&webview)?;
    if state.dialog_open.swap(true, Ordering::SeqCst) {
        return Err("已有文件对话框打开".into());
    }
    let _guard = DialogGuard(&state.dialog_open);
    let parent = webview.window();
    let _hold = crate::windows::sessions::hold(&app, parent.label(), "dialog");
    let file = rfd::AsyncFileDialog::new()
        .set_parent(&parent)
        .set_title("导出 bBar 本地备份")
        .set_file_name("bbar-backup.json")
        .add_filter("JSON 备份", &["json"])
        .save_file()
        .await;
    let Some(file) = file else { return Ok(None) };
    let data = state.store.lock().unwrap().backup(None)?;
    crate::backup::write(file.path(), &data)?;
    parent.set_focus().map_err(|e| e.to_string())?;
    Ok(Some(file.path().to_string_lossy().into_owned()))
}

fn write_clipboard(text: String) -> Result<()> {
    arboard::Clipboard::new()
        .map_err(|e| e.to_string())?
        .set_text(text)
        .map_err(|e| format!("剪贴板暂时不可用：{e}"))
}

fn text_field<'a>(payload: &'a Value, name: &str) -> sdk::Result<&'a str> {
    payload
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| sdk::Error::invalid(format!("缺少文本参数 {name}")))
}

fn plugin_session(state: &AppState, token: &str) -> sdk::Result<ActivePlugin> {
    let active = state
        .active
        .lock()
        .unwrap()
        .get(token)
        .cloned()
        .ok_or_else(sdk::Error::closed)?;
    if active.cancellation.is_cancelled() {
        return Err(sdk::Error::closed());
    }
    Ok(active)
}

fn restore_plugin_focus(app: &AppHandle, webview: &Webview, active: &ActivePlugin) {
    if !active.cancellation.is_cancelled()
        && let Ok(window) = windows::sessions::window_for(app, webview.label())
        && window.is_visible().unwrap_or(false)
    {
        let _ = window.set_focus();
        let _ = webview.set_focus();
    }
}

async fn plugin_text_file(
    app: &AppHandle,
    webview: &Webview,
    state: &AppState,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
) -> sdk::Result<Value> {
    let writing = method == "files.saveText";
    let permission = if writing { "files:write" } else { "files:read" };
    if !active.permissions.iter().any(|p| p == permission) {
        return Err(sdk::Error::denied());
    }
    let options = payload.get("options").cloned().unwrap_or(json!({}));
    let (filters, suggested_name, text) = if writing {
        let options: plugin_io::SaveTextOptions = serde_json::from_value(options)
            .map_err(|e| sdk::Error::invalid(format!("文件选项无效：{e}")))?;
        if let Some(name) = &options.suggested_name {
            plugin_io::validate_suggested_name(name)?;
        }
        let text = text_field(&payload, "text")?.to_string();
        if text.len() > plugin_io::MAX_TEXT_BYTES {
            return Err(sdk::Error::limit("文本内容超过 512 KiB"));
        }
        (options.filters, options.suggested_name, Some(text))
    } else {
        let options: plugin_io::FileDialogOptions = serde_json::from_value(options)
            .map_err(|e| sdk::Error::invalid(format!("文件选项无效：{e}")))?;
        (options.filters, None, None)
    };
    plugin_io::validate_filters(&filters)?;
    if active.cancellation.is_cancelled() {
        return Err(sdk::Error::closed());
    }
    if state.dialog_open.swap(true, Ordering::SeqCst) {
        return Err(sdk::Error::new("BUSY", "已有文件对话框打开"));
    }
    let _guard = DialogGuard(&state.dialog_open);
    let (parent, _window_hold) = windows::sessions::dialog_owner(app, webview.label())?;
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_parent(&parent)
        .set_title(if writing {
            "保存插件导出的文本"
        } else {
            "选择要导入的文本文件"
        });
    for filter in filters {
        dialog = dialog.add_filter(&filter.name, &filter.extensions);
    }
    if let Some(name) = suggested_name {
        dialog = dialog.set_file_name(name);
    }
    let selected = if writing {
        dialog.save_file().await
    } else {
        dialog.pick_file().await
    };
    restore_plugin_focus(app, webview, active);
    if active.cancellation.is_cancelled() {
        return Err(sdk::Error::closed());
    }
    let Some(file) = selected else {
        return Ok(Value::Null);
    };
    let path = file.path().to_path_buf();
    let name = path
        .file_name()
        .ok_or("所选文件没有名称")?
        .to_string_lossy()
        .into_owned();
    let cancellation = active.cancellation.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if cancellation.is_cancelled() {
            return Err(sdk::Error::closed());
        }
        if let Some(text) = text {
            plugin_io::save_text(&path, &text, &cancellation)?;
            Ok(json!({"name": name}))
        } else {
            let text = plugin_io::read_text(&path)?;
            Ok(json!({"name": name, "text": text}))
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

fn native_process(
    app: &AppHandle,
    state: &AppState,
    active: &ActivePlugin,
) -> sdk::Result<std::sync::Arc<native::NativeProcess>> {
    if !active.permissions.iter().any(|p| p == "native:run") {
        return Err(sdk::Error::denied());
    }
    let _mutation = state.plugin_mutation.lock().unwrap();
    if active.cancellation.is_cancelled() {
        return Err(sdk::Error::closed());
    }
    let record = installed_plugin(state, &active.plugin_id)?;
    state.native.get_or_start(app, &record)
}

async fn plugin_binary_file(
    app: &AppHandle,
    webview: &Webview,
    state: &AppState,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
) -> sdk::Result<Value> {
    use sdk::Error;
    if !active.permissions.iter().any(|p| p == "files:binary") {
        return Err(Error::denied());
    }
    if method == "files.path" {
        if !active.permissions.iter().any(|p| p == "native:run") {
            return Err(Error::denied());
        }
        return Ok(json!(active.files.path(text_field(&payload, "id")?)?));
    }
    if method == "files.release" {
        active.files.release(text_field(&payload, "id")?);
        return Ok(Value::Null);
    }
    if method == "files.readBytes" {
        let id = text_field(&payload, "id")?.to_string();
        let options: plugin_input::ReadOptions =
            serde_json::from_value(payload.get("options").cloned().unwrap_or(json!({})))
                .map_err(|e| Error::invalid(e.to_string()))?;
        let grants = active.files.clone();
        let bytes = tauri::async_runtime::spawn_blocking(move || {
            grants.read(&id, options.offset, options.length)
        })
        .await
        .map_err(|e| Error::new("INTERNAL_ERROR", e.to_string()))??;
        if active.cancellation.is_cancelled() {
            return Err(Error::closed());
        }
        return Ok(json!(
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ));
    }
    let options = payload.get("options").cloned().unwrap_or(json!({}));
    let (filters, name, multiple, data) = if method == "files.saveBytes" {
        let options: plugin_io::SaveTextOptions =
            serde_json::from_value(options).map_err(|e| Error::invalid(e.to_string()))?;
        if let Some(name) = &options.suggested_name {
            plugin_io::validate_suggested_name(name)?;
        }
        let data = base64::engine::general_purpose::STANDARD
            .decode(text_field(&payload, "data")?)
            .map_err(|_| Error::invalid("data 必须为 base64 数据"))?;
        if data.len() > plugin_input::SAVE_BYTES {
            return Err(Error::limit("二进制导出最多 8 MiB"));
        }
        (options.filters, options.suggested_name, false, Some(data))
    } else {
        let options: plugin_input::PickOptions =
            serde_json::from_value(options).map_err(|e| Error::invalid(e.to_string()))?;
        (options.filters, None, options.multiple, None)
    };
    plugin_io::validate_filters(&filters)?;
    if state.dialog_open.swap(true, Ordering::SeqCst) {
        return Err(Error::new("BUSY", "已有文件对话框打开"));
    }
    let _guard = DialogGuard(&state.dialog_open);
    let (parent, _window_hold) = windows::sessions::dialog_owner(app, webview.label())?;
    let mut dialog = rfd::AsyncFileDialog::new()
        .set_parent(&parent)
        .set_title(if data.is_some() {
            "保存插件导出的文件"
        } else {
            "选择交给插件处理的文件"
        });
    for filter in filters {
        dialog = dialog.add_filter(&filter.name, &filter.extensions);
    }
    if let Some(name) = name {
        dialog = dialog.set_file_name(name);
    }
    let files = if data.is_some() {
        dialog.save_file().await.map(|f| vec![f])
    } else if multiple {
        dialog.pick_files().await
    } else {
        dialog.pick_file().await.map(|f| vec![f])
    };
    restore_plugin_focus(app, webview, active);
    if active.cancellation.is_cancelled() {
        return Err(Error::closed());
    }
    let Some(files) = files else {
        return Ok(Value::Null);
    };
    let paths: Vec<_> = files.into_iter().map(|f| f.path().to_path_buf()).collect();
    let cancellation = active.cancellation.clone();
    let grants = active.files.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if cancellation.is_cancelled() {
            return Err(Error::closed());
        }
        if let Some(data) = data {
            plugin_io::save_bytes(&paths[0], &data, &cancellation)?;
            Ok(json!({"name":paths[0].file_name().unwrap().to_string_lossy()}))
        } else {
            let selection = plugin_input::Selection::from_paths(paths)?;
            let granted = grants.grant(&selection.files)?;
            if cancellation.is_cancelled() {
                grants.clear();
                return Err(Error::closed());
            }
            Ok(json!(granted))
        }
    })
    .await
    .map_err(|e| Error::new("INTERNAL_ERROR", e.to_string()))?
}

#[tauri::command]
async fn plugin_request(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    method: String,
    payload: Value,
    request_id: Option<String>,
) -> sdk::Result<Value> {
    use sdk::Error;
    let active = plugin_session(&state, webview.label())?;
    let _work = runtime::WorkGuard::new(&active);
    let required = match method.as_str() {
        "storage.get" | "storage.set" | "storage.remove" | "storage.snapshot"
        | "storage.commit" => Some("storage:plugin"),
        "clipboard.writeText" => Some("clipboard:write"),
        "clipboard.readText" => Some("clipboard:read"),
        "files.open" | "files.reveal" => Some("files:open"),
        "files.readText" => Some("files:read"),
        "files.saveText" => Some("files:write"),
        "files.pick" | "files.readBytes" | "files.saveBytes" | "files.release" | "files.path" => {
            Some("files:binary")
        }
        name if name.starts_with("native.") => Some("native:run"),
        _ => None,
    };
    if required.is_some_and(|permission| !active.permissions.iter().any(|p| p == permission)) {
        return Err(Error::denied());
    }
    let limit = if method == "storage.commit" || method == "documents.commit" {
        32 * 1024 * 1024
    } else if method == "desktop.copyImage" {
        44 * 1024 * 1024
    } else if method == "net.socketSend" {
        2 * 1024 * 1024
    } else if method == "files.saveBytes" || method == "net.open" {
        12 * 1024 * 1024
    } else {
        1024 * 1024
    };
    if payload.to_string().len() > limit {
        return Err(Error::limit("请求内容超过大小限制"));
    }
    let http_request = if method == "http.request" {
        let options = serde_json::from_value(payload.get("options").cloned().unwrap_or(json!({})))
            .map_err(|e| Error::invalid(format!("HTTP 选项无效：{e}")))?;
        let request = plugin_io::HttpRequest::new(
            text_field(&payload, "url")?,
            options,
            &active.permissions,
        )?;
        Some(request)
    } else {
        None
    };
    state
        .migrations
        .gate(&active.plugin_id, webview.label(), &method)?;
    match method.as_str() {
        "window.detach" => {
            windows::sessions::detach(&app, webview.label())?;
            return Ok(Value::Null);
        }
        "host.capabilities" => {
            return Ok(json!({
                "hostVersion":env!("CARGO_PKG_VERSION"), "apiVersion":active.instance.api_version.to_string(), "platform":format!("{}-{}",std::env::consts::OS,std::env::consts::ARCH),
                "permissions":active.permissions,
                "features":crate::platform::features(),
                "limits":{"binaryChunkBytes":plugin_input::CHUNK_BYTES,"binarySaveBytes":plugin_input::SAVE_BYTES,"inputFiles":plugin_input::MAX_FILES,"httpConcurrency":4,"imagePixels":16*1024*1024,"storageBytes":crate::plugin_data::MAX_BYTES,"storageKeys":crate::plugin_data::MAX_KEYS,"storageCommitBytes":32*1024*1024,"storageOperations":2000,"platformBytes":64*1024*1024,"platformItems":10000,"attachmentBytes":8*1024*1024,"dynamicFeatures":100,"searchProviders":4,"searchResultsPerProvider":50,"webSocketConnections":4,"webSocketMessageBytes":1024*1024,"directoryWatchers":8,"mediaJobsPerPlugin":2,"backgroundIdleSeconds":180}
            }));
        }
        "request.prepare" => {
            active
                .requests
                .prepare(text_field(&payload, "id")?, &active.cancellation)?;
            return Ok(Value::Null);
        }
        "request.cancel" => {
            active.requests.cancel(text_field(&payload, "id")?);
            return Ok(Value::Null);
        }
        "request.release" => {
            active.requests.release(text_field(&payload, "id")?);
            return Ok(Value::Null);
        }
        "plugins.redirect" => {
            if !active.permissions.iter().any(|p| p == "plugins:redirect") {
                return Err(Error::denied());
            }
            let input = if let Some(ids) = payload.get("files") {
                let ids: Vec<String> = serde_json::from_value(ids.clone())
                    .map_err(|e| Error::invalid(e.to_string()))?;
                let files = ids
                    .iter()
                    .map(|id| active.files.select(id))
                    .collect::<sdk::Result<Vec<_>>>()?;
                Some(plugin_input::Selection {
                    id: uuid::Uuid::new_v4().to_string(),
                    kind: "files".into(),
                    files,
                    image: None,
                })
            } else {
                None
            };
            return Ok(json!(
                crate::routing::activate(
                    &app,
                    text_field(&payload, "commandId")?,
                    payload.get("text").and_then(Value::as_str).unwrap_or(""),
                    input,
                    "redirect"
                )
                .await?
            ));
        }
        name if name.starts_with("browser.") => {
            return windows::browser::request(&app, webview.label(), &active, &method, payload)
                .await;
        }
        name if name.starts_with("ai.") => {
            return crate::ai::request(
                &app,
                webview.label(),
                &active,
                &method,
                payload,
                request_id.as_deref(),
            )
            .await;
        }
        name if name.starts_with("tools.") => {
            return crate::mcp::request(&app, &active, &method, payload);
        }
        name if name.starts_with("media.") => {
            return crate::media::request(&app, webview.label(), &active, &method, payload).await;
        }
        name if name.starts_with("schedules.") => {
            return crate::schedules::request(&app, &active, &method, payload);
        }
        name if name.starts_with("net.") => {
            return crate::network::request(
                &app,
                webview.label(),
                &active,
                &method,
                payload,
                request_id.as_deref(),
            )
            .await;
        }
        name if name.starts_with("credentials.") => {
            return crate::credentials::request(
                &app.config().identifier,
                &active,
                &method,
                payload,
            );
        }
        "desktop.notify" | "desktop.dismissNotification" => {
            #[cfg(target_os = "macos")]
            {
                let token = webview.label().to_string();
                return tauri::async_runtime::spawn_blocking(move || {
                    crate::notifications::request(&app, &token, &active, &method, payload)
                })
                .await
                .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
            }
            #[cfg(not(target_os = "macos"))]
            return crate::notifications::request(&app, webview.label(), &active, &method, payload);
        }
        "desktop.recordStart" | "desktop.recordStop" => {
            return crate::media::record(&app, webview.label(), &active, &method, payload).await;
        }
        "desktop.dragFiles" => {
            return crate::desktop_services::drag_files(&app, webview.label(), &active, payload)
                .await;
        }
        "desktop.selectRegion" | "desktop.pickColor" => {
            let mode = if method == "desktop.pickColor" {
                "color"
            } else {
                "region"
            };
            let selection =
                crate::screen_selection::select(&app, webview.label(), &active, mode).await?;
            if selection.is_null() {
                return Ok(Value::Null);
            }
            if mode == "color" {
                return Ok(selection["color"].clone());
            }
            tokio::time::sleep(std::time::Duration::from_millis(120)).await;
            return Ok(selection);
        }
        name if name.starts_with("desktop.") => {
            return crate::desktop_services::request(
                &app,
                webview.label(),
                &active,
                &method,
                payload,
            );
        }
        name if name.starts_with("windows.") => {
            return windows::custom::request(&app, webview.label(), &method, payload);
        }
        name if name.starts_with("documents.") => {
            return crate::documents::request(&app, &active, &method, payload);
        }
        "directory.watch" | "directory.unwatch" | "directory.remember" | "directory.restore"
        | "directory.grants" => {
            return crate::directory_access::request(
                &app,
                webview.label(),
                &active,
                &method,
                payload,
            );
        }
        name if name.starts_with("directory.") => {
            return crate::directory_io::request(
                &app,
                webview.label(),
                &active,
                &method,
                payload,
                request_id.as_deref(),
            )
            .await;
        }
        name if name.starts_with("features.") => {
            return crate::dynamic_features::request(&app, &active, &method, payload);
        }
        "platform.progress" => {
            state.dynamic_search.progress(webview.label(), payload)?;
            return Ok(Value::Null);
        }
        "platform.respond" => {
            state.dynamic_search.respond(webview.label(), payload)?;
            return Ok(Value::Null);
        }
        #[cfg(windows)]
        "runtime.firstPaint" => {
            windows::sessions::first_paint(&app, webview.label())?;
            return Ok(Value::Null);
        }
        "runtime.initialized" => {
            let record = installed_plugin(&state, &active.plugin_id)?;
            if crate::node_runtime::is_node(&record) {
                let process = native_process(&app, &state, &active)?;
                process.ensure_ready(&active.cancellation).await?;
            }
            runtime::initialized(&app, webview.label())?;
            return Ok(Value::Null);
        }
        "runtime.ready" | "runtime.pulse" => {
            if method == "runtime.ready" {
                runtime::ready(&app, webview.label());
            } else {
                runtime::pulse(&app, webview.label());
            }
            return Ok(Value::Null);
        }
        "files.readText" | "files.saveText" => {
            return plugin_text_file(&app, &webview, &state, &active, &method, payload).await;
        }
        "files.pick" | "files.readBytes" | "files.saveBytes" | "files.release" | "files.path" => {
            return plugin_binary_file(&app, &webview, &state, &active, &method, payload).await;
        }
        _ => (),
    }
    if method == "http.request" || method == "native.request" {
        let cancellation = match request_id {
            Some(id) => active.requests.start(&id)?,
            None => active.cancellation.child_token(),
        };
        if cancellation.is_cancelled() {
            return Err(Error::cancelled());
        }
        let result = if method == "http.request" {
            let request = http_request.expect("validated HTTP request");
            let _slot = active
                .http_slots
                .try_acquire()
                .map_err(|_| Error::limit("当前插件最多同时运行 4 个 HTTP 请求"))?;
            request
                .send(&cancellation)
                .await
                .map(|response| json!(response))
        } else {
            let operation = text_field(&payload, "method")?.to_string();
            native::validate_method(&operation)?;
            let interactive = payload.get("dialog").and_then(Value::as_bool) == Some(true);
            if interactive && !cfg!(windows) {
                return Err(Error::new(
                    "UNSUPPORTED",
                    "当前平台尚不支持原生后台对话框所有者，请使用 SDK 文件对话框",
                ));
            }
            let process = native_process(&app, &state, &active)?;
            let _dialog = if interactive {
                if state.dialog_open.swap(true, Ordering::SeqCst) {
                    return Err(Error::new("BUSY", "已有文件对话框打开"));
                }
                Some(DialogGuard(&state.dialog_open))
            } else {
                None
            };
            let owner = if interactive {
                Some(windows::sessions::dialog_owner(&app, webview.label())?)
            } else {
                None
            };
            let context = owner
                .as_ref()
                .map(|(window, _guard)| {
                    #[cfg(windows)]
                    let hwnd =
                        (window.hwnd().map_err(|error| error.to_string())?.0 as isize).to_string();
                    #[cfg(not(windows))]
                    let hwnd = String::new();
                    Ok::<_, Error>((
                        window.label() != "main",
                        json!({"parentHwnd":hwnd,"sessionId":webview.label()}),
                    ))
                })
                .transpose()?;
            let result = process
                .request(
                    operation,
                    payload.get("payload").cloned().unwrap_or(Value::Null),
                    &cancellation,
                    context,
                )
                .await;
            if interactive {
                restore_plugin_focus(&app, &webview, &active);
            }
            result
        };
        return if active.cancellation.is_cancelled() {
            Err(Error::closed())
        } else {
            result
        };
    }
    if method.starts_with("native.") {
        if !active.permissions.iter().any(|p| p == "native:run") {
            return Err(Error::denied());
        }
        match method.as_str() {
            "native.capabilities" => {
                let record = installed_plugin(&state, &active.plugin_id)?;
                return Ok(json!(state.native.capabilities(&record)?));
            }
            "native.stop" => {
                let _mutation = state.plugin_mutation.lock().unwrap();
                if active.cancellation.is_cancelled() {
                    return Err(Error::closed());
                }
                state.native.stop(&active.plugin_id);
                let _ = app.emit_to("main", "catalog-changed", ());
                return Ok(Value::Null);
            }
            "native.task.list" => {
                let _mutation = state.plugin_mutation.lock().unwrap();
                if active.cancellation.is_cancelled() {
                    return Err(Error::closed());
                }
                return Ok(json!(state.native.tasks(&active.plugin_id)?));
            }
            "native.task.cancel" => {
                let _mutation = state.plugin_mutation.lock().unwrap();
                if active.cancellation.is_cancelled() {
                    return Err(Error::closed());
                }
                state
                    .native
                    .cancel_task(&active.plugin_id, text_field(&payload, "id")?)?;
                return Ok(Value::Null);
            }
            "native.task.start" => {
                let operation = text_field(&payload, "method")?.to_string();
                native::validate_method(&operation)?;
                let process = native_process(&app, &state, &active)?;
                let task = process
                    .start_task(
                        operation,
                        payload.get("payload").cloned().unwrap_or(Value::Null),
                        &active.cancellation,
                    )
                    .await?;
                return Ok(json!(task));
            }
            _ => return Err(Error::new("UNSUPPORTED", "SDK 不支持此方法")),
        }
    }
    let _mutation = state.plugin_mutation.lock().unwrap();
    if active.cancellation.is_cancelled() {
        return Err(Error::closed());
    }
    match method.as_str() {
        "storage.snapshot" => Ok(json!(
            state
                .store
                .lock()
                .unwrap()
                .data_snapshot(&active.plugin_id)?
        )),
        "storage.commit" => {
            let request = serde_json::from_value(payload)
                .map_err(|error| Error::invalid(format!("提交参数无效：{error}")))?;
            let record = installed_plugin(&state, &active.plugin_id)?;
            let result = state.migrations.commit(
                &state.store.lock().unwrap(),
                &active.plugin_id,
                webview.label(),
                request,
                record.manifest.data_version(),
                &active.cancellation,
            )?;
            runtime::migration_complete(&app, webview.label());
            windows::sessions::changed(&app);
            Ok(json!(result))
        }
        "clipboard.readText" => {
            let text = arboard::Clipboard::new()
                .map_err(|e| e.to_string())?
                .get_text()
                .map_err(|error| {
                    Error::new(
                        if matches!(error, arboard::Error::ContentNotAvailable) {
                            "NOT_FOUND"
                        } else {
                            "IO_ERROR"
                        },
                        "剪贴板没有可读取的文本，或暂时不可用",
                    )
                })?;
            if text.len() > plugin_io::MAX_TEXT_BYTES {
                return Err(Error::limit("剪贴板文本超过 512 KiB"));
            }
            Ok(json!(text))
        }
        "files.open" | "files.reveal" => {
            let target = paths::resolve(text_field(&payload, "path")?)
                .ok_or_else(|| Error::new("NOT_FOUND", "文件或目录不存在，或不是绝对路径"))?;
            if method == "files.reveal" {
                apps::reveal_file(&target.path)?;
            } else {
                apps::open(&target.path)?;
            }
            Ok(Value::Null)
        }
        "storage.get" | "storage.set" | "storage.remove" => {
            let key = text_field(&payload, "key")?;
            if key.is_empty() || key.len() > 200 {
                return Err("存储键长度应为 1～200 字节".into());
            }
            let store = state.store.lock().unwrap();
            match method.as_str() {
                "storage.get" => store.kv_get(&active.plugin_id, key).map_err(Into::into),
                "storage.set" => {
                    store.data_single(
                        &active.plugin_id,
                        crate::plugin_data::Operation::Set {
                            key: key.into(),
                            value: payload.get("value").ok_or("缺少 value")?.clone(),
                        },
                    )?;
                    Ok(Value::Null)
                }
                _ => {
                    store.data_single(
                        &active.plugin_id,
                        crate::plugin_data::Operation::Remove { key: key.into() },
                    )?;
                    Ok(Value::Null)
                }
            }
        }
        "clipboard.writeText" => {
            write_clipboard(text_field(&payload, "text")?.into())?;
            Ok(Value::Null)
        }
        "theme.get" => Ok(json!(state.store.lock().unwrap().settings.theme)),
        "window.hide" => {
            windows::sessions::hide(&app, webview.label())?;
            Ok(Value::Null)
        }
        "window.terminate" => {
            windows::sessions::close(&app, webview.label(), true)?;
            Ok(Value::Null)
        }
        "window.type" => Ok(json!(windows::sessions::window_type(
            &app,
            webview.label()
        )?)),
        "input.configure" => {
            windows::sessions::configure_input(&app, webview.label(), &payload)?;
            Ok(Value::Null)
        }
        "input.action" => {
            windows::sessions::input_action(
                &app,
                webview.label(),
                text_field(&payload, "action")?,
            )?;
            Ok(Value::Null)
        }
        "window.back" => {
            windows::sessions::back(&app, webview.label())?;
            Ok(Value::Null)
        }
        "window.height" => {
            windows::sessions::set_height(
                &app,
                webview.label(),
                payload
                    .get("height")
                    .and_then(Value::as_f64)
                    .ok_or("缺少 height")?,
            )?;
            Ok(Value::Null)
        }
        "input.set" => {
            windows::sessions::set_input(&app, webview.label(), text_field(&payload, "value")?)?;
            Ok(Value::Null)
        }
        "log" => {
            let level = text_field(&payload, "level")?;
            if !["info", "warn", "error"].contains(&level) {
                return Err("不支持的日志级别".into());
            }
            let source = payload
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or("sdk");
            if !["sdk", "console", "runtime"].contains(&source) {
                return Err("不支持的日志来源".into());
            }
            state.logs.push(
                &active.plugin_id,
                level,
                source,
                text_field(&payload, "message")?,
            );
            if source == "runtime" && payload.get("fatal").and_then(Value::as_bool) == Some(true) {
                let token = webview.label().to_string();
                let message = text_field(&payload, "message")?.to_string();
                tauri::async_runtime::spawn_blocking(move || {
                    runtime::fail(&app, &token, "runtime", &message)
                });
            }
            Ok(Value::Null)
        }
        _ => Err(Error::new("UNSUPPORTED", "SDK 不支持此方法")),
    }
}

fn seed_launcher_shortcuts(state: &AppState) -> Result<()> {
    let store = state.store.lock().unwrap();
    if store.is_seeded()? {
        return Ok(());
    }
    store.set_pinned("builtin:plugins", true)?;
    store.set_pinned("builtin:settings", true)?;
    store.mark_seeded()
}
