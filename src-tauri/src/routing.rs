use crate::{
    commands::AppState,
    instructions::{Preference, Trigger},
    models::*,
    sdk::{Error, Result},
    storage,
};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Mutex};
use tauri::{AppHandle, Emitter, Manager, State, Webview};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

#[derive(Default)]
pub struct Shortcuts {
    registered: Mutex<HashMap<String, String>>,
    mutation: Mutex<()>,
    revision: std::sync::atomic::AtomicU64,
}

pub fn clear_registry(app: &AppHandle) -> storage::Result<()> {
    let state = app.state::<AppState>();
    let _mutation = state.shortcuts.mutation.lock().unwrap();
    state
        .shortcuts
        .revision
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    app.global_shortcut()
        .unregister_all()
        .map_err(|error| error.to_string())?;
    state.shortcuts.registered.lock().unwrap().clear();
    Ok(())
}

pub fn refresh(app: &AppHandle) -> storage::Result<()> {
    let state = app.state::<AppState>();
    let revision = state
        .shortcuts
        .revision
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        + 1;
    let (records, settings) = {
        let store = state.store.lock().unwrap();
        (store.plugins()?, store.settings.clone())
    };
    let mut desired: HashMap<String, String> = records
        .iter()
        .filter(|p| p.runnable())
        .flat_map(|record| {
            record
                .preferences
                .iter()
                .filter(|(id, p)| p.enabled && crate::instructions::resolve(record, id).is_some())
                .filter_map(|(id, p)| p.shortcut.clone().map(|shortcut| (id.clone(), shortcut)))
        })
        .collect();
    for command in crate::host_catalog::catalog(&state, &settings) {
        if let Some(key) = settings
            .command_preferences
            .get(&command.id)
            .and_then(|p| p.shortcut.as_ref())
        {
            desired.insert(command.id, key.clone());
        }
    }
    let _mutation = state.shortcuts.mutation.lock().unwrap();
    if state
        .shortcuts
        .revision
        .load(std::sync::atomic::Ordering::SeqCst)
        != revision
    {
        return Ok(());
    }
    let mut registered = state.shortcuts.registered.lock().unwrap().clone();
    let obsolete: Vec<_> = registered
        .iter()
        .filter(|(id, shortcut)| desired.get(*id) != Some(*shortcut))
        .map(|(id, shortcut)| (id.clone(), shortcut.clone()))
        .collect();
    for (id, shortcut) in obsolete {
        let _ = app.global_shortcut().unregister(shortcut.as_str());
        registered.remove(&id);
        state.shortcuts.registered.lock().unwrap().remove(&id);
    }
    for (id, shortcut) in desired {
        if registered.get(&id) == Some(&shortcut) {
            continue;
        }
        register(app, &id, &shortcut)?;
        state
            .shortcuts
            .registered
            .lock()
            .unwrap()
            .insert(id, shortcut);
    }
    Ok(())
}
fn register(app: &AppHandle, id: &str, shortcut: &str) -> storage::Result<()> {
    let command = id.to_string();
    app.global_shortcut()
        .on_shortcut(shortcut, move |app, _, event| {
            if event.state == ShortcutState::Pressed {
                crate::system_context::capture();
                let app = app.clone();
                let command = command.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(error) = invoke_from_clipboard(&app, &command, "hotkey").await {
                        let _ = app.emit_to("main", "input-error", error.to_string());
                    }
                });
            }
        })
        .map_err(|e| format!("快捷键不可用：{e}"))
}

