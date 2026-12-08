use crate::{paths, plugin_input::Selection, storage::Result};
use std::{sync::Mutex, time::Instant};

static LAST_CHANGE: Mutex<(Option<u32>, Option<Instant>)> = Mutex::new((None, None));

pub enum Content {
    Text { text: String, path: Option<String> },
    Selection(Selection),
}

#[derive(Default)]
pub struct ClipboardState {
    sequence: Mutex<Option<u32>>,
}

impl ClipboardState {
    pub fn capture_recent(&self, seconds: i32) -> Result<Option<Content>> {
        #[cfg(target_os = "macos")]
        observe_change(&mut LAST_CHANGE.lock().unwrap(), sequence(), Instant::now());
        if seconds < 0 {
            return Ok(None);
        }
        if seconds > 0
            && LAST_CHANGE
                .lock()
                .unwrap()
                .1
                .is_none_or(|time| time.elapsed().as_secs_f64() > f64::from(seconds))
        {
            return Ok(None);
        }
        self.capture()
    }
    pub fn capture(&self) -> Result<Option<Content>> {
        self.capture_with(read, sequence)
    }

    fn capture_with<T>(
        &self,
        mut read: impl FnMut() -> Result<Option<T>>,
        mut sequence: impl FnMut() -> Option<u32>,
    ) -> Result<Option<T>> {
        let mut previous = self.sequence.lock().unwrap();
        let mut before = sequence();
        if before.is_some() && *previous == before {
            return Ok(None);
        }
        for _ in 0..2 {
            let content = read()?;
            let after = sequence();
            if after == before {
                *previous = after;
                return Ok(content);
            }
            // Rendering delayed data can also change the sequence; reread once.
            before = after;
        }
        Ok(None)
    }
}

#[cfg(windows)]
pub fn start(app: &tauri::AppHandle) -> Result<()> {
    use tauri::Manager;
    use windows::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener},
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{WM_CLIPBOARDUPDATE, WM_NCDESTROY},
        },
    };
    const ID: usize = 0x42544342;
    unsafe extern "system" fn listener(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _: usize,
        _: usize,
    ) -> LRESULT {
        if message == WM_CLIPBOARDUPDATE {
            let current = sequence();
            let mut previous = LAST_CHANGE.lock().unwrap();
            if current != previous.0 {
                *previous = (current, Some(Instant::now()));
            }
        }
        if message == WM_NCDESTROY {
            let _ = unsafe { RemoveClipboardFormatListener(hwnd) };
            let _ = unsafe { RemoveWindowSubclass(hwnd, Some(listener), ID) };
        }
        unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
    }
    *LAST_CHANGE.lock().unwrap() = (sequence(), None);
    let window = app.get_window("main").ok_or("主窗口不存在")?;
    let handle = window.hwnd().map_err(|e| e.to_string())?.0 as usize;
    let (sender, receiver) = std::sync::mpsc::channel();
    window
        .run_on_main_thread(move || {
            let hwnd = HWND(handle as *mut _);
            let result = unsafe { AddClipboardFormatListener(hwnd) }
                .map_err(|e| e.to_string())
                .and_then(|_| {
                    if unsafe { SetWindowSubclass(hwnd, Some(listener), ID, 0) }.as_bool() {
                        Ok(())
                    } else {
                        let _ = unsafe { RemoveClipboardFormatListener(hwnd) };
                        Err("无法监听剪贴板变化".into())
                    }
                });
            let _ = sender.send(result);
        })
        .map_err(|e| e.to_string())?;
    receiver.recv().map_err(|e| e.to_string())?
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn start(_: &tauri::AppHandle) -> Result<()> {
    Ok(())
}

#[cfg(windows)]
fn sequence() -> Option<u32> {
    clipboard_win::seq_num().map(|sequence| sequence.get())
}

#[cfg(not(any(windows, target_os = "macos")))]
fn sequence() -> Option<u32> {
    None
}

