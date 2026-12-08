use crate::{plugin_input::CapturedImage, storage::Result, windows};
use serde::Serialize;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, PhysicalPosition, State, Webview,
    WebviewUrl, WebviewWindowBuilder, Window,
    menu::{ContextMenu, Menu, MenuItem, PredefinedMenuItem},
};

#[derive(Default)]
pub struct PreviewState(Mutex<HashMap<String, Preview>>);

struct Preview {
    image: Arc<CapturedImage>,
    menu: Option<Menu<tauri::Wry>>,
}

#[derive(Serialize)]
pub struct ImageSize {
    width: u32,
    height: u32,
}

fn dimensions(image: &CapturedImage) -> ImageSize {
    ImageSize {
        width: image.summary.width,
        height: image.summary.height,
    }
}

fn current(webview: &Webview, state: &PreviewState) -> Result<Arc<CapturedImage>> {
    state
        .0
        .lock()
        .unwrap()
        .get(webview.label())
        .map(|preview| preview.image.clone())
        .ok_or_else(|| "图片预览已关闭".into())
}

fn fit_size(image: &CapturedImage, available: LogicalSize<f64>) -> LogicalSize<f64> {
    let width = f64::from(image.summary.width);
    let height = f64::from(image.summary.height);
    let scale = (available.width * 0.9 / width)
        .min(available.height * 0.9 / height)
        .min(1.0);
    LogicalSize::new((width * scale).max(32.0), (height * scale).max(32.0))
}

pub fn open(app: &AppHandle, image: Arc<CapturedImage>) -> Result<()> {
    let label = format!("image-preview-{}", uuid::Uuid::new_v4().simple());
    let main = app.get_window("main").ok_or("主窗口不存在")?;
    let monitor = main
        .current_monitor()
        .map_err(|error| error.to_string())?
        .ok_or("显示器不存在")?;
    let area = monitor.work_area();
    let scale = monitor.scale_factor();
    let size = fit_size(&image, area.size.to_logical(scale));
    app.state::<PreviewState>()
        .0
        .lock()
        .unwrap()
        .insert(label.clone(), Preview { image, menu: None });
    let result = WebviewWindowBuilder::new(
        app,
        &label,
        WebviewUrl::App("index.html?window=image".into()),
    )
    .title("图片悬浮预览 · bBar")
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .resizable(true)
    .inner_size(size.width, size.height)
    .min_inner_size(32.0, 32.0)
    .visible(false)
    .disable_drag_drop_handler()
    .on_menu_event(|window, event| {
        if let Some(action) = event
            .id()
            .as_ref()
            .strip_prefix(&format!("{}:", window.label()))
        {
            let _ = window
                .app_handle()
                .emit_to(window.label(), "image-preview-menu", action);
        }
    })
    .build();
    let window = match result {
        Ok(window) => window,
        Err(error) => {
            app.state::<PreviewState>().0.lock().unwrap().remove(&label);
            return Err(format!("无法打开图片预览：{error}"));
        }
    };
    let display = (|| -> Result<()> {
        window
            .set_position(PhysicalPosition::new(
                area.position.x + ((f64::from(area.size.width) - size.width * scale) / 2.0) as i32,
                area.position.y
                    + ((f64::from(area.size.height) - size.height * scale) / 2.0) as i32,
            ))
            .map_err(|error| error.to_string())?;
        window.show().map_err(|error| error.to_string())?;
        window.set_focus().map_err(|error| error.to_string())?;
        Ok(())
    })();
    if display.is_err() {
        let _ = window.destroy();
        app.state::<PreviewState>().0.lock().unwrap().remove(&label);
    }
    display
}

pub async fn save(
    app: &AppHandle,
    owner: &Window,
    image: Arc<CapturedImage>,
) -> Result<Option<String>> {
    let _hold = windows::sessions::hold(app, owner.label(), "dialog");
    let file = rfd::AsyncFileDialog::new()
        .set_parent(owner)
        .set_title("保存为图片文件")
        .set_file_name("图片.png")
        .add_filter("PNG 图片", &["png"])
        .save_file()
        .await;
    let Some(file) = file else {
        return Ok(None);
    };
    file.write(&image.png)
        .await
        .map_err(|error| format!("无法保存图片：{error}"))?;
    Ok(Some(file.path().to_string_lossy().into_owned()))
}

#[tauri::command]
pub fn get_image_preview(webview: Webview, state: State<'_, PreviewState>) -> Result<ImageSize> {
    Ok(dimensions(current(&webview, &state)?.as_ref()))
}

#[tauri::command]
pub fn read_image_preview(
    webview: Webview,
    state: State<'_, PreviewState>,
) -> Result<tauri::ipc::Response> {
    Ok(tauri::ipc::Response::new(
        current(&webview, &state)?.png.as_ref().clone(),
    ))
}

