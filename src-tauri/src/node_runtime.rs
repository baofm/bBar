//! External Node.js runtimes. No shell, downloads, or dependency installation.
use crate::{
    commands::AppState,
    models::{NativeRuntime, PluginRecord},
    storage::Result,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, Webview};

const PROBE: &str = "process.stdout.write(JSON.stringify({version:process.versions.node,path:process.execPath,platform:process.platform,arch:process.arch,name:process.release.name}));";

fn node_target() -> (&'static str, &'static str) {
    (
        if cfg!(target_os = "macos") {
            "darwin"
        } else {
            "win32"
        },
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            "arm64"
        } else {
            "x64"
        },
    )
}
fn executable_name() -> &'static str {
    if cfg!(windows) { "node.exe" } else { "node" }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Runtime {
    pub path: String,
    pub version: String,
    pub platform: String,
    pub arch: String,
    name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Configuration {
    configured_path: Option<String>,
    inherited_path: Option<String>,
    required: Option<String>,
    available: bool,
    runtime: Option<Runtime>,
    message: String,
}

pub fn is_node(record: &PluginRecord) -> bool {
    record
        .manifest
        .native
        .as_ref()
        .is_some_and(|n| n.runtime == NativeRuntime::Node)
}

// Rust canonicalize returns extended Windows paths. Node's CommonJS entry
// resolver can reject a verbatim drive prefix (EISDIR on `D:`). Keep the checked
// absolute target, but express disk/UNC prefixes in their regular Win32 form.
pub fn program_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        use std::{
            ffi::OsString,
            path::{Component, Prefix},
        };
        let mut components = path.components();
        if let Some(Component::Prefix(prefix)) = components.next() {
            let mut value = match prefix.kind() {
                Prefix::VerbatimDisk(drive) => OsString::from(format!("{}:", drive as char)),
                Prefix::VerbatimUNC(server, share) => {
                    let mut value = OsString::from("\\\\");
                    value.push(server);
                    value.push("\\");
                    value.push(share);
                    value
                }
                _ => return path.to_path_buf(),
            };
            value.push(components.as_path());
            return PathBuf::from(value);
        }
    }
    path.to_path_buf()
}

// Also clear NODE_OPTIONS for the backend: system-wide preload/inspect flags must
// not inject code or open a debugger into plugins or the runtime probe.
pub fn clean_environment(command: &mut Command) {
    command
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH")
        .env_remove("NODE_REPL_EXTERNAL_MODULE");
}

