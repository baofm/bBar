# bBar WebView2 profile patch

The Windows builder forwards `WebviewAttributes::profile_name` to Wry's
`with_profile_name`. Used with the vendored tauri 2.12.5 and tauri-runtime
2.12.2 patches. Environment/data-directory selection and plugin permissions
remain host-controlled. This patch is in addition to the existing bBar
changes in this crate.
