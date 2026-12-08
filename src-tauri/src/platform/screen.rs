use crate::sdk::{Error, Result};
use core_graphics::{
    access::ScreenCaptureAccess,
    display::CGDisplay,
    event::CGEvent,
    event_source::{CGEventSource, CGEventSourceStateID},
};
use serde_json::{Value, json};
use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug)]
struct Display {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    scale: f64,
}
impl Display {
    fn physical(&self, x: i32, y: i32, width: u32, height: u32) -> Option<[f64; 4]> {
        let sx = x as f64 / self.scale;
        let sy = y as f64 / self.scale;
        let w = width as f64 / self.scale;
        let h = height as f64 / self.scale;
        (sx >= self.x
            && sy >= self.y
            && sx + w <= self.x + self.width + 0.01
            && sy + h <= self.y + self.height + 0.01)
            .then_some([sx, sy, w, h])
    }
}
fn displays() -> Result<Vec<Display>> {
    CGDisplay::active_displays()
        .map_err(|e| Error::new("IO_ERROR", format!("读取显示器失败：{e}")))?
        .into_iter()
        .map(|id| {
            let display = CGDisplay::new(id);
            let bounds = display.bounds();
            let mode = display
                .display_mode()
                .ok_or_else(|| Error::new("IO_ERROR", "显示器模式不可用"))?;
            Ok(Display {
                x: bounds.origin.x,
                y: bounds.origin.y,
                width: bounds.size.width,
                height: bounds.size.height,
                scale: mode.pixel_width() as f64 / mode.width() as f64,
            })
        })
        .collect()
}
pub fn allowed() -> bool {
    ScreenCaptureAccess.preflight()
}
pub fn open_privacy_settings() -> Result<()> {
    use objc2_foundation::{NSString, NSURL};
    let url = NSURL::URLWithString(&NSString::from_str(
        "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
    ))
    .ok_or_else(|| Error::invalid("系统设置链接无效"))?;
    if objc2_app_kit::NSWorkspace::sharedWorkspace().openURL(&url) {
        Ok(())
    } else {
        Err(Error::new("IO_ERROR", "无法打开系统设置"))
    }
}
fn require() -> Result<()> {
    if allowed() {
        Ok(())
    } else {
        Err(Error::new(
            "PERMISSION_DENIED",
            "请在系统设置 → 隐私与安全性 → 屏幕与系统音频录制中允许 bBar，然后重新打开应用",
        ))
    }
}
pub fn cursor() -> Result<Value> {
    let source = CGEventSource::new(CGEventSourceStateID::CombinedSessionState)
        .map_err(|_| Error::new("IO_ERROR", "无法读取指针"))?;
    let point = CGEvent::new(source)
        .map_err(|_| Error::new("IO_ERROR", "无法读取指针"))?
        .location();
    let display = displays()?
        .into_iter()
        .find(|d| {
            point.x >= d.x && point.x < d.x + d.width && point.y >= d.y && point.y < d.y + d.height
        })
        .ok_or_else(|| Error::invalid("指针不在显示器范围内"))?;
    Ok(
        json!({"x":(point.x*display.scale).round() as i32,"y":(point.y*display.scale).round() as i32}),
    )
}
pub fn logical_point(x: i32, y: i32) -> Result<core_graphics::geometry::CGPoint> {
    let candidates: Vec<_> = displays()?
        .into_iter()
        .filter_map(|d| d.physical(x, y, 1, 1))
        .collect();
    if candidates.len() != 1 {
        return Err(Error::invalid("指针坐标不存在或存在缩放歧义"));
    }
    Ok(core_graphics::geometry::CGPoint::new(
        candidates[0][0],
        candidates[0][1],
    ))
}
pub fn capture_rgba(value: &Value) -> Result<image::RgbaImage> {
    require()?;
    let field = |name| {
        value
            .get(name)
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok())
            .ok_or_else(|| Error::invalid(format!("缺少整数 {name}")))
    };
    let (x, y, width, height) = (field("x")?, field("y")?, field("width")?, field("height")?);
    if width <= 0 || height <= 0 || i64::from(width) * i64::from(height) > 16 * 1024 * 1024 {
        return Err(Error::limit("截图区域最多1600万像素"));
    }
    let matches: Vec<_> = displays()?
        .into_iter()
        .filter_map(|d| {
            d.physical(x, y, width as u32, height as u32)
                .map(|rect| (d, rect))
        })
        .collect();
    // Physical origins can overlap on mixed-DPI arrangements. Refuse ambiguity
    // rather than silently capture pixels from another display.
    if matches.len() != 1 {
        return Err(Error::invalid(
            "请选择单个显示器内的区域；当前坐标不存在或在混合缩放显示器间有歧义",
        ));
    }
    let (display, logical) = matches[0];
    let left = logical[0].floor();
    let top = logical[1].floor();
    let right = (logical[0] + logical[2]).ceil();
    let bottom = (logical[1] + logical[3]).ceil();
    let rect = [left, top, right - left, bottom - top]
        .map(|v| v.to_string())
        .join(",");
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("capture.png");
    // Apple's maintained capture utility uses the current screen capture stack;
    // no shell expansion, interactive UI, audio or global clipboard writes.
    let mut child = Command::new("/usr/sbin/screencapture")
        .args(["-x", "-t", "png", "-R", &rect])
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                return Err(Error::new("IO_ERROR", "系统截图失败，请检查屏幕录制权限"));
            }
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::new("TIMEOUT", "系统截图超时"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut reader = image::ImageReader::open(path)?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|e| Error::new("IO_ERROR", e.to_string()))?
        .into_rgba8();
    if image.width() != ((right - left) * display.scale).round() as u32
        || image.height() != ((bottom - top) * display.scale).round() as u32
    {
        return Err(Error::new(
            "IO_ERROR",
            "截图像素尺寸与显示器缩放不一致，请重新选择区域",
        ));
    }
    let offset_x = ((logical[0] - left) * display.scale).round() as u32;
    let offset_y = ((logical[1] - top) * display.scale).round() as u32;
    if offset_x + width as u32 > image.width() || offset_y + height as u32 > image.height() {
        return Err(Error::invalid("截图裁剪边界无效"));
    }
    Ok(
        image::imageops::crop_imm(&image, offset_x, offset_y, width as u32, height as u32)
            .to_image(),
    )
}
pub fn capture(value: &Value) -> Result<Vec<u8>> {
    Ok(
        crate::plugin_input::CapturedImage::from_rgba(capture_rgba(value)?)?
            .png
            .as_ref()
            .clone(),
    )
}
pub fn color(value: &Value) -> Result<Value> {
    let mut rect = value.clone();
    rect["width"] = json!(1);
    rect["height"] = json!(1);
    let image = capture_rgba(&rect)?;
    let pixel = image.get_pixel(0, 0);
    Ok(json!({"r":pixel[0],"g":pixel[1],"b":pixel[2]}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retina_coordinates_preserve_negative_origins_and_reject_cross_display_regions() {
        let display = Display {
            x: -1440.,
            y: 0.,
            width: 1440.,
            height: 900.,
            scale: 2.,
        };
        assert_eq!(
            display.physical(-2880, 0, 200, 100),
            Some([-1440., 0., 100., 50.])
        );
        assert!(display.physical(-100, 0, 200, 100).is_none());
        assert!(display.physical(-2881, 0, 1, 1).is_none());
    }
    #[test]
    fn denied_screen_access_returns_a_permission_error_without_prompting() {
        if !allowed() {
            assert_eq!(
                capture_rgba(&json!({"x":0,"y":0,"width":1,"height":1}))
                    .unwrap_err()
                    .code,
                "PERMISSION_DENIED"
            );
        }
    }
}
