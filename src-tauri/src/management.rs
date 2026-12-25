//! Private management transport for the bundled settings UI. Public plugins
//! have no management authority, regardless of their manifest or requested ID.
use crate::{commands, commands::AppState, storage::Result, system_plugins};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Listener, Manager, Webview};

#[derive(Default)]
struct DevelopmentStatus(std::sync::Mutex<serde_json::Map<String, Value>>);
#[derive(Default)]
struct PreviewOperations(tokio::sync::Mutex<()>);

fn field<T: DeserializeOwned>(args: &Value, key: &str) -> Result<T> {
    serde_json::from_value(args.get(key).cloned().unwrap_or(Value::Null))
        .map_err(|e| format!("参数 {key} 无效：{e}"))
}
fn value<T: Serialize>(result: Result<T>) -> Result<Value> {
    serde_json::to_value(result?).map_err(|e| e.to_string())
}

pub fn emit(app: &AppHandle, event: &str, payload: Value) {
    let tokens: Vec<_> = app
        .state::<AppState>()
        .active
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, active)| {
            active.system
                && active.instance.parent_token.is_none()
                && !active.cancellation.is_cancelled()
        })
        .map(|(token, _)| token.clone())
        .collect();
    let data = json!({"event":event,"payload":payload});
    for token in tokens {
        if let Some(webview) = app.get_webview(&token) {
            let _ = webview.eval(format!(
                "window.dispatchEvent(new CustomEvent('bbar-management',{{detail:{data}}}))"
            ));
        }
    }
}

pub fn start(app: &AppHandle) {
    app.manage(DevelopmentStatus::default());
    app.manage(PreviewOperations::default());
    if let Some(main) = app.get_webview("main") {
        for event in [
            "catalog-changed",
            "settings-changed",
            "sessions-changed",
            "browser-cleanup-changed",
            "native-status-changed",
            "app-update-progress",
            "app-icons-changed",
            "development-status",
            "theme-color-changed",
            "topbar-accent-line-changed",
            "acrylic-transparency-changed",
            #[cfg(target_os = "macos")]
            "macos-transparency-changed",
        ] {
            let handle = app.clone();
            main.listen(event, move |message| {
                let handle = handle.clone();
                let payload = serde_json::from_str(message.payload()).unwrap_or(Value::Null);
                // Publishers may still own a state lock; deliver on another turn.
                tauri::async_runtime::spawn(async move { emit(&handle, event, payload) });
            });
        }
    }
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut pending = std::collections::BTreeSet::new();
        let mut statuses = serde_json::Map::new();
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            for change in handle.state::<AppState>().development.take_changes() {
                if let Some(error) = change.error {
                    statuses.insert(change.id.clone(), json!({"kind":"error","message":error}));
                    pending.remove(&change.id);
                } else {
                    pending.insert(change.id);
                }
            }
            for id in pending.clone() {
                let app = handle.clone();
                let key = id.clone();
                match tauri::async_runtime::spawn_blocking(move || {
                    commands::automatic_reload(&app, &key)
                })
                .await
                {
                    Ok(Ok(false)) => continue,
                    Ok(Ok(true)) => {
                        statuses.remove(&id);
                    }
                    result => {
                        let error = match result {
                            Ok(Err(error)) => error,
                            Err(error) => error.to_string(),
                            _ => unreachable!(),
                        };
                        statuses.insert(id.clone(), json!({"kind":"error","message":error}));
                    }
                }
                pending.remove(&id);
            }
            let changed = {
                let state = handle.state::<DevelopmentStatus>();
                let mut previous = state.0.lock().unwrap();
                if *previous == statuses {
                    false
                } else {
                    *previous = statuses.clone();
                    true
                }
            };
            if changed {
                emit(
                    &handle,
                    "development-status",
                    Value::Object(statuses.clone()),
                );
            }
        }
    });
}

