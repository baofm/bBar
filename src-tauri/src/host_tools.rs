use crate::{
    commands::AppState,
    models::{CommandItem, ExecuteResult},
    storage::Result,
};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter, Manager};

static CAPTURING: AtomicBool = AtomicBool::new(false);
struct CaptureGuard;
impl Drop for CaptureGuard {
    fn drop(&mut self) {
        CAPTURING.store(false, Ordering::Release);
    }
}

const TOOLS: &[(&str, &str, &str, &[&str])] = &[
    (
        "screenshot",
        "截图",
        "框选屏幕，复制并交给工具处理",
        &["capture", "screenshot"],
    ),
    (
        "screenshot-pin",
        "截图悬浮",
        "框选屏幕后将图片悬浮在桌面",
        &["截图置顶", "贴图"],
    ),
    (
        "color",
        "取色",
        "点击屏幕，复制十六进制颜色值",
        &["拾色器", "color"],
    ),
    (
        "lock",
        "锁屏",
        "锁定 Windows，保留正在运行的应用",
        &["lock", "锁定电脑"],
    ),
    ("desktop", "显示桌面", "显示或恢复桌面窗口", &["desktop"]),
    ("shutdown", "关机", "确认后关闭电脑", &["shutdown"]),
    (
        "restart",
        "重启电脑",
        "确认后重新启动 Windows",
        &["重启", "restart", "reboot"],
    ),
];

pub fn commands() -> Vec<CommandItem> {
    TOOLS
        .iter()
        .filter(|(id, ..)| {
            cfg!(windows)
                || (cfg!(target_os = "macos")
                    && ["screenshot", "screenshot-pin", "color"].contains(id))
        })
        .map(|(id, title, description, aliases)| CommandItem {
            id: format!("builtin:{id}"),
            title: (*title).into(),
            subtitle: (*description).into(),
            kind: "builtin".into(),
            icon: None,
            keywords: aliases.iter().map(|s| (*s).into()).collect(),
        })
        .collect()
}
pub fn is_tool(id: &str) -> bool {
    TOOLS.iter().any(|(key, ..)| id == format!("builtin:{key}"))
}

pub async fn execute(app: &AppHandle, id: &str) -> Result<ExecuteResult> {
    let action = id.trim_start_matches("builtin:");
    if ["screenshot", "screenshot-pin", "color"].contains(&action) {
        return capture(app, action).await;
    }
    if ["shutdown", "restart"].contains(&action) {
        let parent = app.get_window("main").ok_or("主窗口不存在")?;
        let state = app.state::<AppState>();
        if state
            .dialog_open
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return Err("请先关闭当前对话框".into());
        }
        let _guard = crate::commands::DialogGuard(&state.dialog_open);
        let label = if action == "shutdown" {
            "关闭电脑"
        } else {
            "重启电脑"
        };
        let response = rfd::AsyncMessageDialog::new()
            .set_parent(&parent)
            .set_title(format!("确认{label}"))
            .set_description(format!("将{label}。请先保存其他应用中的工作。"))
            .set_buttons(rfd::MessageButtons::OkCancel)
            .set_level(rfd::MessageLevel::Warning)
            .show()
            .await;
        if response != rfd::MessageDialogResult::Ok {
            return Ok(ExecuteResult::action("cancelled"));
        }
    }
    crate::windows::hide(app)?;
    let action = action.to_string();
    let result = tauri::async_runtime::spawn_blocking(move || system_action(&action))
        .await
        .map_err(|e| e.to_string())?;
    if let Err(error) = result {
        crate::windows::show(app)?;
        return Err(error);
    }
    Ok(ExecuteResult::action("launched"))
}

