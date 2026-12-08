use crate::{commands::AppState, models::ActivePlugin, storage::Result};
use serde::Serialize;
use std::{
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, Webview};

// Lifecycle mutations may cancel a session while its request waits for this
// lock. Check the original token only after acquiring the lock, before I/O.
pub fn lock_session_mutation<'a>(
    mutation: &'a std::sync::Mutex<()>,
    cancellation: &tokio_util::sync::CancellationToken,
) -> crate::sdk::Result<std::sync::MutexGuard<'a, ()>> {
    let guard = mutation.lock().unwrap();
    if cancellation.is_cancelled() {
        return Err(crate::sdk::Error::closed());
    }
    Ok(guard)
}

pub struct WorkGuard(std::sync::Arc<std::sync::atomic::AtomicUsize>);
impl WorkGuard {
    pub fn new(active: &ActivePlugin) -> Self {
        active.instance.work_count.fetch_add(1, Ordering::SeqCst);
        Self(active.instance.work_count.clone())
    }
}
impl Drop for WorkGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeStatus {
    Loading,
    Ready,
    Failed,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginRuntimeState {
    pub id: String,
    pub token: String,
    pub state: RuntimeStatus,
    pub page_ready: bool,
    pub kind: Option<String>,
    pub message: String,
    pub auto_reload_stopped: bool,
    pub debugging: bool,
}

#[derive(Clone)]
pub struct SessionHealth {
    pub state: RuntimeStatus,
    kind: Option<String>,
    message: String,
    auto_reload_stopped: bool,
    silent_for: Duration,
}

impl SessionHealth {
    pub fn new() -> Self {
        Self {
            state: RuntimeStatus::Loading,
            kind: None,
            message: "插件正在加载…".into(),
            auto_reload_stopped: false,
            silent_for: Duration::ZERO,
        }
    }

    pub fn failed(kind: &str, message: &str) -> Self {
        Self {
            state: RuntimeStatus::Failed,
            kind: Some(kind.into()),
            message: message.chars().take(2000).collect(),
            auto_reload_stopped: false,
            silent_for: Duration::ZERO,
        }
    }

    fn ready(&mut self) -> bool {
        if self.state == RuntimeStatus::Failed {
            return false;
        }
        let changed = self.state == RuntimeStatus::Loading;
        self.state = RuntimeStatus::Ready;
        self.message.clear();
        self.silent_for = Duration::ZERO;
        changed
    }

    fn tick(&mut self, elapsed: Duration, visible: bool) -> Option<&'static str> {
        if self.state == RuntimeStatus::Failed {
            return None;
        }
        // Hidden WebViews throttle timers; resume and machine sleep start a fresh grace period.
        if !visible || elapsed > Duration::from_secs(3) {
            self.silent_for = Duration::ZERO;
            return None;
        }
        self.silent_for += elapsed;
        self.timeout_kind()
    }

    fn timeout_kind(&self) -> Option<&'static str> {
        if self.state == RuntimeStatus::Failed {
            return None;
        }
        let timeout = if self.state == RuntimeStatus::Loading {
            15
        } else {
            10
        };
        (self.silent_for >= Duration::from_secs(timeout)).then_some(
            if self.state == RuntimeStatus::Loading {
                "load"
            } else {
                "unresponsive"
            },
        )
    }

    pub(crate) fn snapshot(&self, token: &str, active: &ActivePlugin) -> PluginRuntimeState {
        PluginRuntimeState {
            id: active.plugin_id.clone(),
            token: token.into(),
            state: if (active.preparing || !active.instance.initialized)
                && self.state == RuntimeStatus::Ready
            {
                RuntimeStatus::Loading
            } else {
                self.state
            },
            page_ready: self.state == RuntimeStatus::Ready,
            kind: self.kind.clone(),
            message: if active.preparing && self.state == RuntimeStatus::Ready {
                "正在准备插件数据…".into()
            } else if !active.instance.initialized && self.state == RuntimeStatus::Ready {
                "正在初始化插件…".into()
            } else {
                self.message.clone()
            },
            auto_reload_stopped: self.auto_reload_stopped,
            debugging: active.debugging,
        }
    }
}

