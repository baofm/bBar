use crate::{
    models::{AppEntry, CommandItem},
    storage::Result,
};
use base64::Engine;
use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSWorkspace};
use objc2_foundation::{NSArray, NSDictionary, NSString, NSURL};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

pub(super) fn roots() -> Vec<(PathBuf, usize, &'static str)> {
    let mut roots = vec![
        (PathBuf::from("/Applications"), 4, "应用程序"),
        (PathBuf::from("/System/Applications"), 4, "系统应用"),
        (
            PathBuf::from("/System/Library/CoreServices/Applications"),
            2,
            "系统工具",
        ),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        roots.push((PathBuf::from(home).join("Applications"), 4, "用户应用"));
    }
    roots
}

pub(super) fn discover() -> Vec<AppEntry> {
    discover_in(&roots())
}

fn bundle(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
}

fn info(path: &Path) -> Option<plist::Dictionary> {
    plist::Value::from_file(path.join("Contents/Info.plist"))
        .ok()?
        .into_dictionary()
}

fn text<'a>(info: &'a plist::Dictionary, key: &str) -> Option<&'a str> {
    info.get(key)?.as_string().filter(|s| !s.trim().is_empty())
}

fn discover_in(roots: &[(PathBuf, usize, &str)]) -> Vec<AppEntry> {
    let mut seen = HashSet::new();
    let mut apps = Vec::new();
    for (root, depth, source) in roots {
        let mut walker = WalkDir::new(root).max_depth(*depth).into_iter();
        while let Some(entry) = walker.next() {
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            if !bundle(path) {
                continue;
            }
            // A bundle is a single application, never a tree of helper apps.
            if entry.file_type().is_dir() {
                walker.skip_current_dir();
            }
            let Ok(path) = path.canonicalize() else {
                continue;
            };
            if !seen.insert(path.clone()) {
                continue;
            }
            let Some(info) = info(&path) else {
                continue;
            };
            if text(&info, "CFBundlePackageType") != Some("APPL") {
                continue;
            }
            let id = text(&info, "CFBundleIdentifier").unwrap_or_default();
            if id.starts_with("dev.bbar.") {
                continue;
            }
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            let title = text(&info, "CFBundleDisplayName")
                .or_else(|| text(&info, "CFBundleName"))
                .unwrap_or(&stem)
                .to_owned();
            // Keep path case: APFS volumes may be case-sensitive, and duplicate
            // installations of the same bundle identifier must remain distinct.
            let hash = format!("{:x}", Sha256::digest(path.as_os_str().as_encoded_bytes()));
            apps.push(AppEntry {
                command: CommandItem {
                    id: format!("app:macos:{}", &hash[..24]),
                    title,
                    subtitle: (*source).into(),
                    kind: "app".into(),
                    icon: None,
                    keywords: vec![stem.into_owned(), id.into()],
                },
                path,
            });
        }
    }
    apps.sort_by(|a, b| {
        a.command
            .title
            .cmp(&b.command.title)
            .then(a.path.cmp(&b.path))
    });
    apps
}

pub(super) fn open(path: &Path) -> Result<()> {
    if !path.is_absolute() || !path.exists() {
        return Err("要打开的路径不存在或不是绝对路径".into());
    }
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        if NSWorkspace::sharedWorkspace().openURL(&url) {
            Ok(())
        } else {
            Err("macOS 未能打开此应用或文件".into())
        }
    })
}

pub(super) fn reveal(path: &Path) -> Result<()> {
    if !path.is_absolute() || !path.exists() {
        return Err("要定位的路径不存在或不是绝对路径".into());
    }
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        NSWorkspace::sharedWorkspace()
            .activateFileViewerSelectingURLs(&NSArray::from_slice(&[&*url]));
        Ok(())
    })
}

pub(super) fn icon(path: &Path) -> Option<String> {
    if !path.exists() {
        return None;
    }
    autoreleasepool(|_| {
        let image = NSWorkspace::sharedWorkspace()
            .iconForFile(&NSString::from_str(&path.to_string_lossy()));
        let tiff = image.TIFFRepresentation()?;
        let bitmap = NSBitmapImageRep::imageRepWithData(&tiff)?;
        // No format-specific properties are needed for PNG.
        let png = unsafe {
            bitmap.representationUsingType_properties(
                NSBitmapImageFileType::PNG,
                &NSDictionary::new(),
            )
        }?;
        let thumbnail = image::load_from_memory_with_format(&png.to_vec(), image::ImageFormat::Png)
            .ok()?
            .thumbnail(64, 64);
        let mut output = std::io::Cursor::new(Vec::new());
        thumbnail
            .write_to(&mut output, image::ImageFormat::Png)
            .ok()?;
        Some(format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(output.into_inner())
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn app(root: &Path, name: &str, id: &str) -> PathBuf {
        let path = root.join(name);
        std::fs::create_dir_all(path.join("Contents")).unwrap();
        let mut info = plist::Dictionary::new();
        info.insert("CFBundlePackageType".into(), "APPL".into());
        info.insert("CFBundleIdentifier".into(), id.into());
        info.insert("CFBundleDisplayName".into(), "测试 应用".into());
        plist::Value::Dictionary(info)
            .to_file_xml(path.join("Contents/Info.plist"))
            .unwrap();
        path
    }
    #[test]
    fn bundles_are_atomic_and_ids_survive_renaming_the_display_label() {
        let root = tempfile::tempdir().unwrap();
        let outer = app(root.path(), "Editor.app", "test.editor");
        app(&outer.join("Contents"), "Helper.app", "test.helper");
        app(root.path(), "Editor Copy.app", "test.editor");
        app(root.path(), "bBar.app", "dev.bbar.desktop");
        std::fs::create_dir(root.path().join("Broken.app")).unwrap();
        let roots = [(root.path().into(), 8, "测试")];
        let first = discover_in(&roots);
        assert_eq!(first.len(), 2);
        assert_ne!(first[0].command.id, first[1].command.id);
        assert!(first.iter().all(|a| a.command.title == "测试 应用"));
        let mut metadata = info(&outer).unwrap();
        metadata.insert("CFBundleDisplayName".into(), "Changed".into());
        plist::Value::Dictionary(metadata)
            .to_file_xml(outer.join("Contents/Info.plist"))
            .unwrap();
        let second = discover_in(&roots);
        assert_eq!(
            first
                .iter()
                .find(|a| a.path == outer.canonicalize().unwrap())
                .unwrap()
                .command
                .id,
            second
                .iter()
                .find(|a| a.path == outer.canonicalize().unwrap())
                .unwrap()
                .command
                .id
        );
    }
    #[test]
    fn repeated_roots_do_not_duplicate_applications_and_invalid_paths_are_rejected() {
        let root = tempfile::tempdir().unwrap();
        app(root.path(), "Tool.app", "test.tool");
        let roots = vec![(root.path().into(), 4, "测试"); 2];
        assert_eq!(discover_in(&roots).len(), 1);
        assert!(open(Path::new("relative.app")).is_err());
        assert!(reveal(&root.path().join("missing.app")).is_err());
    }

    #[test]
    #[ignore = "requires an installed macOS desktop; reads applications and icons only"]
    fn installed_applications_have_readable_icons() {
        let apps = discover();
        assert!(!apps.is_empty());
        let sample = apps
            .iter()
            .find(|app| app.path.starts_with("/System/Applications"))
            .unwrap();
        assert!(icon(&sample.path).is_some());
        eprintln!(
            "discovered {} apps; icon verified: {}",
            apps.len(),
            sample.path.display()
        );
    }
}
