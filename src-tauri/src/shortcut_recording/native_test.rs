use super::*;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tauri::{Listener, WebviewUrl, WebviewWindowBuilder};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Input::KeyboardAndMouse::{
            INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY,
            VK_MENU, VK_SPACE,
        },
        Shell::{DefSubclassProc, SetWindowSubclass},
        WindowsAndMessaging::{SC_KEYMENU, WM_SYSCOMMAND},
    },
};

static MENU_REQUESTED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn observe_menu(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if message == WM_SYSCOMMAND && wparam.0 as u32 & 0xfff0 == SC_KEYMENU {
        MENU_REQUESTED.store(true, Ordering::SeqCst);
        return LRESULT(0);
    }
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

fn send_keys(keys: &[(VIRTUAL_KEY, bool)]) -> Result<()> {
    let inputs: Vec<_> = keys
        .iter()
        .map(|&(key, up)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key,
                    dwFlags: if up {
                        KEYEVENTF_KEYUP
                    } else {
                        Default::default()
                    },
                    ..Default::default()
                },
            },
        })
        .collect();
    if unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) } != inputs.len() as u32 {
        return Err("SendInput failed".into());
    }
    Ok(())
}

#[test]
#[ignore = "requires an interactive Windows desktop; uses an isolated WebView2 test window"]
fn alt_space_reaches_the_recorder_without_requesting_a_system_menu() {
    let directory = tempfile::tempdir().unwrap();
    let profile = directory.path().join("webview-profile");
    let mut context = tauri::generate_context!();
    context.config_mut().identifier = "dev.bbar.shortcut-recording-test".into();
    context.config_mut().app.windows.clear();
    MENU_REQUESTED.store(false, Ordering::SeqCst);
    let (report, result) = std::sync::mpsc::channel();
    let application = tauri::Builder::default()
        .any_thread()
        .manage(Recorder::default())
        .setup(move |app| {
            let (recorded, captured) = std::sync::mpsc::channel();
            let window = WebviewWindowBuilder::new(
                app,
                "main",
                WebviewUrl::External("about:blank".parse().unwrap()),
            )
            .title("bBar 快捷键录入测试")
            .inner_size(480.0, 160.0)
            .decorations(false)
            .data_directory(profile)
            .build()?;
            let hwnd = HWND(window.hwnd()?.0);
            assert!(unsafe { SetWindowSubclass(hwnd, Some(observe_menu), 9081, 0) }.as_bool());
            let view = app.get_webview("main").unwrap();
            attach(&view).map_err(std::io::Error::other)?;
            window.listen("shortcut-recorded", move |event| {
                let _ = recorded.send(event.payload().to_owned());
            });
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                let check = || -> Result<serde_json::Value> {
                    window.set_focus().map_err(|error| error.to_string())?;
                    view.set_focus().map_err(|error| error.to_string())?;
                    std::thread::sleep(Duration::from_millis(250));
                    set_shortcut_recording(handle.clone(), view.clone(), true)?;
                    if !handle.state::<Recorder>().0.lock().unwrap().active {
                        return Err("test window did not gain focus".into());
                    }
                    send_keys(&[(VK_MENU, false), (VK_SPACE, false)])?;
                    let payload = captured
                        .recv_timeout(Duration::from_secs(5))
                        .map_err(|error| error.to_string())?;
                    // The input blurs as soon as the shortcut is recorded, before physical key-up.
                    set_shortcut_recording(handle.clone(), view, false)?;
                    send_keys(&[
                        (VK_SPACE, false),
                        (VK_SPACE, false),
                        (VK_SPACE, true),
                        (VK_MENU, true),
                    ])?;
                    std::thread::sleep(Duration::from_millis(150));
                    if MENU_REQUESTED.load(Ordering::SeqCst) {
                        return Err("Alt+Space requested the native system menu".into());
                    }
                    if captured.try_recv().is_ok() {
                        return Err("held keys recorded the shortcut more than once".into());
                    }
                    // Outside recording the original native shortcut must still work.
                    send_keys(&[
                        (VK_MENU, false),
                        (VK_SPACE, false),
                        (VK_SPACE, true),
                        (VK_MENU, true),
                    ])?;
                    std::thread::sleep(Duration::from_millis(150));
                    if !MENU_REQUESTED.load(Ordering::SeqCst) || captured.try_recv().is_ok() {
                        return Err("normal Alt+Space behavior was not restored".into());
                    }
                    serde_json::from_str(&payload).map_err(|error| error.to_string())
                };
                let outcome = check();
                let _ = send_keys(&[(VK_SPACE, true), (VK_MENU, true)]);
                let _ = report.send(outcome);
                handle.exit(0);
            });
            Ok(())
        })
        .build(context)
        .unwrap();
    application.run_return(|_, _| {});
    let payload = result
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
        .unwrap();
    assert_eq!(payload["code"], "Space");
    assert_eq!(payload["altKey"], true);
    assert_eq!(payload["ctrlKey"], false);
    assert_eq!(payload["shiftKey"], false);
}
