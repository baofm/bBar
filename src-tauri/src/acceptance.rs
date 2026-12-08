use serde::Deserialize;
use std::{
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
};

static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();

#[cfg(windows)]
pub fn observe_launcher_memory(level: i32) {
    if let Some(directory) = DIRECTORY.get() {
        let _ = fs::write(
            directory.join("launcher-memory.json"),
            serde_json::json!({ "level": level }).to_string(),
        );
    }
}

#[cfg(windows)]
pub fn observe_host_visibility(label: &str, visible: bool) {
    if let Some(directory) = DIRECTORY.get() {
        let _ = fs::write(
            directory.join(format!("{label}.visibility.json")),
            serde_json::json!({ "visible": visible }).to_string(),
        );
    }
}

// One-shot browser probes, only compiled in explicitly isolated Debug review builds.
pub fn browser_fault(stage: &str, id: &str) -> bool {
    DIRECTORY.get().is_some_and(|directory| {
        fs::remove_file(directory.join(format!("browser-{stage}-{id}"))).is_ok()
    })
}

pub fn browser_test_url(url: &tauri::Url) -> bool {
    DIRECTORY
        .get()
        .and_then(|directory| fs::read_to_string(directory.join("browser-origin")).ok())
        .is_some_and(|origin| {
            url.origin().ascii_serialization() == origin.trim()
                && url.host_str() == Some("127.0.0.1")
        })
}