pub fn current(app: &AppHandle) -> Option<PluginRuntimeState> {
    app.state::<AppState>()
        .active
        .lock()
        .unwrap()
        .iter()
        .find(|(_, active)| active.window_label == "main" && !active.instance.background)
        .map(|(token, active)| active.health.snapshot(token, active))
}

pub fn ready(app: &AppHandle, token: &str) {
    let state = app.state::<AppState>();
    let update = {
        let mut sessions = state.active.lock().unwrap();
        sessions.get_mut(token).and_then(|active| {
            active.health.ready().then(|| {
                (
                    active.health.snapshot(token, active),
                    !active.reviewing && !active.instance.background,
                )
            })
        })
    };
    if let Some((update, show)) = update {
        if show && update.state == RuntimeStatus::Ready {
            let _ = crate::windows::sessions::show_ready(app, token);
        }
        crate::windows::emit_runtime(app, &update);
    }
}

pub fn migration_complete(app: &AppHandle, token: &str) {
    let update = {
        let state = app.state::<AppState>();
        let mut sessions = state.active.lock().unwrap();
        sessions.get_mut(token).map(|active| {
            let migrated = active.preparing;
            active.migration_completed |= migrated;
            active.preparing = false;
            (
                active.health.snapshot(token, active),
                migrated,
                !active.reviewing && !active.instance.background,
            )
        })
    };
    if let Some((update, migrated, show)) = update {
        if migrated {
            let _ = app.state::<AppState>().store.lock().unwrap().append_plugin_log(
                &update.id, "info", "host", "本次数据迁移已提交；后续页面故障不会自动回退数据，可从版本历史或数据管理处理。",
            );
        }
        if show && update.state == RuntimeStatus::Ready {
            let _ = crate::windows::sessions::show_ready(app, token);
        }
        crate::windows::emit_runtime(app, &update);
    }
}

pub fn pulse(app: &AppHandle, token: &str) {
    if let Some(active) = app
        .state::<AppState>()
        .active
        .lock()
        .unwrap()
        .get_mut(token)
    {
        active.health.silent_for = Duration::ZERO;
    }
}

pub fn initialized(app: &AppHandle, token: &str) -> Result<()> {
    let state = app.state::<AppState>();
    let (update, show) = {
        let mut pages = state.active.lock().unwrap();
        let active = pages.get_mut(token).ok_or("插件页面已关闭")?;
        if active.cancellation.is_cancelled() {
            return Err("插件页面已结束".into());
        }
        if active.preparing || state.migrations.pending(token) {
            return Err("请先提交插件数据迁移，再完成初始化".into());
        }
        if active.health.state != RuntimeStatus::Ready {
            return Err("插件页面尚未加载完成".into());
        }
        active.instance.initialized = true;
        active.instance.initializing_for = Duration::ZERO;
        active.instance.idle_since = Instant::now();
        (
            active.health.snapshot(token, active),
            !active.reviewing && !active.instance.background,
        )
    };
    if show {
        crate::windows::sessions::show_ready(app, token)?;
    }
    crate::windows::emit_runtime(app, &update);
    crate::windows::custom::emit(app, token, "ready");
    Ok(())
}

pub fn set_debugging(app: &AppHandle, token: &str, enabled: bool) {
    let state = app.state::<AppState>();
    let update = {
        let mut sessions = state.active.lock().unwrap();
        sessions.get_mut(token).map(|active| {
            active.debugging = enabled;
            active.health.silent_for = Duration::ZERO;
            active.health.snapshot(token, active)
        })
    };
    if let Some(update) = update {
        crate::windows::emit_runtime(app, &update);
    }
}