pub async fn capture(app: &AppHandle, mode: &str) -> Result<ExecuteResult> {
    if CAPTURING.swap(true, Ordering::AcqRel) {
        return Err("已有屏幕选择正在进行".into());
    }
    let _guard = CaptureGuard;
    let visible = app
        .get_window("main")
        .is_some_and(|window| window.is_visible().unwrap_or(false));
    crate::windows::hide(app)?;
    crate::wake::suspend_ball(app)?;
    let result = capture_inner(app, mode).await;
    if let Err(error) = crate::wake::restore_ball(app) {
        crate::host_error!("恢复悬浮球失败：{error}");
    }
    if visible && (result.is_err() || result.as_ref().is_ok_and(|r| r.kind == "cancelled")) {
        crate::windows::show(app)?;
    }
    result
}

async fn capture_inner(app: &AppHandle, mode: &str) -> Result<ExecuteResult> {
    let selection =
        crate::screen_selection::select_host(app, if mode == "color" { "color" } else { "region" })
            .await
            .map_err(|e| e.to_string())?;
    if selection.is_null() {
        return Ok(ExecuteResult::action("cancelled"));
    }
    if mode == "color" {
        // The color was sampled at confirmation, before a moving target can change.
        let color = &selection["color"];
        let value = format!(
            "#{:02X}{:02X}{:02X}",
            color["r"].as_u64().unwrap(),
            color["g"].as_u64().unwrap(),
            color["b"].as_u64().unwrap()
        );
        arboard::Clipboard::new()
            .map_err(|e| e.to_string())?
            .set_text(&value)
            .map_err(|e| e.to_string())?;
        if let Err(error) = crate::notifications::show_host(
            app,
            "取色成功",
            &format!("颜色 {value} 已复制到剪贴板"),
        ) {
            // Copying already succeeded. Disabled or unavailable notifications must
            // not turn it into a failed capture and reopen the search panel.
            crate::host_error!("取色通知发送失败：{error}");
        }
        return Ok(ExecuteResult::action("copied"));
    }
    // Wait for the region overlays to leave the compositor before reading pixels.
    tokio::time::sleep(std::time::Duration::from_millis(80)).await;
    let input = tauri::async_runtime::spawn_blocking(move || {
        let png = crate::desktop_services::capture(&selection).map_err(|e| e.to_string())?;
        let image = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .map_err(|e| e.to_string())?
            .into_rgba8();
        arboard::Clipboard::new()
            .map_err(|e| e.to_string())?
            .set_image(arboard::ImageData {
                width: image.width() as usize,
                height: image.height() as usize,
                bytes: std::borrow::Cow::Borrowed(image.as_raw()),
            })
            .map_err(|e| e.to_string())?;
        crate::plugin_input::Selection::from_image(image).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    if mode == "screenshot-pin" {
        crate::image_preview::open(app, input.image.ok_or("截图没有图片内容")?)?;
    } else {
        let revision = crate::commands::begin_input(&app.state::<AppState>());
        if let Some(summary) = crate::commands::accept_input(app, input, revision) {
            crate::windows::show(app)?;
            app.emit_to("main", "screen-input", summary)
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(ExecuteResult::action("input"))
}

#[cfg(windows)]
fn system_action(action: &str) -> Result<()> {
    use std::os::windows::process::CommandExt;
    match action {
        "lock" => unsafe { windows::Win32::System::Shutdown::LockWorkStation() }
            .map_err(|e| e.to_string()),
        "desktop" => crate::desktop_services::simulate(
            &serde_json::json!({"type":"keys","keys":["WIN","D"]}),
        )
        .map_err(|e| e.to_string()),
        "shutdown" | "restart" => {
            let root = std::env::var_os("SystemRoot").ok_or("无法定位 Windows 目录")?;
            let status = std::process::Command::new(
                std::path::Path::new(&root).join("System32/shutdown.exe"),
            )
            .args([if action == "shutdown" { "/s" } else { "/r" }, "/t", "0"])
            .creation_flags(0x08000000)
            .status()
            .map_err(|e| e.to_string())?;
            if status.success() {
                Ok(())
            } else {
                Err(format!("Windows 未接受请求：{status}"))
            }
        }
        _ => Err("未知系统动作".into()),
    }
}
#[cfg(not(windows))]
fn system_action(_: &str) -> Result<()> {
    Err("当前系统动作仅支持 Windows".into())
}
