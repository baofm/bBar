//! Acceptance helper for the bBar native protocol; never bundled with the application.
#![cfg_attr(windows, windows_subsystem = "windows")]
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{self, BufRead, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

type Jobs = Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>;
type Output = Arc<Mutex<io::Stdout>>;
fn emit(output: &Output, value: Value) {
    let mut output = output.lock().unwrap();
    writeln!(output, "{value}").unwrap();
    output.flush().unwrap();
}
fn reply(output: &Output, id: u64, result: Result<Value, &str>) {
    if id == 0 {
        return;
    }
    emit(
        output,
        match result {
            Ok(result) => json!({"id":id,"ok":true,"result":result}),
            Err(error) => json!({"id":id,"ok":false,"error":error}),
        },
    );
}
fn task_event(output: &Output, id: &str, state: &str, progress: f64, message: &str, result: Value) {
    emit(
        output,
        json!({"event":"task","payload":{"id":id,"state":state,"progress":progress,"message":message,"result":result}}),
    );
}
fn wait(ms: u64, cancel: &AtomicBool) -> bool {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        if cancel.load(Ordering::SeqCst) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    !cancel.load(Ordering::SeqCst)
}
fn main() {
    let output = Arc::new(Mutex::new(io::stdout()));
    let requests: Jobs = Arc::default();
    let tasks: Jobs = Arc::default();
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            break;
        };
        let id = message["id"].as_u64().unwrap_or(0);
        let payload = message.get("payload").cloned().unwrap_or(Value::Null);
        match message["method"].as_str().unwrap_or("") {
            "__shutdown" => break,
            "__cancel" => {
                if let Some(cancel) = requests
                    .lock()
                    .unwrap()
                    .get(&payload["requestId"].to_string())
                {
                    cancel.store(true, Ordering::SeqCst);
                }
            }
            "__task_cancel" => {
                if let Some(cancel) = tasks
                    .lock()
                    .unwrap()
                    .get(payload["id"].as_str().unwrap_or(""))
                {
                    cancel.store(true, Ordering::SeqCst);
                }
            }
            "__task_start" => {
                let Some(task_id) = payload["id"].as_str().map(str::to_string) else {
                    reply(&output, id, Err("missing task id"));
                    continue;
                };
                if payload["method"] != "count" {
                    reply(&output, id, Err("unsupported task method"));
                    continue;
                }
                let steps = payload["payload"]["steps"]
                    .as_u64()
                    .unwrap_or(5)
                    .clamp(1, 60);
                let ms = payload["payload"]["intervalMs"]
                    .as_u64()
                    .unwrap_or(1000)
                    .clamp(50, 10000);
                let cancel = Arc::new(AtomicBool::new(false));
                tasks
                    .lock()
                    .unwrap()
                    .insert(task_id.clone(), cancel.clone());
                reply(&output, id, Ok(Value::Null));
                let output = output.clone();
                let tasks = tasks.clone();
                std::thread::spawn(move || {
                    for step in 0..steps {
                        task_event(
                            &output,
                            &task_id,
                            "running",
                            step as f64 / steps as f64,
                            &format!("{step}/{steps}"),
                            Value::Null,
                        );
                        if !wait(ms, &cancel) {
                            task_event(
                                &output,
                                &task_id,
                                "cancelled",
                                step as f64 / steps as f64,
                                "cancelled",
                                Value::Null,
                            );
                            tasks.lock().unwrap().remove(&task_id);
                            return;
                        }
                    }
                    task_event(
                        &output,
                        &task_id,
                        "completed",
                        1.0,
                        "completed",
                        json!({"count":steps}),
                    );
                    tasks.lock().unwrap().remove(&task_id);
                });
            }
            "delay" => {
                let cancel = Arc::new(AtomicBool::new(false));
                requests
                    .lock()
                    .unwrap()
                    .insert(id.to_string(), cancel.clone());
                let requests = requests.clone();
                let output = output.clone();
                std::thread::spawn(move || {
                    if wait(payload["ms"].as_u64().unwrap_or(5000).min(120000), &cancel) {
                        reply(&output, id, Ok(payload));
                    } else {
                        reply(&output, id, Err("cancelled"));
                    }
                    requests.lock().unwrap().remove(&id.to_string());
                });
            }
            "echo" => reply(&output, id, Ok(payload)),
            "emit" => {
                emit(&output, json!({"event":"probe","payload":payload}));
                reply(&output, id, Ok(Value::Null));
            }
            "error" => reply(&output, id, Err("probe error")),
            "crash" => std::process::exit(7),
            _ => reply(&output, id, Err("unknown method")),
        }
    }
    for job in requests
        .lock()
        .unwrap()
        .values()
        .chain(tasks.lock().unwrap().values())
    {
        job.store(true, Ordering::SeqCst);
    }
}
