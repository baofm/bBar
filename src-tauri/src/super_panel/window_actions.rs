use crate::{models::CommandItem, storage::Result, system_context::WindowContext};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub title: String,
    pub icon: Option<String>,
    pub directory: Option<String>,
}

#[derive(Clone)]
pub struct Action {
    pub item: CommandItem,
    executable: PathBuf,
    arguments: Vec<String>,
    #[cfg(windows)]
    console: bool,
}

pub fn capture(
    mut context: Option<WindowContext>,
) -> (Option<WindowContext>, Option<Source>, Vec<Action>) {
    let Some(window) = context.as_mut() else {
        return (None, None, vec![]);
    };
    #[cfg(any(windows, target_os = "macos"))]
    if window.app.eq_ignore_ascii_case("explorer.exe")
        || (cfg!(target_os = "macos")
            && Path::new(&window.path)
                .file_name()
                .is_some_and(|name| name == "Finder"))
    {
        window.explorer_directory = crate::desktop_context::explorer_directory(window)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned));
    }
    let source = Source {
        title: if window.app.eq_ignore_ascii_case("explorer.exe") {
            "Windows 资源管理器".into()
        } else {
            window.app.trim_end_matches(".exe").to_owned()
        },
        icon: crate::apps::icon(Path::new(&window.path)),
        directory: window.explorer_directory.clone(),
    };
    let actions = window
        .explorer_directory
        .as_deref()
        .map(directory_actions)
        .unwrap_or_default();
    (context, Some(source), actions)
}

#[cfg(windows)]
fn directory_actions(directory: &str) -> Vec<Action> {
    let mut actions = vec![];
    let mut add =
        |id: &str, title: &str, executable: Option<PathBuf>, arguments: Vec<String>, console| {
            if let Some(executable) = executable.filter(|path| path.is_file()) {
                // CMD treats a forward slash in argv[0] as a switch. Normalize
                // known executable paths before building either launch form.
                let executable: PathBuf = executable.components().collect();
                actions.push(Action {
                    item: CommandItem {
                        id: format!("panel:window:{id}"),
                        title: title.into(),
                        subtitle: directory.into(),
                        kind: "app".into(),
                        icon: crate::apps::icon(&executable).map(Into::into),
                        keywords: vec![],
                    },
                    executable,
                    arguments,
                    console,
                });
            }
        };
    let system = std::env::var_os("SystemRoot").map(PathBuf::from);
    add(
        "cmd",
        "CMD 中打开",
        system.as_ref().map(|root| root.join("System32/cmd.exe")),
        vec!["/D".into(), "/K".into()],
        true,
    );
    let code = find_program(&["Code.exe", "../Code.exe"])
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA")
                .map(|root| PathBuf::from(root).join("Programs/Microsoft VS Code/Code.exe"))
                .filter(|path| path.is_file())
        })
        .or_else(|| {
            std::env::var_os("ProgramFiles")
                .map(|root| PathBuf::from(root).join("Microsoft VS Code/Code.exe"))
                .filter(|path| path.is_file())
        });
    add(
        "vscode",
        "Visual Studio Code 中打开",
        code,
        vec![directory.into()],
        false,
    );
    add(
        "powershell",
        "PowerShell 中打开",
        system.map(|root| root.join("System32/WindowsPowerShell/v1.0/powershell.exe")),
        vec!["-NoLogo".into(), "-NoProfile".into(), "-NoExit".into()],
        true,
    );
    let claude = find_program(&[
        "claude.exe",
        "node_modules/@anthropic-ai/claude-code/bin/claude.exe",
    ])
    .or_else(|| {
        std::env::var_os("USERPROFILE")
            .map(|root| PathBuf::from(root).join(".local/bin/claude.exe"))
            .filter(|path| path.is_file())
    });
    add("claude", "Claude Code 中打开", claude, vec![], true);
    actions
}

pub fn selected_directory_actions(directory: &str) -> Vec<Action> {
    directory_actions(directory)
        .into_iter()
        .map(|mut action| {
            action.item.id = action
                .item
                .id
                .replacen("panel:window:", "panel:selection:", 1);
            action
        })
        .collect()
}