pub(crate) fn change_binding(
    app: &AppHandle,
    id: &str,
    shortcut: Option<&str>,
) -> storage::Result<()> {
    let state = app.state::<AppState>();
    let _mutation = state.shortcuts.mutation.lock().unwrap();
    state
        .shortcuts
        .revision
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let mut registered = state.shortcuts.registered.lock().unwrap().clone();
    if registered.get(id).map(String::as_str) == shortcut {
        return Ok(());
    }
    if let (Some(previous), Some(next)) = (registered.get(id), shortcut)
        && crate::host_catalog::shortcut_id(previous)? == crate::host_catalog::shortcut_id(next)?
    {
        state
            .shortcuts
            .registered
            .lock()
            .unwrap()
            .insert(id.into(), next.into());
        return Ok(());
    }
    if let Some(next) = shortcut {
        register(app, id, next)?;
    }
    if let Some(previous) = registered.remove(id) {
        let _ = app.global_shortcut().unregister(previous.as_str());
    }
    if let Some(next) = shortcut {
        registered.insert(id.into(), next.into());
    }
    *state.shortcuts.registered.lock().unwrap() = registered;
    Ok(())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Preserve the existing Tauri IPC argument schema.
pub async fn set_instruction_routing(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
    command_id: String,
    shortcut: Option<String>,
    panel: bool,
    order: i64,
    input_mode: String,
) -> storage::Result<Vec<crate::instructions::InstructionView>> {
    crate::commands::host(&webview)?;
    if !["clipboard", "selection", "none"].contains(&input_mode.as_str()) {
        return Err("inputMode 应为 clipboard/selection/none".into());
    }
    let _mutation = state.plugin_mutation.lock().unwrap();
    let panel_state = app.state::<crate::super_panel::PanelState>();
    let _panel_mutation = panel_state.mutation.lock().unwrap();
    let store = state.store.lock().unwrap();
    let records = store.plugins()?;
    let record = records
        .iter()
        .find(|r| r.manifest.id == id)
        .ok_or("插件不存在")?;
    if !record.features().any(|feature| {
        crate::instructions::declarations(feature)
            .iter()
            .any(|item| crate::instructions::command_id(record, feature, item) == command_id)
    }) {
        return Err("指令不存在".into());
    }
    let current = record
        .preferences
        .get(&command_id)
        .cloned()
        .unwrap_or_default();
    let next = Preference {
        shortcut: shortcut.filter(|s| !s.trim().is_empty()),
        panel: false,
        order,
        input_mode,
        ..current.clone()
    };
    if let Some(shortcut) = &next.shortcut {
        crate::host_catalog::check_shortcut(&store.settings, &records, &command_id, shortcut)?;
    }
    let available = record.runnable();
    let mut settings = store.settings.clone();
    drop(store);
    change_binding(
        &app,
        &command_id,
        (available && next.enabled)
            .then_some(next.shortcut.as_deref())
            .flatten(),
    )?;
    if panel && !settings.super_panel.pins.contains(&command_id) {
        settings.super_panel.pins.push(command_id.clone());
    } else if !panel {
        settings.super_panel.pins.retain(|id| id != &command_id);
    }
    let mut store = state.store.lock().unwrap();
    let saved = (|| {
        settings.super_panel.validate(&settings.shortcut)?;
        let tx = store
            .db
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        store.set_instruction_preferences(&id, &command_id, &next)?;
        tx.execute(
            "INSERT OR REPLACE INTO settings(id,value) VALUES(1,?1)",
            [serde_json::to_string(&settings).map_err(|e| e.to_string())?],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    })();
    if let Err(error) = saved {
        drop(store);
        let _ = change_binding(
            &app,
            &command_id,
            (available && current.enabled)
                .then_some(current.shortcut.as_deref())
                .flatten(),
        );
        return Err(error);
    }
    store.settings = settings.clone();
    let mut record = record.clone();
    record.preferences.insert(command_id, next);
    let views = crate::instructions::views(&record, &store.pins()?, &settings.super_panel.pins);
    drop(store);
    *panel_state.settings.lock().unwrap() = settings.super_panel;
    crate::commands::catalog_changed(&app);
    crate::super_panel::changed(&app);
    Ok(views)
}

pub async fn activate(
    app: &AppHandle,
    command: &str,
    text: &str,
    input: Option<crate::plugin_input::Selection>,
    from: &str,
) -> Result<ExecuteResult> {
    let state = app.state::<AppState>();
    let _mutation = state.plugin_mutation.lock().unwrap();
    let records = state.store.lock().unwrap().plugins()?;
    let (record, feature, instruction) = records
        .iter()
        .filter(|p| p.runnable())
        .find_map(|r| crate::instructions::resolve(r, command).map(|(f, i)| (r, f, i)))
        .ok_or_else(|| Error::new("NOT_FOUND", "指令未安装或已停用"))?;
    let input = if matches!(
        instruction.trigger,
        Trigger::Command | Trigger::Text { .. } | Trigger::Regex { .. } | Trigger::Window { .. }
    ) {
        None
    } else {
        input
    };
    crate::instructions::validate_invocation(&instruction, text, input.as_ref())
        .map_err(Error::invalid)?;
    let session = if feature.background && record.manifest.schema_version == 2 {
        crate::windows::open_background_instruction(
            app,
            record,
            feature,
            &instruction,
            text,
            input,
            from,
        )?
    } else {
        let auto_detach = state
            .store
            .lock()
            .unwrap()
            .plugin_runtime_settings(&record.manifest.id)?
            .auto_detach;
        if !auto_detach {
            let source = crate::system_context::current();
            crate::windows::show(app)?;
            // Showing the launcher captures the foreground again. Panel actions
            // must retain the original window and directory snapshot instead.
            if from == "panel" {
                crate::system_context::remember(source);
            }
        }
        crate::windows::open_instruction(app, record, feature, &instruction, text, input, from)?
    };
    state.store.lock().unwrap().record_use(command)?;
    let mut result = ExecuteResult::action(if feature.background {
        "launched"
    } else {
        "plugin"
    });
    if !feature.background {
        result.plugin = Some(session);
        let _ = app.emit_to("main", "plugin-activated", &result);
    }
    Ok(result)
}

pub async fn invoke_from_clipboard(
    app: &AppHandle,
    command: &str,
    from: &str,
) -> Result<ExecuteResult> {
    if !command.starts_with("plugin:") {
        return crate::host_catalog::invoke_host(app, command)
            .await
            .map_err(Error::from);
    }
    let preference = {
        let state = app.state::<AppState>();
        let records = state.store.lock().unwrap().plugins()?;
        records
            .iter()
            .find_map(|r| r.preferences.get(command))
            .cloned()
            .unwrap_or_default()
    };
    if preference.input_mode == "none" {
        return activate(app, command, "", None, from).await;
    }
    let (text, input) = if preference.input_mode == "selection" {
        (capture_selection(app).await?, None)
    } else {
        tauri::async_runtime::spawn_blocking(|| {
            let input = crate::plugin_input::Selection::clipboard()?;
            let text = arboard::Clipboard::new()
                .ok()
                .and_then(|mut c| c.get_text().ok())
                .unwrap_or_default();
            Ok::<_, Error>((text, input))
        })
        .await
        .map_err(|e| Error::new("INTERNAL_ERROR", e.to_string()))??
    };
    activate(app, command, &text, input, from).await
}

async fn capture_selection(app: &AppHandle) -> Result<String> {
    #[cfg(windows)]
    {
        use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
        let target = crate::system_context::current()
            .ok_or_else(|| Error::new("NOT_FOUND", "原窗口已关闭"))?;
        crate::windows::hide(app)?;
        crate::desktop_services::restore(&target)?;
        let original = snapshot_clipboard()?;
        let before = unsafe { GetClipboardSequenceNumber() };
        crate::desktop_services::simulate(&json!({"type":"keys","keys":["CTRL","C"]}))?;
        let mut sequence = before;
        for _ in 0..20 {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            sequence = unsafe { GetClipboardSequenceNumber() };
            if sequence != before {
                break;
            }
        }
        if sequence == before {
            return Err(Error::new("NOT_FOUND", "目标应用没有提供选中内容"));
        }
        let _clipboard = clipboard_win::Clipboard::new_attempts(10)
            .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
        if unsafe { GetClipboardSequenceNumber() } != sequence {
            return Err(Error::new("STATE_CONFLICT", "剪贴板已变化，保留新内容"));
        }
        let mut bytes = vec![];
        let text = clipboard_win::raw::get_string(&mut bytes)
            .map_err(|_| Error::new("NOT_FOUND", "选中内容不是文本"));
        clipboard_win::raw::empty().map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
        for (format, data) in original {
            clipboard_win::raw::set_without_clear(format, &data)
                .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
        }
        text?;
        String::from_utf8(bytes).map_err(|_| Error::invalid("选中内容编码无效"))
    }
    #[cfg(target_os = "macos")]
    {
        let _ = app;
        crate::platform::accessibility::require()?;
        let target = crate::system_context::current()
            .ok_or_else(|| Error::new("NOT_FOUND", "原窗口已关闭或未提供辅助功能上下文"))?;
        tauri::async_runtime::spawn_blocking(move || {
            crate::platform::accessibility::selected_text(&target)
        })
        .await
        .map_err(|e| Error::new("IO_ERROR", e.to_string()))?
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        Err(Error::new("UNSUPPORTED", "仅Windows支持"))
    }
}

#[cfg(windows)]
pub(crate) fn snapshot_clipboard() -> Result<Vec<(u32, Vec<u8>)>> {
    let _clipboard = clipboard_win::Clipboard::new_attempts(10)
        .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
    let mut values = vec![];
    let mut total = 0;
    for format in clipboard_win::raw::EnumFormats::new() {
        if [2, 3, 9, 14].contains(&format) {
            if format == 2
                && (clipboard_win::raw::is_format_avail(8)
                    || clipboard_win::raw::is_format_avail(17))
            {
                continue;
            }
            return Err(Error::new(
                "UNSUPPORTED",
                "当前剪贴板格式无法完整保留，请改用现有剪贴板模式",
            ));
        }
        if (0x200..0x400).contains(&format) {
            return Err(Error::new(
                "UNSUPPORTED",
                "当前剪贴板为应用专用格式，请改用现有剪贴板模式",
            ));
        }
        let size = clipboard_win::raw::size(format)
            .map(|size| size.get())
            .unwrap_or(0);
        total += size;
        if total > 64 * 1024 * 1024 {
            return Err(Error::limit("原剪贴板过大，请改用现有剪贴板模式"));
        }
        let mut bytes = vec![];
        clipboard_win::raw::get_vec(format, &mut bytes)
            .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
        values.push((format, bytes));
    }
    Ok(values)
}

#[tauri::command]
pub async fn execute_panel_command(
    app: AppHandle,
    webview: Webview,
    id: String,
) -> storage::Result<ExecuteResult> {
    crate::commands::host(&webview)?;
    invoke_from_clipboard(&app, &id, "panel")
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_panel_commands(
    webview: Webview,
    state: State<'_, AppState>,
) -> storage::Result<Vec<Value>> {
    crate::commands::host(&webview)?;
    let store = state.store.lock().unwrap();
    let records = store.plugins()?;
    let pins = &store.settings.super_panel.pins;
    let input = crate::plugin_input::Selection::clipboard().map_err(|e| e.to_string())?;
    let text = arboard::Clipboard::new()
        .ok()
        .and_then(|mut c| c.get_text().ok())
        .unwrap_or_default();
    let mut commands = vec![];
    for record in records.iter().filter(|r| r.runnable()) {
        for feature in record.features() {
            for item in crate::instructions::declarations(feature) {
                let preference = crate::instructions::preference(record, feature, &item);
                let command = crate::instructions::command(record, feature, &item);
                let matches = matches!(item.trigger, Trigger::Command)
                    || crate::instructions::validate_invocation(&item, &text, input.as_ref())
                        .is_ok();
                if preference.enabled && matches && pins.contains(&command.id) {
                    commands.push((preference.order, json!(command)));
                }
            }
        }
    }
    commands.sort_by_key(|item| item.0);
    Ok(commands.into_iter().map(|item| item.1).collect())
}
