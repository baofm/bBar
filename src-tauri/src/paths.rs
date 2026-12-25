use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq)]
pub struct PathTarget {
    pub path: PathBuf,
    pub is_file: bool,
}

#[cfg(target_os = "macos")]
pub(crate) fn local_file_url(text: &str) -> Option<PathBuf> {
    let (scheme, location) = text.split_once("://")?;
    let (host, _) = location.split_once('/')?;
    if !scheme.eq_ignore_ascii_case("file")
        || !(host.is_empty() || host.eq_ignore_ascii_case("localhost"))
    {
        return None;
    }
    let url = tauri::Url::parse(text).ok()?;
    if url.host_str().is_some() || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    url.to_file_path()
        .ok()
        .filter(|p| p.is_absolute() && p.to_str().is_some())
}

#[cfg(target_os = "macos")]
fn macos_path(text: &str) -> Option<PathBuf> {
    if text == "~" || text.starts_with("~/") {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        return Some(home.join(text[1..].trim_start_matches('/')));
    }
    if text.starts_with('/') {
        return Some(PathBuf::from(text));
    }
    local_file_url(text)
}

pub fn is_application(path: &std::path::Path) -> bool {
    #[cfg(target_os = "macos")]
    return crate::apps::application_name(path).is_some();
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        false
    }
}

pub fn resolve(text: &str) -> Option<PathTarget> {
    let text = text.trim();
    let text = text
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or(text);
    #[cfg(target_os = "macos")]
    let path = macos_path(text)?;
    #[cfg(not(target_os = "macos"))]
    let path = PathBuf::from(text);
    if !path.is_absolute() {
        return None;
    }
    let metadata = std::fs::metadata(&path).ok()?;
    (metadata.is_dir() || metadata.is_file()).then_some(PathTarget {
        path,
        is_file: metadata.is_file(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_paths_accept_home_and_encoded_local_finder_urls_only() {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        assert_eq!(resolve("~").unwrap().path, home);
        assert_eq!(macos_path("~//Documents").unwrap(), home.join("Documents"));
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("图 片 #1 %.png");
        std::fs::write(&file, "").unwrap();
        let url = tauri::Url::from_file_path(&file).unwrap().to_string();
        for text in [url.clone(), url.replace("file:///", "file://localhost/")] {
            assert_eq!(resolve(&text).unwrap().path, file);
        }
        for invalid in [
            "~another",
            "$HOME",
            "file:relative",
            "file://server/share",
            "file:///tmp?x",
            "file:///tmp#x",
            "file:///tmp/%FF",
            "https://localhost/",
        ] {
            assert!(macos_path(invalid).is_none(), "{invalid}");
        }
    }

    #[test]
    fn existing_directory_accepts_spaces_unicode_and_wrapping_quotes() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("备份 文件夹");
        std::fs::create_dir(&folder).unwrap();
        assert_eq!(
            resolve(folder.to_str().unwrap()),
            Some(PathTarget {
                path: folder.clone(),
                is_file: false
            })
        );
        assert_eq!(
            resolve(&format!("  \"{}\"\r\n", folder.display())),
            Some(PathTarget {
                path: folder,
                is_file: false
            })
        );
    }

    #[test]
    fn files_preserve_the_complete_path_and_are_distinguished_from_directories() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("报告 2026.txt");
        std::fs::write(&file, "text").unwrap();
        assert_eq!(
            resolve(&format!("\"{}\"", file.display())),
            Some(PathTarget {
                path: file.clone(),
                is_file: true
            })
        );
        std::fs::remove_file(&file).unwrap();
        assert!(resolve(file.to_str().unwrap()).is_none());
        std::fs::create_dir(&file).unwrap();
        assert!(!resolve(file.to_str().unwrap()).unwrap().is_file);
    }

    #[test]
    fn missing_paths_and_non_paths_are_not_recognized() {
        let root = tempfile::tempdir().unwrap();
        assert!(resolve(root.path().join("missing").to_str().unwrap()).is_none());
        for input in [
            "",
            ".",
            "..",
            "relative/path",
            "https://example.com",
            "cmd /c echo test",
        ] {
            assert!(resolve(input).is_none(), "{input}");
        }
    }

    #[test]
    fn removed_directory_is_rejected_on_revalidation() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("removed");
        std::fs::create_dir(&folder).unwrap();
        assert!(resolve(folder.to_str().unwrap()).is_some());
        std::fs::remove_dir(&folder).unwrap();
        assert!(resolve(folder.to_str().unwrap()).is_none());
    }
}
