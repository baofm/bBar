use crate::{models::AppEntry, storage::Result};
use std::{io::Write, path::Path};

const FILE: &str = "apps-cache-v1.json";

pub fn load(data_dir: &Path) -> Vec<AppEntry> {
    let bytes = match std::fs::read(data_dir.join(FILE)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            crate::host_error!("应用索引缓存读取失败，将重新扫描：{error}");
            return Vec::new();
        }
    };
    serde_json::from_slice(&bytes).unwrap_or_else(|error| {
        crate::host_error!("应用索引缓存无效，将重新扫描：{error}");
        Vec::new()
    })
}

pub fn save(data_dir: &Path, entries: &[AppEntry]) -> Result<()> {
    let bytes = serde_json::to_vec(entries).map_err(|error| error.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(data_dir).map_err(|error| error.to_string())?;
    file.write_all(&bytes).map_err(|error| error.to_string())?;
    file.persist(data_dir.join(FILE))
        .map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::CommandItem;

    #[test]
    fn cache_retains_launch_identity_and_replaces_removed_apps() {
        let directory = tempfile::tempdir().unwrap();
        let entry = AppEntry {
            command: CommandItem {
                id: "app:store-app".into(),
                title: "示例应用".into(),
                subtitle: "Windows 应用".into(),
                kind: "app".into(),
                icon: Some("data:image/png;base64,icon".into()),
                keywords: vec!["sample".into()],
            },
            path: r"shell:AppsFolder\Sample_123!App".into(),
        };
        assert!(load(directory.path()).is_empty());
        save(directory.path(), std::slice::from_ref(&entry)).unwrap();
        let loaded = load(directory.path());
        assert!(loaded == [entry]);
        save(directory.path(), &[]).unwrap();
        assert!(load(directory.path()).is_empty());
    }

    #[test]
    fn damaged_cache_can_be_rebuilt() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join(FILE), b"[{\"command\":").unwrap();
        assert!(load(directory.path()).is_empty());
        save(directory.path(), &[]).unwrap();
        assert_eq!(std::fs::read(directory.path().join(FILE)).unwrap(), b"[]");
    }
}
