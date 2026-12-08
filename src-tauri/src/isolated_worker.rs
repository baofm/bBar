//! Short-lived Windows workers keep Shell and JSON Schema caches out of the host.
//! Only inherited pipes carry data; no listener, files, or Tauri state are opened.
use crate::storage::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    io::{Read, Write},
    os::windows::{io::OwnedHandle, process::CommandExt},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, SyncSender},
    thread::JoinHandle,
    time::{Duration, Instant},
};

const ARGUMENT: &str = "--bbar-internal-worker-v1";
const MAX_FRAME: usize = 16 * 1024 * 1024;
pub const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    Icon { path: PathBuf },
    Schemas { schemas: Vec<Value> },
    Instance { schema: Value, value: Value },
}

fn read_frame(reader: &mut impl Read) -> Result<Vec<u8>> {
    let mut length = [0; 4];
    reader.read_exact(&mut length).map_err(|e| e.to_string())?;
    let length = u32::from_le_bytes(length) as usize;
    if length == 0 || length > MAX_FRAME {
        return Err("工作进程消息大小超限".into());
    }
    let mut bytes = vec![0; length];
    reader.read_exact(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes)
}

fn write_frame(writer: &mut impl Write, bytes: &[u8]) -> Result<()> {
    if bytes.is_empty() || bytes.len() > MAX_FRAME {
        return Err("工作进程消息大小超限".into());
    }
    writer
        .write_all(&(bytes.len() as u32).to_le_bytes())
        .and_then(|_| writer.write_all(bytes))
        .and_then(|_| writer.flush())
        .map_err(|e| e.to_string())
}

fn execute(request: Request) -> Result<Value> {
    match request {
        Request::Icon { path } => Ok(crate::apps::extract_icon(&path).into()),
        Request::Schemas { schemas } => {
            for schema in schemas {
                jsonschema::validator_for(&schema).map_err(|e| e.to_string())?;
            }
            Ok(Value::Null)
        }
        Request::Instance { schema, value } => {
            jsonschema::validator_for(&schema)
                .map_err(|e| e.to_string())?
                .validate(&value)
                .map_err(|e| e.to_string())?;
            Ok(Value::Null)
        }
    }
}

/// Called before logging, single-instance registration, COM or WebView setup.
pub fn run_if_requested() -> bool {
    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(ARGUMENT)) {
        return false;
    }
    // Match Tauri's DPI setup without creating its runtime or any windows.
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        SetProcessDpiAwarenessContext,
    };
    unsafe {
        if SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_err() {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE);
        }
    }
    // Match the application's original scan thread. Some Shell handlers return
    // different fallback artwork in an STA; keep one MTA for the whole batch.
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    let com_initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    while let Ok(bytes) = read_frame(&mut input) {
        let response = serde_json::from_slice(&bytes)
            .map_err(|e| e.to_string())
            .and_then(execute);
        let Ok(bytes) = serde_json::to_vec(&response) else {
            break;
        };
        if write_frame(&mut output, &bytes).is_err() {
            break;
        }
    }
    if com_initialized {
        unsafe { CoUninitialize() };
    }
    true
}

pub struct Worker {
    child: Child,
    // Closing the job also kills descendants if the host is forcibly terminated.
    job: Option<OwnedHandle>,
    sender: Option<SyncSender<Vec<u8>>>,
    receiver: Receiver<Result<Value>>,
    io: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn start() -> Result<Self> {
        let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
        command.arg(ARGUMENT);
        Self::spawn(command)
    }

    fn spawn(mut command: Command) -> Result<Self> {
        command
            .creation_flags(0x08000000) // CREATE_NO_WINDOW
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let child = command.spawn().map_err(|e| e.to_string())?;
        let (sender, requests) = mpsc::sync_channel::<Vec<u8>>(1);
        let (responses, receiver) = mpsc::sync_channel(1);
        let mut worker = Self {
            child,
            job: None,
            sender: Some(sender),
            receiver,
            io: None,
        };
        // No request is sent until assignment succeeds. Before that, parent death
        // closes stdin and the worker exits without doing any work.
        worker.job = Some(crate::native::attach_job(&worker.child).map_err(|e| e.to_string())?);
        let mut input = worker.child.stdin.take().ok_or("工作进程输入管道不可用")?;
        let mut output = worker.child.stdout.take().ok_or("工作进程输出管道不可用")?;
        worker.io = Some(
            std::thread::Builder::new()
                .name("bbar-worker-io".into())
                .spawn(move || {
                    while let Ok(bytes) = requests.recv() {
                        let response = write_frame(&mut input, &bytes)
                            .and_then(|_| read_frame(&mut output))
                            .and_then(|bytes| {
                                serde_json::from_slice::<Result<Value>>(&bytes)
                                    .map_err(|e| e.to_string())
                            })
                            .and_then(|value| value);
                        let failed = response.is_err();
                        if responses.send(response).is_err() || failed {
                            break;
                        }
                    }
                })
                .map_err(|e| e.to_string())?,
        );
        Ok(worker)
    }

