use crate::instructions::TriggerMatching;
use crate::{
    commands::AppState, instructions::Trigger, models::*, plugin_input::Selection, storage::Result,
    system_context::WindowContext,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, Webview, WebviewUrl,
    WebviewWindowBuilder, Window, WindowEvent,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

mod input;
mod matching;
#[cfg(windows)]
mod mouse;
mod selection_actions;
mod window_actions;

pub const LABEL: &str = "super-panel";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PanelSettings {
    pub master_enabled: bool,
    pub enabled: bool,
    pub trigger: String,
    pub hold_delay_ms: u64,
    pub shortcut: String,
    pub capture_selection: bool,
    pub blocked_apps: Vec<String>,
    pub pins: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsChange {
    master_enabled: Option<bool>,
    enabled: Option<bool>,
    trigger: Option<String>,
    hold_delay_ms: Option<u64>,
    shortcut: Option<String>,
    capture_selection: Option<bool>,
    blocked_apps: Option<Vec<String>>,
}

impl SettingsChange {
    pub fn apply(self, mut settings: PanelSettings) -> PanelSettings {
        if let Some(value) = self.master_enabled {
            settings.master_enabled = value;
        }
        if let Some(value) = self.enabled {
            settings.enabled = value;
        }
        if let Some(value) = self.trigger {
            settings.trigger = value;
        }
        if let Some(value) = self.hold_delay_ms {
            settings.hold_delay_ms = value;
        }
        if let Some(value) = self.shortcut {
            settings.shortcut = value;
        }
        if let Some(value) = self.capture_selection {
            settings.capture_selection = value;
        }
        if let Some(value) = self.blocked_apps {
            settings.blocked_apps = value;
        }
        settings
    }
}

impl Default for PanelSettings {
    fn default() -> Self {
        Self {
            master_enabled: false,
            enabled: false,
            trigger: "middle-click".into(),
            hold_delay_ms: 450,
            shortcut: "Alt+Shift+P".into(),
            capture_selection: cfg!(windows),
            blocked_apps: vec![],
            pins: vec![],
        }
    }
}

impl crate::storage::Store {
    pub fn migrate_panel_pins(&mut self) -> Result<()> {
        let records = self.plugins()?;
        let mut legacy: Vec<_> = records
            .iter()
            .flat_map(|record| {
                record
                    .preferences
                    .iter()
                    .filter(|(_, preference)| preference.panel)
                    .map(move |(id, preference)| {
                        (record.manifest.id.clone(), id.clone(), preference.clone())
                    })
            })
            .collect();
        if legacy.is_empty() {
            return Ok(());
        }
        legacy.sort_by(|a, b| a.2.order.cmp(&b.2.order).then_with(|| a.1.cmp(&b.1)));
        let mut settings = self.settings.clone();
        for (_, id, _) in &legacy {
            if !settings.super_panel.pins.contains(id) {
                settings.super_panel.pins.push(id.clone());
            }
        }
        settings.super_panel.pins =
            crate::instructions::normalize_ids(&settings.super_panel.pins, &records);
        let tx = self
            .db
            .unchecked_transaction()
            .map_err(|error| error.to_string())?;
        for (plugin, id, mut preference) in legacy {
            preference.panel = false;
            self.set_instruction_preferences(&plugin, &id, &preference)?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO settings(id,value) VALUES(1,?1)",
            [serde_json::to_string(&settings).map_err(|error| error.to_string())?],
        )
        .map_err(|error| error.to_string())?;
        tx.commit().map_err(|error| error.to_string())?;
        self.settings = settings;
        Ok(())
    }
}

impl PanelSettings {
    pub fn validate(&self, launcher: &str) -> Result<()> {
        if !(200..=1000).contains(&self.hold_delay_ms) {
            return Err("长按时间应在 200～1000 毫秒之间".into());
        }
        if ![
            "middle-click",
            "middle-hold",
            "right-hold",
            "back-click",
            "back-hold",
            "forward-click",
            "forward-hold",
        ]
        .contains(&self.trigger.as_str())
        {
            return Err("不支持的超级面板触发方式".into());
        }
        if self.shortcut.len() > 100
            || !self.shortcut.contains('+')
            || (self.master_enabled && self.shortcut.eq_ignore_ascii_case(launcher))
        {
            return Err("超级面板快捷键应包含修饰键，且不能与主搜索快捷键相同".into());
        }
        if self.blocked_apps.len() > 100
            || self.blocked_apps.iter().any(|name| {
                name.trim().is_empty() || name.len() > 260 || name.contains(['/', '\\'])
            })
        {
            return Err("屏蔽应用请输入进程名称，例如 game.exe，最多 100 项".into());
        }
        if self.pins.len() > 100 || self.pins.iter().any(|id| id.len() > 1024) {
            return Err("超级面板最多固定 100 项".into());
        }
        Ok(())
    }
    fn blocked(&self, source: &WindowContext) -> bool {
        self.blocked_apps
            .iter()
            .any(|app| app.trim().eq_ignore_ascii_case(&source.app))
    }
}

#[derive(Clone, Default)]
struct Payload {
    text: String,
    selection: Option<Selection>,
}

#[derive(Clone)]
struct Session {
    revision: u64,
    payload: Payload,
    source: Option<WindowContext>,
    window: Option<window_actions::Source>,
    window_actions: Vec<window_actions::Action>,
    selection_actions: Vec<selection_actions::Action>,
    cursor: PhysicalPosition<f64>,
    notice: Option<String>,
    pending_show: bool,
}

#[derive(Default)]
pub struct PanelState {
    pub mutation: Mutex<()>,
    session: Mutex<Option<Session>>,
    generation: AtomicU64,
    opening: AtomicBool,
    pub settings: Mutex<PanelSettings>,
    pub error: Mutex<Option<String>>,
    registered: Mutex<Option<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Context {
    kind: &'static str,
    label: String,
    text: String,
    preview: Option<String>,
    thumbnail: Option<String>,
    source_app: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PanelView {
    mouse_gestures: bool,
    revision: u64,
    context: Context,
    pinned: Vec<CommandItem>,
    matches: Vec<CommandItem>,
    window_matches: Vec<CommandItem>,
    window: Option<window_actions::Source>,
    notice: Option<String>,
    theme: String,
    theme_color: String,
}

fn trusted(webview: &Webview) -> Result<()> {
    if ["main", LABEL].contains(&webview.label()) {
        Ok(())
    } else {
        Err("此操作仅允许宿主界面调用".into())
    }
}

pub fn register(app: &AppHandle, shortcut: &str) -> Result<()> {
    app.global_shortcut()
        .on_shortcut(shortcut, |app, _, event| {
            if event.state == ShortcutState::Pressed {
                request_open(app, false);
            }
        })
        .map_err(|error| format!("超级面板快捷键无法注册：{error}"))
}

pub fn configure(app: &AppHandle, settings: &PanelSettings) -> Result<()> {
    let state = app.state::<PanelState>();
    let mut registered = state.registered.lock().unwrap();
    if !settings.master_enabled {
        if let Some(shortcut) = registered.as_deref() {
            app.global_shortcut()
                .unregister(shortcut)
                .map_err(|error| format!("无法停用超级面板快捷键：{error}"))?;
            *registered = None;
        }
    } else if registered.as_deref() != Some(&settings.shortcut) {
        register(app, &settings.shortcut)?;
        if let Some(previous) = registered.replace(settings.shortcut.clone()) {
            let _ = app.global_shortcut().unregister(previous.as_str());
        }
    }
    *state.settings.lock().unwrap() = settings.clone();
    *state.error.lock().unwrap() = None;
    if !settings.master_enabled {
        close(app);
    }
    Ok(())
}

pub fn registry_cleared(app: &AppHandle) {
    *app.state::<PanelState>().registered.lock().unwrap() = None;
}

pub fn start(app: &AppHandle) {
    let migration_error = app
        .state::<AppState>()
        .store
        .lock()
        .unwrap()
        .migrate_panel_pins()
        .err();
    let settings = app
        .state::<AppState>()
        .store
        .lock()
        .unwrap()
        .settings
        .super_panel
        .clone();
    *app.state::<PanelState>().settings.lock().unwrap() = settings.clone();
    if let Err(error) = configure(app, &settings) {
        *app.state::<PanelState>().error.lock().unwrap() = Some(error);
    } else if let Some(error) = migration_error {
        *app.state::<PanelState>().error.lock().unwrap() = Some(error);
    }
    #[cfg(windows)]
    if let Err(error) = mouse::start(app.clone()) {
        *app.state::<PanelState>().error.lock().unwrap() = Some(error);
    }
}

pub fn stop() {
    #[cfg(windows)]
    mouse::stop();
}

pub fn changed(app: &AppHandle) {
    let _ = app.emit_to(LABEL, "super-panel-changed", ());
}

pub fn request_open(app: &AppHandle, preview: bool) {
    request_open_with_source(app, preview, None);
}

pub(super) fn request_open_with_source(
    app: &AppHandle,
    preview: bool,
    captured_source: Option<WindowContext>,
) {
    let state = app.state::<PanelState>();
    if !state.settings.lock().unwrap().master_enabled {
        return;
    }
    if state.opening.swap(true, Ordering::SeqCst) {
        return;
    }
    let revision = state.generation.fetch_add(1, Ordering::SeqCst) + 1;
    let source = if preview {
        None
    } else {
        captured_source.or_else(crate::system_context::foreground)
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = open(&app, revision, source, preview).await {
            let _ = app.emit_to("main", "input-error", error);
        }
        app.state::<PanelState>()
            .opening
            .store(false, Ordering::SeqCst);
    });
}

async fn open(
    app: &AppHandle,
    revision: u64,
    source: Option<WindowContext>,
    preview: bool,
) -> Result<()> {
    let state = app.state::<PanelState>();
    let settings = state.settings.lock().unwrap().clone();
    if !settings.master_enabled {
        return Ok(());
    }
    let cursor = app.cursor_position().map_err(|error| error.to_string())?;
    let (source, window, window_actions) =
        tauri::async_runtime::spawn_blocking(move || window_actions::capture(source))
            .await
            .map_err(|error| error.to_string())?;
    if revision != state.generation.load(Ordering::SeqCst) {
        return Ok(());
    }
    let (payload, notice) = if preview {
        (Payload::default(), None)
    } else if settings.capture_selection {
        if let Some(source) = source.as_ref() {
            match input::capture(source).await {
                Ok(payload) => (payload, None),
                Err(error) => (Payload::default(), Some(error)),
            }
        } else {
            #[cfg(target_os = "macos")]
            let notice = Some(
                crate::platform::accessibility::require()
                    .err()
                    .map(|error| error.message)
                    .unwrap_or_else(|| "当前窗口未提供选中文字，可切换到剪贴板模式".into()),
            );
            #[cfg(not(target_os = "macos"))]
            let notice = None;
            (Payload::default(), notice)
        }
    } else {
        match input::clipboard() {
            Ok(payload) => (payload, None),
            Err(error) => (Payload::default(), Some(error)),
        }
    };
    if let Some(source) = &source
        && crate::system_context::foreground().is_none_or(|current| current.handle != source.handle)
    {
        return Ok(());
    }
    crate::system_context::remember(source.clone());
    let selection_actions = selection_actions::capture(payload.selection.as_ref());
    let mut session = state.session.lock().unwrap();
    if revision != state.generation.load(Ordering::SeqCst) {
        return Ok(());
    }
    *session = Some(Session {
        revision,
        payload,
        source,
        window,
        window_actions,
        selection_actions,
        cursor,
        notice,
        pending_show: true,
    });
    drop(session);
    if app.get_window(LABEL).is_none() {
        let theme = app
            .state::<AppState>()
            .store
            .lock()
            .unwrap()
            .settings
            .theme
            .clone();
        let window = WebviewWindowBuilder::new(
            app,
            LABEL,
            WebviewUrl::App("index.html?window=super-panel".into()),
        )
        .title("超级面板 · bBar")
        .inner_size(256.0, 256.0)
        .decorations(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible(false)
        .transparent(true)
        .background_color(tauri::window::Color(0, 0, 0, 0))
        .disable_drag_drop_handler()
        .build()
        .map_err(|error| error.to_string())?;
        crate::windows::appearance::prepare(&window.as_ref().window(), &theme)?;
    }
    changed(app);
    Ok(())
}

fn content_matches(trigger: &Trigger, session: &Session) -> bool {
    match trigger {
        Trigger::Command => false,
        Trigger::Text { .. } | Trigger::Regex { .. } => trigger.matches_text(&session.payload.text),
        Trigger::Files { .. } | Trigger::Image => {
            session.payload.selection.as_ref().is_some_and(|selection| {
                trigger.matches_files(
                    &selection
                        .files
                        .iter()
                        .map(|file| file.info.clone())
                        .collect::<Vec<_>>(),
                    selection.kind == "image",
                )
            })
        }
        Trigger::Window { .. } => session
            .source
            .as_ref()
            .is_some_and(|source| trigger.matches_window(source)),
    }
}

fn view(app: &AppHandle) -> Result<PanelView> {
    let session = app
        .state::<PanelState>()
        .session
        .lock()
        .unwrap()
        .clone()
        .ok_or("超级面板已关闭")?;
    let state = app.state::<AppState>();
    let snapshot = crate::commands::snapshot(&state)?;
    let (records, usage) = {
        let store = state.store.lock().unwrap();
        (store.plugins()?, store.usage_counts()?)
    };
    let pinned_ids = snapshot.settings.super_panel.pins.clone();
    let (matches, window_matches) = matching::commands(&records, &usage, |trigger| {
        content_matches(trigger, &session)
    });
    let pinned = pinned_ids
        .iter()
        .filter_map(|id| {
            snapshot
                .commands
                .iter()
                .find(|command| {
                    &command.id == id
                        && (!id.starts_with("plugin:")
                            || records.iter().any(|record| {
                                crate::instructions::resolve(record, id).is_some_and(
                                    |(_, instruction)| {
                                        matches!(instruction.trigger, Trigger::Command)
                                            || content_matches(&instruction.trigger, &session)
                                    },
                                )
                            }))
                })
                .cloned()
        })
        .collect();
    let payload = &session.payload;
    let (kind, label, thumbnail) = if let Some(selection) = &payload.selection {
        if let Some(image) = &selection.image {
            (
                "image",
                format!(
                    "选中的图片 {} × {}",
                    image.summary.width, image.summary.height
                ),
                Some(image.summary.thumbnail.clone()),
            )
        } else {
            (
                "files",
                format!("选中的文件 {}", selection.files.len()),
                None,
            )
        }
    } else if !payload.text.is_empty() {
        (
            "text",
            format!("选中的文本 {}", payload.text.chars().count()),
            None,
        )
    } else {
        ("none", "超级面板".into(), None)
    };
    Ok(PanelView {
        mouse_gestures: cfg!(windows),
        revision: session.revision,
        context: Context {
            kind,
            label,
            text: payload.text.clone(),
            preview: (kind == "text")
                .then(|| matching::timestamp_preview(&payload.text))
                .flatten(),
            thumbnail,
            source_app: session.source.map_or_else(String::new, |source| source.app),
        },
        pinned,
        matches: matches
            .into_iter()
            .chain(
                session
                    .selection_actions
                    .into_iter()
                    .map(|action| action.item),
            )
            .collect(),
        window_matches: window_matches
            .into_iter()
            .chain(session.window_actions.into_iter().map(|action| action.item))
            .collect(),
        window: session.window,
        notice: session.notice,
        theme: snapshot.settings.theme,
        theme_color: snapshot.settings.theme_color,
    })
}

#[tauri::command(async)]
pub fn get_super_panel(app: AppHandle, webview: Webview) -> Result<PanelView> {
    trusted(&webview)?;
    view(&app)
}

#[tauri::command]
pub fn get_super_panel_error(app: AppHandle, webview: Webview) -> Result<Option<String>> {
    crate::commands::host(&webview)?;
    Ok(app.state::<PanelState>().error.lock().unwrap().clone())
}

#[tauri::command]
pub fn show_super_panel(app: AppHandle, webview: Webview) -> Result<()> {
    crate::commands::host(&webview)?;
    if !app
        .state::<PanelState>()
        .settings
        .lock()
        .unwrap()
        .master_enabled
    {
        return Err("超级面板已关闭，请先打开总开关".into());
    }
    request_open(&app, true);
    Ok(())
}

#[tauri::command]
pub fn super_panel_ready(
    app: AppHandle,
    webview: Webview,
    height: f64,
    revision: u64,
) -> Result<()> {
    if webview.label() != LABEL {
        return Err("仅超级面板可调整自身窗口".into());
    }
    if !height.is_finite() {
        return Err("面板高度无效".into());
    }
    let state = app.state::<PanelState>();
    if !state.settings.lock().unwrap().master_enabled {
        return Ok(());
    }
    let mut current = state.session.lock().unwrap();
    let Some(session) = current.as_mut() else {
        return Ok(());
    };
    if revision != session.revision {
        return Ok(());
    }
    let window = webview.window();
    let monitor = if session.pending_show {
        app.monitor_from_point(session.cursor.x, session.cursor.y)
    } else {
        window.current_monitor()
    }
    .map_err(|e| e.to_string())?
    .ok_or("显示器不可用")?;
    let area = monitor.work_area();
    let scale = monitor.scale_factor();
    let height = height
        .clamp(256.0, 560.0)
        .min(f64::from(area.size.height) / scale);
    window
        .set_size(PhysicalSize::new(
            (256.0 * scale).round() as u32,
            (height * scale).round() as u32,
        ))
        .map_err(|e| e.to_string())?;
    let outer = window.outer_size().map_err(|e| e.to_string())?;
    let width = outer.width as i32;
    let tall = outer.height as i32;
    let right = area.position.x + area.size.width as i32;
    let bottom = area.position.y + area.size.height as i32;
    let origin = if session.pending_show {
        PhysicalPosition::new(
            session.cursor.x as i32 - width / 2,
            session.cursor.y as i32 + 12,
        )
    } else {
        window.outer_position().map_err(|e| e.to_string())?
    };
    let x = origin
        .x
        .clamp(area.position.x, (right - width).max(area.position.x));
    let y = origin
        .y
        .clamp(area.position.y, (bottom - tall).max(area.position.y));
    window
        .set_position(PhysicalPosition::new(x, y))
        .map_err(|e| e.to_string())?;
    if session.pending_show {
        session.pending_show = false;
        drop(current);
        window.show().map_err(|e| e.to_string())?;
        #[cfg(windows)]
        crate::windows::visibility::sync(&window);
        window.set_focus().map_err(|e| e.to_string())?;
        webview.set_focus().map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn close(app: &AppHandle) {
    let state = app.state::<PanelState>();
    state.generation.fetch_add(1, Ordering::SeqCst);
    *state.session.lock().unwrap() = None;
    if let Some(window) = app.get_window(LABEL) {
        let _ = window.hide();
        #[cfg(windows)]
        crate::windows::visibility::sync(&window);
    }
}

pub fn on_window_event(window: &Window, event: &WindowEvent) -> bool {
    if window.label() != LABEL {
        return false;
    }
    match event {
        WindowEvent::Focused(false) => {
            let revision = window
                .app_handle()
                .state::<PanelState>()
                .generation
                .load(Ordering::SeqCst);
            let window = window.clone();
            tauri::async_runtime::spawn(async move {
                // WebView2 briefly transfers focus between native parent and child on show.
                tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                let state = window.app_handle().state::<PanelState>();
                if state.generation.load(Ordering::SeqCst) == revision
                    && state
                        .session
                        .lock()
                        .unwrap()
                        .as_ref()
                        .is_some_and(|session| !session.pending_show)
                    && window.is_focused().is_ok_and(|focused| !focused)
                {
                    close(window.app_handle());
                }
            });
        }
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            close(window.app_handle());
        }
        _ => (),
    }
    true
}

#[tauri::command(async)]
pub fn get_super_panel_catalog(app: AppHandle, webview: Webview) -> Result<Vec<CommandItem>> {
    crate::commands::host(&webview)?;
    Ok(crate::commands::snapshot(&app.state::<AppState>())?.commands)
}

#[tauri::command(async)]
pub fn set_super_panel_pin(
    app: AppHandle,
    webview: Webview,
    id: String,
    pinned: bool,
    r#move: Option<String>,
) -> Result<()> {
    trusted(&webview)?;
    let panel_state = app.state::<PanelState>();
    let _mutation = panel_state.mutation.lock().unwrap();
    let state = app.state::<AppState>();
    if pinned && !crate::commands::command_exists(&state, &id)? {
        return Err("此功能已不存在或停用".into());
    }
    let mut store = state.store.lock().unwrap();
    let mut settings = store.settings.clone();
    let pins = &mut settings.super_panel.pins;
    if pinned && !pins.contains(&id) {
        pins.push(id.clone());
    }
    if !pinned {
        pins.retain(|pin| pin != &id);
    }
    if let Some(direction) = r#move
        && let Some(index) = pins.iter().position(|pin| pin == &id)
    {
        match direction.as_str() {
            "up" if index > 0 => pins.swap(index, index - 1),
            "down" if index + 1 < pins.len() => pins.swap(index, index + 1),
            "up" | "down" => (),
            _ => return Err("排序方向无效".into()),
        }
    }
    settings.super_panel.validate(&settings.shortcut)?;
    // The panel has one list for apps, builtins and plugin instructions.
    store.save_settings(settings.clone())?;
    drop(store);
    *app.state::<PanelState>().settings.lock().unwrap() = settings.super_panel;
    crate::commands::catalog_changed(&app);
    changed(&app);
    Ok(())
}

#[tauri::command]
pub async fn execute_super_panel_item(
    app: AppHandle,
    webview: Webview,
    revision: u64,
    id: String,
) -> Result<ExecuteResult> {
    trusted(&webview)?;
    let displayed = view(&app)?;
    if displayed.revision != revision
        || !displayed
            .pinned
            .iter()
            .chain(displayed.matches.iter())
            .chain(displayed.window_matches.iter())
            .any(|item| item.id == id)
    {
        return Err("面板内容已变化，请重新选择".into());
    }
    let session = app
        .state::<PanelState>()
        .session
        .lock()
        .unwrap()
        .clone()
        .ok_or("面板已关闭")?;
    if session.revision != revision {
        return Err("面板内容已变化，请重新选择".into());
    }
    close(&app);
    crate::system_context::remember(session.source.clone());
    let result = if let Some(action) = session
        .selection_actions
        .iter()
        .find(|action| action.item.id == id)
    {
        action.execute(&app).await
    } else if let Some(action) = session
        .window_actions
        .iter()
        .find(|action| action.item.id == id)
    {
        action
            .execute(
                session
                    .source
                    .as_ref()
                    .and_then(|source| source.explorer_directory.as_deref())
                    .ok_or("没有可用的来源目录")?,
            )
            .map(|_| ExecuteResult::action("launched"))
    } else if id.starts_with("plugin:") {
        crate::routing::activate(
            &app,
            &id,
            &session.payload.text,
            session.payload.selection,
            "panel",
        )
        .await
        .map_err(|e| e.to_string())
    } else {
        let main = app.get_webview("main").ok_or("主界面不存在")?;
        crate::commands::execute_command(
            app.clone(),
            main,
            app.state::<AppState>(),
            id,
            session.payload.text,
            None,
        )
        .await
    };
    match result {
        Ok(result) => {
            if result.kind == "navigate" {
                crate::windows::show(&app)?;
                app.emit_to("main", "super-panel-navigate", json!({"view":result.view}))
                    .map_err(|e| e.to_string())?;
            }
            Ok(result)
        }
        Err(error) => {
            crate::windows::show(&app)?;
            let _ = app.emit_to("main", "input-error", &error);
            Err(error)
        }
    }
}

#[tauri::command(async)]
pub fn super_panel_action(app: AppHandle, webview: Webview, action: String) -> Result<()> {
    trusted(&webview)?;
    let session = app.state::<PanelState>().session.lock().unwrap().clone();
    close(&app);
    match action.as_str() {
        "close" => (),
        "search" => {
            let session = session.ok_or("面板已关闭")?;
            let input = session.payload.selection;
            let revision = crate::commands::begin_input(&app.state::<AppState>());
            let input_view =
                input.and_then(|input| crate::commands::accept_input(&app, input, revision));
            crate::windows::show(&app)?;
            crate::system_context::remember(session.source);
            app.emit_to(
                "main",
                "super-panel-input",
                json!({"text":session.payload.text,"selection":input_view}),
            )
            .map_err(|e| e.to_string())?;
        }
        "settings" | "manage" => {
            crate::windows::show(&app)?;
            app.emit_to(
                "main",
                "super-panel-navigate",
                json!({"view":"panel-settings"}),
            )
            .map_err(|e| e.to_string())?;
        }
        "block" if cfg!(windows) => {
            let panel_state = app.state::<PanelState>();
            let _mutation = panel_state.mutation.lock().unwrap();
            let source = session
                .and_then(|s| s.source)
                .ok_or("没有可屏蔽的来源应用")?;
            let state = app.state::<AppState>();
            let mut store = state.store.lock().unwrap();
            let mut settings = store.settings.clone();
            if !settings.super_panel.blocked(&source) {
                settings.super_panel.blocked_apps.push(source.app);
            }
            settings.super_panel.validate(&settings.shortcut)?;
            store.save_settings(settings.clone())?;
            drop(store);
            *app.state::<PanelState>().settings.lock().unwrap() = settings.super_panel;
            crate::commands::catalog_changed(&app);
        }
        _ => return Err("未知面板操作".into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_settings_keep_hold_delay_and_validate_updates() {
        let old: PanelSettings = serde_json::from_str(r#"{"trigger":"right-hold"}"#).unwrap();
        assert_eq!(old.hold_delay_ms, 450);
        assert!(!old.master_enabled);
        for delay in [200, 250, 450, 1000] {
            let change: SettingsChange =
                serde_json::from_value(json!({"holdDelayMs": delay})).unwrap();
            let settings = change.apply(old.clone());
            assert_eq!(settings.hold_delay_ms, delay);
            settings.validate("Alt+Space").unwrap();
        }
        for delay in [0, 199, 1001, u64::MAX] {
            let settings = PanelSettings {
                hold_delay_ms: delay,
                ..old.clone()
            };
            assert!(settings.validate("Alt+Space").is_err());
        }
    }
}
