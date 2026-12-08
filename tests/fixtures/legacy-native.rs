// Deliberately implements the original request/reply protocol, without __hello.
// A handshake sent to this helper is a compatibility failure.
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

fn main() {
    for line in io::stdin().lock().lines() {
        let frame: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let method = frame["method"].as_str().unwrap();
        assert_ne!(
            method, "__hello",
            "legacy helpers must not receive a handshake"
        );
        if method == "__shutdown" {
            break;
        }
        let result = json!({
            "echo": frame["payload"],
            "pid": std::process::id(),
            "data": std::env::var("BBAR_PLUGIN_DATA_DIR").unwrap(),
            "cache": std::env::var("BBAR_PLUGIN_CACHE_DIR").unwrap(),
            "parentHwnd": std::env::var("BBAR_PARENT_HWND").unwrap()
        });
        println!("{}", json!({"id":frame["id"],"ok":true,"result":result}));
        io::stdout().flush().unwrap();
    }
}
