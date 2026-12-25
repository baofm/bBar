#[cfg(all(debug_assertions, feature = "acceptance-tests"))]
mod acceptance;
mod ai;
mod apps;
mod backup;
mod browser_profiles;
mod clipboard_image;
mod commands;
mod context_menu;
mod credentials;
mod data_commands;
#[cfg_attr(not(windows), path = "platform/desktop_context.rs")]
mod desktop_context;
mod desktop_services;
mod development;
mod directory_access;
mod directory_io;
mod distribution;
mod documents;
mod dynamic_features;
mod dynamic_search;
mod host_catalog;
mod host_log;
mod host_tools;
mod http_client;
mod image_file;
mod image_preview;
mod instructions;
#[cfg(windows)]
mod isolated_worker;
mod launcher_clipboard;
mod management;
mod mcp;
mod media;
mod models;
mod native;
mod native_protocol;
mod native_tasks;
mod network;
mod node_runtime;
#[cfg_attr(target_os = "macos", path = "platform/macos_notifications.rs")]
#[cfg_attr(
    not(any(windows, target_os = "macos")),
    path = "platform/notifications.rs"
)]
mod notifications;
mod paths;
mod platform;
mod platform_store;
#[cfg(test)]
mod platform_tests;
mod plugin_data;
mod plugin_input;
mod plugin_io;
mod plugin_logs;
mod plugin_runtime;
mod plugins;
mod routing;
mod runtime;
mod schedules;
mod schema_validation;
mod screen_selection;
mod sdk;
mod search;
mod shortcut_recording;
mod state_lock;
mod storage;
mod super_panel;
mod system_context;
mod system_plugins;
#[cfg_attr(target_os = "macos", path = "platform/system_settings.rs")]
mod system_settings;
mod tray_menu;
mod updater;
mod wake;
mod windows;

pub fn run() {
    #[cfg(windows)]
    if isolated_worker::run_if_requested() {
        return;
    }
    commands::run();
}