#[cfg(windows)]
pub fn observe_browser(view: &tauri::Webview) {
    let Some(directory) = DIRECTORY.get() else {
        return;
    };
    let path = directory.join(format!("{}.browser.json", view.label()));
    let _ = view.with_webview(move |platform| {
        use windows_core::Interface;
        use webview2_com::{CoTaskMemPWSTR, Microsoft::Web::WebView2::Win32::*};
        let result = (|| unsafe {
            let core = platform.controller().CoreWebView2()?;
            let profile = core.cast::<ICoreWebView2_13>()?.Profile()?;
            let mut name = windows_core::PWSTR::null();
            let mut path = windows_core::PWSTR::null();
            profile.ProfileName(&mut name)?;
            let name = CoTaskMemPWSTR::from(name);
            profile.ProfilePath(&mut path)?;
            let path = CoTaskMemPWSTR::from(path);
            let mut pid = 0;
            core.BrowserProcessId(&mut pid)?;
            Ok::<_, windows_core::Error>(serde_json::json!({"name":name.to_string(),"path":path.to_string(),"browserPid":pid}))
        })();
        if let Ok(value) = result { let _ = fs::write(path, value.to_string()); }
    });
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ArmedCheckpoint {
    phase: String,
    plugin_id: String,
}

pub fn configure(identifier: &str, data_dir: &Path) {
    if identifier.starts_with("dev.bbar.review") {
        DIRECTORY
            .set(data_dir.join(".acceptance"))
            .expect("acceptance directory is configured once");
    }
}

// Review-only scheduling probe: let the runner put a synchronous UI status query
// behind the native-process lock before startup continues. Never waits indefinitely.
pub fn pause_native_start(plugin_id: &str) -> Result<(), String> {
    let Some(directory) = DIRECTORY.get() else {
        return Ok(());
    };
    let armed = directory.join("native-start.json");
    let bytes = match fs::read(&armed) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    let observation: SessionObservation =
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    if observation.plugin_id != plugin_id {
        return Ok(());
    }
    fs::remove_file(armed).map_err(|error| error.to_string())?;
    fs::write(
        directory.join("native-start.reached"),
        std::process::id().to_string(),
    )
    .map_err(|error| error.to_string())?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !directory.join("native-start.release").exists() {
        if std::time::Instant::now() >= deadline {
            return Err("native start probe timed out".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Ok(())
}

pub fn observe_native_status() -> Result<(), String> {
    if let Some(directory) = DIRECTORY.get()
        && directory.join("native-start.reached").exists()
        && !directory.join("native-start.release").exists()
    {
        fs::write(directory.join("native-start.status-entered"), b"entered")
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

// Review-only interleaving: pause a selected operation while the runner issues
// another real IPC request. Production builds never contain these checkpoints.
pub fn pause_concurrency(phase: &str, plugin_id: &str) -> Result<(), String> {
    let Some(directory) = DIRECTORY.get() else {
        return Ok(());
    };
    let path = directory.join("concurrency.json");
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    let armed: ArmedCheckpoint = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if armed.phase != phase || armed.plugin_id != plugin_id {
        return Ok(());
    }
    fs::remove_file(path).map_err(|e| e.to_string())?;
    fs::write(directory.join("concurrency.reached"), phase).map_err(|e| e.to_string())?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !directory.join("concurrency.release").exists() {
        if std::time::Instant::now() >= deadline {
            return Err(format!("concurrency probe timed out: {phase}"));
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    Ok(())
}

pub fn observe_concurrency(phase: &str) -> Result<(), String> {
    if let Some(directory) = DIRECTORY.get()
        && directory.join("concurrency.reached").exists()
        && !directory.join("concurrency.release").exists()
    {
        fs::write(directory.join(format!("concurrency.{phase}")), b"entered")
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn checkpoint(phase: &str, plugin_id: &str) -> Result<(), String> {
    let Some(directory) = DIRECTORY.get() else {
        return Ok(());
    };
    let bytes = match fs::read(directory.join("armed.json")) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("acceptance checkpoint: {error}")),
    };
    let armed: ArmedCheckpoint = serde_json::from_slice(&bytes)
        .map_err(|error| format!("acceptance checkpoint: {error}"))?;
    if armed.phase != phase || armed.plugin_id != plugin_id {
        return Ok(());
    }
    let reached = serde_json::to_vec(&serde_json::json!({
        "phase": phase,
        "pluginId": plugin_id,
        "pid": std::process::id(),
    }))
    .map_err(|error| error.to_string())?;
    let temporary = directory.join("reached.tmp");
    let mut output = fs::File::create(&temporary).map_err(|error| error.to_string())?;
    output
        .write_all(&reached)
        .and_then(|()| output.sync_all())
        .map_err(|error| error.to_string())?;
    drop(output);
    fs::rename(temporary, directory.join("reached.json")).map_err(|error| error.to_string())?;
    // The runner terminates this exact host PID, then exercises normal startup recovery.
    loop {
        std::thread::park();
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WindowFault {
    phase: String,
    token: String,
}

pub fn take_window_fault(phase: &str, token: &str) -> Result<bool, String> {
    let Some(directory) = DIRECTORY.get() else {
        return Ok(false);
    };
    let path = directory.join("window-fault.json");
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.to_string()),
    };
    let fault: WindowFault = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    if fault.phase != phase || fault.token != token {
        return Ok(false);
    }
    fs::remove_file(path).map_err(|error| error.to_string())?;
    Ok(true)
}

#[cfg(windows)]
pub fn prepare_reparent_failure(
    page: &tauri::Webview,
    destination: &tauri::Window,
) -> Result<(), String> {
    use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::SetParent};

    let target = destination.hwnd().map_err(|error| error.to_string())?.0 as isize;
    let (sender, receiver) = std::sync::mpsc::channel();
    page.with_webview(move |platform| {
        let prepare = || -> Result<(), String> {
            let mut page_container = Default::default();
            unsafe {
                platform
                    .controller()
                    .ParentWindow(&mut page_container)
                    .map_err(|error| error.to_string())?;
                // This newly created hidden review window becomes a child of the original
                // WebView container. Wry's subsequent real SetParent must reject the cycle.
                SetParent(HWND(target as *mut _), Some(HWND(page_container.0)))
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        };
        let _ = sender.send(prepare());
    })
    .map_err(|error| error.to_string())?;
    receiver.recv().map_err(|error| error.to_string())?
}

pub fn resource_counts(active: &crate::models::ActivePlugin) -> serde_json::Value {
    serde_json::json!({
        "fileHandles": active.files.count(),
        "requestReservations": active.requests.count(),
        "cancelled": active.cancellation.is_cancelled(),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SessionObservation {
    plugin_id: String,
}

pub fn observe_closed_session(
    token: &str,
    active: &crate::models::ActivePlugin,
    before: serde_json::Value,
) -> Result<(), String> {
    let Some(directory) = DIRECTORY.get() else {
        return Ok(());
    };
    let bytes = match fs::read(directory.join("observe-sessions.json")) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    let observation: SessionObservation =
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    if observation.plugin_id != active.plugin_id {
        return Ok(());
    }
    let record = serde_json::json!({
        "token": token,
        "pluginId": active.plugin_id,
        "pid": std::process::id(),
        "before": before,
        "after": resource_counts(active),
    });
    let mut output = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(directory.join("closed-sessions.jsonl"))
        .map_err(|error| error.to_string())?;
    writeln!(output, "{record}").map_err(|error| error.to_string())
}
