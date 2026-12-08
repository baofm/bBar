use crate::{
    models::ActivePlugin,
    sdk::{Error, Result},
};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Mutex, time::Duration};
use tauri::{AppHandle, Manager, State, Webview, WebviewUrl, WebviewWindowBuilder};
use tokio::sync::oneshot;

#[derive(Clone)]
struct Screen {
    label: String,
    position: tauri::PhysicalPosition<i32>,
    size: tauri::PhysicalSize<u32>,
    scale: f64,
    #[cfg(target_os = "macos")]
    snapshot: Option<std::sync::Arc<image::RgbaImage>>,
}

struct Pending {
    sender: oneshot::Sender<Value>,
    windows: Vec<Screen>,
    mode: String,
}
#[derive(Default)]
pub struct Selection {
    pending: Mutex<HashMap<String, Pending>>,
}

pub async fn select(
    app: &AppHandle,
    token: &str,
    active: &ActivePlugin,
    mode: &str,
) -> Result<Value> {
    if !active.permissions.iter().any(|p| p == "screen:capture") {
        return Err(Error::denied());
    }
    select_window(
        app,
        crate::windows::sessions::window_for(app, token)?,
        mode,
        &active.cancellation,
    )
    .await
}

pub async fn select_host(app: &AppHandle, mode: &str) -> Result<Value> {
    let window = app.get_window("main").ok_or_else(Error::closed)?;
    select_window(
        app,
        window,
        mode,
        &tokio_util::sync::CancellationToken::new(),
    )
    .await
}

