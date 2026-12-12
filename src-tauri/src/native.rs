use crate::{
    models::PluginRecord,
    native_protocol::{Capabilities, FEATURES},
    native_tasks::{NativeTask, TaskUpdate, Tasks},
    plugins,
    sdk::{Error, Result},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};

pub struct NativeManager {
    processes: Mutex<HashMap<String, Arc<NativeProcess>>>,
    #[cfg(windows)]
    parent_hwnd: Option<isize>,
}

pub struct NativeProcess {
    root: PathBuf,
    app: AppHandle,
    plugin_id: String,
    tasks: Mutex<Tasks>,
    events: Mutex<()>,
    stopping: Mutex<()>,
    background: bool,
    started_at: u64,
    capabilities: Mutex<Capabilities>,
    negotiation_error: Mutex<Option<Error>>,
    negotiated: tokio::sync::Notify,
    child: Mutex<Child>,
    input: mpsc::SyncSender<Vec<u8>>,
    pending: Mutex<HashMap<u64, tokio::sync::oneshot::Sender<Result<Value>>>>,
    next: AtomicU64,
    hello_id: AtomicU64,
    stopped: AtomicBool,
    #[cfg(windows)]
    job: Mutex<Option<std::os::windows::io::OwnedHandle>>,
}

impl NativeManager {
    pub fn new(_app: &AppHandle) -> Result<Self> {
        // Setup runs on the UI thread before plugin requests are accepted. The
        // main window lives until app exit, so its HWND is stable across helper
        // restarts. Never query it while holding plugin_mutation/processes:
        // Window::hwnd dispatches to the UI thread, whose synchronous status and
        // snapshot commands can be waiting for those same locks.
        #[cfg(windows)]
        let parent_hwnd = _app
            .get_window("main")
            .map(|window| {
                window
                    .hwnd()
                    .map(|handle| handle.0 as isize)
                    .map_err(|error| error.to_string())
            })
            .transpose()?;
        Ok(Self {
            processes: Mutex::new(HashMap::new()),
            #[cfg(windows)]
            parent_hwnd,
        })
    }

    pub fn capabilities(&self, record: &PluginRecord) -> Result<Capabilities> {
        let native = record
            .manifest
            .native
            .as_ref()
            .ok_or_else(|| Error::new("UNSUPPORTED", "插件没有原生辅助程序"))?;
        Ok(self
            .processes
            .lock()
            .unwrap()
            .get(&record.manifest.id)
            .filter(|process| !process.stopped.load(Ordering::SeqCst))
            .map_or_else(
                || Capabilities::unverified(native.protocol_version),
                |process| process.capabilities.lock().unwrap().clone(),
            ))
    }

    pub fn status(&self) -> Vec<Value> {
        self.processes.lock().unwrap().iter().map(|(id, process)| {
            let tasks = process.tasks.lock().unwrap();
            json!({
            "id":id,"running":!process.stopped.load(Ordering::SeqCst),"background":process.background,
            "startedAt":process.started_at,"pid":process.child.lock().unwrap().id(),
            "generation":tasks.generation,
            "capabilities":process.capabilities.lock().unwrap().clone(),"tasks":tasks.list()
        })}).collect()
    }

