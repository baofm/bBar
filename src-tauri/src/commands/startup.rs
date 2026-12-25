use super::*;
use crate::windows;

pub fn run() {
    let context = tauri::generate_context!();
    let autostart_name = if context.config().identifier == "dev.bbar.desktop" {
        "bBar".to_string()
    } else {
        context.config().identifier.clone()
    };
    let application = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if args.iter().any(|arg| arg == "--background") {
                return;
            }
            if let Err(error) = windows::show(app) {
                crate::host_error!("{error}");
            }
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(crate::updater::plugin())
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .app_name(autostart_name)
                .args(["--background"])
                .build(),
        )
        .register_asynchronous_uri_scheme_protocol("bbar-plugin", windows::protocol)
        .invoke_handler(tauri::generate_handler![
            crate::updater::get_app_update_state,
            crate::updater::set_app_update_options,
            crate::updater::check_app_update,
            crate::updater::download_app_update,
            crate::updater::cancel_app_update,
            crate::shortcut_recording::set_shortcut_recording,
            crate::wake::floating_ball_ready,
            crate::wake::floating_ball_action,
            crate::host_catalog::get_host_catalog,
            crate::host_catalog::save_command_preferences,
            crate::host_catalog::add_custom_launches,
            crate::host_catalog::edit_custom_launch,
            crate::tray_menu::tray_menu_ready,
            crate::tray_menu::tray_menu_action,
            crate::super_panel::get_super_panel,
            crate::super_panel::get_super_panel_error,
            crate::super_panel::show_super_panel,
            crate::super_panel::super_panel_ready,
            crate::super_panel::super_panel_action,
            crate::super_panel::get_super_panel_catalog,
            crate::super_panel::set_super_panel_pin,
            crate::super_panel::execute_super_panel_item,
            crate::instructions::get_plugin_instructions,
            crate::instructions::set_instruction_preferences,
            crate::dynamic_search::get_dynamic_results,
            crate::dynamic_search::cancel_dynamic_search,
            crate::routing::get_panel_commands,
            crate::routing::execute_panel_command,
            crate::routing::set_instruction_routing,
            crate::schedules::get_schedules,
            crate::schedules::schedule_action,
            crate::media::get_media_jobs,
            crate::media::stop_media_job,
            crate::media::configure_media,
            crate::media::get_media_configuration,
            crate::ai::get_ai_providers,
            crate::ai::save_ai_provider,
            crate::ai::remove_ai_provider,
            crate::mcp::get_mcp_status,
            crate::mcp::get_tools,
            crate::mcp::set_tool_enabled,
            crate::mcp::set_mcp_server,
            crate::mcp::configuration::get_mcp_connection,
            crate::mcp::configuration::rotate_mcp_key,
            crate::mcp::configuration::configure_mcp_client,
            crate::mcp::configuration::remove_mcp_client,
            crate::mcp::set_plugin_tools_enabled,
            crate::distribution::get_catalog_sources,
            crate::distribution::save_catalog_source,
            crate::distribution::remove_catalog_source,
            crate::distribution::fetch_catalog,
            crate::distribution::download_catalog_plugin,
            crate::distribution::cancel_catalog_download,
            windows::browser::get_browser_sessions,
            windows::browser::browser_action,
            crate::directory_access::get_directory_grants,
            crate::directory_access::revoke_directory_grant,
            crate::screen_selection::finish_screen_selection,
            crate::screen_selection::preview_screen_color,
            get_snapshot,
            windows::appearance::get_window_appearance,
            search_commands,
            resolve_path,
            capture_input,
            capture_launcher_clipboard,
            clear_input,
            image_preview::get_image_preview,
            image_preview::read_image_preview,
            image_preview::show_image_preview_menu,
            image_preview::preview_image_action,
            execute_command,
            set_pinned,
            get_command_menu,
            execute_command_menu,
            save_settings,
            refresh_apps,
            choose_plugin,
            install_plugin,
            cancel_plugin_install,
            windows::sessions::get_sessions,
            windows::sessions::get_session,
            windows::sessions::capture_session_input,
            windows::sessions::get_session_diagnostics,
            windows::sessions::detach_session,
            windows::sessions::plugin_window_ready,
            windows::sessions::session_action,
            windows::sessions::forward_sub_input_key,
            windows::sessions::set_session_input,
            windows::sessions::set_window_hold,
            set_plugin_enabled,
            uninstall_plugin,
            get_plugin_details,
            crate::plugin_runtime::set_plugin_runtime_settings,
            get_plugin_history,
            rollback_plugin,
            get_plugin_runtime,
            restart_plugin,
            set_plugin_debugging,
            stop_plugin_native,
            get_native_status,
            crate::node_runtime::get_node_runtime,
            crate::node_runtime::configure_node_runtime,
            crate::node_runtime::choose_node_runtime,
            crate::node_runtime::open_node_download,
            cancel_native_task,
            preview_plugin_diagnostics,
            cancel_plugin_diagnostics,
            export_plugin_diagnostics,
            get_plugin_logs,
            clear_plugin_logs,
            inspect_development_plugin,
            reload_plugin,
            get_development_changes,
            set_plugin_auto_reload,
            hide_window,
            start_right_drag,
            resize_window,
            close_plugin,
            update_plugin_input,
            export_backup,
            crate::data_commands::get_data_overview,
            crate::data_commands::choose_backup,
            crate::data_commands::cancel_backup_restore,
            crate::data_commands::restore_backup,
            crate::data_commands::get_restore_points,
            crate::data_commands::undo_restore,
            crate::data_commands::retry_system_settings,
            crate::data_commands::export_plugin_data,
            crate::data_commands::clear_plugin_data,
            plugin_request,
            crate::management::management_request,
            crate::system_plugins::open_settings
        ])
        .setup(|app| {
            #[cfg(target_os = "macos")]
            crate::platform::lifecycle::setup(app)?;
            app.manage(crate::browser_profiles::Profiles::default());
            #[cfg(windows)]
            app.manage(windows::memory::LauncherMemory::default());
            app.manage(crate::shortcut_recording::Recorder::default());
            app.manage(crate::updater::UpdateState::default());
            app.manage(crate::tray_menu::MenuState::default());
            app.manage(image_preview::PreviewState::default());
            app.manage(crate::super_panel::PanelState::default());
            app.manage(crate::screen_selection::Selection::default());
            let data_dir = if cfg!(debug_assertions) {
                std::env::var_os("BBAR_DATA_DIR")
                    .map(PathBuf::from)
                    .unwrap_or(app.path().app_data_dir()?)
            } else {
                app.path().app_data_dir()?
            };
            fs::create_dir_all(&data_dir)?;
            let data_dir = data_dir.canonicalize()?;
            crate::host_log::initialize(&data_dir)?;
            #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
            crate::acceptance::configure(&app.config().identifier, &data_dir);
            let mut store =
                Store::open(&data_dir.join("bbar.db")).map_err(std::io::Error::other)?;
            store.include_system = true;
            let retained = store
                .retained_plugin_roots()
                .map_err(std::io::Error::other)?;
            plugins::recover_orphans(&data_dir, &retained).map_err(std::io::Error::other)?;
            plugins::recover_staging(&data_dir).map_err(std::io::Error::other)?;
            for name in ["browser-profiles", "plugin-temp"] {
                let directory = data_dir.join(name);
                if !directory.exists() {
                    continue;
                }
                match directory.canonicalize() {
                    Ok(target) if target == directory => {
                        if let Err(error) = plugins::remove_managed_directory(&data_dir, &directory)
                        {
                            crate::host_error!("启动临时目录清理失败（{name}）：{error}");
                        }
                    }
                    Ok(_) => crate::host_error!("拒绝清理重定向到其他目录的临时路径：{name}"),
                    Err(error) => crate::host_error!("无法检查启动临时目录（{name}）：{error}"),
                }
            }
            let shortcut = store.settings.shortcut.clone();
            let launch_at_login = store.settings.launch_at_login;
            if let Some(window) = app.get_window("main") {
                windows::appearance::prepare(&window, &store.settings.theme)
                    .map_err(std::io::Error::other)?;
            }
            app.manage(AppState {
                search_index: Mutex::default(),
                directory_access: crate::directory_access::DirectoryAccess::default(),
                browsers: windows::browser::BrowserManager::default(),
                distribution: crate::distribution::Distribution::default(),
                mcp: crate::mcp::Mcp::default(),
                media: crate::media::Media::default(),
                scheduler: crate::schedules::Scheduler::default(),
                shortcuts: crate::routing::Shortcuts::default(),
                network: crate::network::Network::default(),
                notifications: crate::notifications::Notifications::default(),
                dynamic_search: crate::dynamic_search::SearchManager::default(),
                store: Mutex::new(store),
                apps: Mutex::new(apps::cache::load(&data_dir)),
                app_monitor: apps::monitor::Monitor::default(),
                active: Mutex::new(HashMap::new()),
                window_state: windows::WindowState::default(),
                migrations: crate::plugin_data::MigrationManager::default(),
                logs: crate::plugin_logs::PluginLogs::default(),
                pending_install: Mutex::new(None),
                pending_reload: Mutex::new(None),
                pending_restore: Mutex::new(None),
                pending_diagnostics: Mutex::new(None),
                plugin_mutation: Mutex::new(()),
                shortcut_error: Mutex::new(None),
                autostart_error: Mutex::new(None),
                dialog_open: AtomicBool::new(false),
                quitting: AtomicBool::new(false),
                #[cfg(windows)]
                right_drag_active: AtomicBool::new(false),
                data_dir,
                development: development::DevelopmentWatch::new(app.handle().clone()),
                native: native::NativeManager::new(app.handle())
                    .map_err(|error| std::io::Error::other(error.to_string()))?,
                input: Mutex::new(None),
                input_revision: AtomicU64::new(0),
                launcher_clipboard: launcher_clipboard::ClipboardState::default(),
            });
            #[cfg(target_os = "macos")]
            crate::notifications::setup(app.handle());
            // Updates or external cleanup can remove the Run entry while the saved
            // preference stays enabled. Refresh it with this executable's path.
            if launch_at_login && let Err(error) = autostart(app.handle(), true) {
                crate::host_error!("{error}");
            }
            #[cfg(windows)]
            windows::focus::watch_activation(&app.get_window("main").ok_or("主窗口不存在")?)
                .map_err(std::io::Error::other)?;
            apps::monitor::start(app.handle());
            if let Some(webview) = app.get_webview("main") {
                crate::shortcut_recording::attach(&webview).map_err(std::io::Error::other)?;
                crate::wake::attach_keyboard(&webview).map_err(std::io::Error::other)?;
            }
            crate::management::start(app.handle());
            seed_launcher_shortcuts(&app.state::<AppState>()).map_err(std::io::Error::other)?;
            catalog_changed(app.handle());
            runtime::monitor(app.handle().clone());
            crate::browser_profiles::initialize(app.handle());
            crate::schedules::start(app.handle().clone());
            crate::mcp::start(app.handle().clone());
            crate::super_panel::start(app.handle());
            if let Err(error) = crate::launcher_clipboard::start(app.handle()) {
                crate::host_error!("初始化剪贴板监听失败：{error}");
            }
            if let Err(error) = crate::wake::start(app.handle()) {
                crate::host_error!("初始化唤起方式失败：{error}");
            }
            if let Err(error) = register_shortcut(app.handle(), &shortcut) {
                *app.state::<AppState>().shortcut_error.lock().unwrap() = Some(error);
            }
            let tray = tauri::tray::TrayIconBuilder::with_id("main-tray")
                .icon({
                    #[cfg(target_os = "macos")]
                    {
                        crate::platform::lifecycle::tray_icon()
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        app.default_window_icon().expect("application icon").clone()
                    }
                })
                .icon_as_template(cfg!(target_os = "macos"))
                .tooltip("bBar · 你的桌面工具箱")
                .show_menu_on_left_click(false);
            #[cfg(windows)]
            let tray_menu = crate::tray_menu::native_menu(app.handle())?;
            #[cfg(windows)]
            let tray = tray
                .menu(&tray_menu)
                .on_menu_event(crate::tray_menu::on_native_menu_event);
            let _tray = tray
                .on_tray_icon_event(|tray, event| {
                    if let tauri::tray::TrayIconEvent::Click {
                        position,
                        button: tauri::tray::MouseButton::Right,
                        button_state: tauri::tray::MouseButtonState::Up,
                        ..
                    } = event
                    {
                        tray.app_handle()
                            .state::<crate::tray_menu::MenuState>()
                            .clear_left_click();
                        #[cfg(not(windows))]
                        if let Err(error) =
                            crate::tray_menu::Popup::Tray.open(tray.app_handle(), position)
                        {
                            crate::host_error!("打开托盘菜单失败：{error}");
                        }
                        #[cfg(windows)]
                        {
                            let _ = position;
                            let _ = crate::tray_menu::Popup::Ball.hide(tray.app_handle());
                        }
                    }
                    if let tauri::tray::TrayIconEvent::Click {
                        button: tauri::tray::MouseButton::Left,
                        button_state,
                        ..
                    } = event
                    {
                        let app = tray.app_handle();
                        let visible = app
                            .get_window("main")
                            .and_then(|window| window.is_visible().ok())
                            .unwrap_or(false);
                        match button_state {
                            tauri::tray::MouseButtonState::Down => {
                                app.state::<crate::tray_menu::MenuState>()
                                    .record_left_down(visible);
                            }
                            tauri::tray::MouseButtonState::Up => {
                                let _ = crate::tray_menu::Popup::Tray.hide(app);
                                if app
                                    .state::<crate::tray_menu::MenuState>()
                                    .should_hide_on_left_up(visible)
                                {
                                    let _ = windows::hide(app);
                                } else {
                                    let _ = windows::show(app);
                                }
                            }
                        }
                    }
                })
                .build(app)?;
            #[cfg(windows)]
            if let Err(error) = crate::tray_menu::native::prepare(&_tray, &tray_menu) {
                crate::host_error!("初始化托盘菜单外观失败，将使用系统默认样式：{error}");
            }
            if !std::env::args().any(|arg| arg == "--background") {
                windows::show(app.handle()).map_err(std::io::Error::other)?;
            }
            #[cfg(windows)]
            windows::sessions::refresh_visibility(app.handle(), "main");
            #[cfg(all(target_os = "macos", debug_assertions, feature = "acceptance-tests"))]
            crate::platform::acceptance::start(app.handle());
            Ok(())
        })
        .on_webview_event(|webview, event| {
            if crate::wake::on_webview_event(webview, event) {
                return;
            }
            if webview.label().starts_with("image-preview-") {
                return;
            }
            if let tauri::WebviewEvent::DragDrop(event) = event
                && !windows::sessions::drag_drop(webview.app_handle(), webview.label(), event)
                && let tauri::DragDropEvent::Drop { paths, .. } = event
            {
                capture_dropped_input(webview.app_handle(), paths.clone());
            }
        })
        .on_window_event(|window, event| {
            windows::appearance::on_window_event(window, event);
            crate::shortcut_recording::on_window_event(window, event);
            if crate::wake::on_window_event(window, event) {
                return;
            }
            if crate::tray_menu::on_window_event(window, event) {
                return;
            }
            if crate::super_panel::on_window_event(window, event) {
                return;
            }
            if image_preview::on_window_event(window, event) {
                return;
            }
            windows::sessions::on_window_event(window, event);
            if let tauri::WindowEvent::DragDrop(event) = event
                && !windows::sessions::drag_drop(window.app_handle(), window.label(), event)
                && let tauri::DragDropEvent::Drop { paths, .. } = event
            {
                capture_dropped_input(window.app_handle(), paths.clone());
            }
        })
        .build(context)
        .expect("failed to initialise bBar");
    application.run(|app, event| {
        #[cfg(target_os = "macos")]
        if matches!(event, tauri::RunEvent::Reopen { .. }) {
            let _ = windows::show(app);
        }
        if matches!(event, tauri::RunEvent::Exit) {
            apps::monitor::stop(app);
            crate::super_panel::stop();
            crate::wake::stop();
            #[cfg(windows)]
            windows::cleanup_taskbar(app);
            app.state::<AppState>().native.stop_all();
            app.state::<AppState>()
                .quitting
                .store(true, Ordering::SeqCst);
            app.state::<AppState>().development.stop();
        }
        if let tauri::RunEvent::ExitRequested { api, code, .. } = event
            && !app.state::<AppState>().quitting.load(Ordering::SeqCst)
        {
            if cfg!(target_os = "macos") && code.is_none() {
                app.state::<AppState>()
                    .quitting
                    .store(true, Ordering::SeqCst);
            } else {
                api.prevent_exit();
            }
        }
    });
}
