use crate::{
    sdk::{Error, Result},
    system_context::{WindowBounds, WindowContext},
};
use core_foundation::{
    base::{CFGetTypeID, CFHash, CFRelease, CFTypeRef, TCFType},
    string::{CFString, CFStringGetTypeID, CFStringRef},
};
use core_graphics::geometry::{CGPoint, CGSize};
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication, NSWorkspace};
use std::ffi::c_void;

type Element = *const c_void;
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> Element;
    fn AXUIElementGetTypeID() -> usize;
    fn AXUIElementCopyAttributeValue(
        element: Element,
        name: CFStringRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementSetAttributeValue(element: Element, name: CFStringRef, value: CFTypeRef) -> i32;
    fn AXUIElementPerformAction(element: Element, action: CFStringRef) -> i32;
    fn AXUIElementSetMessagingTimeout(element: Element, timeout: f32) -> i32;
    fn AXValueGetValue(value: CFTypeRef, kind: u32, output: *mut c_void) -> bool;
    fn AXValueGetTypeID() -> usize;
    fn AXValueCreate(kind: u32, value: *const c_void) -> CFTypeRef;
}
struct Owned(CFTypeRef);
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) };
    }
}
fn owned(pointer: CFTypeRef) -> Result<Owned> {
    if pointer.is_null() {
        Err(Error::new("NOT_FOUND", "目标应用未提供此辅助功能属性"))
    } else {
        Ok(Owned(pointer))
    }
}
fn attribute(element: Element, name: &str) -> Result<Owned> {
    let mut value = std::ptr::null();
    let code = unsafe {
        AXUIElementCopyAttributeValue(
            element,
            CFString::new(name).as_concrete_TypeRef(),
            &mut value,
        )
    };
    if code != 0 {
        return Err(Error::new(
            "NOT_FOUND",
            format!("目标应用未提供 {name}（{code}）"),
        ));
    }
    owned(value)
}
fn text(element: Element, name: &str) -> Result<String> {
    let value = attribute(element, name)?;
    if unsafe { CFGetTypeID(value.0) } != unsafe { CFStringGetTypeID() } {
        return Err(Error::invalid("辅助功能文本类型无效"));
    }
    Ok(unsafe { CFString::wrap_under_get_rule(value.0.cast()) }.to_string())
}
pub fn allowed() -> bool {
    unsafe { AXIsProcessTrusted() }
}
pub fn open_privacy_settings() -> Result<()> {
    use objc2_foundation::{NSString, NSURL};
    let url = NSURL::URLWithString(&NSString::from_str(
        "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
    ))
    .ok_or_else(|| Error::invalid("系统设置链接无效"))?;
    if NSWorkspace::sharedWorkspace().openURL(&url) {
        Ok(())
    } else {
        Err(Error::new("IO_ERROR", "无法打开系统设置"))
    }
}
pub fn require() -> Result<()> {
    if allowed() {
        Ok(())
    } else {
        Err(Error::new(
            "PERMISSION_DENIED",
            "请在系统设置 → 隐私与安全性 → 辅助功能中允许 bBar，然后重新打开应用",
        ))
    }
}
fn application(pid: u32) -> Result<Owned> {
    require()?;
    if pid == 0 || pid > i32::MAX as u32 || pid == std::process::id() {
        return Err(Error::invalid("目标进程无效"));
    }
    let app = owned(unsafe { AXUIElementCreateApplication(pid as i32) })?;
    unsafe {
        AXUIElementSetMessagingTimeout(app.0, 0.25);
    }
    Ok(app)
}
fn focused(pid: u32) -> Result<Owned> {
    element_attribute(application(pid)?.0, "AXFocusedWindow")
}
fn element_attribute(element: Element, name: &str) -> Result<Owned> {
    let value = attribute(element, name)?;
    if unsafe { CFGetTypeID(value.0) != AXUIElementGetTypeID() } {
        return Err(Error::invalid("辅助功能元素类型无效"));
    }
    Ok(value)
}
fn identity(pid: u32, window: &Owned) -> String {
    format!("macos:{pid}:{}", unsafe { CFHash(window.0) })
}
fn target(context: &WindowContext) -> Result<Owned> {
    let window = focused(context.pid)?;
    if identity(context.pid, &window) != context.handle {
        return Err(Error::new("NOT_FOUND", "原窗口已关闭或焦点已变化"));
    }
    let running = NSRunningApplication::runningApplicationWithProcessIdentifier(context.pid as i32)
        .ok_or_else(|| Error::new("NOT_FOUND", "原应用已关闭"))?;
    let path = running
        .executableURL()
        .and_then(|url| url.path())
        .map(|path| path.to_string())
        .unwrap_or_default();
    if path != context.path {
        return Err(Error::new("NOT_FOUND", "原应用已变化"));
    }
    Ok(window)
}
pub fn foreground() -> Option<WindowContext> {
    objc2::rc::autoreleasepool(|_| {
        let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        let pid = app.processIdentifier() as u32;
        let window = focused(pid).ok()?;
        let position = attribute(window.0, "AXPosition").ok()?;
        let size = attribute(window.0, "AXSize").ok()?;
        if unsafe {
            CFGetTypeID(position.0) != AXValueGetTypeID()
                || CFGetTypeID(size.0) != AXValueGetTypeID()
        } {
            return None;
        }
        let mut point = CGPoint::new(0., 0.);
        let mut extent = CGSize::new(0., 0.);
        if !unsafe {
            AXValueGetValue(position.0, 1, std::ptr::from_mut(&mut point).cast())
                && AXValueGetValue(size.0, 2, std::ptr::from_mut(&mut extent).cast())
        } {
            return None;
        }
        Some(WindowContext {
            handle: identity(pid, &window),
            pid,
            app: app.localizedName()?.to_string(),
            path: app.executableURL()?.path()?.to_string(),
            title: text(window.0, "AXTitle").unwrap_or_default(),
            class_name: "AXWindow".into(),
            bounds: WindowBounds {
                x: point.x.round() as i32,
                y: point.y.round() as i32,
                width: extent.width.round() as i32,
                height: extent.height.round() as i32,
            },
            explorer_directory: None,
        })
    })
}
pub fn valid(context: &WindowContext) -> bool {
    target(context).is_ok()
}
pub fn restore(context: &WindowContext) -> Result<()> {
    let window = target(context)?;
    let app = NSRunningApplication::runningApplicationWithProcessIdentifier(context.pid as i32)
        .ok_or_else(|| Error::new("NOT_FOUND", "原应用已关闭"))?;
    #[allow(deprecated)]
    if !app.activateWithOptions(NSApplicationActivationOptions::ActivateIgnoringOtherApps) {
        return Err(Error::new("IO_ERROR", "无法激活目标应用"));
    }
    if unsafe { AXUIElementPerformAction(window.0, CFString::new("AXRaise").as_concrete_TypeRef()) }
        != 0
    {
        return Err(Error::new("IO_ERROR", "目标应用拒绝提升窗口"));
    }
    // Activation is asynchronous. Do not send a subsequent paste to whichever
    // application still owns focus while macOS switches applications.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    while std::time::Instant::now() < deadline {
        if app.isActive() && target(context).is_ok() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Err(Error::new("TIMEOUT", "目标应用未获得焦点，已取消后续输入"))
}
pub fn selected_text(context: &WindowContext) -> Result<String> {
    target(context)?;
    let element = element_attribute(application(context.pid)?.0, "AXFocusedUIElement")?;
    let value = text(element.0, "AXSelectedText")?;
    if value.len() > 1024 * 1024 {
        return Err(Error::limit("选中文字超过1MB"));
    }
    Ok(value)
}
pub fn move_window(context: &WindowContext, value: &serde_json::Value) -> Result<()> {
    let window = target(context)?;
    let number = |key| {
        value
            .get(key)
            .and_then(serde_json::Value::as_f64)
            .filter(|n| n.is_finite() && n.abs() < 32768.)
            .ok_or_else(|| Error::invalid(format!("无效坐标 {key}")))
    };
    let point = CGPoint::new(number("x")?, number("y")?);
    let size = CGSize::new(number("width")?, number("height")?);
    if size.width < 64. || size.height < 64. {
        return Err(Error::invalid("窗口宽高最少64"));
    }
    let position = owned(unsafe { AXValueCreate(1, std::ptr::from_ref(&point).cast()) })?;
    let extent = owned(unsafe { AXValueCreate(2, std::ptr::from_ref(&size).cast()) })?;
    for (name, value) in [("AXPosition", position), ("AXSize", extent)] {
        if unsafe {
            AXUIElementSetAttributeValue(
                window.0,
                CFString::new(name).as_concrete_TypeRef(),
                value.0,
            )
        } != 0
        {
            return Err(Error::new("IO_ERROR", "目标应用拒绝移动或调整窗口尺寸"));
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn denied_accessibility_never_claims_window_control() {
        if !allowed() {
            assert_eq!(require().unwrap_err().code, "PERMISSION_DENIED");
            assert!(foreground().is_none());
        }
    }
}