pub fn fail(app: &AppHandle, token: &str, kind: &str, message: &str) {
    stop(app, token, kind, message, false);
}

fn stop(app: &AppHandle, token: &str, kind: &str, message: &str, check_timeout: bool) {
    if (check_timeout || kind == "unresponsive")
        && crate::windows::debugging(app)
            .iter()
            .any(|open| open == token)
    {
        return;
    }
    let state = app.state::<AppState>();
    let _mutation = state.plugin_mutation.lock().unwrap();
    let update = {
        let mut sessions = state.active.lock().unwrap();
        let Some(active) = sessions.get_mut(token) else {
            return;
        };
        if active.health.state == RuntimeStatus::Failed {
            return;
        }
        if check_timeout && kind != "initialization" && active.health.timeout_kind() != Some(kind) {
            return;
        }
        if kind == "initialization" && active.instance.initialized {
            return;
        }
        let mut store = state.store.lock().unwrap();
        let stopped = store
            .plugins()
            .ok()
            .and_then(|records| {
                records
                    .iter()
                    .find(|p| {
                        p.manifest.id == active.plugin_id && p.root == active.root && p.auto_reload
                    })
                    .cloned()
            })
            .map(|plugin| store.set_auto_reload(&plugin.manifest.id, false).is_ok())
            .unwrap_or(false);
        active.health.state = RuntimeStatus::Failed;
        active.cancellation.cancel();
        state.network.close_session(token);
        state.media.close_session(token);
        state.directory_access.close_session(token);
        active.requests.clear();
        state.migrations.release(token);
        active.files.clear();
        let temporary = state.data_dir.join("plugin-temp");
        if let Err(error) =
            crate::plugins::remove_managed_directory(&temporary, &temporary.join(token))
        {
            let _ = store.append_plugin_log(
                &active.plugin_id,
                "warn",
                "host",
                &format!("临时目录清理失败：{error}"),
            );
        }
        active.health.kind = Some(kind.into());
        let message = if active.migration_completed {
            format!(
                "{message}\n本次数据迁移已提交，页面故障不会自动回退数据；可从版本历史或数据管理处理。"
            )
        } else if active.preparing {
            format!(
                "本次数据迁移未提交，准备前的数据保持不变。可以重新加载；若刚从备份恢复，可到“数据与备份”撤销恢复。\n{message}"
            )
        } else {
            message.to_string()
        };
        active.health.message = message.chars().take(2000).collect();
        active.health.auto_reload_stopped = stopped;
        let _ = store.append_plugin_log(
            &active.plugin_id,
            "error",
            "host",
            &format!("插件已停止（{kind}）：{message}"),
        );
        active.health.snapshot(token, active)
    };
    // Notification submission can be waiting for system authorization. Close it
    // after releasing active so a late macOS callback cannot retain a failed page.
    #[cfg(target_os = "macos")]
    state.notifications.close_session(token);
    let owner = crate::windows::sessions::window_for(app, token).ok();
    state.browsers.close_session(app, token);
    let had_focus = owner
        .as_ref()
        .is_some_and(|window| window.is_focused().unwrap_or(false));
    if !crate::windows::sessions::has_valid_page(app, &update.id) {
        state.native.stop(&update.id);
    }
    if let Some(webview) = app.get_webview(token) {
        let _ = webview.close();
    }
    let shell = state
        .active
        .lock()
        .unwrap()
        .get(token)
        .filter(|active| !active.instance.background)
        .map(|active| active.shell_label.clone());
    if had_focus && let Some(webview) = shell.and_then(|shell| app.get_webview(&shell)) {
        let _ = webview.set_focus();
    }
    crate::commands::catalog_changed(app);
    crate::windows::emit_runtime(app, &update);
    crate::windows::sessions::present_failed(app, token);
}

