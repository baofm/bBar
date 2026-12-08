use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const FILE: &str = "apps-icon-stamps-v1.json";
const MAX_AGE: u64 = 24 * 60 * 60;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Stamp {
    fingerprint: Option<String>,
    checked_at: u64,
}

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(super) fn load(directory: &Path) -> HashMap<String, Stamp> {
    std::fs::read(directory.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub(super) fn save(
    directory: &Path,
    stamps: &HashMap<String, Stamp>,
) -> crate::storage::Result<()> {
    crate::backup::atomic_write(
        &directory.join(FILE),
        &serde_json::to_vec(stamps).map_err(|e| e.to_string())?,
    )
}

impl Stamp {
    pub(super) fn capture(path: &Path) -> Self {
        Self {
            fingerprint: fingerprint(path),
            checked_at: now(),
        }
    }
    pub(super) fn reusable(&self, current: &Self, refresh_unknown: bool) -> bool {
        current.checked_at >= self.checked_at
            && current.checked_at - self.checked_at < MAX_AGE
            && self.fingerprint == current.fingerprint
            && !(refresh_unknown && current.fingerprint.is_none())
    }
}

fn fingerprint(path: &Path) -> Option<String> {
    let mut paths = vec![path.to_owned()];
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "lnk" => paths.extend(shortcut_sources(path)?),
        // URL shortcuts can refer to environment-expanded icons or shell providers.
        // Unknown sources use daily validation and rescan on catalog notifications.
        "url" => return None,
        // Bundle metadata and resources can change without the bundle directory
        // itself changing. Invalidate icons on app-directory events and daily.
        #[cfg(target_os = "macos")]
        "app" => return None,
        _ => (),
    }
    let mut result = String::new();
    for path in paths {
        let path = path.canonicalize().ok()?;
        let metadata = std::fs::metadata(&path).ok()?;
        let modified = metadata
            .modified()
            .ok()?
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_nanos();
        result.push_str(&format!(
            "{}:{}:{modified};",
            path.to_string_lossy(),
            metadata.len()
        ));
    }
    Some(result)
}

#[cfg(windows)]
fn shortcut_sources(path: &Path) -> Option<Vec<PathBuf>> {
    use windows::{
        Win32::{
            System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ},
            UI::Shell::{IShellLinkW, ShellLink},
        },
        core::{Interface, PCWSTR},
    };
    let _com = super::ComApartment::new();
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        file.Load(PCWSTR(super::shell_path(path).as_ptr()), STGM_READ)
            .ok()?;
        let mut target = [0u16; 32768];
        link.GetPath(&mut target, std::ptr::null_mut(), 0).ok()?;
        let string = |buffer: &[u16]| {
            String::from_utf16_lossy(
                &buffer[..buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len())],
            )
        };
        let target = string(&target);
        if target.is_empty() {
            return None;
        }
        let mut paths = vec![PathBuf::from(target)];
        let mut icon = [0u16; 32768];
        let mut index = 0;
        link.GetIconLocation(&mut icon, &mut index).ok()?;
        let icon = string(&icon);
        if !icon.is_empty() {
            paths.push(PathBuf::from(icon));
        }
        Some(paths)
    }
}

#[cfg(not(windows))]
fn shortcut_sources(_path: &Path) -> Option<Vec<PathBuf>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn shortcut_stamp_tracks_target_and_explicit_icon_without_changing_shortcut() {
        use windows::{
            Win32::{
                System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile},
                UI::Shell::{IShellLinkW, ShellLink},
            },
            core::{Interface, PCWSTR},
        };
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("target.exe");
        let icon = directory.path().join("icon.ico");
        let path = directory.path().join("shortcut.lnk");
        std::fs::write(&target, b"target").unwrap();
        std::fs::write(&icon, b"icon").unwrap();
        let _com = super::super::ComApartment::new();
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(PCWSTR(super::super::shell_path(&target).as_ptr()))
                .unwrap();
            link.SetIconLocation(PCWSTR(super::super::shell_path(&icon).as_ptr()), 0)
                .unwrap();
            let file: IPersistFile = link.cast().unwrap();
            file.Save(PCWSTR(super::super::shell_path(&path).as_ptr()), true)
                .unwrap();
        }
        let original = Stamp::capture(&path);
        assert!(original.fingerprint.is_some());
        assert!(original.reusable(&Stamp::capture(&path), false));
        let shortcut_modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&target, b"updated target").unwrap();
        assert!(!original.reusable(&Stamp::capture(&path), false));
        let updated = Stamp::capture(&path);
        std::fs::write(&icon, b"updated icon").unwrap();
        assert!(!updated.reusable(&Stamp::capture(&path), false));
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            shortcut_modified
        );
    }
    #[test]
    fn changed_deleted_old_and_clock_rollback_sources_are_not_reused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.exe");
        std::fs::write(&path, b"old").unwrap();
        let original = Stamp::capture(&path);
        assert!(original.reusable(&Stamp::capture(&path), false));
        std::fs::write(&path, b"new contents").unwrap();
        assert!(!original.reusable(&Stamp::capture(&path), false));
        std::fs::remove_file(&path).unwrap();
        assert!(!original.reusable(&Stamp::capture(&path), false));
        let mut current = original.clone();
        current.checked_at += MAX_AGE;
        assert!(!original.reusable(&current, false));
        current.checked_at = original.checked_at - 1;
        assert!(!original.reusable(&current, false));
        let unknown = Stamp {
            fingerprint: None,
            checked_at: now(),
        };
        assert!(!unknown.reusable(&unknown, true));
    }
}