async fn select_window(
    app: &AppHandle,
    window: tauri::Window,
    mode: &str,
    cancellation: &tokio_util::sync::CancellationToken,
) -> Result<Value> {
    let state = app.state::<Selection>();
    let monitors = window
        .available_monitors()
        .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
    #[cfg(target_os = "macos")]
    let snapshots = {
        if !crate::platform::screen::allowed() {
            return Err(Error::new(
                "PERMISSION_DENIED",
                "请在系统设置 → 隐私与安全性 → 屏幕与系统音频录制中允许 bBar，然后重新打开应用",
            ));
        }
        let mut snapshots = Vec::new();
        let mut pixels = 0u64;
        for monitor in &monitors {
            if mode == "color" {
                pixels += u64::from(monitor.size().width) * u64::from(monitor.size().height);
                if pixels > 32 * 1024 * 1024 {
                    return Err(Error::limit("取色显示器总像素超过3200万"));
                }
                snapshots.push(Some(std::sync::Arc::new(crate::platform::screen::capture_rgba(&json!({"x":monitor.position().x,"y":monitor.position().y,"width":monitor.size().width,"height":monitor.size().height}))?)));
            } else {
                snapshots.push(None);
            }
        }
        snapshots
    };
    let id = uuid::Uuid::new_v4().simple().to_string();
    let (sender, receiver) = oneshot::channel();
    {
        let mut pending = state.pending.lock().unwrap();
        if !pending.is_empty() {
            return Err(Error::new("BUSY", "已有屏幕选择正在进行"));
        }
        pending.insert(
            id.clone(),
            Pending {
                sender,
                windows: vec![],
                mode: mode.into(),
            },
        );
    }
    let build = (|| {
        for (index, monitor) in monitors.iter().enumerate() {
            let label = format!("screen-{id}-{index}");
            let window = WebviewWindowBuilder::new(
                app,
                &label,
                WebviewUrl::App(
                    format!("index.html?window=screen&request={id}&mode={mode}").into(),
                ),
            )
            .title("bBar 屏幕选择")
            .transparent(true)
            // Native erase events must clear the backing surface as well as the WebView.
            .background_color(tauri::window::Color(0, 0, 0, 0))
            .decorations(false)
            .shadow(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .resizable(false)
            .visible(false)
            .build()
            .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
            state
                .pending
                .lock()
                .unwrap()
                .get_mut(&id)
                .ok_or_else(Error::closed)?
                .windows
                .push(Screen {
                    label,
                    position: *monitor.position(),
                    size: *monitor.size(),
                    scale: monitor.scale_factor(),
                    #[cfg(target_os = "macos")]
                    snapshot: snapshots[index].clone(),
                });
            #[cfg(windows)]
            {
                use windows::Win32::{
                    Foundation::HWND,
                    Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute},
                    UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE},
                };
                if mode == "color" {
                    // Keep the magnifier out of live desktop reads, including rapid movement
                    // over its previous position. Hiding it between samples would flicker.
                    unsafe {
                        SetWindowDisplayAffinity(
                            HWND(
                                window
                                    .hwnd()
                                    .map_err(|e| Error::new("IO_ERROR", e.to_string()))?
                                    .0 as *mut _,
                            ),
                            WDA_EXCLUDEFROMCAPTURE,
                        )
                    }
                    .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
                }
                let disabled: i32 = 1;
                // A closing overlay must not fade into the pixels captured immediately after it.
                unsafe {
                    DwmSetWindowAttribute(
                        HWND(
                            window
                                .hwnd()
                                .map_err(|e| Error::new("IO_ERROR", e.to_string()))?
                                .0 as *mut _,
                        ),
                        DWMWA_TRANSITIONS_FORCEDISABLED,
                        std::ptr::from_ref(&disabled).cast(),
                        std::mem::size_of_val(&disabled) as u32,
                    )
                }
                .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
            }
            window
                .set_position(*monitor.position())
                .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
            window
                .set_size(*monitor.size())
                .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
            window
                .show()
                .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
            if index == 0 {
                let _ = window.set_focus();
            }
        }
        Ok::<_, Error>(())
    })();
    if let Err(error) = build {
        cleanup(app, &id);
        return Err(error);
    }
    let result = tokio::select! {_=cancellation.cancelled()=>Err(Error::closed()),result=tokio::time::timeout(Duration::from_secs(60),receiver)=>match result{Ok(Ok(value))=>Ok(value),Ok(Err(_))=>Err(Error::cancelled()),Err(_)=>Err(Error::new("TIMEOUT","屏幕选择超时"))}};
    cleanup(app, &id);
    result
}
fn cleanup(app: &AppHandle, id: &str) {
    if let Some(pending) = app.state::<Selection>().pending.lock().unwrap().remove(id) {
        for screen in pending.windows {
            if let Some(window) = app.get_webview_window(&screen.label) {
                let _ = window.hide();
                let _ = window.destroy();
            }
        }
    }
}
#[tauri::command]
pub fn finish_screen_selection(
    app: AppHandle,
    webview: Webview,
    state: State<'_, Selection>,
    id: String,
    rectangle: Option<[f64; 4]>,
) -> std::result::Result<(), String> {
    let mut pending = state.pending.lock().unwrap();
    let item = pending
        .get(&id)
        .filter(|item| {
            item.windows
                .iter()
                .any(|screen| screen.label == webview.label())
        })
        .ok_or("屏幕选择已失效或来源无效")?;
    let mode = item.mode.clone();
    let value = if let Some(rect) = rectangle {
        let window = app.get_window(webview.label()).ok_or("选择窗口已关闭")?;
        let scale = window.scale_factor().map_err(|e| e.to_string())?;
        let position = window.outer_position().map_err(|e| e.to_string())?;
        if rect.iter().any(|v| !v.is_finite() || *v < 0.0) {
            return Err("选择区域无效".into());
        }
        let bounds = window.inner_size().map_err(|e| e.to_string())?;
        if (rect[0] + rect[2]) * scale > bounds.width as f64 + 1.0
            || (rect[1] + rect[3]) * scale > bounds.height as f64 + 1.0
        {
            return Err("选择区域超出屏幕".into());
        }
        let mut value = json!({"mode":mode,"x":position.x+(rect[0]*scale).round() as i32,"y":position.y+(rect[1]*scale).round() as i32,"width":(rect[2]*scale).round() as u32,"height":(rect[3]*scale).round() as u32});
        if mode == "color" {
            // Clamp rounding at the final physical pixel, especially at fractional DPI.
            value["x"] =
                json!(position.x + ((rect[0] * scale).round() as i32).min(bounds.width as i32 - 1));
            value["y"] = json!(
                position.y + ((rect[1] * scale).round() as i32).min(bounds.height as i32 - 1)
            );
            #[cfg(not(target_os = "macos"))]
            {
                value["color"] =
                    crate::desktop_services::color(&value).map_err(|e| e.to_string())?;
            }
            #[cfg(target_os = "macos")]
            {
                let screen = item
                    .windows
                    .iter()
                    .find(|screen| screen.label == webview.label())
                    .ok_or("显示器已变化")?;
                let image = screen.snapshot.as_ref().ok_or("屏幕快照已失效")?;
                let x = ((rect[0] * scale).round() as u32).min(image.width() - 1);
                let y = ((rect[1] * scale).round() as u32).min(image.height() - 1);
                let pixel = image.get_pixel(x, y);
                value["color"] = json!({"r":pixel[0],"g":pixel[1],"b":pixel[2]});
            }
        }
        value
    } else {
        Value::Null
    };
    let item = pending.remove(&id).ok_or("选择已失效")?;
    for screen in item.windows {
        if let Some(window) = app.get_webview_window(&screen.label) {
            let _ = window.hide();
            let _ = window.destroy();
        }
    }
    let _ = item.sender.send(value);
    Ok(())
}

