use crate::{
    models::ActivePlugin,
    sdk::{Error, Result},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

fn permission(active: &ActivePlugin, permission: &str) -> Result<()> {
    if active.permissions.iter().any(|p| p == permission) {
        Ok(())
    } else {
        Err(Error::denied())
    }
}
fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    value
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::invalid(format!("缺少 {name}")))
}

pub fn request(
    app: &AppHandle,
    token: &str,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
) -> Result<Value> {
    match method {
        "desktop.environment" => Ok(
            json!({"os":std::env::consts::OS,"arch":std::env::consts::ARCH,"version":env!("CARGO_PKG_VERSION"),"locale":crate::desktop_context::locale()}),
        ),
        "desktop.window" => {
            permission(active, "system:context")?;
            Ok(json!(crate::system_context::current()))
        }
        "desktop.openUrl" => {
            permission(active, "system:open")?;
            let url = field(&payload, "url")?;
            crate::desktop_context::open_url(url)?;
            Ok(Value::Null)
        }
        "desktop.beep" => {
            permission(active, "system:notify")?;
            crate::desktop_context::beep()?;
            Ok(Value::Null)
        }
        "desktop.directory" => {
            permission(active, "system:context")?;
            let path = match field(&payload, "name")? {
                "home" => app.path().home_dir(),
                "desktop" => app.path().desktop_dir(),
                "documents" => app.path().document_dir(),
                "downloads" => app.path().download_dir(),
                "pictures" => app.path().picture_dir(),
                "temp" => app.path().temp_dir(),
                _ => return Err(Error::invalid("未知系统目录")),
            }
            .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
            Ok(json!(path.to_string_lossy()))
        }
        "desktop.monitors" => {
            permission(active, "screen:capture")?;
            let window = crate::windows::sessions::window_for(app, token)?;
            let monitors = window
                .available_monitors()
                .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
            Ok(json!(monitors.iter().map(|m|json!({"name":m.name(),"x":m.position().x,"y":m.position().y,"width":m.size().width,"height":m.size().height,"scaleFactor":m.scale_factor()})).collect::<Vec<_>>()))
        }
        "desktop.cursor" => {
            permission(active, "screen:capture")?;
            cursor()
        }
        "desktop.capture" => {
            permission(active, "screen:capture")?;
            let png = capture(&payload)?;
            Ok(json!({"data":STANDARD.encode(png),"mime":"image/png"}))
        }
        "desktop.color" => {
            permission(active, "screen:capture")?;
            color(&payload)
        }
        "desktop.input" => {
            permission(active, "input:simulate")?;
            simulate(&payload)?;
            Ok(json!({"sent":true,"targetAccepted":null}))
        }
        "desktop.paste" => {
            permission(active, "input:simulate")?;
            permission(active, "clipboard:write")?;
            #[cfg(target_os = "macos")]
            crate::platform::accessibility::require()?;
            let target = crate::system_context::current()
                .ok_or_else(|| Error::new("NOT_FOUND", "原活动窗口已关闭"))?;
            let text = field(&payload, "text")?;
            arboard::Clipboard::new()
                .map_err(|e| Error::new("IO_ERROR", e.to_string()))?
                .set_text(text)
                .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
            crate::windows::sessions::hide(app, token)?;
            restore(&target)?;
            simulate(
                &json!({"type":"keys","keys":[if cfg!(target_os = "macos") { "CMD" } else { "CTRL" },"V"]}),
            )?;
            Ok(json!({"sent":true,"targetAccepted":null}))
        }
        "desktop.copyFiles" => {
            permission(active, "clipboard:write")?;
            let ids: Vec<String> =
                serde_json::from_value(payload.get("ids").cloned().unwrap_or(Value::Null))
                    .map_err(|e| Error::invalid(e.to_string()))?;
            if ids.is_empty() || ids.len() > 64 {
                return Err(Error::invalid("应提供 1～64 个文件句柄"));
            }
            let paths = ids
                .iter()
                .map(|id| active.files.path(id))
                .collect::<Result<Vec<_>>>()?;
            arboard::Clipboard::new()
                .map_err(|e| Error::new("IO_ERROR", e.to_string()))?
                .set()
                .file_list(&paths)
                .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
            Ok(Value::Null)
        }
        "desktop.readImage" => {
            permission(active, "clipboard:read")?;
            let image = crate::clipboard_image::read()?
                .ok_or_else(|| Error::new("NOT_FOUND", "剪贴板无图片"))?;
            let selection = crate::plugin_input::Selection::from_image(image)?;
            Ok(json!(active.files.grant(&selection.files)?.remove(0)))
        }
        "desktop.copyImage" => {
            permission(active, "clipboard:write")?;
            let bytes = STANDARD
                .decode(field(&payload, "data")?)
                .map_err(|_| Error::invalid("无效图片数据"))?;
            if bytes.len() > 32 * 1024 * 1024 {
                return Err(Error::limit("图片超过32MiB"));
            }
            let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
                .with_guessed_format()
                .map_err(Error::from)?;
            let (w, h) = reader
                .into_dimensions()
                .map_err(|e| Error::invalid(e.to_string()))?;
            if u64::from(w) * u64::from(h) > crate::clipboard_image::MAX_PIXELS as u64 {
                return Err(Error::limit("图片像素超限"));
            }
            let bytes = STANDARD
                .decode(field(&payload, "data")?)
                .map_err(|_| Error::invalid("无效图片数据"))?;
            let image = image::load_from_memory(&bytes)
                .map_err(|e| Error::invalid(e.to_string()))?
                .into_rgba8();
            arboard::Clipboard::new()
                .map_err(|e| Error::new("IO_ERROR", e.to_string()))?
                .set_image(arboard::ImageData {
                    width: w as usize,
                    height: h as usize,
                    bytes: std::borrow::Cow::Owned(image.into_raw()),
                })
                .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
            Ok(Value::Null)
        }
        _ => crate::desktop_context::request(app, active, method, payload),
    }
}