#[tauri::command]
pub async fn management_request(
    app: AppHandle,
    webview: Webview,
    command: String,
    args: Value,
) -> Result<Value> {
    if !system_plugins::authorized(&webview) {
        return Err("仅内置设置插件可使用管理接口".into());
    }
    if !args.is_object() || args.to_string().len() > 1024 * 1024 {
        return Err("管理请求参数无效或过大".into());
    }
    let active = app
        .state::<AppState>()
        .active
        .lock()
        .unwrap()
        .get(webview.label())
        .cloned()
        .ok_or("设置会话已关闭")?;
    let _work = crate::runtime::WorkGuard::new(&active);
    // A replacement settings session cannot consume a preview from an operation
    // that outlived its caller. Completed mutations remain host-owned.
    let previews = app.state::<PreviewOperations>();
    let owns_preview = [
        "choose_plugin",
        "download_catalog_plugin",
        "inspect_development_plugin",
        "install_plugin",
        "reload_plugin",
        "cancel_plugin_install",
        "choose_backup",
        "restore_backup",
        "cancel_backup_restore",
        "preview_plugin_diagnostics",
        "export_plugin_diagnostics",
        "cancel_plugin_diagnostics",
    ]
    .contains(&command.as_str());
    let _preview = if owns_preview {
        Some(previews.0.lock().await)
    } else {
        None
    };
    if active.cancellation.is_cancelled() {
        return Err("设置会话已关闭".into());
    }
    let mut result = dispatch(&app, &webview, &command, &args).await;
    if let Ok(value) = &mut result {
        omit_snapshot_icons(value);
    }
    if owns_preview && active.cancellation.is_cancelled() {
        commands::clear_management_previews(&app.state::<AppState>());
    }
    if let Ok(result) = &result {
        if ["execute_command", "execute_command_menu"].contains(&command.as_str())
            && result.get("plugin").is_some_and(|v| !v.is_null())
        {
            let _ = app.emit_to("main", "plugin-activated", result);
        }
        if !command.starts_with("get_")
            && ![
                "search_commands",
                "preview_transparency",
                "set_shortcut_recording",
                "set_window_hold",
                "settings_entry_ready",
            ]
            .contains(&command.as_str())
        {
            let _ = app.emit_to("main", "catalog-changed", ());
        }
    }
    result
}

// Explicit typed dispatch; public plugins cannot forward arbitrary IPC commands.

