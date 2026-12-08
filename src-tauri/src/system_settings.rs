use crate::{apps, models::CommandItem, storage::Result};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

#[derive(Deserialize)]
struct Entry {
    id: String,
    title: String,
    #[serde(default)]
    aliases: Vec<String>,
    target: Target,
    icon: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Target {
    Settings(String),
    SystemFile(String),
}

static CATALOG: LazyLock<Vec<Entry>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("catalog/windows-system.json"))
        .expect("Windows system command catalog must be valid")
});

static COMMANDS: LazyLock<Vec<CommandItem>> = LazyLock::new(|| {
    // Read native icons once, rather than querying the Shell on every keystroke.
    let settings_icon = system_root()
        .ok()
        .and_then(|root| apps::icon(&root.join("ImmersiveControlPanel/SystemSettings.exe")));
    CATALOG
        .iter()
        .map(|entry| CommandItem {
            id: format!("system:settings:{}", entry.id),
            title: entry.title.clone(),
            subtitle: "Windows 系统设置".into(),
            kind: "builtin".into(),
            icon: entry
                .icon
                .as_ref()
                .and_then(|path| apps::icon(Path::new(path)))
                .or_else(|| settings_icon.clone())
                .map(Into::into),
            keywords: entry.aliases.clone(),
        })
        .collect()
});

fn system_root() -> Result<PathBuf> {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .ok_or_else(|| "无法定位 Windows 目录".into())
}

pub fn commands() -> Vec<CommandItem> {
    if cfg!(windows) {
        COMMANDS.clone()
    } else {
        Vec::new()
    }
}

pub fn target(id: &str) -> Result<PathBuf> {
    let entry = id
        .strip_prefix("system:settings:")
        .and_then(|key| CATALOG.iter().find(|entry| entry.id == key))
        .ok_or("系统设置入口不存在")?;
    match &entry.target {
        Target::Settings(page) => Ok(format!("ms-settings:{page}").into()),
        Target::SystemFile(file) => Ok(system_root()?.join("System32").join(file)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn catalog_ids_are_unique_and_targets_are_explicit() {
        let mut ids = HashSet::new();
        for entry in CATALOG.iter() {
            assert!(ids.insert(&entry.id), "duplicate ID: {}", entry.id);
            assert!(!entry.title.is_empty());
            match &entry.target {
                Target::Settings(page) => assert!(
                    !page.is_empty()
                        && page
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                ),
                Target::SystemFile(file) => {
                    assert_eq!(Path::new(file).components().count(), 1);
                    assert_eq!(Path::new(file).extension().unwrap(), "msc");
                }
            }
        }
        for id in [
            "system:settings:unknown",
            "system:settings:display?unexpected=1",
            "system:settings:../cmd.exe",
            "ms-settings:display",
        ] {
            assert!(target(id).is_err(), "{id}");
        }
    }

    #[test]
    fn existing_ids_keep_their_windows_targets() {
        for page in ["display", "sound", "bluetooth"] {
            assert_eq!(
                target(&format!("system:settings:{page}")).unwrap(),
                PathBuf::from(format!("ms-settings:{page}"))
            );
        }
        assert_eq!(
            target("system:settings:sound-devices").unwrap(),
            PathBuf::from("ms-settings:sound-devices")
        );
        assert_eq!(
            target("system:settings:connecteddevices").unwrap(),
            PathBuf::from("ms-settings:connecteddevices")
        );
    }

    #[test]
    #[cfg(windows)]
    fn device_manager_resolves_to_the_windows_console_file() {
        let path = target("system:settings:device-manager").unwrap();
        assert!(path.is_absolute());
        assert_eq!(path, system_root().unwrap().join("System32/devmgmt.msc"));
        assert!(path.is_file());
    }

    #[test]
    #[cfg(windows)]
    fn device_queries_find_named_entries_and_preserve_old_aliases() {
        let commands = commands();
        let titles: Vec<_> = crate::search::search("设备", &commands, &[], &[], &[])
            .into_iter()
            .map(|result| result.command.title)
            .collect();
        assert_eq!(
            titles,
            [
                "设备管理器",
                "播放设备",
                "声音设备",
                "蓝牙设备",
                "已连接设备"
            ]
        );

        for (query, id) in [
            ("设备管理器", "device-manager"),
            ("shebeiguanliqi", "device-manager"),
            ("sbglq", "device-manager"),
            ("device manager", "device-manager"),
            ("devmgmt.msc", "device-manager"),
            ("声音播放设置", "sound"),
            ("播放设备", "sound"),
            ("bfsb", "sound"),
            ("playback", "sound"),
            ("所有声音设备", "sound-devices"),
            ("audio devices", "sound-devices"),
            ("蓝牙或其他设备设置", "bluetooth"),
            ("蓝牙设备", "bluetooth"),
            ("lysb", "bluetooth"),
            ("bluetooth", "bluetooth"),
            ("已连接设备", "connecteddevices"),
            ("connected devices", "connecteddevices"),
        ] {
            let results = crate::search::search(query, &commands, &[], &[], &[]);
            assert_eq!(
                results.first().map(|result| result.command.id.as_str()),
                Some(format!("system:settings:{id}").as_str()),
                "{query}"
            );
        }
        let results = crate::search::search("声音播放设置", &commands, &[], &[], &[]);
        assert!(results[0].matched_ranges.is_empty());
    }
}
