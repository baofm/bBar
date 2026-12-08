use crate::{models::*, storage::Result};
use base64::{Engine, engine::general_purpose::STANDARD};
pub use bbar_plugin_protocol::package::{
    MAX_ENTRIES, MAX_PACKAGE_BYTES, MAX_RESOURCE_BYTES, identifier, relative_path, resource_path,
};
#[cfg(test)]
use bbar_plugin_protocol::package::{compatible, extract_package};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};
use walkdir::WalkDir;

#[cfg(test)]
pub fn validate_manifest(manifest: &Manifest) -> Result<()> {
    bbar_plugin_protocol::package::validate_manifest_with(
        manifest,
        env!("CARGO_PKG_VERSION"),
        &crate::schema_validation::schemas,
    )
}

pub fn read_manifest(root: &Path) -> Result<Manifest> {
    bbar_plugin_protocol::package::read_manifest_with(
        root,
        env!("CARGO_PKG_VERSION"),
        &crate::schema_validation::schemas,
    )
}

pub fn runtime_issue(manifest: &Manifest, root: &Path) -> Option<String> {
    bbar_plugin_protocol::package::runtime_issue_with(
        manifest,
        root,
        env!("CARGO_PKG_VERSION"),
        &crate::schema_validation::schemas,
    )
    .or_else(|| {
        manifest.native.as_ref().and_then(|native| {
            (bbar_plugin_protocol::platform::current() != Some(native.platform.as_str())).then(
                || {
                    format!(
                        "插件后台需要 {}，当前宿主为 {}-{}",
                        native.platform,
                        std::env::consts::OS,
                        std::env::consts::ARCH
                    )
                },
            )
        })
    })
}

pub fn stage(source: &Path, staging_root: &Path) -> Result<tempfile::TempDir> {
    bbar_plugin_protocol::package::stage_with(
        source,
        staging_root,
        env!("CARGO_PKG_VERSION"),
        &crate::schema_validation::schemas,
    )
}

pub fn check_identity(id: &str, records: &[PluginRecord]) -> Result<()> {
    crate::system_plugins::mutable(id)?;
    if let Some(other) = records
        .iter()
        .find(|p| p.manifest.id != id && p.manifest.id.eq_ignore_ascii_case(id))
    {
        return Err(format!(
            "插件 ID {id} 与已登记的 {} 仅大小写不同，不能安装或覆盖；请使用原始 ID",
            other.manifest.id
        ));
    }
    Ok(())
}

pub fn content_digest(root: &Path) -> Result<String> {
    let mut files = WalkDir::new(root)
        .min_depth(1)
        .into_iter()
        .map(|entry| entry.map_err(|error| error.to_string()))
        .collect::<Result<Vec<_>>>()?;
    files.sort_by(|a, b| a.path().cmp(b.path()));
    let mut digest = Sha256::new();
    for file in files.into_iter().filter(|file| file.file_type().is_file()) {
        let name = file
            .path()
            .strip_prefix(root)
            .map_err(|error| error.to_string())?
            .to_string_lossy();
        digest.update((name.len() as u64).to_le_bytes());
        digest.update(name.as_bytes());
        let bytes = fs::read(file.path()).map_err(|error| error.to_string())?;
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
    }
    Ok(format!("{:x}", digest.finalize()))
}

