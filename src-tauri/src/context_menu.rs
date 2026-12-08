use crate::models::{CommandItem, CommandMenuAction, CommandMenuItem, CommandMenuSource};
use std::path::Path;

pub fn items(
    command: &CommandItem,
    source: CommandMenuSource,
    pinned: bool,
    recent: bool,
    application_path: Option<&Path>,
) -> Vec<CommandMenuItem> {
    use CommandMenuAction::*;
    if !["app", "builtin", "plugin"].contains(&command.kind.as_str()) {
        return Vec::new();
    }
    let mut items = Vec::new();
    if source == CommandMenuSource::Recent && recent {
        items.push(CommandMenuItem {
            action: RemoveRecent,
            label: "从\"使用记录\"中删除",
        });
    }
    items.push(if pinned {
        CommandMenuItem {
            action: Unpin,
            label: "取消固定\"搜索框\"",
        }
    } else {
        CommandMenuItem {
            action: Pin,
            label: "固定到\"搜索框\"",
        }
    });
    if command.kind == "app"
        && let Some(path) = application_path.filter(|path| {
            path.is_absolute()
                && (path.is_file()
                    || (cfg!(target_os = "macos")
                        && path.is_dir()
                        && path
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))))
        })
    {
        items.push(CommandMenuItem {
            action: Reveal,
            label: "打开文件位置",
        });
        if cfg!(windows)
            && path.extension().is_some_and(|extension| {
                extension.eq_ignore_ascii_case("exe") || extension.eq_ignore_ascii_case("lnk")
            })
        {
            items.push(CommandMenuItem {
                action: RunAsAdmin,
                label: "以管理员身份打开",
            });
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(kind: &str) -> CommandItem {
        CommandItem {
            id: "test".into(),
            title: "测试".into(),
            subtitle: String::new(),
            kind: kind.into(),
            icon: None,
            keywords: Vec::new(),
        }
    }

    #[test]
    fn system_commands_only_offer_relevant_pin_and_history_actions() {
        let command = command("builtin");
        let actions = |source, pinned, recent| {
            items(&command, source, pinned, recent, None)
                .into_iter()
                .map(|item| item.action)
                .collect::<Vec<_>>()
        };
        use CommandMenuAction::*;
        use CommandMenuSource::*;
        assert_eq!(actions(Other, false, true), vec![Pin]);
        assert_eq!(actions(Recent, false, true), vec![RemoveRecent, Pin]);
        assert_eq!(actions(Recent, true, true), vec![RemoveRecent, Unpin]);
        assert_eq!(actions(Recent, false, false), vec![Pin]);
        assert_eq!(actions(Other, true, false), vec![Unpin]);
    }

    #[test]
    fn desktop_apps_use_existing_catalog_files_and_elevation_requires_executable_types() {
        let directory = tempfile::tempdir().unwrap();
        let app = command("app");
        for extension in ["exe", "LNK", "url"] {
            let file = directory.path().join(format!("应用.{extension}"));
            std::fs::write(&file, "fixture").unwrap();
            let menu = items(&app, CommandMenuSource::Recent, false, true, Some(&file));
            assert!(
                menu.iter()
                    .any(|item| item.action == CommandMenuAction::Reveal)
            );
            assert_eq!(
                menu.iter()
                    .any(|item| item.action == CommandMenuAction::RunAsAdmin),
                cfg!(windows) && extension != "url"
            );
            std::fs::remove_file(&file).unwrap();
            assert_eq!(
                items(&app, CommandMenuSource::Other, false, true, Some(&file)).len(),
                1
            );
        }
        let store_app = Path::new(r"shell:AppsFolder\test!App");
        assert_eq!(
            items(
                &app,
                CommandMenuSource::Other,
                false,
                false,
                Some(store_app)
            )
            .len(),
            1
        );
        for kind in ["file", "directory", "calculator"] {
            assert!(items(&command(kind), CommandMenuSource::Other, false, false, None).is_empty());
        }
    }
}
