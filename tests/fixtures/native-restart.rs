// Standalone protocol fixture, compiled with rustc by verify-native-restart.mjs.
// The runner sends only the host's well-formed JSON frames; no dependencies needed.
use std::io::{self, BufRead, Write};

fn main() {
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        if line.contains("\"__shutdown\"") || line.contains("\"exit\"") {
            return;
        }
        if line.contains("\"__cancel\"") || line.contains("\"pending\"") {
            continue;
        }
        let tail = line.split("\"id\":").nth(1).unwrap().trim_start();
        let id: u64 = tail
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .unwrap();
        let result = if line.contains("\"__hello\"") {
            "{\"protocolVersion\":1,\"features\":[\"request-cancel\",\"dialog-owner\"]}".to_string()
        } else {
            let hwnd = std::env::var("BBAR_PARENT_HWND").unwrap_or_default();
            let data_exists = std::env::var("BBAR_PLUGIN_DATA_DIR")
                .is_ok_and(|p| std::path::Path::new(&p).is_dir());
            let cache_exists = std::env::var("BBAR_PLUGIN_CACHE_DIR")
                .is_ok_and(|p| std::path::Path::new(&p).is_dir());
            format!(
                "{{\"pid\":{},\"parentHwnd\":\"{}\",\"dataExists\":{},\"cacheExists\":{}}}",
                std::process::id(),
                hwnd,
                data_exists,
                cache_exists
            )
        };
        println!("{{\"id\":{id},\"ok\":true,\"result\":{result}}}");
        io::stdout().flush().unwrap();
    }
}