fn probe(path: &Path, timeout: Duration) -> Result<Runtime> {
    if !path.is_absolute() || !path.is_file() {
        return Err(format!(
            "Node.js 程序路径不存在，请重新选择 {}",
            executable_name()
        ));
    }
    let mut output = tempfile::tempfile().map_err(|e| e.to_string())?;
    let mut command = Command::new(path);
    command
        .args(["--eval", PROBE])
        .stdin(Stdio::null())
        .stdout(output.try_clone().map_err(|e| e.to_string())?)
        .stderr(Stdio::null());
    clean_environment(&mut command);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("无法启动 Node.js：{e}"))?;
    let started = Instant::now();
    let result = loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                break if status.success() {
                    Ok(())
                } else {
                    Err("所选程序未能返回 Node.js 版本".into())
                };
            }
            Err(error) => break Err(error.to_string()),
            Ok(None) => (),
        }
        if started.elapsed() >= timeout
            || output
                .metadata()
                .map(|m| m.len() > 16 * 1024)
                .unwrap_or(true)
        {
            break Err("Node.js 检测超时或输出无效，请检查程序路径".into());
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    // Reap the probe even on timeout; never leave a hidden detection process.
    let _ = child.kill();
    let _ = child.wait();
    result?;
    output.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    output
        .take(16 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let runtime: Runtime =
        serde_json::from_slice(&bytes).map_err(|_| "所选程序不是可用的 Node.js".to_string())?;
    if runtime.name != "node" || !Path::new(&runtime.path).is_absolute() {
        return Err("所选程序不是可用的 Node.js".into());
    }
    node_semver::Version::parse(&runtime.version).map_err(|_| "Node.js 版本无效".to_string())?;
    Ok(runtime)
}

fn compatible(runtime: &Runtime, required: Option<&str>) -> Result<()> {
    let (platform, arch) = node_target();
    if runtime.platform != platform || runtime.arch != arch {
        return Err(format!(
            "需要 {platform} {arch} Node.js，当前为 {} {}",
            runtime.platform, runtime.arch
        ));
    }
    let version = node_semver::Version::parse(&runtime.version).map_err(|e| e.to_string())?;
    if version.major < 22 {
        return Err(format!(
            "bBar 的 Node.js 后台要求 Node.js 22 或更高版本，当前为 {}",
            runtime.version
        ));
    }
    if let Some(required) = required {
        let range = node_semver::Range::parse(required).map_err(|e| e.to_string())?;
        if !version.satisfies(&range) {
            return Err(format!(
                "插件需要 Node.js {required}，当前检测到 {}。请选择兼容版本。",
                runtime.version
            ));
        }
    }
    Ok(())
}

#[cfg(windows)]
fn registry_paths() -> Vec<std::ffi::OsString> {
    use windows::{Win32::System::Registry::*, core::w};
    let mut result = Vec::new();
    for (key, subkey) in [
        (HKEY_CURRENT_USER, w!("Environment")),
        (
            HKEY_LOCAL_MACHINE,
            w!("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment"),
        ),
    ] {
        let mut bytes = 0u32;
        unsafe {
            let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
            if RegGetValueW(key, subkey, w!("Path"), flags, None, None, Some(&mut bytes)).is_ok()
                && bytes <= 128 * 1024
            {
                let mut buffer = vec![0u16; (bytes as usize / 2) + 1];
                if RegGetValueW(
                    key,
                    subkey,
                    w!("Path"),
                    flags,
                    None,
                    Some(buffer.as_mut_ptr().cast()),
                    Some(&mut bytes),
                )
                .is_ok()
                {
                    use std::os::windows::ffi::OsStringExt;
                    let end = buffer.iter().position(|v| *v == 0).unwrap_or(buffer.len());
                    result.push(std::ffi::OsString::from_wide(&buffer[..end]));
                }
            }
        }
    }
    result
}

fn candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    // Read current registry PATH as well as the inherited process PATH so a newly
    // installed runtime can be found without restarting bBar.
    #[cfg(windows)]
    for value in registry_paths() {
        paths.extend(std::env::split_paths(&value));
    }
    if let Some(value) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&value));
    }
    #[cfg(windows)]
    for variable in ["ProgramW6432", "ProgramFiles", "LOCALAPPDATA", "APPDATA"] {
        if let Some(value) = std::env::var_os(variable) {
            paths.push(PathBuf::from(value).join("nodejs"));
        }
    }
    // Finder-launched applications usually don't inherit shell/Homebrew PATH.
    #[cfg(target_os = "macos")]
    paths.extend(
        [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/opt/homebrew/opt/node@22/bin",
            "/usr/local/opt/node@22/bin",
            "/opt/homebrew/opt/node@24/bin",
            "/usr/local/opt/node@24/bin",
        ]
        .map(PathBuf::from),
    );
    let mut seen = HashSet::new();
    paths
        .into_iter()
        .filter(|p| p.is_absolute())
        .map(|p| p.join(executable_name()))
        .filter(|p| {
            p.is_file()
                && seen.insert(if cfg!(windows) {
                    p.to_string_lossy().to_lowercase()
                } else {
                    p.to_string_lossy().into_owned()
                })
        })
        .take(16)
        .collect()
}

fn detect(paths: &[PathBuf], required: Option<&str>) -> (Option<Runtime>, Result<()>) {
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut first = None;
    let (platform, arch) = node_target();
    let mut failure = format!(
        "未找到 Node.js。请安装兼容的 {platform} {arch} 版本，或选择已有的 {}。",
        executable_name()
    );
    for path in paths {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match probe(path, remaining.min(Duration::from_secs(2))) {
            Ok(runtime) => match compatible(&runtime, required) {
                Ok(()) => return (Some(runtime), Ok(())),
                Err(error) => {
                    if first.is_none() {
                        failure = error;
                        first = Some(runtime);
                    }
                }
            },
            Err(error) => {
                if first.is_none() {
                    failure = error;
                }
            }
        }
    }
    (first, Err(failure))
}