async fn dispatch(
    app: &AppHandle,
    webview: &Webview,
    command: &str,
    args: &Value,
) -> Result<Value> {
    if [
        "get_snapshot",
        #[cfg(target_os = "macos")]
        "get_macos_permissions",
        "get_sessions",
        "get_plugin_details",
        "preview_plugin_diagnostics",
        "get_plugin_logs",
        "get_data_overview",
    ]
    .contains(&command)
    {
        let app = app.clone();
        let webview = webview.clone();
        let command = command.to_string();
        let args = args.clone();
        return tauri::async_runtime::spawn_blocking(move || {
            dispatch_blocking(&app, &webview, &command, &args)
        })
        .await
        .map_err(|error| error.to_string())?;
    }
    match command {
        #[cfg(target_os = "macos")]
        "open_macos_screen_settings" => crate::platform::screen::open_privacy_settings()
            .map(|_| Value::Null)
            .map_err(|e| e.to_string()),
        #[cfg(target_os = "macos")]
        "open_macos_accessibility_settings" => {
            crate::platform::accessibility::open_privacy_settings()
                .map(|_| Value::Null)
                .map_err(|e| e.to_string())
        }
        "get_node_runtime" => value(
            crate::node_runtime::get_node_runtime(
                app.clone(),
                webview.clone(),
                field(args, "pluginId")?,
            )
            .await,
        ),
        "configure_node_runtime" => value(
            crate::node_runtime::configure_node_runtime(
                app.clone(),
                webview.clone(),
                field(args, "pluginId")?,
                field(args, "path")?,
            )
            .await,
        ),
        "choose_node_runtime" => value(
            crate::node_runtime::choose_node_runtime(
                app.clone(),
                webview.clone(),
                field(args, "pluginId")?,
            )
            .await,
        ),
        "open_node_download" => value(crate::node_runtime::open_node_download(
            app.clone(),
            webview.clone(),
            field(args, "pluginId")?,
        )),
        "settings_entry_ready" => {
            let request_id: uuid::Uuid = field(args, "requestId")?;
            let accepted: bool = field(args, "accepted")?;
            app.emit(
                &format!("settings-entry-{}-{request_id}", webview.label()),
                accepted,
            )
            .map_err(|error| error.to_string())?;
            Ok(Value::Null)
        }
        "patch_settings" => value(commands::patch_settings(
            app.clone(),
            field(args, "change")?,
        )),
        "get_development_status" => Ok(Value::Object(
            app.state::<DevelopmentStatus>().0.lock().unwrap().clone(),
        )),
        "preview_transparency" => {
            let amount: Option<u8> = field(args, "value")?;
            if amount.is_some_and(|value| value > 100) {
                return Err("透明度超出范围".into());
            }
            crate::windows::appearance::update_transparency(app, amount);
            Ok(Value::Null)
        }
        "set_window_hold" => {
            let enabled: bool = field(args, "enabled")?;
            app.state::<AppState>().window_state.set(
                webview.window().label(),
                webview.label(),
                enabled,
            );
            Ok(Value::Null)
        }
        "add_custom_launches" => value(
            crate::host_catalog::add_custom_launches(
                app.clone(),
                webview.clone(),
                field(args, "paths")?,
                field(args, "folder")?,
                field(args, "inputId")?,
            )
            .await,
        ),
        "browser_action" => value(crate::windows::browser::browser_action(
            app.clone(),
            webview.clone(),
            field(args, "id")?,
            field(args, "action")?,
        )),
        "cancel_app_update" => value(crate::updater::cancel_app_update(
            app.clone(),
            webview.clone(),
        )),
        "cancel_backup_restore" => value(crate::data_commands::cancel_backup_restore(
            webview.clone(),
            app.state(),
            field(args, "token")?,
        )),
        "cancel_catalog_download" => value(crate::distribution::cancel_catalog_download(
            webview.clone(),
            app.state(),
            field(args, "requestId")?,
        )),
        "cancel_native_task" => value(
            crate::commands::cancel_native_task(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "id")?,
                field(args, "taskId")?,
            )
            .await,
        ),
        "cancel_plugin_diagnostics" => value(crate::commands::cancel_plugin_diagnostics(
            webview.clone(),
            app.state(),
            field(args, "token")?,
        )),
        "cancel_plugin_install" => value(crate::commands::cancel_plugin_install(
            webview.clone(),
            app.state(),
            field(args, "token")?,
        )),
        "check_app_update" => {
            value(crate::updater::check_app_update(app.clone(), webview.clone()).await)
        }
        "choose_backup" => value(
            crate::data_commands::choose_backup(app.clone(), webview.clone(), app.state()).await,
        ),
        "choose_plugin" => value(
            crate::commands::choose_plugin(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "kind")?,
            )
            .await,
        ),
        "clear_plugin_data" => value(
            crate::data_commands::clear_plugin_data(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "id")?,
                field(args, "scope")?,
            )
            .await,
        ),
        "clear_plugin_logs" => value(crate::commands::clear_plugin_logs(
            webview.clone(),
            app.state(),
            field(args, "id")?,
        )),
        "configure_mcp_client" => value(
            crate::mcp::configuration::configure_mcp_client(
                app.clone(),
                webview.clone(),
                field(args, "client")?,
            )
            .await,
        ),
        "remove_mcp_client" => value(
            crate::mcp::configuration::remove_mcp_client(
                app.clone(),
                webview.clone(),
                field(args, "client")?,
            )
            .await,
        ),
        "configure_media" => value(
            crate::media::configure_media(app.clone(), webview.clone(), field(args, "path")?).await,
        ),
        "download_app_update" => {
            value(crate::updater::download_app_update(app.clone(), webview.clone()).await)
        }
        "download_catalog_plugin" => value(
            crate::distribution::download_catalog_plugin(
                app.clone(),
                webview.clone(),
                field(args, "sourceId")?,
                field(args, "id")?,
                field(args, "version")?,
                field(args, "requestId")?,
            )
            .await,
        ),
        "edit_custom_launch" => value(crate::host_catalog::edit_custom_launch(
            app.clone(),
            webview.clone(),
            field(args, "id")?,
            field(args, "name")?,
        )),
        "execute_command" => value(
            crate::commands::execute_command(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "id")?,
                field(args, "query")?,
                field(args, "inputId")?,
            )
            .await,
        ),
        "execute_command_menu" => value(
            crate::commands::execute_command_menu(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "id")?,
                field(args, "source")?,
                field(args, "action")?,
            )
            .await,
        ),
        "export_backup" => {
            value(crate::commands::export_backup(app.clone(), webview.clone(), app.state()).await)
        }
        "export_plugin_data" => value(
            crate::data_commands::export_plugin_data(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "id")?,
                field(args, "raw")?,
            )
            .await,
        ),
        "export_plugin_diagnostics" => value(
            crate::commands::export_plugin_diagnostics(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "token")?,
            )
            .await,
        ),
        "fetch_catalog" => value(
            crate::distribution::fetch_catalog(
                app.clone(),
                webview.clone(),
                field(args, "sourceId")?,
            )
            .await,
        ),
        "get_ai_providers" => value(crate::ai::get_ai_providers(webview.clone(), app.state())),
        "get_app_update_state" => value(crate::updater::get_app_update_state(
            app.clone(),
            webview.clone(),
        )),
        "get_browser_sessions" => value(crate::windows::browser::get_browser_sessions(
            webview.clone(),
            app.state(),
        )),
        "get_catalog_sources" => value(crate::distribution::get_catalog_sources(
            webview.clone(),
            app.state(),
        )),
        "get_command_menu" => value(
            crate::commands::get_command_menu(
                webview.clone(),
                app.state(),
                field(args, "id")?,
                field(args, "source")?,
            )
            .await,
        ),
        "get_directory_grants" => value(crate::directory_access::get_directory_grants(
            webview.clone(),
            app.state(),
        )),
        "get_host_catalog" => value(crate::host_catalog::get_host_catalog(
            webview.clone(),
            app.state(),
        )),
        "get_mcp_connection" => value(crate::mcp::configuration::get_mcp_connection(
            app.clone(),
            webview.clone(),
        )),
        "get_mcp_status" => value(crate::mcp::get_mcp_status(webview.clone(), app.state())),
        "get_media_configuration" => value(crate::media::get_media_configuration(
            webview.clone(),
            app.state(),
        )),
        "get_media_jobs" => value(crate::media::get_media_jobs(webview.clone(), app.state())),
        "get_native_status" => value(crate::commands::get_native_status(
            webview.clone(),
            app.state(),
        )),
        "get_plugin_history" => value(crate::commands::get_plugin_history(
            webview.clone(),
            app.state(),
            field(args, "id")?,
        )),
        "get_plugin_instructions" => value(crate::instructions::get_plugin_instructions(
            webview.clone(),
            app.state(),
            field(args, "id")?,
        )),
        "get_restore_points" => value(crate::data_commands::get_restore_points(
            webview.clone(),
            app.state(),
        )),
        "get_schedules" => value(crate::schedules::get_schedules(
            webview.clone(),
            app.state(),
        )),
        "get_super_panel_catalog" => value(crate::super_panel::get_super_panel_catalog(
            app.clone(),
            webview.clone(),
        )),
        "get_super_panel_error" => value(crate::super_panel::get_super_panel_error(
            app.clone(),
            webview.clone(),
        )),
        "get_tools" => value(crate::mcp::get_tools(webview.clone(), app.state())),
        "get_window_appearance" => value(crate::windows::appearance::get_window_appearance(
            app.clone(),
            webview.clone(),
        )),
        "inspect_development_plugin" => value(
            crate::commands::inspect_development_plugin(
                webview.clone(),
                app.state(),
                field(args, "id")?,
            )
            .await,
        ),
        "install_plugin" => value(
            crate::commands::install_plugin(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "token")?,
                field(args, "approvedPermissions")?,
            )
            .await,
        ),
        "refresh_apps" => {
            value(crate::commands::refresh_apps(app.clone(), webview.clone(), app.state()).await)
        }
        "reload_plugin" => value(
            crate::commands::reload_plugin(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "id")?,
                field(args, "approvedPermissions")?,
                field(args, "automatic")?,
                field(args, "previewToken")?,
            )
            .await,
        ),
        "remove_ai_provider" => value(crate::ai::remove_ai_provider(
            app.clone(),
            webview.clone(),
            app.state(),
            field(args, "id")?,
        )),
        "remove_catalog_source" => value(crate::distribution::remove_catalog_source(
            webview.clone(),
            app.state(),
            field(args, "id")?,
        )),
        "restore_backup" => value(
            crate::data_commands::restore_backup(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "token")?,
                field(args, "selection")?,
            )
            .await,
        ),
        "retry_system_settings" => value(
            crate::data_commands::retry_system_settings(app.clone(), webview.clone(), app.state())
                .await,
        ),
        "revoke_directory_grant" => value(
            crate::directory_access::revoke_directory_grant(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "pluginId")?,
                field(args, "id")?,
            )
            .await,
        ),
        "rollback_plugin" => value(
            crate::commands::rollback_plugin(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "id")?,
                field(args, "historyId")?,
                field(args, "approvedPermissions")?,
                field(args, "restoreData")?,
            )
            .await,
        ),
        "rotate_mcp_key" => {
            value(crate::mcp::configuration::rotate_mcp_key(app.clone(), webview.clone()).await)
        }
        "save_ai_provider" => value(crate::ai::save_ai_provider(
            app.clone(),
            webview.clone(),
            app.state(),
            field(args, "configuration")?,
            field(args, "token")?,
        )),
        "save_catalog_source" => value(crate::distribution::save_catalog_source(
            webview.clone(),
            app.state(),
            field(args, "source")?,
        )),
        "save_command_preferences" => value(
            crate::host_catalog::save_command_preferences(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "id")?,
                field(args, "preference")?,
            )
            .await,
        ),
        "schedule_action" => value(
            crate::schedules::schedule_action(
                webview.clone(),
                app.state(),
                field(args, "pluginId")?,
                field(args, "id")?,
                field(args, "action")?,
            )
            .await,
        ),
        "search_commands" => value(
            crate::commands::search_commands(
                webview.clone(),
                field(args, "query")?,
                field(args, "scope")?,
                field(args, "contextPath")?,
                field(args, "contextText")?,
                field(args, "inputId")?,
            )
            .await,
        ),
        "session_action" => value(
            crate::windows::sessions::session_action(
                app.clone(),
                webview.clone(),
                field(args, "token")?,
                field(args, "action")?,
            )
            .await,
        ),
        "set_app_update_options" => value(crate::updater::set_app_update_options(
            app.clone(),
            webview.clone(),
            field(args, "includePrerelease")?,
        )),
        "set_instruction_preferences" => value(
            crate::instructions::set_instruction_preferences(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "id")?,
                field(args, "commandId")?,
                field(args, "enabled")?,
                field(args, "aliases")?,
            )
            .await,
        ),
        "set_instruction_routing" => value(
            crate::routing::set_instruction_routing(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "id")?,
                field(args, "commandId")?,
                field(args, "shortcut")?,
                field(args, "panel")?,
                field(args, "order")?,
                field(args, "inputMode")?,
            )
            .await,
        ),
        "set_mcp_server" => value(
            crate::mcp::set_mcp_server(
                app.clone(),
                webview.clone(),
                field(args, "enabled")?,
                field(args, "port")?,
            )
            .await,
        ),
        "set_pinned" => value(crate::commands::set_pinned(
            app.clone(),
            webview.clone(),
            app.state(),
            field(args, "id")?,
            field(args, "pinned")?,
        )),
        "set_plugin_auto_reload" => value(
            crate::commands::set_plugin_auto_reload(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "id")?,
                field(args, "enabled")?,
            )
            .await,
        ),
        "set_plugin_enabled" => value(
            crate::commands::set_plugin_enabled(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "id")?,
                field(args, "enabled")?,
            )
            .await,
        ),
        "set_plugin_runtime_settings" => value(
            crate::plugin_runtime::set_plugin_runtime_settings(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "id")?,
                field(args, "settings")?,
            )
            .await,
        ),
        "set_plugin_tools_enabled" => value(
            crate::mcp::set_plugin_tools_enabled(
                webview.clone(),
                app.state(),
                field(args, "pluginId")?,
                field(args, "enabled")?,
            )
            .await,
        ),
        "set_shortcut_recording" => value(crate::shortcut_recording::set_shortcut_recording(
            app.clone(),
            webview.clone(),
            field(args, "active")?,
        )),
        "set_super_panel_pin" => value(crate::super_panel::set_super_panel_pin(
            app.clone(),
            webview.clone(),
            field(args, "id")?,
            field(args, "pinned")?,
            field(args, "move")?,
        )),
        "set_tool_enabled" => value(
            crate::mcp::set_tool_enabled(
                webview.clone(),
                app.state(),
                field(args, "pluginId")?,
                field(args, "name")?,
                field(args, "enabled")?,
            )
            .await,
        ),
        "show_super_panel" => value(crate::super_panel::show_super_panel(
            app.clone(),
            webview.clone(),
        )),
        "stop_media_job" => value(crate::media::stop_media_job(
            webview.clone(),
            app.state(),
            field(args, "id")?,
        )),
        "stop_plugin_native" => value(
            crate::commands::stop_plugin_native(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "id")?,
            )
            .await,
        ),
        "undo_restore" => value(
            crate::data_commands::undo_restore(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "id")?,
            )
            .await,
        ),
        "uninstall_plugin" => value(
            crate::commands::uninstall_plugin(
                app.clone(),
                webview.clone(),
                app.state(),
                field(args, "id")?,
                field(args, "removeData")?,
            )
            .await,
        ),
        _ => Err(format!("不支持的管理操作：{command}")),
    }
}

