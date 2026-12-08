use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq)]
pub struct PathTarget {
    pub path: PathBuf,
    pub is_file: bool,
}

pub fn resolve(text: &str) -> Option<PathTarget> {
    let text = text.trim();
    let text = text
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or(text);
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