pub fn monitor(app: AppHandle) {
    std::thread::spawn(move || {
        let mut previous = Instant::now();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let state = app.state::<AppState>();
            if state.quitting.load(Ordering::SeqCst) {
                break;
            }
            state.native.tick();
            if let Err(error) = state.logs.flush(&mut state.store.lock().unwrap()) {
                crate::host_error!("{error}");
            }
            let now = Instant::now();
            let elapsed = now.duration_since(previous);
            previous = now;
            let mutable = state.plugin_mutation.try_lock().is_ok();
            let debugging = crate::windows::debugging(&app);
            let migrations = state.migrations.expired(&state.active.lock().unwrap());
            for token in migrations {
                fail(
                    &app,
                    &token,
                    "migration",
                    "数据迁移未在 15 秒内完成；原数据保持不变，可以重新加载或回退版本。",
                );
            }
            let expired: Vec<_> = state
                .active
                .lock()
                .unwrap()
                .iter_mut()
                .filter_map(|(token, active)| {
                    if !active.instance.initialized
                        && !active.preparing
                        && !active.cancellation.is_cancelled()
                        && mutable
                        && !debugging.contains(token)
                    {
                        if elapsed <= Duration::from_secs(3) {
                            active.instance.initializing_for += elapsed;
                        }
                        if active.instance.initializing_for >= Duration::from_secs(15) {
                            return Some((token.clone(), "initialization"));
                        }
                    }
                    active
                        .health
                        .tick(
                            elapsed,
                            active.visible
                                && !active.preparing
                                && active.instance.initialized
                                && mutable
                                && !state.window_state.dialog_open(&active.window_label)
                                && !(active.window_label == "main"
                                    && state.dialog_open.load(Ordering::SeqCst))
                                && !debugging.contains(token),
                        )
                        .map(|kind| (token.clone(), kind))
                })
                .collect();
            for (token, kind) in expired {
                stop(
                    &app,
                    &token,
                    kind,
                    if kind == "initialization" {
                        "插件初始化未在 15 秒内完成。可重新加载、查看日志或结束实例。"
                    } else if kind == "load" {
                        "插件未能在 15 秒内完成加载。可以重新加载、查看日志或回退版本。"
                    } else {
                        "插件页面连续 10 秒没有响应。已停止当前页面，可以重新加载或返回搜索。"
                    },
                    true,
                );
            }
            reclaim_background(&app);
        }
    });
}

fn reclaim_background(app: &AppHandle) {
    let state = app.state::<AppState>();
    let Ok(_mutation) = state.plugin_mutation.try_lock() else {
        return;
    };
    let pages: Vec<_> = state
        .active
        .lock()
        .unwrap()
        .iter()
        .map(|(token, active)| (token.clone(), active.clone()))
        .collect();
    let mut idle = Vec::new();
    for (token, active) in &pages {
        let keep_running = state
            .store
            .lock()
            .unwrap()
            .plugin_runtime_settings(&active.plugin_id)
            .is_ok_and(|settings| settings.run_at_startup);
        if !active.instance.background
            || keep_running
            || !active.instance.initialized
            || active.preparing
            || active.debugging
            || active.cancellation.is_cancelled()
        {
            continue;
        }
        let working = active.requests.count() > 0
            || active.instance.work_count.load(Ordering::SeqCst) > 0
            || state.browsers.has_session(token)
            || pages
                .iter()
                .any(|(_, child)| child.instance.parent_token.as_deref() == Some(token))
            || state.native.tasks(&active.plugin_id).is_ok_and(|tasks| {
                tasks.iter().any(|task| {
                    matches!(
                        task.state,
                        crate::native_tasks::TaskState::Running
                            | crate::native_tasks::TaskState::Cancelling
                    )
                })
            });
        if working {
            if let Some(current) = state.active.lock().unwrap().get_mut(token) {
                current.instance.idle_since = Instant::now();
            }
        } else {
            idle.push((token.clone(), active.instance.idle_since));
        }
    }
    idle.sort_by_key(|(_, since)| *since);
    let excess = idle.len().saturating_sub(5);
    for (index, (token, since)) in idle.into_iter().enumerate() {
        if index < excess || since.elapsed() >= Duration::from_secs(180) {
            let _ = crate::windows::sessions::close(app, &token, true);
        }
    }
}