    pub fn call(
        &mut self,
        request: &Request,
        timeout: Duration,
        cancelled: impl Fn() -> bool,
    ) -> Result<Value> {
        let bytes = serde_json::to_vec(request).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_FRAME {
            return Err("工作进程消息大小超限".into());
        }
        let result = self.exchange(bytes, timeout, cancelled);
        if result.is_err() {
            self.stop();
        }
        result
    }

    fn exchange(
        &mut self,
        bytes: Vec<u8>,
        timeout: Duration,
        cancelled: impl Fn() -> bool,
    ) -> Result<Value> {
        if cancelled() {
            return Err("工作进程操作已取消".into());
        }
        self.sender
            .as_ref()
            .ok_or("工作进程已关闭")?
            .try_send(bytes)
            .map_err(|e| e.to_string())?;
        let deadline = Instant::now() + timeout;
        loop {
            if cancelled() {
                return Err("工作进程操作已取消".into());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("工作进程超时".into());
            }
            match self
                .receiver
                .recv_timeout(remaining.min(Duration::from_millis(25)))
            {
                Ok(value) => return value,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("工作进程异常退出".into()),
            }
        }
    }

    fn stop(&mut self) {
        self.sender.take();
        self.job.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(io) = self.io.take() {
            let _ = io.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn framing_rejects_oversized_and_truncated_messages() {
        assert!(read_frame(&mut ((MAX_FRAME as u32 + 1).to_le_bytes().as_slice())).is_err());
        assert!(read_frame(&mut [3, 0, 0, 0, b'{'].as_slice()).is_err());
        let mut bytes = Vec::new();
        write_frame(&mut bytes, b"{}\n").unwrap();
        assert_eq!(read_frame(&mut bytes.as_slice()).unwrap(), b"{}\n");
    }

    #[test]
    fn worker_preserves_schema_and_instance_validation() {
        let schema = json!({"type":"object","properties":{"n":{"$ref":"#/$defs/n"}},"required":["n"],"additionalProperties":false,"$defs":{"n":{"type":"integer","minimum":2}}});
        assert!(
            execute(Request::Schemas {
                schemas: vec![schema.clone()]
            })
            .is_ok()
        );
        assert!(
            execute(Request::Instance {
                schema: schema.clone(),
                value: json!({"n":2})
            })
            .is_ok()
        );
        for value in [json!({}), json!({"n":1}), json!({"n":2,"extra":true})] {
            assert!(
                execute(Request::Instance {
                    schema: schema.clone(),
                    value
                })
                .is_err()
            );
        }
        for schema in [json!({"type":"bogus"}), json!({"$ref":"#/missing"})] {
            assert!(
                execute(Request::Schemas {
                    schemas: vec![schema]
                })
                .is_err()
            );
        }
    }

    #[test]
    fn timeout_cancellation_and_crash_reap_workers() {
        for mode in ["timeout", "cancel", "crash"] {
            let mut command = Command::new("powershell.exe");
            command.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                if mode == "crash" {
                    "exit 7"
                } else {
                    "Start-Sleep -Seconds 60"
                },
            ]);
            let mut worker = Worker::spawn(command).unwrap();
            let started = Instant::now();
            assert!(
                worker
                    .call(
                        &Request::Schemas { schemas: vec![] },
                        Duration::from_millis(600),
                        || mode == "cancel" && started.elapsed() > Duration::from_millis(50)
                    )
                    .is_err()
            );
            assert!(worker.child.try_wait().unwrap().is_some());
            assert!(started.elapsed() < Duration::from_secs(5));
        }
    }

    #[test]
    fn closing_the_job_terminates_the_worker_without_an_explicit_kill() {
        let mut command = Command::new("powershell.exe");
        command.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Start-Sleep -Seconds 60",
        ]);
        let mut worker = Worker::spawn(command).unwrap();
        drop(worker.job.take());
        let deadline = Instant::now() + Duration::from_secs(5);
        while worker.child.try_wait().unwrap().is_none() {
            assert!(
                Instant::now() < deadline,
                "job closure did not terminate worker"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