fn read() -> Result<Option<Content>> {
    if let Some(selection) = Selection::clipboard().map_err(|error| error.to_string())? {
        return Ok(Some(Content::Selection(selection)));
    }
    let mut clipboard = arboard::Clipboard::new().map_err(|error| error.to_string())?;
    let text = match clipboard.get_text() {
        Ok(text) => text,
        Err(arboard::Error::ContentNotAvailable) => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    if text.len() > 1024 * 1024 {
        return Err("剪贴板文字超过 1 MB，请在插件中打开".into());
    }
    if text.trim().is_empty() {
        return Ok(None);
    }
    let path = paths::resolve(&text).map(|target| target.path.to_string_lossy().into_owned());
    Ok(Some(Content::Text { text, path }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_rendering_accepts_the_second_stable_read() {
        let state = ClipboardState::default();
        let mut sequences = [10, 11, 11].into_iter();
        let mut reads = 0;
        let content = state
            .capture_with(
                || {
                    reads += 1;
                    Ok(Some("rendered content"))
                },
                || Some(sequences.next().unwrap()),
            )
            .unwrap();
        assert_eq!(content, Some("rendered content"));
        assert_eq!(reads, 2);
        assert_eq!(
            state
                .capture_with::<&str>(
                    || panic!("stable sequence was already captured"),
                    || Some(11)
                )
                .unwrap(),
            None
        );
    }

    #[test]
    fn copying_during_read_returns_the_latest_content() {
        let state = ClipboardState::default();
        let mut sequences = [20, 21, 21].into_iter();
        let mut contents = ["old content", "new content"].into_iter();
        let content = state
            .capture_with(|| Ok(contents.next()), || Some(sequences.next().unwrap()))
            .unwrap();
        assert_eq!(content, Some("new content"));
        assert_eq!(contents.next(), None);
    }

    #[test]
    fn continuous_changes_are_not_committed_or_marked_as_captured() {
        let state = ClipboardState::default();
        let mut sequences = [30, 31, 32].into_iter();
        let mut reads = 0;
        let content = state
            .capture_with(
                || {
                    reads += 1;
                    Ok(Some("unstable content"))
                },
                || Some(sequences.next().unwrap()),
            )
            .unwrap();
        assert_eq!(content, None);
        assert_eq!(reads, 2);
        assert_eq!(
            state
                .capture_with(|| Ok(Some("stable content")), || Some(32))
                .unwrap(),
            Some("stable content")
        );
    }

    #[test]
    fn duplicate_sequences_do_not_read_the_clipboard() {
        let state = ClipboardState::default();
        assert_eq!(
            state
                .capture_with(|| Ok(Some("copied content")), || Some(40))
                .unwrap(),
            Some("copied content")
        );
        assert_eq!(
            state
                .capture_with::<&str>(|| panic!("duplicate sequence must not read"), || Some(40))
                .unwrap(),
            None
        );
    }
}

#[cfg(target_os = "macos")]
fn observe_change(
    previous: &mut (Option<u32>, Option<Instant>),
    current: Option<u32>,
    now: Instant,
) {
    if let Some(current) = current {
        if previous.0.is_some_and(|old| old != current) {
            previous.1 = Some(now);
        }
        previous.0 = Some(current);
    }
}

#[cfg(target_os = "macos")]
fn sequence() -> Option<u32> {
    objc2::rc::autoreleasepool(|_| {
        Some(objc2_app_kit::NSPasteboard::generalPasteboard().changeCount() as u32)
    })
}

#[cfg(target_os = "macos")]
pub fn start(app: &tauri::AppHandle) -> Result<()> {
    use tauri::Manager;
    *LAST_CHANGE.lock().unwrap() = (sequence(), None);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            if app
                .state::<crate::commands::AppState>()
                .quitting
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                break;
            }
            observe_change(&mut LAST_CHANGE.lock().unwrap(), sequence(), Instant::now());
        }
    });
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
mod macos_tests {
    use super::*;
    #[test]
    fn existing_clipboard_is_not_recent_and_repeated_observations_do_not_extend_its_lifetime() {
        let now = Instant::now();
        let mut state = (None, None);
        observe_change(&mut state, Some(9), now);
        assert_eq!(state, (Some(9), None));
        let copied_at = now + std::time::Duration::from_secs(1);
        observe_change(&mut state, Some(10), copied_at);
        observe_change(
            &mut state,
            Some(10),
            copied_at + std::time::Duration::from_secs(5),
        );
        assert_eq!(state, (Some(10), Some(copied_at)));
        observe_change(&mut state, None, now);
        assert_eq!(state.1, Some(copied_at));
    }
    #[test]
    #[ignore = "requires macOS pasteboard service; only uses a unique named pasteboard"]
    fn named_pasteboard_change_count_tracks_writes() {
        objc2::rc::autoreleasepool(|_| {
            let pasteboard = objc2_app_kit::NSPasteboard::pasteboardWithUniqueName();
            let before = pasteboard.changeCount();
            pasteboard.clearContents();
            assert_ne!(pasteboard.changeCount(), before);
        });
    }
}
