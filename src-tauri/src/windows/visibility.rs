//! Native window visibility and WebView2 controller visibility are independent.
//! Only host-owned views use this helper; plugin visibility belongs to sessions.
use tauri::{Manager, Window};

pub fn sync(window: &Window) {
    if !matches!(
        window.label(),
        "main" | "super-panel" | "floating-ball" | "tray-menu" | "floating-ball-menu"
    ) {
        return;
    }
    let Some(view) = window.app_handle().get_webview(window.label()) else {
        return;
    };
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    let handle = hwnd.0 as usize;
    let label = window.label().to_string();
    let _ = view.with_webview(move |platform| {
        use windows::Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{IsIconic, IsWindowVisible},
        };
        // Query the current HWND state on the UI thread so a queued hide cannot
        // hide the controller after a newer show. Do not change child HWNDs or
        // plugin controllers that might be hidden for loading/review/background.
        let visible = unsafe {
            let hwnd = HWND(handle as *mut _);
            IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool()
        };
        let result = (|| unsafe {
            let controller = platform.controller();
            let mut current = Default::default();
            controller.IsVisible(&mut current)?;
            if current.as_bool() != visible {
                controller.SetIsVisible(visible)?;
            }
            #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
            {
                controller.IsVisible(&mut current)?;
                crate::acceptance::observe_host_visibility(&label, current.as_bool());
            }
            Ok::<_, windows_core::Error>(())
        })();
        if let Err(error) = result {
            crate::host_error!("同步宿主页面可见性失败（{label}）：{error}");
        }
    });
}