#[cfg(windows)]
pub fn attach_native_handlers(webview: &Webview) -> Result<()> {
    use webview2_com::{
        AcceleratorKeyPressedEventHandler, Microsoft::Web::WebView2::Win32::*,
        NavigationCompletedEventHandler, ProcessFailedEventHandler,
    };
    crate::wake::attach_keyboard(webview)?;
    let app = webview.app_handle().clone();
    let token = webview.label().to_string();
    webview
        .with_webview(move |platform| {
            let register = || -> std::result::Result<(), webview2_com::Error> {
                let core = unsafe { platform.controller().CoreWebView2()? };
                let app_failed = app.clone();
                let failed_token = token.clone();
                let process_handler =
                    ProcessFailedEventHandler::create(Box::new(move |_, args| {
                        if let Some(args) = args {
                            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                            unsafe {
                                args.ProcessFailedKind(&mut kind)?;
                            }
                            let failure = if kind
                                == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE
                            {
                                Some(("unresponsive", "插件页面没有响应，已停止当前页面。"))
                            } else if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                                || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED
                            {
                                Some(("crash", "插件页面进程已退出。可以重新加载或回退版本。"))
                            } else {
                                None
                            };
                            if let Some((kind, message)) = failure {
                                let app = app_failed.clone();
                                let token = failed_token.clone();
                                tauri::async_runtime::spawn_blocking(move || {
                                    fail(&app, &token, kind, message)
                                });
                            }
                        }
                        Ok(())
                    }));
                let app_navigation = app.clone();
                let navigation_token = token.clone();
                let navigation_handler =
                    NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                        if let Some(args) = args {
                            let mut success = Default::default();
                            unsafe {
                                args.IsSuccess(&mut success)?;
                            }
                            if !success.as_bool() {
                                let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                                unsafe {
                                    args.WebErrorStatus(&mut status)?;
                                }
                                let app = app_navigation.clone();
                                let token = navigation_token.clone();
                                tauri::async_runtime::spawn_blocking(move || {
                                    fail(
                                        &app,
                                        &token,
                                        "load",
                                        &format!(
                                            "插件页面加载失败（WebView2 错误 {}）。",
                                            status.0
                                        ),
                                    )
                                });
                            }
                        }
                        Ok(())
                    }));
                let mut event_token = 0;
                unsafe {
                    core.add_ProcessFailed(&process_handler, &mut event_token)?;
                    core.add_NavigationCompleted(&navigation_handler, &mut event_token)?;
                }
                let shortcut_app = app.clone();
                let shortcut_token = token.clone();
                let shortcut =
                    AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                        use windows::Win32::UI::Input::KeyboardAndMouse::{
                            GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT,
                        };
                        if let Some(args) = args {
                            let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                            let mut key = 0;
                            unsafe {
                                args.KeyEventKind(&mut kind)?;
                                args.VirtualKey(&mut key)?;
                            }
                            let modifier = |key| unsafe { GetKeyState(key) < 0 };
                            if kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                                && key == 0x44
                                && !crate::shortcut_recording::is_recording(
                                    &shortcut_app,
                                    &shortcut_token,
                                )
                                && modifier(VK_CONTROL.0 as i32)
                                && !modifier(VK_MENU.0 as i32)
                                && !modifier(VK_SHIFT.0 as i32)
                                && shortcut_app
                                    .state::<AppState>()
                                    .active
                                    .lock()
                                    .unwrap()
                                    .get(&shortcut_token)
                                    .is_some_and(|active| active.window_label == "main")
                            {
                                unsafe {
                                    args.SetHandled(true)?;
                                }
                                let app = shortcut_app.clone();
                                let token = shortcut_token.clone();
                                tauri::async_runtime::spawn_blocking(move || {
                                    if let Err(message) =
                                        crate::windows::sessions::detach(&app, &token)
                                    {
                                        use tauri::Emitter;
                                        let _ = app.emit_to("main", "input-error", message);
                                    }
                                });
                            }
                        }
                        Ok(())
                    }));
                unsafe {
                    platform
                        .controller()
                        .add_AcceleratorKeyPressed(&shortcut, &mut event_token)?;
                }
                Ok(())
            };
            if let Err(error) = register() {
                let state = app.state::<AppState>();
                let id = state
                    .active
                    .lock()
                    .unwrap()
                    .get(&token)
                    .map(|active| active.plugin_id.clone());
                if let Some(id) = id {
                    let _ = state.store.lock().unwrap().append_plugin_log(
                        &id,
                        "warn",
                        "host",
                        &format!("原生插件故障监听未启用：{error}"),
                    );
                }
            }
        })
        .map_err(|e| e.to_string())
}