// The settings UI reads snapshot commands only by ID, while app icons in them are
// 128 px PNG data URLs (about 12 KB per app). Drop those icons from every snapshot,
// top-level or nested as `snapshot`, that crosses this bridge. Plugin icons, and
// command lists returned as arrays (search results, catalogs), keep their icons.
fn omit_snapshot_icons(result: &mut Value) {
    let is_snapshot = |value: &Value| value.get("pinnedIds").is_some();
    let snapshot = if is_snapshot(result) {
        Some(result)
    } else {
        result
            .get_mut("snapshot")
            .filter(|nested| is_snapshot(nested))
    };
    let Some(commands) = snapshot
        .and_then(|snapshot| snapshot.get_mut("commands"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for icon in commands
        .iter_mut()
        .filter_map(|command| command.get_mut("icon"))
    {
        *icon = Value::Null;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{CommandItem, PluginReloadResult, Settings, Snapshot};

    fn command(id: &str) -> CommandItem {
        CommandItem {
            id: id.into(),
            title: "记事本".into(),
            subtitle: "开始菜单应用".into(),
            kind: "app".into(),
            icon: Some("data:image/png;base64,AAAA".into()),
            keywords: vec!["jishiben".into()],
        }
    }

    fn snapshot() -> Snapshot {
        Snapshot {
            has_search_providers: false,
            platform: crate::platform::info(),
            version: "0.0.0",
            settings: Settings::default(),
            shortcut_error: None,
            autostart_error: None,
            commands: vec![command("app:1"), command("app:2")],
            plugins: Vec::new(),
            pinned_ids: vec!["app:1".into()],
            recent_ids: Vec::new(),
            data_dir: String::new(),
        }
    }

    #[test]
    fn snapshots_lose_command_icons_and_keep_everything_else() {
        let mut slim = serde_json::to_value(snapshot()).unwrap();
        omit_snapshot_icons(&mut slim);
        let mut expected = serde_json::to_value(snapshot()).unwrap();
        for command in expected["commands"].as_array_mut().unwrap() {
            command["icon"] = Value::Null;
        }
        assert_eq!(slim, expected);

        let mut nested = serde_json::to_value(PluginReloadResult {
            snapshot: snapshot(),
            session: None,
        })
        .unwrap();
        omit_snapshot_icons(&mut nested);
        assert_eq!(nested["snapshot"], expected);
    }

    #[test]
    fn command_lists_that_are_not_snapshots_keep_icons() {
        for original in [
            serde_json::to_value(vec![command("app:1")]).unwrap(),
            json!({ "commands": [command("app:1")] }),
            json!({ "snapshot": { "commands": [command("app:1")] } }),
        ] {
            let mut value = original.clone();
            omit_snapshot_icons(&mut value);
            assert_eq!(value, original);
        }
    }
}

fn dispatch_blocking(
    app: &AppHandle,
    webview: &Webview,
    command: &str,
    args: &Value,
) -> Result<Value> {
    match command {
        "get_snapshot" => value(crate::commands::get_snapshot(webview.clone(), app.state())),
        #[cfg(target_os = "macos")]
        "get_macos_permissions" => {
            let notifications = if crate::notifications::available() {
                crate::notifications::authorization_status().unwrap_or("unknown")
            } else {
                "unavailable"
            };
            Ok(json!({
                "screenCapture":crate::platform::screen::allowed(),
                "accessibility":crate::platform::accessibility::allowed(),
                "notifications":notifications,
            }))
        }
        "get_sessions" => value(crate::windows::sessions::get_sessions(
            app.clone(),
            webview.clone(),
        )),
        "get_plugin_details" => value(crate::commands::get_plugin_details(
            webview.clone(),
            app.state(),
            field(args, "id")?,
        )),
        "preview_plugin_diagnostics" => value(crate::commands::preview_plugin_diagnostics(
            webview.clone(),
            app.state(),
            field(args, "id")?,
            field(args, "includeLogs")?,
        )),
        "get_plugin_logs" => value(crate::commands::get_plugin_logs(
            webview.clone(),
            app.state(),
            field(args, "id")?,
        )),
        "get_data_overview" => value(crate::data_commands::get_data_overview(
            webview.clone(),
            app.state(),
        )),
        _ => Err("不支持的同步管理请求".into()),
    }
}