#[cfg(target_os = "macos")]
fn check_drag_source(window: &tauri::Window, token: &str) -> Result<()> {
    use objc2_app_kit::{NSEvent, NSWindow};
    let state = window.state::<crate::commands::AppState>();
    if !state
        .active
        .lock()
        .unwrap()
        .get(token)
        .is_some_and(|session| {
            session.visible
                && session.window_label == window.label()
                && !session.cancellation.is_cancelled()
        })
    {
        return Err(Error::closed());
    }
    // The drag crate synthesizes the AppKit drag event. Require a real press
    // inside the plugin's foreground window before creating a dragging session.
    let pointer = window.ns_window().map_err(|_| Error::closed())?;
    let native = unsafe { &*pointer.cast::<NSWindow>() };
    let view = native.contentView().ok_or_else(Error::closed)?;
    let point = view.convertPoint_fromView(native.mouseLocationOutsideOfEventStream(), None);
    let bounds = view.bounds();
    if !native.isVisible()
        || !native.isKeyWindow()
        || NSEvent::pressedMouseButtons() & 1 == 0
        || point.x < bounds.origin.x
        || point.y < bounds.origin.y
        || point.x >= bounds.origin.x + bounds.size.width
        || point.y >= bounds.origin.y + bounds.size.height
    {
        return Err(Error::new(
            "STATE_CONFLICT",
            "请在当前插件窗口内按住鼠标左键拖出文件",
        ));
    }
    Ok(())
}

#[cfg(any(windows, target_os = "macos"))]
pub async fn drag_files(
    app: &AppHandle,
    token: &str,
    active: &ActivePlugin,
    payload: Value,
) -> Result<Value> {
    permission(active, "files:binary")?;
    let ids: Vec<String> =
        serde_json::from_value(payload.get("ids").cloned().unwrap_or(Value::Null))
            .map_err(|e| Error::invalid(e.to_string()))?;
    if ids.is_empty() || ids.len() > 64 {
        return Err(Error::invalid("请选择1～64个文件句柄"));
    }
    let paths = ids
        .iter()
        .map(|id| active.files.path(id))
        .collect::<Result<Vec<_>>>()?;
    let window = crate::windows::sessions::window_for(app, token)?;
    let hold = crate::windows::sessions::hold(app, window.label(), "drag-out");
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let sender = std::sync::Arc::new(std::sync::Mutex::new(Some(sender)));
    let callback_sender = sender.clone();
    let cancelled = active.cancellation.clone();
    #[cfg(target_os = "macos")]
    let token = token.to_owned();
    app.run_on_main_thread(move || {
        let start = || -> Result<()> {
            if cancelled.is_cancelled() {
                return Err(Error::closed());
            }
            #[cfg(target_os = "macos")]
            check_drag_source(&window, &token)?;
            drag::start_drag(
                &window,
                drag::DragItem::Files(paths),
                drag::Image::Raw(include_bytes!("../icons/32x32.png").to_vec()),
                move |result, position| {
                    if let Some(sender) = callback_sender.lock().unwrap().take() {
                        let y = position.y;
                        #[cfg(target_os = "macos")]
                        let y = {
                            // drag 2.1.1 flips AppKit points using a pixel height.
                            let main = core_graphics::display::CGDisplay::main();
                            y - main.pixels_high() as i32 + main.bounds().size.height.round() as i32
                        };
                        let _ = sender.send(Ok(json!({
                            "dropped": matches!(result, drag::DragResult::Dropped), "x": position.x, "y": y
                        })));
                    }
                },
                drag::Options::default(),
            ).map_err(|error| Error::new("IO_ERROR", error.to_string()))
        };
        if let Err(error) = start() && let Some(sender) = sender.lock().unwrap().take() {
            let _ = sender.send(Err(error));
        }
    }).map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
    let result = tokio::select! {
        result = receiver => result.map_err(|_| Error::closed())?,
        _ = active.cancellation.cancelled() => Err(Error::closed()),
    };
    drop(hold);
    result
}

