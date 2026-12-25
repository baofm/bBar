//! Compiled only into macOS Debug acceptance hosts. No IPC control surface.
use crate::{commands::AppState, storage::Result};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Mutex, time::Duration};
use tauri::{AppHandle, Manager, Webview};

async fn evaluate(page: &Webview, script: &str) -> Result<Value> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let tx = Mutex::new(Some(tx));
    page.eval_with_callback(script, move |result| {
        if let Some(tx) = tx.lock().unwrap().take() {
            let _ = tx.send(result);
        }
    })
    .map_err(|e| e.to_string())?;
    let result = tokio::time::timeout(Duration::from_secs(10), rx)
        .await
        .map_err(|_| "WebView callback timed out")?
        .map_err(|e| format!("JS callback dropped for {script}: {e}"))?;
    serde_json::from_str(&result).map_err(|e| format!("Invalid JS result {result:?}: {e}"))
}

async fn wait_js(page: &Webview, script: &str) -> Result<Value> {
    for _ in 0..100 {
        let value = match evaluate(page, script).await {
            Ok(value) => value,
            Err(error) if error.starts_with("JS callback dropped") => {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
            Err(error) => return Err(error),
        };
        if !value.is_null() && value != false {
            return Ok(value);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("WebView readiness timed out: {script}"))
}

async fn run(app: &AppHandle) -> Result<Value> {
    tokio::time::sleep(Duration::from_millis(1000)).await;
    let main = app.get_webview("main").ok_or("main missing")?;
    wait_js(&main, "document.querySelector('#app')?.children.length > 0").await?;
    // Preparation is safe to repeat without stacking native materials.
    super::window_appearance::prepare(&main.window())?;
    let main_appearance = super::window_appearance::inspect(&main.window()).await?;
    // Invoke real production IPC from the trusted host page, then read its result.
    evaluate(&main, "window.__macTest = null; window.__TAURI_INTERNALS__.invoke('get_snapshot').then(v => window.__macTest = {ok:true,platform:v.platform},e => window.__macTest = {error:String(e)}); true").await?;
    let snapshot = wait_js(&main, "window.__macTest").await?;
    if snapshot["platform"]["os"] != "macos" {
        return Err(format!("Snapshot IPC failed: {snapshot}"));
    }
    evaluate(&main, "window.__macPath = null; window.__TAURI_INTERNALS__.invoke('search_commands', {query:'file:///System/Library/CoreServices/Finder.app'}).then(rows => window.__macPath = rows.map(row => row.title), e => window.__macPath = {error:String(e)}); true").await?;
    let finder = wait_js(&main, "window.__macPath").await?;
    if finder[0] != "打开应用" || finder[1] != "在访达中显示" {
        return Err(format!("Finder path actions missing: {finder}"));
    }
    wait_js(
        &main,
        "document.querySelector('.brand-button:not(:disabled)') !== null",
    )
    .await?;
    evaluate(
        &main,
        "document.querySelector('.brand-button').click();true",
    )
    .await?;
    wait_js(
        &main,
        "document.querySelector('.app-shell.plugin-open') !== null",
    )
    .await?;
    let settings_token = app
        .state::<AppState>()
        .active
        .lock()
        .unwrap()
        .iter()
        .find(|(_, active)| active.system && active.plugin_id == crate::system_plugins::SETTINGS_ID)
        .map(|(token, _)| token.clone())
        .ok_or("settings session missing")?;
    let page = app.get_webview(&settings_token).ok_or("settings missing")?;
    wait_js(
        &page,
        "Boolean(window.bbar && document.querySelector('#app')?.children.length)",
    )
    .await?;
    wait_js(
        &page,
        "document.documentElement.dataset.material === 'vibrancy'",
    )
    .await?;
    let transparent_host = evaluate(&main, "['.app-shell.plugin-open','.plugin-viewport'].every(selector => { const el=document.querySelector(selector); return el && getComputedStyle(el).backgroundColor === 'rgba(0, 0, 0, 0)' })").await?;
    if transparent_host != true {
        return Err("host background covers the native settings material".into());
    }
    evaluate(&page, "window.__macTest = null; window.bbar.getCapabilities().then(v => window.__macTest = {ok:true,platform:v.platform,features:v.features},e => window.__macTest = {error:String(e)}); true").await?;
    let capabilities = wait_js(&page, "window.__macTest").await?;
    if !capabilities["platform"]
        .as_str()
        .unwrap_or("")
        .starts_with("macos-")
    {
        return Err(format!("Plugin IPC failed: {capabilities}"));
    }
    let features = capabilities["features"]
        .as_array()
        .ok_or("missing plugin features")?;
    for feature in ["desktop.context", "desktop.drag", "desktop.notifications"] {
        if !features.iter().any(|value| value == feature) {
            return Err(format!("missing plugin capability: {feature}"));
        }
    }
    for _ in 0..100 {
        let ready = app
            .state::<AppState>()
            .active
            .lock()
            .unwrap()
            .get(&settings_token)
            .is_some_and(|active| {
                active.instance.initialized
                    && active.health.state == crate::runtime::RuntimeStatus::Ready
            });
        if ready {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    evaluate(&page, "window.__macState = {value:'迁移保留',count:42}; const input=document.createElement('input'); input.id='mac-acceptance-input'; input.value='未保存文字'; document.body.append(input); true").await?;
    let detached = crate::windows::sessions::detach(app, &settings_token)?;
    if detached.window_label == "main" {
        return Err("detach did not create a window".into());
    }
    let detached_window = app
        .get_window(&detached.window_label)
        .ok_or("detached window missing")?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let detached_appearance = super::window_appearance::inspect(&detached_window).await?;
    detached_window
        .set_size(tauri::LogicalSize::new(680., 560.))
        .map_err(|e| e.to_string())?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let resized_appearance = super::window_appearance::inspect(&detached_window).await?;
    let material_controls = check_material_controls(app, &main, &page, &detached_window).await?;
    let retained = evaluate(
        &page,
        "({state:window.__macState,input:document.querySelector('#mac-acceptance-input')?.value})",
    )
    .await?;
    if retained != json!({"state":{"value":"迁移保留","count":42},"input":"未保存文字"}) {
        return Err(format!("WebView state was lost: {retained}"));
    }
    crate::windows::sessions::session_action(
        app.clone(),
        main.clone(),
        Some(settings_token.clone()),
        crate::windows::sessions::SessionAction::Back,
    )
    .await?;
    crate::windows::sessions::session_action(
        app.clone(),
        main.clone(),
        Some(settings_token),
        crate::windows::sessions::SessionAction::Focus,
    )
    .await?;
    let reattached = evaluate(
        &page,
        "({state:window.__macState,input:document.querySelector('#mac-acceptance-input')?.value})",
    )
    .await?;
    if reattached != retained {
        return Err("WebView state lost on hide/restore".into());
    }
    let services = tauri::async_runtime::spawn_blocking(|| {
        json!({"screenCaptureAllowed":crate::platform::screen::allowed(),"accessibilityAllowed":crate::platform::accessibility::allowed(),"notifications":crate::notifications::authorization_status().map_err(|e| e.to_string())})
    }).await.map_err(|e| e.to_string())?;
    let native = backend(app).await?;
    Ok(
        json!({"snapshot":snapshot,"finderPathActions":finder,"capabilities":capabilities,"settings":true,"detachState":retained,"hideRestoreState":reattached,"services":services,"native":native,"appearance":{"main":main_appearance,"detached":detached_appearance,"resized":resized_appearance,"controls":material_controls}}),
    )
}

async fn check_material_controls(
    app: &AppHandle,
    main: &Webview,
    page: &Webview,
    window: &tauri::Window,
) -> Result<Value> {
    wait_js(page, "document.querySelector('#acrylic-transparency') && !document.querySelector('#acrylic-transparency').disabled").await?;
    wait_js(page, "document.querySelectorAll('.permission-row').length === 3 && !document.querySelector('[aria-label=\"双击 Ctrl 唤起\"]') && !document.querySelector('[aria-label=\"插件共享主程序浏览器进程\"]') && document.querySelector('#detach-shortcut')?.value === '⌘ D'").await?;
    let material = evaluate(page, "document.documentElement.dataset.material").await?;
    if material != "vibrancy" {
        return Err(format!("unexpected Mac material: {material}"));
    }
    let original_windows_tint = app
        .state::<AppState>()
        .store
        .lock()
        .unwrap()
        .settings
        .acrylic_transparency;
    evaluate(page, "document.querySelector('#acrylic-transparency').value='70';document.querySelector('#acrylic-transparency').dispatchEvent(new Event('input',{bubbles:true}));true").await?;
    wait_js(main, "Math.abs(parseFloat(document.documentElement.style.getPropertyValue('--macos-tint-opacity')) - 0.3) < 0.001").await?;
    if app
        .state::<AppState>()
        .store
        .lock()
        .unwrap()
        .settings
        .macos_transparency
        .is_some()
    {
        return Err("preview persisted before change".into());
    }
    evaluate(page, "document.querySelector('#acrylic-transparency').dispatchEvent(new Event('change',{bubbles:true}));true").await?;
    for _ in 0..50 {
        if app
            .state::<AppState>()
            .store
            .lock()
            .unwrap()
            .settings
            .macos_transparency
            == Some(70)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if app
        .state::<AppState>()
        .store
        .lock()
        .unwrap()
        .settings
        .macos_transparency
        != Some(70)
    {
        return Err("Mac transparency was not saved".into());
    }
    evaluate(
        page,
        "document.querySelector('.theme-choice:nth-child(2)').click();true",
    )
    .await?;
    wait_js(page, "document.documentElement.dataset.theme === 'light'").await?;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let light = super::window_appearance::inspect(window).await?;
    evaluate(
        page,
        "document.querySelector('.transparency-reset').click();true",
    )
    .await?;
    wait_js(
        main,
        "document.documentElement.style.getPropertyValue('--macos-tint-opacity') === ''",
    )
    .await?;
    for _ in 0..50 {
        if app
            .state::<AppState>()
            .store
            .lock()
            .unwrap()
            .settings
            .macos_transparency
            .is_none()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    {
        let state = app.state::<AppState>();
        let store = state.store.lock().unwrap();
        if store.settings.acrylic_transparency != original_windows_tint
            || store.settings.macos_transparency.is_some()
            || !store.settings.double_ctrl
            || !store.settings.super_panel.enabled
        {
            return Err("platform transparency preferences were mixed or reset failed".into());
        }
    }
    evaluate(
        page,
        "document.querySelector('.theme-choice:first-child').click();true",
    )
    .await?;
    wait_js(page, "document.documentElement.dataset.theme === 'dark'").await?;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let dark = super::window_appearance::inspect(window).await?;
    Ok(
        json!({"preview":true,"saved":true,"reset":true,"windowsPreferencePreserved":true,"light":light,"dark":dark}),
    )
}

async fn backend(app: &AppHandle) -> Result<Value> {
    let state = app.state::<AppState>();
    let source = state
        .data_dir
        .parent()
        .ok_or("missing fixture root")?
        .join("node-plugin");
    let staged = crate::plugins::stage(&source, &state.data_dir.join("staging"))?;
    let manifest = crate::plugins::read_manifest(staged.path())?;
    if manifest.id != "dev.verify.macos.node" {
        return Err("unexpected fixture".into());
    }
    let record =
        crate::plugins::publish(staged, &state.data_dir, &manifest.permissions, "directory")?;
    state
        .store
        .lock()
        .unwrap()
        .switch_plugin_version(&record, None, "install", None, false)?;
    let handle = app.clone();
    let start_record = record.clone();
    let process = tauri::async_runtime::spawn_blocking(move || {
        handle
            .state::<AppState>()
            .native
            .get_or_start(&handle, &start_record)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    let cancel = tokio_util::sync::CancellationToken::new();
    let info = process
        .request("info".into(), json!({}), &cancel, None)
        .await
        .map_err(|e| e.to_string())?;
    let saved = process
        .request(
            "save".into(),
            json!({"text":"Mac 后台存储验证"}),
            &cancel,
            None,
        )
        .await
        .map_err(|e| e.to_string())?;
    if saved["text"] != "Mac 后台存储验证" {
        return Err("native data roundtrip failed".into());
    }
    let cancellation = tokio_util::sync::CancellationToken::new();
    let future = process.request(
        "wait".into(),
        json!({"milliseconds":5000}),
        &cancellation,
        None,
    );
    let cancelling = async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        cancellation.cancel();
    };
    let (result, ()) = tokio::join!(future, cancelling);
    if result.is_ok() {
        return Err("native request was not cancelled".into());
    }
    let handle = app.clone();
    let id = record.manifest.id.clone();
    tauri::async_runtime::spawn_blocking(move || handle.state::<AppState>().native.stop(&id))
        .await
        .map_err(|e| e.to_string())?;
    if state.native.running(&record.manifest.id) {
        return Err("native backend remained running".into());
    }
    Ok(json!({"info":info,"saved":saved,"cancelled":true,"stopped":true}))
}

pub fn start(app: &AppHandle) {
    if app.config().identifier != "dev.bbar.review.macos.acceptance" {
        return;
    }
    let Some(path) = std::env::var_os("BBAR_MACOS_ACCEPTANCE_REPORT").map(PathBuf::from) else {
        return;
    };
    let data = app.state::<AppState>().data_dir.clone();
    if path.parent().and_then(|p| p.canonicalize().ok()).as_ref() != Some(&data) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let result = run(&app).await;
        let report = match result {
            Ok(details) => json!({"passed":true,"details":details}),
            Err(error) => json!({"passed":false,"error":error}),
        };
        let _ = std::fs::write(path, serde_json::to_vec_pretty(&report).unwrap());
        app.state::<AppState>()
            .quitting
            .store(true, std::sync::atomic::Ordering::SeqCst);
        app.exit(if report["passed"] == true { 0 } else { 1 });
    });
}
