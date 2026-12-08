use std::{
    fs::{self, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

const MAX_BYTES: u64 = 512 * 1024;
const PREVIEW_BYTES: u64 = 64 * 1024;
static DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
static WRITER: Mutex<()> = Mutex::new(());

pub fn initialize(data_dir: &Path) -> std::io::Result<()> {
    let directory = data_dir.join("logs");
    fs::create_dir_all(&directory)?;
    if DIRECTORY.set(directory).is_ok() {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            write(format_args!("panic: {info}"));
            previous(info);
        }));
    }
    Ok(())
}

fn append(directory: &Path, message: &str) -> std::io::Result<()> {
    let current = directory.join("host.log");
    let mut end = message.len().min(8192);
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    let line = format!("{} {}\n", chrono::Utc::now().to_rfc3339(), &message[..end]);
    if fs::metadata(&current).map_or(0, |m| m.len()) + line.len() as u64 > MAX_BYTES {
        let older = directory.join("host.2.log");
        if older.exists() {
            fs::remove_file(&older)?;
        }
        let old = directory.join("host.1.log");
        if old.exists() {
            fs::rename(&old, older)?;
        }
        if current.exists() {
            fs::rename(&current, old)?;
        }
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(current)?
        .write_all(line.as_bytes())
}

pub fn write(arguments: std::fmt::Arguments<'_>) {
    let message = arguments.to_string();
    eprintln!("{message}");
    if let Some(directory) = DIRECTORY.get() {
        // Panic hooks must not deadlock if an error happens while writing a log.
        if std::thread::panicking() {
            if let Ok(_guard) = WRITER.try_lock() {
                let _ = append(directory, &message);
            }
        } else {
            let _guard = WRITER
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let _ = append(directory, &message);
        }
    }
}

pub fn preview(data_dir: &Path) -> std::io::Result<String> {
    let path = data_dir.join("logs/host.log");
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(error) => return Err(error),
    };
    let start = file.metadata()?.len().saturating_sub(PREVIEW_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(PREVIEW_BYTES).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[macro_export]
macro_rules! host_error {
    ($($argument:tt)*) => { $crate::host_log::write(format_args!($($argument)*)) };
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn logs_rotate_stay_bounded_and_preview_is_a_tail() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        fs::create_dir(&logs).unwrap();
        for _ in 0..300 {
            append(&logs, &"日志".repeat(2000)).unwrap();
        }
        append(&logs, "final-marker").unwrap();
        let files: Vec<_> = fs::read_dir(&logs).unwrap().collect();
        assert_eq!(files.len(), 3);
        for file in files {
            assert!(file.unwrap().metadata().unwrap().len() <= MAX_BYTES);
        }
        let tail = preview(dir.path()).unwrap();
        assert!(tail.ends_with("final-marker\n"));
        assert!(tail.len() <= PREVIEW_BYTES as usize + 3);
    }
}