    pub fn tick(&self) {
        let processes: Vec<_> = self.processes.lock().unwrap().values().cloned().collect();
        for process in processes {
            let _events = process.events.lock().unwrap();
            let overdue = process.tasks.lock().unwrap().overdue();
            for task in overdue {
                process.emit("task", json!(task));
                let _ = process.app.emit_to("main", "native-status-changed", ());
            }
        }
    }
    pub fn running(&self, id: &str) -> bool {
        self.processes
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|process| !process.stopped.load(Ordering::SeqCst))
    }

    pub fn stop(&self, id: &str) {
        let process = self.processes.lock().unwrap().get(id).cloned();
        if let Some(process) = process {
            process.stop();
        }
    }

    pub fn close_page(&self, id: &str) {
        let process = {
            let processes = self.processes.lock().unwrap();
            if processes.get(id).is_some_and(|process| !process.background) {
                processes.get(id).cloned()
            } else {
                None
            }
        };
        if let Some(process) = process {
            process.stop();
        }
    }

    pub fn forget(&self, id: &str) {
        let process = self.processes.lock().unwrap().remove(id);
        if let Some(process) = process {
            process.stop();
        }
    }

    pub fn stop_all(&self) {
        let processes: Vec<_> = self
            .processes
            .lock()
            .unwrap()
            .drain()
            .map(|(_, process)| process)
            .collect();
        for process in processes {
            process.stop();
        }
    }

    pub fn tasks(&self, id: &str) -> Result<Vec<NativeTask>> {
        let process = self.processes.lock().unwrap().get(id).cloned();
        if let Some(process) = process {
            process.require("tasks")?;
            Ok(process.tasks.lock().unwrap().list())
        } else {
            Ok(Vec::new())
        }
    }
    pub fn cancel_task(&self, plugin_id: &str, id: &str) -> Result<()> {
        let process = self
            .processes
            .lock()
            .unwrap()
            .get(plugin_id)
            .cloned()
            .ok_or_else(|| Error::new("NOT_FOUND", "原生进程没有运行"))?;
        process.cancel_task(id)
    }

    pub fn get_or_start(
        &self,
        app: &AppHandle,
        record: &PluginRecord,
    ) -> Result<Arc<NativeProcess>> {
        let native = record
            .manifest
            .native
            .as_ref()
            .ok_or("插件没有原生辅助程序")?;
        if !record.runnable()
            || !record
                .manifest
                .permissions
                .iter()
                .any(|p| p == "native:run")
        {
            return Err(Error::denied());
        }
        if bbar_plugin_protocol::platform::current() != Some(native.platform.as_str()) {
            return Err(Error::new(
                "UNSUPPORTED",
                format!(
                    "此插件后台需要 {}，当前宿主为 {}-{}",
                    native.platform,
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ),
            ));
        }
        // Runtime discovery can read settings and run a bounded probe. Do it
        // outside the process lock (snapshots lock the store before processes).
        if let Some(process) = self.processes.lock().unwrap().get(&record.manifest.id)
            && process.root == record.root
            && !process.stopped.load(Ordering::SeqCst)
        {
            return Ok(process.clone());
        }
        let node = if crate::node_runtime::is_node(record) {
            Some(
                crate::node_runtime::resolve(app, record)
                    .map_err(|e| Error::new("NODE_RUNTIME_UNAVAILABLE", e))?,
            )
        } else {
            None
        };
        let mut processes = self.processes.lock().unwrap();
        if let Some(process) = processes.get(&record.manifest.id) {
            if process.root == record.root && !process.stopped.load(Ordering::SeqCst) {
                return Ok(process.clone());
            }
            process.stop();
        }
        #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
        crate::acceptance::pause_native_start(&record.manifest.id)?;
        let executable = plugins::resource_path(&record.root, &native.executable)?;
        let uses_node = node.is_some();
        let process_path = |path: PathBuf| {
            if uses_node {
                crate::node_runtime::program_path(&path)
            } else {
                path
            }
        };
        let working_directory = process_path(record.root.clone());
        let mut command = if let Some(node) = node {
            let mut command = Command::new(node.path);
            // An absolute entry path is an argument, never shell text.
            command
                .arg("--")
                .arg(crate::node_runtime::program_path(&executable));
            crate::node_runtime::clean_environment(&mut command);
            command
        } else {
            Command::new(executable)
        };
        command
            .current_dir(working_directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let data_root = app
            .state::<crate::commands::AppState>()
            .data_dir
            .join("plugin-data")
            .join(&record.manifest.id);
        std::fs::create_dir_all(data_root.join("data"))?;
        std::fs::create_dir_all(data_root.join("cache"))?;
        let data_dir = process_path(data_root.join("data"));
        let cache_dir = process_path(data_root.join("cache"));
        command
            .env("BBAR_PLUGIN_DATA_DIR", &data_dir)
            .env("BBAR_PLUGIN_CACHE_DIR", &cache_dir)
            .env("BTOOLS_PLUGIN_DATA_DIR", &data_dir)
            .env("BTOOLS_PLUGIN_CACHE_DIR", &cache_dir);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000004); // CREATE_NO_WINDOW | CREATE_SUSPENDED
            if let Some(hwnd) = self.parent_hwnd {
                let hwnd = hwnd.to_string();
                command
                    .env("BBAR_PARENT_HWND", &hwnd)
                    .env("BTOOLS_PARENT_HWND", &hwnd);
            }
        }
        #[cfg(target_os = "macos")]
        crate::platform::process::configure(&mut command);
        let mut child = command
            .spawn()
            .map_err(|e| Error::new("NATIVE_ERROR", format!("原生程序启动失败：{e}")))?;
        #[cfg(windows)]
        let job = match attach_job(&child) {
            Ok(job) => job,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        #[cfg(windows)]
        if let Err(error) = resume_child(&child) {
            drop(job);
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
        let mut input = child.stdin.take().expect("piped stdin");
        let (input_sender, input_receiver) = mpsc::sync_channel::<Vec<u8>>(32);
        let output = child.stdout.take().expect("piped stdout");
        let errors = child.stderr.take().expect("piped stderr");
        let process = Arc::new(NativeProcess {
            root: record.root.clone(),
            app: app.clone(),
            plugin_id: record.manifest.id.clone(),
            tasks: Mutex::new(Tasks::default()),
            events: Mutex::new(()),
            stopping: Mutex::new(()),
            background: native.background,
            started_at: crate::backup::now(),
            capabilities: Mutex::new(Capabilities::unverified(native.protocol_version)),
            negotiation_error: Mutex::new(None),
            negotiated: tokio::sync::Notify::new(),
            child: Mutex::new(child),
            input: input_sender,
            pending: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
            hello_id: AtomicU64::new(0),
            stopped: AtomicBool::new(false),
            #[cfg(windows)]
            job: Mutex::new(Some(job)),
        });
        let writer_process = Arc::downgrade(&process);
        std::thread::spawn(move || {
            while let Ok(bytes) = input_receiver.recv() {
                if bytes.is_empty() {
                    break;
                }
                if input.write_all(&bytes).is_err() {
                    if let Some(process) = writer_process.upgrade() {
                        process.stop_with_reason(true);
                    }
                    break;
                }
            }
        });
        let weak = Arc::downgrade(&process);
        let handle = app.clone();
        let id = record.manifest.id.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(output);
            let mut event_window = Instant::now();
            let mut event_count = 0;
            let mut line = Vec::new();
            loop {
                line.clear();
                let read = (&mut reader)
                    .take(1024 * 1024 + 1)
                    .read_until(b'\n', &mut line);
                let Some(process) = weak.upgrade() else { break };
                if !matches!(read, Ok(size) if size > 0 && size <= 1024 * 1024) {
                    break;
                }
                let Ok(mut message) = serde_json::from_slice::<Value>(&line) else {
                    break;
                };
                if line.capacity() > 64 * 1024 {
                    line.shrink_to(64 * 1024);
                }
                if let Some(event) = message
                    .get("event")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                {
                    let _events = process.events.lock().unwrap();
                    if process.stopped.load(Ordering::SeqCst) {
                        break;
                    }
                    {
                        let capabilities = process.capabilities.lock().unwrap();
                        if capabilities.protocol_version.is_some()
                            && (!capabilities.supports("events")
                                || (event == "task" && !capabilities.supports("tasks")))
                        {
                            break;
                        }
                    }
                    if line.len() > 64 * 1024
                        || event.is_empty()
                        || event.len() > 100
                        || event.starts_with("__")
                    {
                        break;
                    }
                    if event_window.elapsed() >= Duration::from_secs(1) {
                        event_window = Instant::now();
                        event_count = 0;
                    }
                    event_count += 1;
                    if event_count > 120 {
                        break;
                    }
                    let payload = message
                        .as_object_mut()
                        .and_then(|map| map.remove("payload"))
                        .unwrap_or(Value::Null);
                    if event == "task" {
                        let Ok(update) = serde_json::from_value::<TaskUpdate>(payload) else {
                            break;
                        };
                        let changed = process.tasks.lock().unwrap().update(update);
                        match changed {
                            Ok(Some(task)) => process.emit("task", json!(task)),
                            Ok(None) => (),
                            Err(_) => break,
                        }
                    } else {
                        process.emit(&event, payload);
                    }
                    continue;
                }
                let Some(sequence) = message.get("id").and_then(Value::as_u64) else {
                    break;
                };
                if let Some(reply) = process.pending.lock().unwrap().remove(&sequence) {
                    let mut result = if message.get("ok").and_then(Value::as_bool) == Some(true) {
                        Ok(message
                            .as_object_mut()
                            .and_then(|map| map.remove("result"))
                            .unwrap_or(Value::Null))
                    } else {
                        Err(Error::new(
                            "NATIVE_ERROR",
                            message
                                .get("error")
                                .and_then(Value::as_str)
                                .unwrap_or("原生操作失败"),
                        ))
                    };
                    if process.hello_id.load(Ordering::SeqCst) == sequence {
                        result = result.and_then(|value| {
                            *process.capabilities.lock().unwrap() =
                                Capabilities::negotiated(value.clone())?;
                            Ok(value)
                        });
                    }
                    let _ = reply.send(result);
                }
            }
            if let Some(process) = weak.upgrade() {
                let unexpected = !process.stopped.load(Ordering::SeqCst);
                process.stop_with_reason(unexpected);
                if unexpected {
                    let state = handle.state::<crate::commands::AppState>();
                    let mut store = state.store.lock().unwrap();
                    let installed = store
                        .db
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM plugins WHERE id=?1)",
                            [&id],
                            |row| row.get::<_, bool>(0),
                        )
                        .unwrap_or(false);
                    if installed {
                        let _ = store.append_plugin_log(
                            &id,
                            "error",
                            "native",
                            "原生辅助程序已退出或通信中断；下次操作可重新启动。",
                        );
                    }
                }
            }
            let _ = handle.emit_to("main", "catalog-changed", ());
        });
        let handle = app.clone();
        let id = record.manifest.id.clone();
        let weak = Arc::downgrade(&process);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(errors);
            let mut continuation = false;
            loop {
                let mut bytes = Vec::new();
                match (&mut reader).take(4096).read_until(b'\n', &mut bytes) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if !continuation {
                            let Some(process) = weak.upgrade() else { break };
                            let _events = process.events.lock().unwrap();
                            if !process.stopped.load(Ordering::SeqCst) {
                                handle.state::<crate::commands::AppState>().logs.push(
                                    &id,
                                    "warn",
                                    "native",
                                    String::from_utf8_lossy(&bytes).trim(),
                                );
                            }
                        }
                        continuation = !bytes.ends_with(b"\n");
                    }
                }
            }
        });
        processes.insert(record.manifest.id.clone(), process.clone());
        if native.protocol_version.is_some() {
            let negotiating = process.clone();
            tauri::async_runtime::spawn(async move {
                negotiating.negotiate().await;
            });
        }
        let _ = app.emit_to("main", "catalog-changed", ());
        Ok(process)
    }
}