#[cfg(windows)]
fn find_program(names: &[&str]) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|path| path.is_absolute())
        .flat_map(|directory| names.iter().map(move |name| directory.join(name)))
        .find(|path| path.is_file())
}

#[cfg(target_os = "macos")]
fn directory_actions(directory: &str) -> Vec<Action> {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::NSString;
    if !Path::new(directory).is_absolute() || !Path::new(directory).is_dir() {
        return vec![];
    }
    objc2::rc::autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        [
            ("terminal", "在终端中打开", "com.apple.Terminal"),
            (
                "vscode",
                "在 Visual Studio Code 中打开",
                "com.microsoft.VSCode",
            ),
        ]
        .into_iter()
        .filter_map(|(id, title, bundle)| {
            let url =
                workspace.URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle))?;
            let application = url.path()?.to_string();
            let path = Path::new(&application);
            if !path.is_absolute() || !path.is_dir() {
                return None;
            }
            Some(Action {
                item: CommandItem {
                    id: format!("panel:window:{id}"),
                    title: title.into(),
                    subtitle: directory.into(),
                    kind: "app".into(),
                    icon: crate::apps::icon(path).map(Into::into),
                    keywords: vec![],
                },
                executable: "/usr/bin/open".into(),
                arguments: vec!["-a".into(), application, directory.into()],
            })
        })
        .collect()
    })
}

#[cfg(not(any(windows, target_os = "macos")))]
fn directory_actions(_: &str) -> Vec<Action> {
    vec![]
}

impl Action {
    pub fn execute(&self, directory: &str) -> Result<()> {
        if !Path::new(directory).is_dir() {
            return Err("来源文件夹已不存在，请重新打开超级面板".into());
        }
        #[cfg(windows)]
        if self.console {
            return self.start_console(directory);
        }
        #[cfg(windows)]
        {
            let executable = self.executable.to_string_lossy();
            let arguments = join_windows_arguments(&self.arguments);
            if crate::apps::shell_execute_via_explorer(
                &executable,
                (!arguments.is_empty()).then_some(arguments.as_str()),
                Some(directory),
                Some("open"),
                windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL.0,
            )
            .is_ok()
            {
                return Ok(());
            }
            use std::os::windows::process::CommandExt;
            use windows::Win32::System::Threading::CREATE_BREAKAWAY_FROM_JOB;
            if std::process::Command::new(&self.executable)
                .args(&self.arguments)
                .current_dir(directory)
                .creation_flags(CREATE_BREAKAWAY_FROM_JOB.0)
                .spawn()
                .is_ok()
            {
                return Ok(());
            }
        }
        #[cfg(target_os = "macos")]
        {
            // Pass the path as one argv element to LaunchServices, never as shell text.
            let status = std::process::Command::new(&self.executable)
                .args(&self.arguments)
                .status()
                .map_err(|error| format!("{}失败：{error}", self.item.title))?;
            if !status.success() {
                return Err(format!("{}失败：{status}", self.item.title));
            }
        }
        #[cfg(not(target_os = "macos"))]
        std::process::Command::new(&self.executable)
            .args(&self.arguments)
            .current_dir(directory)
            .spawn()
            .map_err(|error| format!("{}失败：{error}", self.item.title))?;
        Ok(())
    }

