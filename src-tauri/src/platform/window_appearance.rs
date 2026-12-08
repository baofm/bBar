use crate::storage::Result;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSColor, NSVisualEffectBlendingMode, NSVisualEffectMaterial,
    NSVisualEffectState, NSVisualEffectView, NSWindow, NSWindowOrderingMode,
};
use tauri::Window;

const CORNER_RADIUS: f64 = 12.0;

pub fn prepare(window: &Window) -> Result<()> {
    let target = window.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    window
        .run_on_main_thread(move || {
            let result = (|| {
                let pointer = target.ns_window().map_err(|error| error.to_string())?;
                // Tauri owns this NSWindow; AppKit access stays on the main thread.
                let native = unsafe { &*pointer.cast::<NSWindow>() };
                let content = native.contentView().ok_or("窗口没有内容视图")?;
                if !content
                    .subviews()
                    .iter()
                    .any(|view| view.downcast_ref::<NSVisualEffectView>().is_some())
                {
                    let mtm = MainThreadMarker::new().ok_or("材质必须在主线程初始化")?;
                    let effect = NSVisualEffectView::initWithFrame(mtm.alloc(), content.bounds());
                    effect.setMaterial(NSVisualEffectMaterial::Popover);
                    effect.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
                    effect.setState(NSVisualEffectState::Active);
                    effect.setAutoresizingMask(
                        NSAutoresizingMaskOptions::ViewWidthSizable
                            | NSAutoresizingMaskOptions::ViewHeightSizable,
                    );
                    content.addSubview_positioned_relativeTo(
                        &effect,
                        NSWindowOrderingMode::Below,
                        None,
                    );
                }
                content.setWantsLayer(true);
                let layer = content.layer().ok_or("窗口没有内容图层")?;
                // Clip the shared container, including every child WKWebView.
                // A CSS radius on the shell cannot clip the plugin's native view.
                layer.setCornerRadius(CORNER_RADIUS);
                layer.setMasksToBounds(true);
                native.setOpaque(false);
                native.setBackgroundColor(Some(&NSColor::clearColor()));
                native.setHasShadow(true);
                native.invalidateShadow();
                Ok(())
            })();
            let _ = tx.send(result);
        })
        .map_err(|error| error.to_string())?;
    rx.recv().map_err(|error| error.to_string())?
}

pub fn is_vibrant(window: &Window) -> bool {
    let target = window.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    if window
        .run_on_main_thread(move || {
            let present = target
                .ns_window()
                .ok()
                .and_then(|pointer| unsafe { &*pointer.cast::<NSWindow>() }.contentView())
                .is_some_and(|content| {
                    content
                        .subviews()
                        .iter()
                        .any(|view| view.downcast_ref::<NSVisualEffectView>().is_some())
                });
            let _ = tx.send(present);
        })
        .is_err()
    {
        return false;
    }
    rx.recv().unwrap_or(false)
}

#[cfg(all(debug_assertions, feature = "acceptance-tests"))]
pub async fn inspect(window: &Window) -> Result<serde_json::Value> {
    let target = window.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    window.run_on_main_thread(move || {
        let result = (|| {
            let pointer = target.ns_window().map_err(|error| error.to_string())?;
            let native = unsafe { &*pointer.cast::<NSWindow>() };
            let content = native.contentView().ok_or("missing content view")?;
            let layer = content.layer().ok_or("missing content layer")?;
            if layer.cornerRadius() != CORNER_RADIUS || !layer.masksToBounds() || native.isOpaque() {
                return Err("native window clipping is not enabled".into());
            }
            let bounds = content.bounds();
            let children = content.subviews().to_vec();
            let effects: Vec<_> = children.iter().filter_map(|view| view.downcast_ref::<NSVisualEffectView>()).collect();
            if effects.len() != 1 || children[0].downcast_ref::<NSVisualEffectView>().is_none() {
                return Err("expected one native material below the WebViews".into());
            }
            let effect = effects[0];
            if effect.blendingMode() != NSVisualEffectBlendingMode::BehindWindow || effect.material() != NSVisualEffectMaterial::Popover || effect.state() != NSVisualEffectState::Active || effect.bounds().size != bounds.size {
                return Err("native material blend mode or size is incorrect".into());
            }
            let screenshot = capture_own_window(&target, native)?;
            Ok(serde_json::json!({"radius":layer.cornerRadius(),"clipsChildren":layer.masksToBounds(),"opaque":native.isOpaque(),"shadow":native.hasShadow(),"width":bounds.size.width,"height":bounds.size.height,"childViews":children.len(),"material":"vibrancy","effectCount":effects.len(),"behindWindow":true,"screenshot":screenshot}))
        })();
        let _ = tx.send(result);
    }).map_err(|error| error.to_string())?;
    rx.await.map_err(|error| error.to_string())?
}

#[cfg(all(debug_assertions, feature = "acceptance-tests"))]
fn capture_own_window(window: &Window, native: &NSWindow) -> Result<serde_json::Value> {
    use core_graphics::{
        base::*,
        color_space::CGColorSpace,
        context::CGContext,
        display::CGDisplay,
        geometry::{CGPoint, CGRect, CGSize},
        window::*,
    };
    use tauri::Manager;
    // Only this acceptance process's own window. No desktop capture or TCC prompt.
    let Some(image) = CGDisplay::screenshot(
        CGRect::new(
            &CGPoint::new(f64::INFINITY, f64::INFINITY),
            &CGSize::new(0., 0.),
        ),
        kCGWindowListOptionIncludingWindow,
        native.windowNumber() as u32,
        kCGWindowImageBoundsIgnoreFraming | kCGWindowImageNominalResolution,
    ) else {
        return Ok(serde_json::json!({"available":false}));
    };
    let (width, height) = (image.width(), image.height());
    if width == 0 || height == 0 || width * height > 16 * 1024 * 1024 {
        return Err("invalid acceptance window image".into());
    }
    let mut context = CGContext::create_bitmap_context(
        None,
        width,
        height,
        8,
        width * 4,
        &CGColorSpace::create_device_rgb(),
        kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big,
    );
    context.draw_image(
        CGRect::new(
            &CGPoint::new(0., 0.),
            &CGSize::new(width as f64, height as f64),
        ),
        &image,
    );
    let pixels = context.data().to_vec();
    let corners: Vec<_> = [0, width - 1, (height - 1) * width, height * width - 1]
        .map(|p| pixels[p * 4 + 3])
        .into();
    let center = pixels[((height / 2) * width + width / 2) * 4 + 3];
    let path = window
        .app_handle()
        .state::<crate::commands::AppState>()
        .data_dir
        .join(format!(
            "window-{}-{width}x{height}-{}.png",
            window.label(),
            uuid::Uuid::new_v4().simple()
        ));
    image::save_buffer(
        &path,
        &pixels,
        width as u32,
        height as u32,
        image::ColorType::Rgba8,
    )
    .map_err(|e| e.to_string())?;
    if center > 0 && corners.iter().any(|alpha| *alpha > 8) {
        return Err(format!("window corners are opaque: {corners:?}"));
    }
    Ok(serde_json::json!({"available":true,"path":path,"cornerAlpha":corners,"centerAlpha":center}))
}
