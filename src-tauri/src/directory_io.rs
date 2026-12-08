use crate::{
    commands::AppState,
    models::ActivePlugin,
    sdk::{Error, Result},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Seek, SeekFrom, Write},
};
use tauri::{AppHandle, Manager};

fn field<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    value
        .get(name)
        .and_then(Value::as_str)
        .ok_or_else(|| Error::invalid(format!("缺少 {name}")))
}
fn permission(active: &ActivePlugin, name: &str) -> Result<()> {
    if active.permissions.iter().any(|p| p == name) {
        Ok(())
    } else {
        Err(Error::denied())
    }
}

pub async fn request(
    app: &AppHandle,
    token: &str,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
    request_id: Option<&str>,
) -> Result<Value> {
    permission(active, "files:directory")?;
    let cancel = match request_id {
        Some(id) => active.requests.start(id)?,
        None => active.cancellation.child_token(),
    };
    if method == "directory.pick" {
        let (parent, _hold) = crate::windows::sessions::dialog_owner(app, token)?;
        let selected = rfd::AsyncFileDialog::new()
            .set_parent(&parent)
            .set_title("授予插件访问所选目录")
            .pick_folder()
            .await;
        let _ = parent.set_focus();
        if cancel.is_cancelled() {
            return Err(Error::cancelled());
        }
        let Some(selected) = selected else {
            return Ok(Value::Null);
        };
        return Ok(json!(
            active.files.open_path(selected.path().to_path_buf())?
        ));
    }
    if method == "directory.space" {
        let area = field(&payload, "area")?;
        if !["data", "cache", "temp"].contains(&area) {
            return Err(Error::invalid("area 应为 data/cache/temp"));
        }
        let state = app.state::<AppState>();
        let path = if area == "temp" {
            state.data_dir.join("plugin-temp").join(token)
        } else {
            state
                .data_dir
                .join("plugin-data")
                .join(&active.plugin_id)
                .join(area)
        };
        fs::create_dir_all(&path)?;
        return Ok(json!(active.files.open_path(path)?));
    }
    let active = active.clone();
    let method = method.to_string();
    tauri::async_runtime::spawn_blocking(move || {
        if cancel.is_cancelled() { return Err(Error::cancelled()); }
        let directory = field(&payload,"directory")?;
        let relative = payload.get("path").and_then(Value::as_str).unwrap_or("");
        let write = ["directory.write","directory.mkdir","directory.remove","directory.move","directory.copy"].contains(&method.as_str());
        if write { permission(&active,"files:write")?; }
        let path = active.files.directory(directory,relative,!["directory.write","directory.mkdir"].contains(&method.as_str()))?;
        match method.as_str() {
            "directory.list" => {
                let offset = payload.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
                let mut entries = fs::read_dir(path)?.collect::<std::io::Result<Vec<_>>>()?;
                entries.sort_by_key(|entry|entry.file_name());
                let total = entries.len();
                let items = entries.into_iter().skip(offset).take(200).map(|entry| {
                    let metadata = entry.metadata()?;
                    Ok(json!({"name":entry.file_name().to_string_lossy(),"kind":if metadata.is_dir(){"directory"}else{"file"},"size":metadata.len(),"link":entry.file_type()?.is_symlink()}))
                }).collect::<Result<Vec<_>>>()?;
                Ok(json!({"entries":items,"total":total,"nextOffset":if offset+200<total {Some(offset+200)} else {None}}))
            },
            "directory.open" => Ok(json!(active.files.open_path(path)?)),
            "directory.stat" => { let metadata = fs::metadata(path)?; Ok(json!({"kind":if metadata.is_dir(){"directory"}else{"file"},"size":metadata.len(),"readonly":metadata.permissions().readonly(),"modified":metadata.modified().ok().and_then(|t|t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d|d.as_millis())})) },
            "directory.write" => {
                let bytes = STANDARD.decode(field(&payload,"data")?).map_err(|_|Error::invalid("无效数据编码"))?;
                if bytes.len()>crate::plugin_input::CHUNK_BYTES { return Err(Error::limit("分块写入最多 256 KiB")); }
                let offset = payload.get("offset").and_then(Value::as_u64).unwrap_or(0);
                let truncate = payload.get("truncate").and_then(Value::as_bool).unwrap_or(false);
                let mut file = fs::OpenOptions::new().write(true).create(true).truncate(truncate).open(path)?;
                file.seek(SeekFrom::Start(offset))?; file.write_all(&bytes)?; file.sync_data()?;
                Ok(json!({"written":bytes.len(),"offset":offset+bytes.len() as u64}))
            },
            "directory.mkdir" => { fs::create_dir(path)?; Ok(Value::Null) },
            "directory.remove" => {
                if relative.is_empty() { return Err(Error::invalid("不能删除授权根目录")); }
                if path.is_dir() { fs::remove_dir(path)?; } else { fs::remove_file(path)?; }
                Ok(Value::Null)
            },
            "directory.move" | "directory.copy" => {
                if relative.is_empty() { return Err(Error::invalid("不能移动授权根目录")); }
                let destination = active.files.directory(field(&payload,"targetDirectory")?,field(&payload,"targetPath")?,false)?;
                if destination.exists() { return Err(Error::new("STATE_CONFLICT","目标已存在")); }
                if method == "directory.copy" { copy(&path,&destination,&cancel)?; } else { fs::rename(path,destination)?; }
                Ok(Value::Null)
            },
            _ => Err(Error::new("UNSUPPORTED","未知目录操作")),
        }
    }).await.map_err(|e|Error::new("INTERNAL_ERROR",e.to_string()))?
}