    #[cfg(windows)]
    fn start_console(&self, directory: &str) -> Result<()> {
        use std::os::windows::ffi::OsStrExt;
        use windows::{
            Win32::{
                Foundation::CloseHandle,
                System::Threading::{
                    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_CONSOLE, CreateProcessW,
                    PROCESS_INFORMATION, STARTUPINFOW,
                },
                UI::WindowsAndMessaging::SW_SHOWNORMAL,
            },
            core::{PCWSTR, PWSTR},
        };
        // Console arguments are fixed host switches. The user directory is passed only
        // as the working directory, never interpreted by CMD or PowerShell as a command.
        let arguments = self.arguments.join(" ");
        if crate::apps::shell_execute_via_explorer(
            &self.executable.to_string_lossy(),
            (!arguments.is_empty()).then_some(arguments.as_str()),
            Some(directory),
            Some("open"),
            SW_SHOWNORMAL.0,
        )
        .is_ok()
        {
            return Ok(());
        }
        let executable: Vec<_> = self
            .executable
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        let directory: Vec<_> = directory.encode_utf16().chain(Some(0)).collect();
        let mut line: Vec<_> = format!("\"{}\" {}", self.executable.display(), arguments)
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let startup = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        let mut process = PROCESS_INFORMATION::default();
        let mut spawn = |flags, cmd_line: &mut Vec<u16>| unsafe {
            // Do not inherit the launcher's redirected/closed standard handles. The
            // new console must provide its own interactive stdin/stdout/stderr.
            CreateProcessW(
                PCWSTR(executable.as_ptr()),
                Some(PWSTR(cmd_line.as_mut_ptr())),
                None,
                None,
                false,
                flags,
                None,
                PCWSTR(directory.as_ptr()),
                &startup,
                &mut process,
            )
        };
        let mut fallback_line = line.clone();
        if spawn(CREATE_NEW_CONSOLE | CREATE_BREAKAWAY_FROM_JOB, &mut line).is_err() {
            spawn(CREATE_NEW_CONSOLE, &mut fallback_line)
                .map_err(|error| format!("{}失败：{error}", self.item.title))?;
        }
        unsafe {
            let _ = CloseHandle(process.hThread);
            let _ = CloseHandle(process.hProcess);
        }
        Ok(())
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn directory_actions_use_launch_services_and_keep_the_path_as_one_argument() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("目录 & 空格 $HOME");
    std::fs::create_dir(&directory).unwrap();
    let path = directory.to_str().unwrap();
    let actions = directory_actions(path);
    let terminal = actions
        .iter()
        .find(|a| a.item.id == "panel:window:terminal")
        .unwrap();
    assert_eq!(terminal.executable, Path::new("/usr/bin/open"));
    assert_eq!(terminal.arguments.len(), 3);
    assert_eq!(terminal.arguments[0], "-a");
    assert_eq!(terminal.arguments[2], path);
    assert!(
        selected_directory_actions(path)
            .iter()
            .any(|a| a.item.id == "panel:selection:terminal")
    );
    std::fs::remove_dir(&directory).unwrap();
    assert!(terminal.execute(path).is_err());
    assert!(directory_actions(path).is_empty());
}

#[cfg(windows)]
fn join_windows_arguments(arguments: &[String]) -> String {
    arguments
        .iter()
        .map(|arg| quote_windows_argument(arg))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(windows)]
fn quote_windows_argument(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| matches!(c, ' ' | '\t' | '"')) {
        return arg.to_owned();
    }
    let mut quoted = String::with_capacity(arg.len() + 2);
    quoted.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                quoted.push('\\');
            }
            quoted.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                quoted.push('\\');
            }
            backslashes = 0;
            quoted.push(ch);
        }
    }
    for _ in 0..(backslashes * 2) {
        quoted.push('\\');
    }
    quoted.push('"');
    quoted
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::os::windows::process::CommandExt;

    #[test]
    fn cmd_path_is_native_and_directory_is_not_a_shell_argument() {
        let directory = r"C:\目录 & 空格 %TEST%";
        let actions = directory_actions(directory);
        let cmd = actions
            .iter()
            .find(|action| action.item.id == "panel:window:cmd")
            .unwrap();
        assert!(!cmd.executable.to_string_lossy().contains('/'));
        assert_eq!(cmd.arguments, ["/D", "/K"]);
        assert_eq!(cmd.item.subtitle, directory);
        let output = std::process::Command::new(&cmd.executable)
            .args(["/D", "/C", "echo", "bbar-window-action"])
            .creation_flags(0x08000000)
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim(),
            "bbar-window-action"
        );
    }

    #[test]
    fn quotes_windows_arguments_with_spaces_and_trailing_backslashes() {
        assert_eq!(quote_windows_argument("/D"), "/D");
        assert_eq!(
            quote_windows_argument(r"C:\目录 & 空格\"),
            r#""C:\目录 & 空格\\""#
        );
        assert_eq!(
            join_windows_arguments(&["--folder".into(), r#"C:\My "Dir""#.into()]),
            r#"--folder "C:\My \"Dir\"""#
        );
    }
}
