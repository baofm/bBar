//! Keep launcher state alive while allowing WebView2 to reclaim idle memory.
//! No script suspension: detached/shared plugin pages may still be doing work.
use std::{sync::Mutex, time::Duration};
use tauri::{AppHandle, Manager};

const IDLE_DELAY: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct LauncherMemory(Mutex<Visibility>);

#[derive(Default)]
struct Visibility {
    visible: Option<bool>,
    revision: u64,
}

impl Visibility {
    fn change(&mut self, visible: bool) -> Option<u64> {
        if self.visible == Some(visible) {
            return None;
        }
        self.visible = Some(visible);
        self.revision += 1;
        Some(self.revision)
    }

    fn current(&self, revision: u64, visible: bool) -> bool {
        self.revision == revision && self.visible == Some(visible)
    }
}

pub fn visibility(app: &AppHandle, visible: bool) {
    let Some(state) = app.try_state::<LauncherMemory>() else {
        return;
    };
    let Some(revision) = state.0.lock().unwrap().change(visible) else {
        return;
    };
    if visible {
        apply(app, revision, true);
    } else {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(IDLE_DELAY).await;
            apply(&app, revision, false);
        });
    }
}

fn apply(app: &AppHandle, revision: u64, visible: bool) {
    if !app
        .state::<LauncherMemory>()
        .0
        .lock()
        .unwrap()
        .current(revision, visible)
    {
        return;
    }
    let Some(view) = app.get_webview("main") else {
        return;
    };
    let app = app.clone();
    // Recheck on the UI thread, not before enqueueing the COM operation. A
    // delayed hide must not lower the target after the launcher has reopened.
    let _ = view.with_webview(move |platform| {
        use webview2_com::Microsoft::Web::WebView2::Win32::*;
        use windows_core::Interface;
        if !app
            .state::<LauncherMemory>()
            .0
            .lock()
            .unwrap()
            .current(revision, visible)
        {
            return;
        }
        let result = (|| unsafe {
            let core = platform.controller().CoreWebView2()?;
            let Ok(memory) = core.cast::<ICoreWebView2_19>() else {
                // Older runtimes keep their existing behavior.
                return Ok::<_, windows_core::Error>(());
            };
            let level = if visible {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
            } else {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
            };
            memory.SetMemoryUsageTargetLevel(level)?;
            #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
            {
                let mut actual = COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL;
                memory.MemoryUsageTargetLevel(&mut actual)?;
                crate::acceptance::observe_launcher_memory(actual.0);
            }
            Ok(())
        })();
        if let Err(error) = result {
            crate::host_error!("设置启动器内存目标失败：{error}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_start_and_duplicate_resize_keep_one_idle_request() {
        let mut state = Visibility::default();
        let hidden = state.change(false).unwrap();
        assert_eq!(state.change(false), None);
        assert!(state.current(hidden, false));
    }

    #[test]
    fn reopening_and_hiding_again_invalidates_both_old_requests() {
        let mut state = Visibility::default();
        let first_hide = state.change(false).unwrap();
        let show = state.change(true).unwrap();
        assert!(!state.current(first_hide, false));
        assert!(state.current(show, true));
        let second_hide = state.change(false).unwrap();
        assert!(!state.current(first_hide, false));
        assert!(!state.current(show, true));
        assert!(state.current(second_hide, false));
    }
}