pub fn validate_method(method: &str) -> Result<()> {
    if method.is_empty()
        || method.len() > 100
        || method.starts_with("__")
        || method.chars().any(char::is_control)
    {
        return Err(Error::invalid("原生方法名称无效或属于宿主保留方法"));
    }
    Ok(())
}

impl NativeProcess {
    async fn negotiate(&self) {
        let cancellation = tokio_util::sync::CancellationToken::new();
        let result = self
            .request_frame(
                "__hello".into(),
                json!({"protocolVersion":1,"features":FEATURES}),
                &cancellation,
                Duration::from_secs(3),
                None,
            )
            .await
            .and_then(Capabilities::negotiated);
        match result {
            Ok(capabilities) => {
                *self.capabilities.lock().unwrap() = capabilities;
            }
            Err(error) => {
                *self.negotiation_error.lock().unwrap() = Some(error.clone());
                self.negotiated.notify_waiters();
                self.stop_with_reason(true);
                let state = self.app.state::<crate::commands::AppState>();
                let mut store = state.store.lock().unwrap();
                let installed = store
                    .db
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM plugins WHERE id=?1)",
                        [&self.plugin_id],
                        |row| row.get::<_, bool>(0),
                    )
                    .unwrap_or(false);
                if installed {
                    let _ = store.append_plugin_log(
                        &self.plugin_id,
                        "error",
                        "host",
                        &format!("原生协议协商失败：{error}"),
                    );
                }
            }
        }
        self.negotiated.notify_waiters();
    }

    pub(crate) async fn ensure_ready(
        &self,
        cancellation: &tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        loop {
            let notified = self.negotiated.notified();
            {
                let capabilities = self.capabilities.lock().unwrap();
                if capabilities.state == "legacy" || capabilities.state == "ready" {
                    return Ok(());
                }
            }
            if let Some(error) = self.negotiation_error.lock().unwrap().clone() {
                return Err(error);
            }
            tokio::select! {
                biased;
                _ = cancellation.cancelled() => return Err(Error::cancelled()),
                _ = notified => (),
            }
        }
    }

    fn require(&self, feature: &str) -> Result<()> {
        let capabilities = self.capabilities.lock().unwrap();
        if capabilities.state == "ready" && !capabilities.supports(feature) {
            return Err(Error::new(
                "UNSUPPORTED",
                format!("原生程序未实现 {feature}"),
            ));
        }
        Ok(())
    }
    fn emit(&self, event: &str, payload: Value) {
        // All callers hold events, so stopping fences old-process events before a restart.
        let tokens: Vec<_> = self
            .app
            .state::<crate::commands::AppState>()
            .active
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, active)| {
                active.plugin_id == self.plugin_id && !active.cancellation.is_cancelled()
            })
            .map(|(token, _)| token.clone())
            .collect();
        let script = format!(
            "window.__bbarNativeEvent?.({})",
            json!({"event":event,"payload":payload})
        );
        for token in tokens {
            if let Some(view) = self.app.get_webview(&token) {
                let _ = view.eval(&script);
            }
        }
        if event == "task" {
            let _ = self.app.emit_to("main", "native-status-changed", ());
        }
    }
    fn send(&self, id: u64, method: &str, payload: Value) -> Result<()> {
        self.send_context(id, method, payload, None)
    }

    fn send_context(
        &self,
        id: u64,
        method: &str,
        payload: Value,
        context: Option<Value>,
    ) -> Result<()> {
        if self.stopped.load(Ordering::SeqCst) {
            return Err(Error::new("NATIVE_ERROR", "原生程序已停止"));
        }
        let mut frame = json!({"id":id,"method":method,"payload":payload});
        if let Some(context) = context {
            frame["context"] = context;
        }
        let mut bytes = serde_json::to_vec(&frame).expect("JSON value");
        if bytes.len() >= 1024 * 1024 {
            return Err(Error::limit("原生协议帧超过 1 MiB"));
        }
        bytes.push(b'\n');
        self.input.try_send(bytes).map_err(|error| match error {
            mpsc::TrySendError::Full(_) => Error::new("BUSY", "原生程序输入队列已满"),
            mpsc::TrySendError::Disconnected(_) => Error::new("NATIVE_ERROR", "原生程序通信已中断"),
        })
    }
    pub async fn request(
        &self,
        method: String,
        payload: Value,
        cancellation: &tokio_util::sync::CancellationToken,
        owner: Option<(bool, Value)>,
    ) -> Result<Value> {
        self.ensure_ready(cancellation).await?;
        let context = if let Some((detached, context)) = owner {
            let supports = self.capabilities.lock().unwrap().supports("dialog-owner");
            if detached && !supports {
                return Err(Error::new(
                    "UNSUPPORTED",
                    "此原生程序不支持独立窗口对话框，请从主面板使用或升级插件",
                ));
            }
            supports.then_some(context)
        } else {
            None
        };
        self.request_frame(
            method,
            payload,
            cancellation,
            Duration::from_secs(120),
            context,
        )
        .await
    }

    async fn request_frame(
        &self,
        method: String,
        payload: Value,
        cancellation: &tokio_util::sync::CancellationToken,
        timeout: Duration,
        context: Option<Value>,
    ) -> Result<Value> {
        if cancellation.is_cancelled() {
            return Err(Error::cancelled());
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        if method == "__hello" {
            self.hello_id.store(id, Ordering::SeqCst);
        }
        let (sender, receiver) = tokio::sync::oneshot::channel();
        {
            let mut pending = self.pending.lock().unwrap();
            if self.stopped.load(Ordering::SeqCst) {
                return Err(Error::new("NATIVE_ERROR", "原生程序已停止"));
            }
            if pending.len() >= 32 {
                return Err(Error::limit("原生请求最多 32 个"));
            }
            pending.insert(id, sender);
        }
        if let Err(error) = self.send_context(id, &method, payload, context) {
            self.pending.lock().unwrap().remove(&id);
            return Err(error);
        }
        let result = tokio::select! {
            biased;
            _ = cancellation.cancelled() => Err(Error::cancelled()),
            response = receiver => response.unwrap_or_else(|_| Err(Error::new("NATIVE_ERROR", "原生程序已停止"))),
            _ = tokio::time::sleep(timeout) => Err(Error::new("TIMEOUT", format!("原生请求超时（{} 秒）", timeout.as_secs()))),
        };
        self.pending.lock().unwrap().remove(&id);
        if result
            .as_ref()
            .is_err_and(|e| matches!(e.code, "CANCELLED" | "TIMEOUT"))
        {
            let capabilities = self.capabilities.lock().unwrap();
            if capabilities.state == "legacy" || capabilities.supports("request-cancel") {
                let _ = self.send(0, "__cancel", json!({"requestId":id}));
            }
        }
        result
    }
    pub async fn start_task(
        &self,
        method: String,
        payload: Value,
        cancellation: &tokio_util::sync::CancellationToken,
    ) -> Result<NativeTask> {
        self.ensure_ready(cancellation).await?;
        self.require("tasks")?;
        if cancellation.is_cancelled() {
            return Err(Error::closed());
        }
        let task = {
            let _events = self.events.lock().unwrap();
            if self.stopped.load(Ordering::SeqCst) {
                return Err(Error::new("NATIVE_ERROR", "原生程序已停止"));
            }
            let task = self.tasks.lock().unwrap().start(method.clone())?;
            self.emit("task", json!(task));
            task
        };
        let result = self
            .request(
                "__task_start".into(),
                json!({"id":task.id,"method":method,"payload":payload}),
                cancellation,
                None,
            )
            .await;
        if let Err(error) = result {
            let _ = self.send(0, "__task_cancel", json!({"id":task.id}));
            let _events = self.events.lock().unwrap();
            let changed = self.tasks.lock().unwrap().fail(&task.id, &error.message);
            if let Some(task) = changed {
                self.emit("task", json!(task));
            }
            return Err(error);
        }
        self.tasks.lock().unwrap().get(&task.id)
    }
    pub fn cancel_task(&self, id: &str) -> Result<()> {
        self.require("tasks")?;
        let _events = self.events.lock().unwrap();
        let changed = self.tasks.lock().unwrap().cancel(id)?;
        if let Some(task) = changed {
            self.emit("task", json!(task));
            if let Err(error) = self.send(0, "__task_cancel", json!({"id":id})) {
                let changed = self.tasks.lock().unwrap().fail(id, &error.message);
                if let Some(task) = changed {
                    self.emit("task", json!(task));
                }
                return Err(error);
            }
        }
        Ok(())
    }
    fn stop(&self) {
        self.stop_with_reason(false);
    }
    fn stop_with_reason(&self, unexpected: bool) {
        let _stopping = self.stopping.lock().unwrap();
        {
            let _events = self.events.lock().unwrap();
            if self.stopped.swap(true, Ordering::SeqCst) {
                return;
            }
            let changed = self.tasks.lock().unwrap().stop(unexpected);
            for task in changed {
                self.emit("task", json!(task));
            }
        }
        for (_, reply) in self.pending.lock().unwrap().drain() {
            let _ = reply.send(Err(Error::new("NATIVE_ERROR", "原生程序已停止")));
        }
        let _ = self
            .input
            .try_send(b"{\"id\":0,\"method\":\"__shutdown\",\"payload\":{}}\n".to_vec());
        let mut child = self.child.lock().unwrap();
        #[cfg(not(target_os = "macos"))]
        {
            let deadline = Instant::now() + Duration::from_secs(2);
            while matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            #[cfg(windows)]
            {
                self.job.lock().unwrap().take();
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        #[cfg(target_os = "macos")]
        crate::platform::process::stop(&mut child, Duration::from_secs(2));
        let _ = self.input.try_send(Vec::new());
    }
}

impl Drop for NativeProcess {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
fn resume_child(child: &Child) -> Result<()> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows::Win32::System::{Diagnostics::ToolHelp::*, Threading::*};
    unsafe {
        let snapshot =
            CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).map_err(|error| error.to_string())?;
        let _snapshot = OwnedHandle::from_raw_handle(snapshot.0);
        let mut entry = THREADENTRY32 {
            dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        Thread32First(snapshot, &mut entry).map_err(|error| error.to_string())?;
        let mut resumed = false;
        loop {
            if entry.th32OwnerProcessID == child.id() {
                let thread = OpenThread(THREAD_SUSPEND_RESUME, false, entry.th32ThreadID)
                    .map_err(|error| error.to_string())?;
                let _thread = OwnedHandle::from_raw_handle(thread.0);
                if ResumeThread(thread) == u32::MAX {
                    return Err(std::io::Error::last_os_error().into());
                }
                resumed = true;
            }
            if Thread32Next(snapshot, &mut entry).is_err() {
                break;
            }
        }
        if resumed {
            Ok(())
        } else {
            Err(Error::new(
                "NATIVE_ERROR",
                "无法恢复已纳入 Job 的原生程序线程",
            ))
        }
    }
}

#[cfg(windows)]
pub(crate) fn attach_job(child: &Child) -> Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::Win32::{Foundation::HANDLE, System::JobObjects::*};
    unsafe {
        let handle = CreateJobObjectW(None, None).map_err(|e| e.to_string())?;
        let job = OwnedHandle::from_raw_handle(handle.0);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            &limits as *const _ as *const _,
            std::mem::size_of_val(&limits) as u32,
        )
        .map_err(|e| e.to_string())?;
        AssignProcessToJobObject(handle, HANDLE(child.as_raw_handle()))
            .map_err(|e| e.to_string())?;
        Ok(job)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::os::windows::{
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    };
    use windows::Win32::{
        Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::{Diagnostics::ToolHelp::*, Threading::*},
    };

    struct TestChild(Child);
    impl Drop for TestChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    struct Descendant(OwnedHandle);
    impl Drop for Descendant {
        fn drop(&mut self) {
            unsafe {
                if WaitForSingleObject(HANDLE(self.0.as_raw_handle()), 0) == WAIT_TIMEOUT {
                    let _ = TerminateProcess(HANDLE(self.0.as_raw_handle()), 1);
                }
            }
        }
    }
    fn descendant(parent: u32) -> Option<Descendant> {
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
            let _snapshot = OwnedHandle::from_raw_handle(snapshot.0);
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            Process32FirstW(snapshot, &mut entry).ok()?;
            loop {
                let name_length = entry
                    .szExeFile
                    .iter()
                    .position(|value| *value == 0)
                    .unwrap_or(entry.szExeFile.len());
                if entry.th32ParentProcessID == parent
                    && String::from_utf16_lossy(&entry.szExeFile[..name_length])
                        .eq_ignore_ascii_case("ping.exe")
                {
                    let handle = OpenProcess(
                        PROCESS_SYNCHRONIZE | PROCESS_TERMINATE,
                        false,
                        entry.th32ProcessID,
                    )
                    .ok()?;
                    return Some(Descendant(OwnedHandle::from_raw_handle(handle.0)));
                }
                if Process32NextW(snapshot, &mut entry).is_err() {
                    return None;
                }
            }
        }
    }

    #[test]
    fn suspended_start_places_immediate_descendants_in_the_job_before_code_runs() {
        let directory = tempfile::tempdir().unwrap();
        let mut child = TestChild(
            Command::new("cmd.exe")
                .args([
                    "/d",
                    "/c",
                    "echo ready>started.txt & ping -t 127.0.0.1 >nul",
                ])
                .current_dir(directory.path())
                .creation_flags(0x08000004)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        std::thread::sleep(Duration::from_millis(30));
        assert!(!directory.path().join("started.txt").exists());
        let job = attach_job(&child.0).unwrap();
        resume_child(&child.0).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let descendant = loop {
            if let Some(process) = descendant(child.0.id()) {
                break process;
            }
            assert!(
                Instant::now() < deadline,
                "test process never created its child"
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(directory.path().join("started.txt").exists());
        drop(job);
        let status = unsafe { WaitForSingleObject(HANDLE(descendant.0.as_raw_handle()), 2000) };
        child.0.wait().unwrap();
        assert_eq!(
            status, WAIT_OBJECT_0,
            "closing the job must reap the immediate descendant"
        );
    }
}
