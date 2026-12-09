fn main() {
    // Recompile the executable's Windows resource when only its icon changes.
    println!("cargo:rerun-if-changed=icons/icon.ico");
    embed_settings();
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "get_app_update_state",
            "set_app_update_options",
            "check_app_update",
            "download_app_update",
            "cancel_app_update",
            "install_app_update",
            "set_shortcut_recording",
            "floating_ball_ready",
            "floating_ball_action",
            "get_host_catalog",
            "save_command_preferences",
            "add_custom_launches",
            "edit_custom_launch",
            "tray_menu_ready",
            "tray_menu_action",
            "get_super_panel",
            "get_super_panel_error",
            "show_super_panel",
            "super_panel_ready",
            "super_panel_action",
            "get_super_panel_catalog",
            "set_super_panel_pin",
            "execute_super_panel_item",
            "get_plugin_instructions",
            "set_instruction_preferences",
            "get_dynamic_results",
            "cancel_dynamic_search",
            "get_panel_commands",
            "execute_panel_command",
            "set_instruction_routing",
            "get_schedules",
            "schedule_action",
            "get_media_jobs",
            "stop_media_job",
            "configure_media",
            "get_media_configuration",
            "get_ai_providers",
            "save_ai_provider",
            "remove_ai_provider",
            "get_mcp_status",
            "get_tools",
            "set_tool_enabled",
            "set_mcp_server",
            "get_mcp_connection",
            "rotate_mcp_key",
            "configure_mcp_client",
            "remove_mcp_client",
            "set_plugin_tools_enabled",
            "get_catalog_sources",
            "save_catalog_source",
            "remove_catalog_source",
            "fetch_catalog",
            "download_catalog_plugin",
            "cancel_catalog_download",
            "get_browser_sessions",
            "browser_action",
            "get_directory_grants",
            "revoke_directory_grant",
            "finish_screen_selection",
            "preview_screen_color",
            "get_snapshot",
            "get_window_appearance",
            "search_commands",
            "resolve_path",
            "capture_input",
            "capture_launcher_clipboard",
            "clear_input",
            "get_image_preview",
            "read_image_preview",
            "show_image_preview_menu",
            "preview_image_action",
            "execute_command",
            "set_pinned",
            "get_command_menu",
            "execute_command_menu",
            "save_settings",
            "refresh_apps",
            "choose_plugin",
            "install_plugin",
            "cancel_plugin_install",
            "get_sessions",
            "get_session",
            "capture_session_input",
            "get_session_diagnostics",
            "detach_session",
            "plugin_window_ready",
            "session_action",
            "set_session_input",
            "forward_sub_input_key",
            "set_window_hold",
            "set_plugin_enabled",
            "uninstall_plugin",
            "get_plugin_details",
            "set_plugin_runtime_settings",
            "set_plugin_debugging",
            "stop_plugin_native",
            "get_native_status",
            "get_node_runtime",
            "configure_node_runtime",
            "choose_node_runtime",
            "open_node_download",
            "cancel_native_task",
            "preview_plugin_diagnostics",
            "cancel_plugin_diagnostics",
            "export_plugin_diagnostics",
            "get_plugin_history",
            "rollback_plugin",
            "get_plugin_runtime",
            "restart_plugin",
            "get_plugin_logs",
            "clear_plugin_logs",
            "inspect_development_plugin",
            "reload_plugin",
            "get_development_changes",
            "set_plugin_auto_reload",
            "hide_window",
            "start_right_drag",
            "resize_window",
            "close_plugin",
            "update_plugin_input",
            "export_backup",
            "get_data_overview",
            "choose_backup",
            "cancel_backup_restore",
            "restore_backup",
            "get_restore_points",
            "undo_restore",
            "retry_system_settings",
            "export_plugin_data",
            "clear_plugin_data",
            "plugin_request",
            "management_request",
            "open_settings",
        ]),
    ))
    .expect("failed to build Tauri metadata");
}

fn embed_settings() {
    use std::{fs, path::Path};
    fn collect(root: &Path, directory: &Path, output: &mut String) {
        let mut entries: Vec<_> = fs::read_dir(directory)
            .expect("run pnpm build before building the host")
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                collect(root, &path, output);
            } else {
                let name = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                output.push_str(&format!(
                    "{name:?} => Some(include_bytes!({:?})),\n",
                    path.canonicalize().unwrap()
                ));
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
    let root = Path::new("../artifacts/builtin-settings");
    assert!(
        root.join("index.html").is_file(),
        "Built-in settings assets are missing; run pnpm build first"
    );
    println!("cargo:rerun-if-changed={}", root.display());
    let mut source =
        String::from("pub fn asset(name: &str) -> Option<&'static [u8]> { match name {\n");
    collect(root, root, &mut source);
    source.push_str("_ => None } }\n");
    fs::write(
        Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("settings_assets.rs"),
        source,
    )
    .unwrap();
}