#[cfg(not(any(windows, target_os = "macos")))]
pub async fn drag_files(
    _app: &AppHandle,
    _token: &str,
    active: &ActivePlugin,
    _payload: Value,
) -> Result<Value> {
    permission(active, "files:binary")?;
    Err(Error::new("UNSUPPORTED", "当前平台尚未实现文件拖出"))
}

#[cfg(windows)]
pub fn restore(context: &crate::system_context::WindowContext) -> Result<()> {
    use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::SetForegroundWindow};
    if !crate::system_context::valid(context) {
        return Err(Error::new("NOT_FOUND", "目标窗口已关闭"));
    }
    let handle = context
        .handle
        .parse::<isize>()
        .map_err(|_| Error::invalid("无效窗口句柄"))?;
    if !unsafe { SetForegroundWindow(HWND(handle as *mut _)) }.as_bool() {
        return Err(Error::new("IO_ERROR", "无法恢复目标窗口焦点"));
    }
    Ok(())
}

#[cfg(windows)]
fn cursor() -> Result<Value> {
    use windows::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) }.map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
    Ok(json!({"x":point.x,"y":point.y}))
}

#[cfg(windows)]
pub(crate) fn color(value: &Value) -> Result<Value> {
    use windows::Win32::Graphics::Gdi::{GetDC, GetPixel, ReleaseDC};
    let x = integer(value, "x")?;
    let y = integer(value, "y")?;
    let rgb = unsafe {
        let dc = GetDC(None);
        let pixel = GetPixel(dc, x, y);
        ReleaseDC(None, dc);
        pixel.0
    };
    if rgb == u32::MAX {
        return Err(Error::invalid("坐标不在屏幕范围内"));
    }
    Ok(json!({"r":rgb&255,"g":(rgb>>8)&255,"b":(rgb>>16)&255}))
}
#[cfg(windows)]
fn integer(value: &Value, name: &str) -> Result<i32> {
    value
        .get(name)
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok())
        .ok_or_else(|| Error::invalid(format!("缺少整数 {name}")))
}

#[cfg(windows)]
pub(crate) fn capture(value: &Value) -> Result<Vec<u8>> {
    Ok(
        crate::plugin_input::CapturedImage::from_rgba(capture_rgba(value)?)?
            .png
            .as_ref()
            .clone(),
    )
}

#[cfg(windows)]
pub(crate) fn capture_rgba(value: &Value) -> Result<image::RgbaImage> {
    use windows::Win32::Graphics::Gdi::*;
    let x = integer(value, "x")?;
    let y = integer(value, "y")?;
    let width = integer(value, "width")?;
    let height = integer(value, "height")?;
    if width <= 0 || height <= 0 || i64::from(width) * i64::from(height) > 16 * 1024 * 1024 {
        return Err(Error::limit("截图区域最多1600万像素"));
    }
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let previous = SelectObject(memory, bitmap.into());
        let copied = BitBlt(
            memory,
            0,
            0,
            width,
            height,
            Some(screen),
            x,
            y,
            SRCCOPY | CAPTUREBLT,
        );
        SelectObject(memory, previous);
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width;
        info.bmiHeader.biHeight = -height;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB.0;
        let mut pixels = vec![0u8; (width as usize) * (height as usize) * 4];
        let rows = GetDIBits(
            memory,
            bitmap,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        copied.map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
        if rows != height {
            return Err(Error::new("IO_ERROR", "屏幕像素读取失败"));
        }
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        image::RgbaImage::from_raw(width as u32, height as u32, pixels)
            .ok_or_else(|| Error::invalid("截图尺寸无效"))
    }
}