/// Only an active color overlay can read its own monitor. The cursor and pixels
/// use physical coordinates; the preview position returned to Vue uses DIP.
#[tauri::command]
pub async fn preview_screen_color(
    app: AppHandle,
    webview: Webview,
    id: String,
) -> std::result::Result<Value, String> {
    let screen = {
        let state = app.state::<Selection>();
        let pending = state.pending.lock().unwrap();
        pending
            .get(&id)
            .filter(|item| item.mode == "color")
            .and_then(|item| {
                item.windows
                    .iter()
                    .find(|screen| screen.label == webview.label())
            })
            .cloned()
            .ok_or("取色已结束或来源无效")?
    };
    // GDI capture must not block WebView pointer events. Monitor geometry is
    // fixed when the overlay opens, so sampling needs no UI-thread round trips.
    tauri::async_runtime::spawn_blocking(move || preview_color(&screen))
        .await
        .map_err(|e| e.to_string())?
}

fn preview_color(screen: &Screen) -> std::result::Result<Value, String> {
    #[cfg(windows)]
    {
        use windows::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};
        let origin = screen.position;
        let bounds = screen.size;
        let scale = screen.scale;
        let mut cursor = POINT::default();
        unsafe { GetCursorPos(&mut cursor) }.map_err(|e| e.to_string())?;
        let x = cursor.x - origin.x;
        let y = cursor.y - origin.y;
        if x < 0 || y < 0 || x >= bounds.width as i32 || y >= bounds.height as i32 {
            return Ok(Value::Null);
        }
        let left = (x - 4).max(0);
        let top = (y - 4).max(0);
        let right = (x + 5).min(bounds.width as i32);
        let bottom = (y + 5).min(bounds.height as i32);
        let image = crate::desktop_services::capture_rgba(&json!({
            "x": origin.x + left, "y": origin.y + top,
            "width": right - left, "height": bottom - top,
        }))
        .map_err(|e| e.to_string())?;
        let mut pixels = Vec::with_capacity(81);
        // Repeat the edge pixel outside the monitor, rather than sampling a
        // neighbouring display or the black gaps of an irregular desktop.
        for row in -4..=4 {
            for col in -4..=4 {
                let pixel = image.get_pixel(
                    ((x + col).clamp(left, right - 1) - left) as u32,
                    ((y + row).clamp(top, bottom - 1) - top) as u32,
                );
                pixels.push([pixel[0], pixel[1], pixel[2]]);
            }
        }
        Ok(json!({"x": x as f64 / scale, "y": y as f64 / scale, "pixels": pixels}))
    }
    #[cfg(target_os = "macos")]
    {
        let cursor = crate::platform::screen::cursor().map_err(|e| e.to_string())?;
        let x = cursor["x"].as_i64().ok_or("指针坐标无效")? as i32 - screen.position.x;
        let y = cursor["y"].as_i64().ok_or("指针坐标无效")? as i32 - screen.position.y;
        if x < 0 || y < 0 || x >= screen.size.width as i32 || y >= screen.size.height as i32 {
            return Ok(Value::Null);
        }
        let image = screen.snapshot.as_ref().ok_or("屏幕快照已失效")?;
        let mut pixels = Vec::with_capacity(81);
        for row in -4..=4 {
            for col in -4..=4 {
                let pixel = image.get_pixel(
                    (x + col).clamp(0, image.width() as i32 - 1) as u32,
                    (y + row).clamp(0, image.height() as i32 - 1) as u32,
                );
                pixels.push([pixel[0], pixel[1], pixel[2]]);
            }
        }
        Ok(json!({"x":x as f64/screen.scale,"y":y as f64/screen.scale,"pixels":pixels}))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = screen;
        Err("当前平台不支持实时取色".into())
    }
}
