use serde_json::{Value, json};
use std::{
    fs::{self, OpenOptions},
    io::{self, BufRead, Write},
    path::PathBuf,
    process::Command,
};

fn reply(id: u64, result: Value) {
    println!("{}", json!({"id":id,"ok":true,"result":result}));
    io::stdout().flush().unwrap();
}

fn main() {
    let mode = fs::read_to_string("probe-mode.txt").unwrap_or_else(|_| "ready".into());
    let mode = mode.trim();
    let directory = PathBuf::from(
        std::env::var_os("BBAR_PLUGIN_DATA_DIR").expect("isolated host data directory"),
    );
    let mut frames = OpenOptions::new()
        .create(true)
        .append(true)
        .open(directory.join("frames.jsonl"))
        .unwrap();
    let descendant = if matches!(mode, "child" | "stubborn") {
        use std::os::windows::process::CommandExt;
        let child = Command::new("ping.exe")
            .args(["-t", "127.0.0.1"])
            .creation_flags(0x08000000)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        fs::write(directory.join("child-pid.txt"), child.id().to_string()).unwrap();
        Some(child)
    } else {
        None
    };
    for line in io::stdin().lock().lines() {
        let frame: Value = serde_json::from_str(&line.unwrap()).unwrap();
        writeln!(frames, "{frame}").unwrap();
        frames.flush().unwrap();
        let id = frame["id"].as_u64().unwrap();
        match frame["method"].as_str().unwrap() {
            "__hello" if mode == "timeout" => (),
            "__hello" if mode == "mismatch" => {
                reply(id, json!({"protocolVersion":2,"features":[]}))
            }
            "__hello" => reply(
                id,
                json!({"protocolVersion":1,"features":if mode == "minimal" {vec!["events"]} else {vec!["events","dialog-owner"]}}),
            ),
            "__shutdown" if mode == "stubborn" => (),
            "__shutdown" => break,
            "context" => reply(
                id,
                json!({"context":frame.get("context"),"pid":std::process::id(),"childPid":descendant.as_ref().map(std::process::Child::id)}),
            ),
            "delay" => {
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    reply(id, json!({"completed":true}));
                });
            }
            "flood" => {
                for index in 0..10000 {
                    eprintln!("rate-limit-probe {index}: {}", "x".repeat(120));
                }
                reply(id, json!({"printed":10000}));
            }
            "dialog" => {
                use windows::{
                    Win32::{
                        Foundation::HWND,
                        UI::WindowsAndMessaging::{MB_OK, MessageBoxW},
                    },
                    core::w,
                };
                let parent = frame["context"]["parentHwnd"]
                    .as_str()
                    .unwrap()
                    .parse::<usize>()
                    .unwrap();
                unsafe {
                    MessageBoxW(
                        Some(HWND(parent as *mut _)),
                        w!("Isolated test dialog. Press Enter to close."),
                        w!("bBar native parent probe"),
                        MB_OK,
                    );
                }
                reply(
                    id,
                    json!({"parentHwnd":parent.to_string(),"sessionId":frame["context"]["sessionId"]}),
                );
            }
            _ => reply(id, frame["payload"].clone()),
        }
    }
    // Intentionally leave the fixture descendant to the host Job. Never use this pattern in plugin business code.
    drop(descendant);
}
