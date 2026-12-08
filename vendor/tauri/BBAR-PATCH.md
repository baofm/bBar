# bBar patch

Source: crates.io tauri 2.12.5 (upstream licenses included).

Adds Windows `WebviewBuilder::profile_name`, forwarding the explicit WebView2
profile through tauri-runtime to Wry. No configuration/IPC API exposes this
choice to plugin pages. Paired with vendor/tauri-runtime and tauri-runtime-wry.

Trailing whitespace in `mobile/ios-api/Sources/Tauri/Logger.swift` is normalized
so the vendored source passes the repository's whitespace check.
