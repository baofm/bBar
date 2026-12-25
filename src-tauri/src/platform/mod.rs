//! Backend availability is independent of plugin permissions and OS authorization.
#[cfg(all(target_os = "macos", debug_assertions, feature = "acceptance-tests"))]
pub mod acceptance;
#[cfg(target_os = "macos")]
pub mod accessibility;
#[cfg(target_os = "macos")]
pub mod input;
#[cfg(target_os = "macos")]
pub mod keychain;
#[cfg(target_os = "macos")]
pub mod lifecycle;
#[cfg(target_os = "macos")]
pub mod process;
#[cfg(target_os = "macos")]
pub mod screen;
#[cfg(target_os = "macos")]
pub mod window_appearance;

const FEATURES: &[&str] = &[
    "errors.v1",
    "lifecycle.visibility",
    "requests.cancel",
    "input.files",
    "input.image",
    "input.events",
    "files.binary",
    "files.path",
    "native.events",
    "native.tasks",
    "native.capabilities",
    "native.dialogOwner",
    "native.cancelOverdue",
    "storage.atomic",
    "storage.migration",
    "window.detach",
    "instructions.v2",
    "features.dynamic",
    "search.dynamic",
    "input.directory",
    "input.window",
    "lifecycle.initialize",
    "lifecycle.background",
    "input.control",
    "input.forwardKeys",
    "window.toolbar",
    "windows.custom",
    "windows.find",
    "browser.automation",
    "browser.keyboard",
    "browser.upload",
    "browser.download",
    "development.hmr",
    "instructions.routing",
    "plugins.redirect",
    "documents.attachments",
    "directory.io",
    "directory.watch",
    "directory.grants",
    "desktop.clipboard",
    "desktop.drag",
    "desktop.paste",
    "desktop.context",
    "desktop.notifications",
    "screen.capture",
    "screen.selection",
    "screen.recording",
    "input.simulate",
    "network.binary",
    "network.stream",
    "network.transfer",
    "network.websocket",
    "credentials.os",
    "schedule.cron",
    "media.image",
    "media.ffmpeg",
    "ai.models",
    "ai.stream",
    "tools.mcp",
    "tools.static",
    "tools.progress",
];
const WINDOWS_ONLY: &[&str] = &[
    "native.events",
    "native.tasks",
    "native.capabilities",
    "native.dialogOwner",
    "native.cancelOverdue",
    "input.window",
    "browser.automation",
    "browser.keyboard",
    "browser.upload",
    "browser.download",
    "desktop.drag",
    "desktop.paste",
    "desktop.context",
    "desktop.notifications",
    "screen.capture",
    "screen.selection",
    "screen.recording",
    "input.simulate",
    "credentials.os",
    "media.ffmpeg",
];

pub fn features() -> Vec<&'static str> {
    let features = features_for(cfg!(windows));
    #[cfg(target_os = "macos")]
    let mut features = features;
    #[cfg(target_os = "macos")]
    if crate::notifications::available() {
        features.push("desktop.notifications");
    }
    features
}
fn features_for(windows: bool) -> Vec<&'static str> {
    FEATURES
        .iter()
        .copied()
        .filter(|feature| {
            windows
                || !WINDOWS_ONLY.contains(feature)
                || (*feature == "credentials.os" && cfg!(target_os = "macos"))
                || (cfg!(target_os = "macos")
                    && [
                        "native.events",
                        "native.tasks",
                        "native.capabilities",
                        "native.cancelOverdue",
                        "screen.capture",
                        "screen.selection",
                        "media.ffmpeg",
                        "input.window",
                        "input.simulate",
                        "desktop.paste",
                        "desktop.drag",
                        "desktop.context",
                    ]
                    .contains(feature))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unsupported_backends_are_not_advertised() {
        let mac = features_for(false);
        for feature in [
            "browser.automation",
            "native.dialogOwner",
            "desktop.notifications",
        ] {
            assert!(!mac.contains(&feature), "{feature}");
        }
        for feature in [
            "storage.atomic",
            "input.files",
            "desktop.clipboard",
            "network.stream",
            "tools.mcp",
        ] {
            assert!(mac.contains(&feature), "{feature}");
        }
        assert_eq!(features_for(true), FEATURES);
        assert_eq!(mac.contains(&"credentials.os"), cfg!(target_os = "macos"));
        for feature in ["desktop.drag", "desktop.context"] {
            assert_eq!(
                mac.contains(&feature),
                cfg!(target_os = "macos"),
                "{feature}"
            );
        }
    }
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub os: &'static str,
    pub arch: &'static str,
    pub label: String,
    pub features: Vec<&'static str>,
    pub double_ctrl: bool,
    pub mouse_gestures: bool,
    pub selection_capture: bool,
    pub updater: bool,
}
pub fn info() -> Info {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    Info {
        os,
        arch,
        label: format!(
            "{} {}",
            if os == "macos" {
                "macOS"
            } else if os == "windows" {
                "Windows"
            } else {
                os
            },
            if arch == "x86_64" {
                "x64"
            } else if arch == "aarch64" {
                "Apple Silicon"
            } else {
                arch
            }
        ),
        features: features(),
        double_ctrl: cfg!(windows),
        mouse_gestures: cfg!(windows),
        selection_capture: cfg!(any(windows, target_os = "macos")),
        updater: {
            #[cfg(target_os = "macos")]
            {
                crate::updater::macos_bundle()
            }
            #[cfg(not(target_os = "macos"))]
            {
                cfg!(all(windows, target_arch = "x86_64"))
            }
        },
    }
}