#[tauri::command]
pub async fn show_image_preview_menu(
    app: AppHandle,
    webview: Webview,
    x: Option<f64>,
    y: Option<f64>,
) -> Result<()> {
    current(&webview, &app.state::<PreviewState>())?;
    let position = match (x, y) {
        (Some(x), Some(y)) if x.is_finite() && y.is_finite() => Some(LogicalPosition::new(x, y)),
        (None, None) => None,
        _ => return Err("菜单位置无效".into()),
    };
    let state = app.state::<PreviewState>();
    let existing = state
        .0
        .lock()
        .unwrap()
        .get(webview.label())
        .and_then(|preview| preview.menu.clone());
    let menu = if let Some(menu) = existing {
        menu
    } else {
        let menu = Menu::new(&app).map_err(|error| error.to_string())?;
        for (index, (id, text)) in [
            ("rotate-left", "向左旋转"),
            ("rotate-right", "向右旋转"),
            ("copy", "复制图像"),
            ("show-main", "呼出 bBar"),
            ("close", "关闭"),
        ]
        .into_iter()
        .enumerate()
        {
            if index >= 2 {
                menu.append(
                    &PredefinedMenuItem::separator(&app).map_err(|error| error.to_string())?,
                )
                .map_err(|error| error.to_string())?;
            }
            let item = MenuItem::with_id(
                &app,
                format!("{}:{id}", webview.label()),
                text,
                true,
                if id == "close" { Some("Esc") } else { None },
            )
            .map_err(|error| error.to_string())?;
            menu.append(&item).map_err(|error| error.to_string())?;
        }
        state
            .0
            .lock()
            .unwrap()
            .get_mut(webview.label())
            .ok_or("图片预览已关闭")?
            .menu = Some(menu.clone());
        menu
    };
    if let Some(position) = position {
        menu.popup_at(webview.window(), position)
            .map_err(|error| error.to_string())
    } else {
        menu.popup(webview.window())
            .map_err(|error| error.to_string())
    }
}

#[tauri::command]
pub async fn preview_image_action(
    app: AppHandle,
    webview: Webview,
    state: State<'_, PreviewState>,
    action: String,
) -> Result<ImageSize> {
    let image = current(&webview, &state)?;
    match action.as_str() {
        "close" => webview
            .window()
            .close()
            .map_err(|error| error.to_string())?,
        "drag" => webview
            .window()
            .start_dragging()
            .map_err(|error| error.to_string())?,
        "show-main" => windows::show(&app)?,
        "copy" => {
            let image = image.clone();
            tauri::async_runtime::spawn_blocking(move || {
                let image = image.rgba().map_err(|error| error.message)?;
                arboard::Clipboard::new()
                    .and_then(|mut clipboard| {
                        clipboard.set_image(arboard::ImageData {
                            width: image.width() as usize,
                            height: image.height() as usize,
                            bytes: std::borrow::Cow::Owned(image.into_raw()),
                        })
                    })
                    .map_err(|error| format!("无法复制图片：{error}"))
            })
            .await
            .map_err(|error| error.to_string())??;
        }
        "rotate-left" | "rotate-right" => {
            let left = action == "rotate-left";
            let rotated = tauri::async_runtime::spawn_blocking(move || {
                let rgba = image.rgba()?;
                CapturedImage::from_rgba(if left {
                    image::imageops::rotate270(&rgba)
                } else {
                    image::imageops::rotate90(&rgba)
                })
            })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.message)?;
            let size = dimensions(&rotated);
            let window = webview.window();
            let monitor = window
                .current_monitor()
                .map_err(|error| error.to_string())?
                .ok_or("显示器不存在")?;
            let area = monitor.work_area();
            let scale = monitor.scale_factor();
            let next = fit_size(&rotated, area.size.to_logical(scale));
            let position = window.outer_position().map_err(|error| error.to_string())?;
            let old = window.outer_size().map_err(|error| error.to_string())?;
            let physical = next.to_physical::<u32>(scale);
            let x = (position.x + (old.width as i32 - physical.width as i32) / 2).clamp(
                area.position.x,
                area.position.x + (area.size.width as i32 - physical.width as i32).max(0),
            );
            let y = (position.y + (old.height as i32 - physical.height as i32) / 2).clamp(
                area.position.y,
                area.position.y + (area.size.height as i32 - physical.height as i32).max(0),
            );
            let mut previews = state.0.lock().unwrap();
            let current = previews.get_mut(webview.label()).ok_or("图片预览已关闭")?;
            current.image = Arc::new(rotated);
            drop(previews);
            window.set_size(next).map_err(|error| error.to_string())?;
            window
                .set_position(PhysicalPosition::new(x, y))
                .map_err(|error| error.to_string())?;
            return Ok(size);
        }
        _ => return Err("不支持的图片操作".into()),
    }
    Ok(dimensions(&image))
}

pub fn on_window_event(window: &Window, event: &tauri::WindowEvent) -> bool {
    if !window.label().starts_with("image-preview-") {
        return false;
    }
    if matches!(event, tauri::WindowEvent::Destroyed) {
        window
            .app_handle()
            .state::<PreviewState>()
            .0
            .lock()
            .unwrap()
            .remove(window.label());
    }
    true
}