#[cfg(windows)]
pub fn simulate(value: &Value) -> Result<()> {
    use windows::Win32::UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::SetCursorPos};
    let mut inputs = vec![];
    let key = |code: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: code,
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    match field(value, "type")? {
        "text" => {
            let text = field(value, "text")?;
            if text.len() > 65536 {
                return Err(Error::limit("模拟输入文本过长"));
            }
            for unit in text.encode_utf16() {
                inputs.push(key(VIRTUAL_KEY(0), unit, KEYEVENTF_UNICODE));
                inputs.push(key(
                    VIRTUAL_KEY(0),
                    unit,
                    KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                ));
            }
        }
        "keys" => {
            let keys: Vec<String> =
                serde_json::from_value(value.get("keys").cloned().unwrap_or(Value::Null))
                    .map_err(|e| Error::invalid(e.to_string()))?;
            if keys.is_empty() || keys.len() > 8 {
                return Err(Error::invalid("组合键应为1～8个"));
            }
            let keys = keys
                .iter()
                .map(|name| {
                    Ok(match name.as_str() {
                        "CTRL" => VK_CONTROL,
                        "SHIFT" => VK_SHIFT,
                        "ALT" => VK_MENU,
                        "WIN" => VK_LWIN,
                        "ENTER" => VK_RETURN,
                        "ESC" => VK_ESCAPE,
                        "TAB" => VK_TAB,
                        "BACKSPACE" => VK_BACK,
                        "SPACE" => VK_SPACE,
                        "LEFT" => VK_LEFT,
                        "RIGHT" => VK_RIGHT,
                        "UP" => VK_UP,
                        "DOWN" => VK_DOWN,
                        value
                            if value.len() == 1 && value.as_bytes()[0].is_ascii_alphanumeric() =>
                        {
                            VIRTUAL_KEY(value.as_bytes()[0].to_ascii_uppercase() as u16)
                        }
                        _ => return Err(Error::invalid("不支持此按键")),
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            for code in &keys {
                inputs.push(key(*code, 0, KEYBD_EVENT_FLAGS(0)));
            }
            for code in keys.iter().rev() {
                inputs.push(key(*code, 0, KEYEVENTF_KEYUP));
            }
        }
        "mouse" => {
            unsafe { SetCursorPos(integer(value, "x")?, integer(value, "y")?) }
                .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
            if value.get("click").and_then(Value::as_bool) == Some(true) {
                for flags in [MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP] {
                    inputs.push(INPUT {
                        r#type: INPUT_MOUSE,
                        Anonymous: INPUT_0 {
                            mi: MOUSEINPUT {
                                dwFlags: flags,
                                ..Default::default()
                            },
                        },
                    });
                }
            }
        }
        _ => return Err(Error::invalid("未知输入类型")),
    }
    if !inputs.is_empty()
        && unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) } != inputs.len() as u32
    {
        return Err(Error::new("IO_ERROR", "系统未接受全部模拟输入"));
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn restore(_: &crate::system_context::WindowContext) -> Result<()> {
    Err(Error::new("UNSUPPORTED", "仅Windows支持"))
}
#[cfg(not(any(windows, target_os = "macos")))]
fn cursor() -> Result<Value> {
    Err(Error::new("UNSUPPORTED", "仅Windows支持"))
}
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn color(_: &Value) -> Result<Value> {
    Err(Error::new("UNSUPPORTED", "仅Windows支持"))
}
#[cfg(not(any(windows, target_os = "macos")))]
pub(crate) fn capture(_: &Value) -> Result<Vec<u8>> {
    Err(Error::new("UNSUPPORTED", "仅Windows支持"))
}
#[cfg(not(any(windows, target_os = "macos")))]
pub fn simulate(_: &Value) -> Result<()> {
    Err(Error::new("UNSUPPORTED", "仅Windows支持"))
}

#[cfg(target_os = "macos")]
pub use crate::platform::accessibility::restore;
#[cfg(target_os = "macos")]
pub use crate::platform::input::simulate;
#[cfg(target_os = "macos")]
use crate::platform::screen::cursor;
#[cfg(target_os = "macos")]
pub(crate) use crate::platform::screen::{capture, color};