fn copy(
    source: &std::path::Path,
    destination: &std::path::Path,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<()> {
    use std::io::Read;
    if source.is_dir() && destination.starts_with(source) {
        return Err(Error::invalid("不能将目录复制到自身内部"));
    }
    fn transfer(
        source: &std::path::Path,
        target: &mut fs::File,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        let mut input = fs::File::open(source)?;
        let mut buffer = vec![0u8; crate::plugin_input::CHUNK_BYTES];
        loop {
            if cancel.is_cancelled() {
                return Err(Error::cancelled());
            }
            let count = input.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            target.write_all(&buffer[..count])?;
        }
        target.sync_all()?;
        Ok(())
    }
    let parent = destination
        .parent()
        .ok_or_else(|| Error::invalid("目标目录无效"))?;
    if source.is_file() {
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        transfer(source, temporary.as_file_mut(), cancel)?;
        temporary
            .persist_noclobber(destination)
            .map_err(|e| Error::from(e.error))?;
    } else {
        let temporary = tempfile::tempdir_in(parent)?;
        for (index, entry) in walkdir::WalkDir::new(source)
            .follow_links(false)
            .into_iter()
            .enumerate()
        {
            if cancel.is_cancelled() {
                return Err(Error::cancelled());
            }
            if index > 10000 {
                return Err(Error::limit("单次目录复制最多10000项"));
            }
            let entry = entry.map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
            if entry.file_type().is_symlink() || !entry.path().canonicalize()?.starts_with(source) {
                return Err(Error::denied());
            }
            let relative = entry
                .path()
                .strip_prefix(source)
                .map_err(|_| Error::denied())?;
            if relative.as_os_str().is_empty() {
                continue;
            }
            let target = temporary.path().join(relative);
            if entry.file_type().is_dir() {
                fs::create_dir(target)?;
            } else {
                let mut output = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(target)?;
                transfer(entry.path(), &mut output, cancel)?;
            }
        }
        if destination.exists() {
            return Err(Error::new("STATE_CONFLICT", "目标已存在"));
        }
        fs::rename(temporary.path(), destination)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_util::sync::CancellationToken;
    #[test]
    fn recursive_copy_preserves_files_and_rejects_self_or_existing_destination() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("源目录");
        fs::create_dir_all(source.join("子目录")).unwrap();
        fs::write(source.join("子目录/文本.txt"), "中文内容").unwrap();
        let source = source.canonicalize().unwrap();
        let cancel = CancellationToken::new();
        let destination = root.path().join("目标");
        copy(&source, &destination, &cancel).unwrap();
        assert_eq!(
            fs::read_to_string(destination.join("子目录/文本.txt")).unwrap(),
            "中文内容"
        );
        assert!(copy(&source, &source.join("自身"), &cancel).is_err());
        assert!(copy(&source, &destination, &cancel).is_err());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
    }
    #[test]
    fn cancelled_copy_leaves_no_partial_file_or_directory() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        fs::create_dir(&source).unwrap();
        let file = source.join("large.bin");
        fs::write(&file, vec![7; 1024 * 1024]).unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            copy(&file, &root.path().join("partial.bin"), &cancel)
                .unwrap_err()
                .code,
            "CANCELLED"
        );
        assert_eq!(
            copy(&source, &root.path().join("partial"), &cancel)
                .unwrap_err()
                .code,
            "CANCELLED"
        );
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }
}