fn configuration(app: &AppHandle, id: Option<&str>) -> Result<Configuration> {
    let (configured_path, inherited_path, required) = {
        let state = app.state::<AppState>();
        let store = state.store.lock().unwrap();
        if let Some(id) = id {
            let record = store
                .plugins()?
                .iter()
                .find(|p| p.manifest.id == id)
                .cloned()
                .ok_or("插件不存在")?;
            if !is_node(&record) {
                return Err("此插件未声明 Node.js 后台".into());
            }
            (
                store.plugin_runtime_settings(id)?.node_path,
                store.settings.node_path.clone(),
                record.manifest.engines.node,
            )
        } else {
            (store.settings.node_path.clone(), None, None)
        }
    };
    let paths = configured_path
        .as_ref()
        .or(inherited_path.as_ref())
        .map(|p| vec![PathBuf::from(p)])
        .unwrap_or_else(candidates);
    let (runtime, result) = detect(&paths, required.as_deref());
    Ok(Configuration {
        configured_path,
        inherited_path,
        required,
        available: result.is_ok(),
        runtime,
        message: result.err().unwrap_or_else(|| "Node.js 已可用".into()),
    })
}

pub fn resolve(app: &AppHandle, record: &PluginRecord) -> Result<Runtime> {
    let config = configuration(app, Some(&record.manifest.id))?;
    if !config.available {
        return Err(config.message);
    }
    config.runtime.ok_or_else(|| "未找到 Node.js".into())
}

fn authorize(app: &AppHandle, webview: &Webview, id: Option<&str>) -> Result<()> {
    if crate::commands::host(webview).is_ok() {
        return Ok(());
    }
    let state = app.state::<AppState>();
    if id.is_some_and(|id| {
        state
            .active
            .lock()
            .unwrap()
            .values()
            .any(|active| active.plugin_id == id && active.shell_label == webview.label())
    }) {
        return Ok(());
    }
    Err("仅设置界面或此插件的宿主窗口可配置 Node.js".into())
}

