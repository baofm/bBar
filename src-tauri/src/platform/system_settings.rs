//! macOS 13+ System Settings panes. Only expose installed Apple extensions.
use crate::{apps, models::CommandItem, storage::Result};
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSString, NSURL};
use std::{path::Path, sync::LazyLock};

#[derive(serde::Deserialize)]
struct Pane {
    id: String,
    title: String,
    aliases: Vec<String>,
    extension: String,
}

static PANES: LazyLock<Vec<Pane>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../catalog/macos-system.json"))
        .expect("macOS system command catalog must be valid")
});

pub struct Target(String);

static COMMANDS: LazyLock<Vec<(CommandItem, Target)>> = LazyLock::new(|| {
    let icon = apps::icon(Path::new("/System/Applications/System Settings.app")).map(Into::into);
    PANES
        .iter()
        .filter_map(|pane| {
            let info = Path::new("/System/Library/ExtensionKit/Extensions")
                .join(format!("{}.appex", pane.extension))
                .join("Contents/Info.plist");
            let plist = plist::Value::from_file(info).ok()?;
            let bundle = plist
                .as_dictionary()?
                .get("CFBundleIdentifier")?
                .as_string()?;
            if !bundle.starts_with("com.apple.")
                || !bundle
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
            {
                return None;
            }
            let item = CommandItem {
                id: format!("system:settings:macos-{}", pane.id),
                title: pane.title.clone(),
                subtitle: "macOS 系统设置".into(),
                kind: "builtin".into(),
                icon: icon.clone(),
                keywords: pane.aliases.clone(),
            };
            Some((item, Target(format!("x-apple.systempreferences:{bundle}"))))
        })
        .collect()
});

pub fn commands() -> Vec<CommandItem> {
    COMMANDS.iter().map(|(item, _)| item.clone()).collect()
}

pub fn target(id: &str) -> Result<&'static Target> {
    COMMANDS
        .iter()
        .find(|(item, _)| item.id == id)
        .map(|(_, target)| target)
        .ok_or_else(|| "系统设置入口不存在".into())
}

pub fn open(target: &Target) -> Result<()> {
    objc2::rc::autoreleasepool(|_| {
        let url = NSURL::URLWithString(&NSString::from_str(&target.0)).ok_or("系统设置链接无效")?;
        if NSWorkspace::sharedWorkspace().openURL(&url) {
            Ok(())
        } else {
            Err("macOS 无法打开此系统设置".into())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_use_installed_panes_and_reject_arbitrary_urls() {
        let mut ids = std::collections::HashSet::new();
        for pane in PANES.iter() {
            assert!(ids.insert(&pane.id));
            assert!(!pane.title.is_empty() && !pane.aliases.is_empty());
            assert!(pane.extension.bytes().all(|b| b.is_ascii_alphanumeric()));
        }
        for invalid in [
            "system:settings:display",
            "system:settings:macos-display?x",
            "x-apple.systempreferences:com.apple.Sound-Settings.extension",
        ] {
            assert!(target(invalid).is_err());
        }
        let commands = commands();
        for (query, key) in [
            ("显示器", "display"),
            ("shengyin", "sound"),
            ("bluetooth", "bluetooth"),
        ] {
            let id = format!("system:settings:macos-{key}");
            let results = crate::search::search(query, &commands, &[], &[], &[]);
            assert_eq!(results.first().map(|result| &result.command.id), Some(&id));
            let target = target(&id).unwrap();
            assert!(target.0.starts_with("x-apple.systempreferences:com.apple."));
        }
    }
}