#[cfg(not(windows))]
pub fn attach_native_handlers(_webview: &Webview) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_platform_write_rechecks_the_original_session_after_locking() {
        use std::sync::{Mutex, mpsc};
        use tokio_util::sync::CancellationToken;
        let mutation = Mutex::new(());
        let old_session = CancellationToken::new();
        let replacement_session = CancellationToken::new();
        let store =
            Mutex::new(crate::storage::Store::open(std::path::Path::new(":memory:")).unwrap());
        let (queued, waiting) = mpsc::channel();
        std::thread::scope(|scope| {
            let lifecycle = mutation.lock().unwrap();
            let worker = scope.spawn(|| -> crate::sdk::Result<()> {
                assert!(!old_session.is_cancelled());
                queued.send(()).unwrap();
                let _guard = lock_session_mutation(&mutation, &old_session)?;
                store
                    .lock()
                    .unwrap()
                    .platform_update("test.queued", None, |snapshot| {
                        snapshot
                            .entries
                            .entry("documents".into())
                            .or_default()
                            .insert("late".into(), serde_json::json!(true));
                        Ok(())
                    })?;
                Ok(())
            });
            waiting.recv_timeout(Duration::from_secs(5)).unwrap();
            old_session.cancel();
            drop(lifecycle);
            assert_eq!(worker.join().unwrap().unwrap_err().code, "SESSION_CLOSED");
        });
        assert!(
            store
                .lock()
                .unwrap()
                .platform_snapshot("test.queued")
                .unwrap()
                .entries
                .is_empty()
        );
        assert!(lock_session_mutation(&mutation, &replacement_session).is_ok());
    }

    #[test]
    fn watchdog_distinguishes_loading_hangs_and_resets_for_hidden_or_sleep() {
        let mut health = SessionHealth::new();
        for _ in 0..14 {
            assert_eq!(health.tick(Duration::from_secs(1), true), None);
        }
        assert_eq!(health.tick(Duration::from_secs(1), true), Some("load"));
        assert!(health.ready());
        assert_eq!(health.timeout_kind(), None);
        for _ in 0..9 {
            assert_eq!(health.tick(Duration::from_secs(1), true), None);
        }
        assert_eq!(health.tick(Duration::from_secs(1), false), None);
        assert_eq!(health.silent_for, Duration::ZERO);
        assert_eq!(health.tick(Duration::from_secs(60), true), None);
        for _ in 0..9 {
            assert_eq!(health.tick(Duration::from_secs(1), true), None);
        }
        assert_eq!(
            health.tick(Duration::from_secs(1), true),
            Some("unresponsive")
        );
    }

    #[test]
    fn failed_sessions_cannot_recover_from_late_readiness() {
        let mut health = SessionHealth::new();
        health.state = RuntimeStatus::Failed;
        assert!(!health.ready());
        assert_eq!(health.tick(Duration::from_secs(30), true), None);
        assert!(health.state == RuntimeStatus::Failed);
    }
}