pub fn publish(
    staged: tempfile::TempDir,
    data_dir: &Path,
    permissions: &[String],
    source_type: &str,
) -> Result<PluginRecord> {
    let manifest = read_manifest(staged.path())?;
    crate::system_plugins::mutable(&manifest.id)?;
    if source_type != "directory" && manifest.development.is_some() {
        return Err("仅开发目录允许 development 配置".into());
    }
    if manifest
        .permissions
        .iter()
        .any(|p| !permissions.contains(p))
    {
        return Err("尚未批准插件声明的全部权限".into());
    }
    let target = data_dir.join("plugins").join(&manifest.id).join(format!(
        "{}-{}",
        manifest.version,
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(target.parent().expect("plugin parent")).map_err(|e| e.to_string())?;
    fs::rename(staged.path(), &target).map_err(|e| e.to_string())?;
    Ok(PluginRecord {
        preferences: Default::default(),
        dynamic_features: vec![],
        manifest,
        root: target,
        enabled: true,
        source_type: source_type.into(),
        development_path: None,
        auto_reload: false,
        issue: None,
    })
}

pub fn stage_development(record: &PluginRecord, staging_root: &Path) -> Result<tempfile::TempDir> {
    let source = record
        .development_path
        .as_ref()
        .ok_or("请重新导入一次开发目录，以关联源文件位置")?;
    if !source.is_dir() {
        return Err("开发目录不存在或不可访问，请重新导入开发目录".into());
    }
    let staged = stage(source, staging_root)?;
    if read_manifest(staged.path())?.id != record.manifest.id {
        return Err("开发目录中的插件 ID 已改变，请作为新插件导入".into());
    }
    Ok(staged)
}

pub fn remove_managed_directory(root: &Path, directory: &Path) -> Result<()> {
    if !directory.exists() {
        return Ok(());
    }
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let target = directory.canonicalize().map_err(|e| e.to_string())?;
    if target == root || !target.starts_with(&root) {
        return Err("拒绝删除插件管理目录以外的路径".into());
    }
    fs::remove_dir_all(target).map_err(|e| e.to_string())
}

pub fn recover_staging(data_dir: &Path) -> Result<()> {
    // Only call during startup, before any preview can own a staged snapshot.
    let staging = data_dir.join("staging");
    remove_managed_directory(data_dir, &staging)
}

pub fn recover_orphans(data_dir: &Path, retained: &[std::path::PathBuf]) -> Result<()> {
    let managed = data_dir.join("plugins");
    fs::create_dir_all(&managed).map_err(|e| e.to_string())?;
    for id in fs::read_dir(&managed).map_err(|e| e.to_string())? {
        let id = id.map_err(|e| e.to_string())?;
        if !id.file_type().map_err(|e| e.to_string())?.is_dir() {
            continue;
        }
        for version in fs::read_dir(id.path()).map_err(|e| e.to_string())? {
            let version = version.map_err(|e| e.to_string())?;
            if version.file_type().map_err(|e| e.to_string())?.is_dir()
                && !retained.iter().any(|root| {
                    root.to_string_lossy()
                        .eq_ignore_ascii_case(&version.path().to_string_lossy())
                })
            {
                remove_managed_directory(&managed, &version.path())?;
            }
        }
    }
    Ok(())
}

mod icon_cache;

pub fn icon_data(record: &PluginRecord) -> Option<std::sync::Arc<str>> {
    icon_cache::get(record)
}

pub fn info(record: &PluginRecord) -> PluginInfo {
    let m = &record.manifest;
    PluginInfo {
        id: m.id.clone(),
        name: m.name.clone(),
        version: m.version.clone(),
        description: m.description.clone(),
        author: m.author.clone(),
        enabled: record.enabled,
        permissions: m.permissions.clone(),
        features: record.features().cloned().collect(),
        icon: icon_data(record),
        source_type: record.source_type.clone(),
        development_path: record
            .development_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned()),
        auto_reload: record.auto_reload,
        native: m.native.clone(),
        native_running: false,
        issue: record.issue.clone(),
        data_version: m.data_version(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_upgrade_rechecks_api_schema_and_engine_bounds() {
        let mut manifest = read_manifest(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/development-probe"),
        )
        .unwrap();
        manifest.engines.bbar = ">=0.1.0-alpha.24, <0.2.0".into();
        assert!(compatible(&manifest, "0.1.0-alpha.25").is_ok());
        assert!(compatible(&manifest, "0.1.1-alpha.1").is_ok());
        assert!(compatible(&manifest, "0.2.0").is_err());
        manifest.engines.api = "2".into();
        assert!(compatible(&manifest, "0.1.0-alpha.25").is_err());
        manifest.engines.api = "1".into();
        manifest.schema_version = 2;
        assert!(compatible(&manifest, "0.1.0-alpha.25").is_err());
    }

    #[test]
    fn approved_staging_snapshot_is_unchanged_when_source_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        fs::create_dir(&source).unwrap();
        fs::write(
            source.join("bbar.json"),
            include_bytes!("../../tests/fixtures/ui-probe/bbar.json"),
        )
        .unwrap();
        let manifest: Manifest =
            serde_json::from_slice(include_bytes!("../../tests/fixtures/ui-probe/bbar.json"))
                .unwrap();
        fs::write(source.join(&manifest.main), b"previewed content").unwrap();
        if let Some(icon) = &manifest.icon {
            fs::write(source.join(icon), b"<svg/>").unwrap();
        }
        let staged = stage(&source, &dir.path().join("staging")).unwrap();
        let digest = content_digest(staged.path()).unwrap();
        fs::write(
            source.join(&manifest.main),
            b"changed after permission preview",
        )
        .unwrap();
        assert_eq!(content_digest(staged.path()).unwrap(), digest);
        let published = publish(staged, dir.path(), &manifest.permissions, "directory").unwrap();
        assert_eq!(
            fs::read(published.root.join(&manifest.main)).unwrap(),
            b"previewed content"
        );
    }

    #[test]
    fn native_permissions_and_executable_are_validated_before_installation() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/ui-probe");
        let mut manifest = read_manifest(&source).unwrap();
        manifest.native = Some(NativeManifest {
            runtime: Default::default(),
            executable: "native/helper.exe".into(),
            platform: "windows-x86_64".into(),
            background: true,
            protocol_version: None,
        });
        assert!(
            validate_manifest(&manifest)
                .unwrap_err()
                .contains("native:run")
        );
        manifest.permissions.push("native:run".into());
        validate_manifest(&manifest).unwrap();
        manifest.native.as_mut().unwrap().executable = "../escape.exe".into();
        assert!(validate_manifest(&manifest).is_err());
        manifest.native.as_mut().unwrap().executable = "helper.cmd".into();
        assert!(validate_manifest(&manifest).is_err());
        manifest.native = None;
        assert!(validate_manifest(&manifest).is_err());
    }

    #[test]
    fn manifest_errors_identify_nested_field_and_line() {
        let root = tempfile::tempdir().unwrap();
        let mut value: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/development-probe/bbar.json"
        ))
        .unwrap();
        value["features"][0]["commands"][0] = serde_json::json!(15);
        fs::write(
            root.path().join("bbar.json"),
            serde_json::to_vec_pretty(&value).unwrap(),
        )
        .unwrap();
        let error = read_manifest(root.path()).err().unwrap();
        assert!(error.contains("features[0].commands[0]"), "{error}");
        assert!(error.contains("line"), "{error}");
    }
    use std::io::Write;

    #[test]
    fn development_reload_validates_identity_permissions_and_preserves_the_installed_copy() {
        let workspace = tempfile::tempdir().unwrap();
        let source = workspace.path().join("source");
        let data = workspace.path().join("data");
        fs::create_dir(&source).unwrap();
        let mut manifest: Manifest = serde_json::from_str(include_str!(
            "../../tests/fixtures/development-probe/bbar.json"
        ))
        .unwrap();
        manifest.icon = None;
        manifest.permissions = vec!["storage:plugin".into()];
        fs::write(source.join("index.html"), "original").unwrap();
        fs::write(
            source.join("bbar.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let staged = stage(&source, &data.join("staging")).unwrap();
        let mut installed = publish(staged, &data, &manifest.permissions, "directory").unwrap();
        installed.development_path = Some(source.clone());
        fs::write(source.join("index.html"), "updated").unwrap();
        let updated = stage_development(&installed, &data.join("staging")).unwrap();
        assert_eq!(
            fs::read_to_string(updated.path().join("index.html")).unwrap(),
            "updated"
        );
        assert_eq!(
            fs::read_to_string(installed.root.join("index.html")).unwrap(),
            "original"
        );

        manifest.permissions.push("clipboard:write".into());
        fs::write(
            source.join("bbar.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let staged = stage_development(&installed, &data.join("staging")).unwrap();
        assert!(publish(staged, &data, &installed.manifest.permissions, "directory").is_err());
        assert!(installed.root.join("index.html").exists());
        let staged = stage_development(&installed, &data.join("staging")).unwrap();
        assert!(publish(staged, &data, &manifest.permissions, "directory").is_ok());

        manifest.id = "changed.id".into();
        fs::write(
            source.join("bbar.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        assert!(stage_development(&installed, &data.join("staging")).is_err());
        fs::write(source.join("bbar.json"), "{ invalid").unwrap();
        assert!(stage_development(&installed, &data.join("staging")).is_err());
        fs::remove_dir_all(&source).unwrap();
        assert!(stage_development(&installed, &data.join("staging")).is_err());
        assert_eq!(
            fs::read_to_string(installed.root.join("index.html")).unwrap(),
            "original"
        );
    }

    #[test]
    fn prevents_directory_traversal_and_windows_streams() {
        for path in [
            "../secret",
            "/secret",
            "C:/secret",
            "foo:stream",
            "..\\secret",
            "assets/../../secret",
        ] {
            assert!(relative_path(path).is_err(), "{path}");
        }
        assert!(relative_path("assets/main.js").is_ok());
    }

    #[test]
    fn interrupted_publication_and_transaction_are_recovered_from_database_references() {
        let directory = tempfile::tempdir().unwrap();
        let data = directory.path().join("data");
        fs::create_dir_all(&data).unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/ui-probe");
        let database = data.join("bbar.db");
        let mut store = crate::storage::Store::open(&database).unwrap();
        let staged = stage(&source, &data.join("staging")).unwrap();
        let permissions = read_manifest(staged.path()).unwrap().permissions;
        assert!(publish(staged, &data, &[], "package").is_err());
        let old = publish(
            stage(&source, &data.join("staging")).unwrap(),
            &data,
            &permissions,
            "package",
        )
        .unwrap();
        store.put_plugin(&old).unwrap();
        let unpublished = publish(
            stage(&source, &data.join("staging")).unwrap(),
            &data,
            &permissions,
            "package",
        )
        .unwrap();
        store.db.execute_batch("CREATE TRIGGER refuse_update BEFORE UPDATE ON plugins BEGIN SELECT RAISE(ABORT, 'injected failure'); END;").unwrap();
        assert!(
            store
                .switch_plugin_version(&unpublished, Some(&old), "install", None, false)
                .is_err()
        );
        let abandoned = stage(&source, &data.join("staging")).unwrap().keep();
        drop(store);
        let mut store = crate::storage::Store::open(&database).unwrap();
        recover_orphans(&data, &store.retained_plugin_roots().unwrap()).unwrap();
        recover_staging(&data).unwrap();
        assert!(old.root.exists());
        assert!(!unpublished.root.exists());
        assert!(!abandoned.exists());
        assert!(store.plugin_history(&old.manifest.id).unwrap().is_empty());
        store
            .db
            .execute_batch("DROP TRIGGER refuse_update;")
            .unwrap();
        let next = publish(
            stage(&source, &data.join("staging")).unwrap(),
            &data,
            &permissions,
            "package",
        )
        .unwrap();
        store
            .switch_plugin_version(&next, Some(&old), "install", None, false)
            .unwrap();
        drop(store);
        let store = crate::storage::Store::open(&database).unwrap();
        recover_orphans(&data, &store.retained_plugin_roots().unwrap()).unwrap();
        assert_eq!(store.plugins().unwrap()[0].root, next.root);
        assert!(old.root.exists() && next.root.exists());
    }

    #[test]
    fn zip_cannot_escape_staging() {
        let temp = tempfile::tempdir().unwrap();
        let package = temp.path().join("bad.bbar");
        let mut zip = zip::ZipWriter::new(fs::File::create(&package).unwrap());
        zip.start_file("../escaped.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"no").unwrap();
        zip.finish().unwrap();
        let destination = temp.path().join("stage");
        fs::create_dir(&destination).unwrap();
        assert!(extract_package(&package, &destination).is_err());
        assert!(!temp.path().join("escaped.txt").exists());
    }

    #[test]
    fn removal_never_touches_external_directory() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        assert!(remove_managed_directory(root.path(), outside.path()).is_err());
        assert!(outside.path().exists());
        assert!(remove_managed_directory(root.path(), root.path()).is_err());
    }

    #[test]
    fn installs_twenty_independent_plugins_without_a_quota() {
        let workspace = tempfile::tempdir().unwrap();
        let source = workspace.path().join("source");
        let data = workspace.path().join("data");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(&data).unwrap();
        fs::write(
            source.join("index.html"),
            "<!doctype html><title>Test plugin</title>",
        )
        .unwrap();
        let mut store = crate::storage::Store::open(&data.join("bbar.db")).unwrap();
        let mut manifest: Manifest =
            serde_json::from_str(include_str!("../../tests/fixtures/ui-probe/bbar.json"))
                .unwrap();
        manifest.icon = None;
        for index in 0..20 {
            manifest.id = format!("test.plugin-{index}");
            fs::write(
                source.join("bbar.json"),
                serde_json::to_vec(&manifest).unwrap(),
            )
            .unwrap();
            let staged = stage(&source, &data.join("staging")).unwrap();
            let record = publish(staged, &data, &manifest.permissions, "directory").unwrap();
            store.put_plugin(&record).unwrap();
        }
        let installed = store.plugins().unwrap();
        assert_eq!(installed.len(), 20);
        assert!(
            installed
                .iter()
                .any(|p| p.manifest.id == "test.plugin-10" && p.enabled)
        );
        assert!(
            installed
                .iter()
                .all(|p| resource_path(&p.root, &p.manifest.main).is_ok())
        );
        recover_orphans(&data, &store.retained_plugin_roots().unwrap()).unwrap();
        assert!(installed.iter().all(|p| p.root.exists()));
    }
}