#[tauri::command]
pub async fn get_node_runtime(
    app: AppHandle,
    webview: Webview,
    plugin_id: Option<String>,
) -> Result<Configuration> {
    authorize(&app, &webview, plugin_id.as_deref())?;
    tauri::async_runtime::spawn_blocking(move || configuration(&app, plugin_id.as_deref()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn configure_node_runtime(
    app: AppHandle,
    webview: Webview,
    plugin_id: Option<String>,
    path: Option<String>,
) -> Result<Configuration> {
    authorize(&app, &webview, plugin_id.as_deref())?;
    tauri::async_runtime::spawn_blocking(move || {
        let selected = path
            .map(|p| p.trim().trim_matches('"').to_string())
            .filter(|p| !p.is_empty());
        let runtime = selected
            .as_ref()
            .map(|p| probe(Path::new(p), Duration::from_secs(2)))
            .transpose()?;
        let state = app.state::<AppState>();
        {
            // Share the normal settings lock so an in-flight general-settings
            // save cannot restore an old global Node path after this save.
            let panel = app.state::<crate::super_panel::PanelState>();
            let _settings_mutation = plugin_id.is_none().then(|| panel.mutation.lock().unwrap());
            let _plugin_mutation = plugin_id
                .as_ref()
                .map(|_| state.plugin_mutation.lock().unwrap());
            authorize(&app, &webview, plugin_id.as_deref())?;
            let mut store = state.store.lock().unwrap();
            if let Some(id) = plugin_id.as_deref() {
                let record = store
                    .plugins()?
                    .iter()
                    .find(|p| p.manifest.id == id)
                    .cloned()
                    .ok_or("插件不存在")?;
                if !is_node(&record) {
                    return Err("此插件未声明 Node.js 后台".into());
                }
                if let Some(runtime) = &runtime {
                    compatible(runtime, record.manifest.engines.node.as_deref())?;
                }
                let mut settings = store.plugin_runtime_settings(id)?;
                settings.node_path = runtime.as_ref().map(|r| r.path.clone());
                store.set_plugin_runtime_settings(id, &settings)?;
            } else {
                if let Some(runtime) = &runtime {
                    compatible(runtime, None)?;
                }
                let mut settings = store.settings.clone();
                settings.node_path = runtime.as_ref().map(|r| r.path.clone());
                store.save_settings(settings)?;
            }
        }
        // Running backends keep their version; changes take effect on next start.
        configuration(&app, plugin_id.as_deref())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn choose_node_runtime(
    app: AppHandle,
    webview: Webview,
    plugin_id: Option<String>,
) -> Result<Option<Configuration>> {
    authorize(&app, &webview, plugin_id.as_deref())?;
    let parent = webview.window();
    let _hold = crate::windows::sessions::hold(&app, parent.label(), "dialog");
    let dialog = rfd::AsyncFileDialog::new()
        .set_parent(&parent)
        .set_title(format!("选择 Node.js 程序（{}）", executable_name()));
    #[cfg(windows)]
    let dialog = dialog.add_filter("Node.js 程序", &["exe"]);
    let file = dialog.pick_file().await;
    match file {
        Some(file) => configure_node_runtime(
            app,
            webview,
            plugin_id,
            Some(file.path().to_string_lossy().into_owned()),
        )
        .await
        .map(Some),
        None => Ok(None),
    }
}

#[tauri::command]
pub fn open_node_download(
    app: AppHandle,
    webview: Webview,
    plugin_id: Option<String>,
) -> Result<()> {
    authorize(&app, &webview, plugin_id.as_deref())?;
    crate::desktop_context::open_url("https://nodejs.org/en/download").map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn runtime(version: &str) -> Runtime {
        Runtime {
            version: version.into(),
            path: "C:\\node.exe".into(),
            platform: node_target().0.into(),
            arch: node_target().1.into(),
            name: "node".into(),
        }
    }
    #[test]
    fn npm_ranges_and_host_floor_are_both_enforced() {
        assert!(compatible(&runtime("24.1.0"), Some(">=22 <25")).is_ok());
        assert!(compatible(&runtime("24.1.0"), Some("^22.0.0")).is_err());
        assert!(compatible(&runtime("24.1.0"), Some("22.x || 24.x")).is_ok());
        assert!(compatible(&runtime("22.1.1"), Some("22.1.0")).is_err());
        assert!(compatible(&runtime("20.1.0"), Some("*")).is_err());
        let mut wrong_arch = runtime("24.1.0");
        wrong_arch.arch = "ia32".into();
        assert!(compatible(&wrong_arch, None).is_err());
    }
    #[test]
    fn missing_or_relative_programs_are_not_executed() {
        assert!(probe(Path::new("node.exe"), Duration::from_secs(1)).is_err());
        assert!(detect(&[], None).1.unwrap_err().contains("未找到"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires an installed macOS Node.js 22+ runtime"]
    fn installed_node_matches_host_and_rejects_wrong_platform() {
        let (runtime, result) = detect(&candidates(), Some(">=22"));
        result.unwrap();
        let mut runtime = runtime.unwrap();
        assert_eq!(runtime.platform, "darwin");
        assert!(Path::new(&runtime.path).is_absolute());
        runtime.platform = "win32".into();
        assert!(compatible(&runtime, None).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn node_program_paths_preserve_unicode_spaces_and_unc_targets() {
        assert_eq!(
            program_path(Path::new(r"\\?\D:\插件 空格\backend.cjs")),
            PathBuf::from(r"D:\插件 空格\backend.cjs")
        );
        assert_eq!(
            program_path(Path::new(r"\\?\UNC\server\share\插件\backend.cjs")),
            PathBuf::from(r"\\server\share\插件\backend.cjs")
        );
        assert_eq!(
            program_path(Path::new(r"D:\normal\backend.cjs")),
            PathBuf::from(r"D:\normal\backend.cjs")
        );
    }
}
