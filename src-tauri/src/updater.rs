use crate::{commands::AppState, storage::Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};
use reqwest::{Client, ClientBuilder, Response, Url};
use rusqlite::OptionalExtension;
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, Webview};
use tauri_plugin_updater::{Update, UpdaterExt};
use tokio_util::sync::CancellationToken;

const REPOSITORY: &str = "baofm/bBar";
const API: &str = "https://api.github.com/repos/baofm/bBar/releases";
const PUBLIC_KEY: &str = include_str!("../update-public-key.txt");
const MAX_PACKAGE: u64 = 256 * 1024 * 1024;
const TOKEN_KEY: &str = "github-update-token";
const OPTIONS_KEY: &str = "app-update.options";
const CANCELLED: &str = "操作已取消";
const DOWNLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

#[cfg(target_os = "macos")]
pub fn macos_bundle() -> bool {
    !cfg!(debug_assertions)
        && std::env::current_exe().ok().is_some_and(|path| {
            path.parent().is_some_and(|macos| {
                macos.ends_with("Contents/MacOS")
                    && macos
                        .parent()
                        .and_then(|contents| contents.parent())
                        .is_some_and(|bundle| {
                            bundle
                                .extension()
                                .is_some_and(|extension| extension == "app")
                        })
            })
        })
}

pub fn plugin() -> tauri::plugin::TauriPlugin<tauri::Wry, tauri_plugin_updater::Config> {
    tauri_plugin_updater::Builder::new()
        .pubkey(PUBLIC_KEY.trim())
        .build()
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Options {
    include_prerelease: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            include_prerelease: !Version::parse(env!("CARGO_PKG_VERSION"))
                .unwrap()
                .pre
                .is_empty(),
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseInfo {
    version: String,
    notes: String,
    published_at: Option<String>,
    prerelease: bool,
    size: u64,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    phase: String,
    downloaded: u64,
    total: u64,
    error: Option<String>,
}
impl Default for Progress {
    fn default() -> Self {
        Self {
            phase: "idle".into(),
            downloaded: 0,
            total: 0,
            error: None,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    current_version: String,
    repository: &'static str,
    include_prerelease: bool,
    has_token: bool,
    release: Option<ReleaseInfo>,
    progress: Progress,
}

#[derive(Clone)]
struct Candidate {
    info: ReleaseInfo,
    asset: Asset,
    update: Update,
    exit_prepared: Arc<AtomicBool>,
}
#[derive(Default)]
struct Session {
    progress: Progress,
    candidate: Option<Candidate>,
    operation: Option<CancellationToken>,
}
#[derive(Default)]
pub struct UpdateState {
    session: Mutex<Session>,
}

#[derive(Clone, Deserialize)]
struct Asset {
    id: u64,
    name: String,
    size: u64,
}
#[derive(Deserialize)]
struct Release {
    tag_name: String,
    body: Option<String>,
    published_at: Option<String>,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

fn options(app: &AppHandle) -> Result<Options> {
    let value = app
        .state::<AppState>()
        .store
        .lock()
        .unwrap()
        .db
        .query_row(
            "SELECT value FROM metadata WHERE key=?1",
            [OPTIONS_KEY],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    value
        .map(|value| serde_json::from_str(&value).map_err(|error| error.to_string()))
        .transpose()
        .map(Option::unwrap_or_default)
}
fn token(app: &AppHandle) -> Result<Option<String>> {
    crate::credentials::host(&app.config().identifier, TOKEN_KEY, "credentials.get", None)
        .map(|value| value.as_str().map(str::to_owned))
        .map_err(|error| error.to_string())
}
fn view(app: &AppHandle) -> Result<View> {
    let options = options(app)?;
    let has_token = token(app)?.is_some();
    let state = app.state::<UpdateState>();
    let session = state.session.lock().unwrap();
    Ok(View {
        current_version: env!("CARGO_PKG_VERSION").into(),
        repository: REPOSITORY,
        include_prerelease: options.include_prerelease,
        has_token,
        release: session
            .candidate
            .as_ref()
            .map(|candidate| candidate.info.clone()),
        progress: session.progress.clone(),
    })
}
fn publish(app: &AppHandle) {
    let progress = app
        .state::<UpdateState>()
        .session
        .lock()
        .unwrap()
        .progress
        .clone();
    let _ = app.emit_to("main", "app-update-progress", progress);
}
fn begin(session: &mut Session, phase: &str) -> Result<CancellationToken> {
    if session.operation.is_some() || session.progress.phase == "installing" {
        return Err("应用更新操作正在进行".into());
    }
    let cancel = CancellationToken::new();
    session.operation = Some(cancel.clone());
    session.progress.phase = phase.into();
    session.progress.error = None;
    session.progress.downloaded = 0;
    Ok(cancel)
}

fn finish_download(
    session: &mut Session,
    cancel: &CancellationToken,
    result: Result<Vec<u8>>,
) -> Option<Vec<u8>> {
    session.operation = None;
    match result {
        Ok(bytes) if !cancel.is_cancelled() => {
            // Keep the update locked while handing verified bytes to the installer.
            session.progress.phase = "installing".into();
            Some(bytes)
        }
        result => {
            session.progress.phase = "available".into();
            session.progress.downloaded = 0;
            session.progress.error = result
                .err()
                .filter(|error| error != CANCELLED && !cancel.is_cancelled());
            None
        }
    }
}

fn install_failed(session: &mut Session, error: String) {
    session.progress.phase = "available".into();
    session.progress.downloaded = 0;
    session.progress.error = Some(error);
}

#[tauri::command]
pub fn get_app_update_state(app: AppHandle, webview: Webview) -> Result<View> {
    crate::commands::host(&webview)?;
    view(&app)
}

#[tauri::command]
pub fn set_app_update_options(
    app: AppHandle,
    webview: Webview,
    include_prerelease: bool,
    access_token: Option<String>,
    remove_token: bool,
) -> Result<View> {
    crate::commands::host(&webview)?;
    if remove_token && access_token.is_some() {
        return Err("不能同时保存和清除访问令牌".into());
    }
    let state = app.state::<UpdateState>();
    let mut session = state.session.lock().unwrap();
    if session.operation.is_some() || session.progress.phase == "installing" {
        return Err("请等待当前更新操作完成，或先取消下载".into());
    }
    if let Some(value) = access_token {
        let value = value.trim();
        if value.is_empty() || value.len() > 2560 || !value.bytes().all(|c| c.is_ascii_graphic()) {
            return Err("请输入有效的 GitHub 访问令牌".into());
        }
        crate::credentials::host(
            &app.config().identifier,
            TOKEN_KEY,
            "credentials.set",
            Some(value),
        )
        .map_err(|error| error.to_string())?;
    } else if remove_token && token(&app)?.is_some() {
        crate::credentials::host(
            &app.config().identifier,
            TOKEN_KEY,
            "credentials.remove",
            None,
        )
        .map_err(|error| error.to_string())?;
    }
    app.state::<AppState>().store.lock().unwrap().db.execute(
        "INSERT INTO metadata(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [OPTIONS_KEY, &serde_json::to_string(&Options { include_prerelease }).map_err(|error| error.to_string())?],
    ).map_err(|error| error.to_string())?;
    *session = Session::default();
    drop(session);
    publish(&app);
    view(&app)
}

fn selected_release(
    releases: Vec<Release>,
    current: &Version,
    include_prerelease: bool,
) -> Option<(Version, Release)> {
    releases
        .into_iter()
        .filter_map(|release| {
            let version = Version::parse(release.tag_name.trim_start_matches('v')).ok()?;
            if release.draft
                || version <= *current
                || (!include_prerelease && (release.prerelease || !version.pre.is_empty()))
            {
                return None;
            }
            Some((version, release))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
}

fn target_for(os: &str, arch: &str) -> Option<(&'static str, &'static str)> {
    match (os, arch) {
        ("windows", "x86_64") => Some(("windows-x86_64", "x64-setup.exe")),
        ("macos", "x86_64") => Some(("darwin-x86_64", "x64.app.tar.gz")),
        ("macos", "aarch64") => Some(("darwin-aarch64", "arm64.app.tar.gz")),
        _ => None,
    }
}

#[test]
fn update_assets_keep_windows_names_and_use_darwin_targets_for_macos() {
    let version = Version::parse("0.2.3").unwrap();
    for (os, arch, target, name) in [
        (
            "windows",
            "x86_64",
            "windows-x86_64",
            "bBar_0.2.3_x64-setup.exe",
        ),
        (
            "macos",
            "x86_64",
            "darwin-x86_64",
            "bBar_0.2.3_x64.app.tar.gz",
        ),
        (
            "macos",
            "aarch64",
            "darwin-aarch64",
            "bBar_0.2.3_arm64.app.tar.gz",
        ),
    ] {
        let (actual, suffix) = target_for(os, arch).unwrap();
        assert_eq!(actual, target);
        assert_eq!(asset_name(&version, suffix), name);
    }
    assert!(target_for("windows", "aarch64").is_none());
}
fn asset_name(version: &Version, suffix: &str) -> String {
    format!("bBar_{version}_{suffix}")
}
fn asset_url(id: u64) -> String {
    format!("{API}/assets/{id}")
}

fn download_host(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none_or(|port| port == 443)
        && matches!(
            url.host_str(),
            Some(
                "api.github.com"
                    | "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
            )
        )
}

async fn response(
    client: &Client,
    address: &str,
    accept: &str,
    credential: Option<&str>,
) -> Result<Response> {
    let mut url = Url::parse(address).map_err(|_| "更新地址无效")?;
    for _ in 0..4 {
        if !download_host(&url) {
            return Err("更新下载地址不属于 GitHub 的受信任 HTTPS 域名".into());
        }
        let mut request = client.get(url.clone()).header("Accept", accept);
        if url.host_str() == Some("api.github.com") {
            request = request.header("X-GitHub-Api-Version", "2022-11-28");
            if let Some(credential) = credential {
                request = request.bearer_auth(credential);
            }
        }
        let response = request
            .send()
            .await
            .map_err(|error| format!("连接更新服务失败：{}", error.without_url()))?;
        if response.status().is_redirection() {
            let next = response
                .headers()
                .get("Location")
                .and_then(|value| value.to_str().ok())
                .ok_or("下载跳转缺少地址")?;
            url = url.join(next).map_err(|_| "下载跳转地址无效")?;
            continue;
        }
        if !response.status().is_success() {
            return Err(match response.status().as_u16() {
                401 => "GitHub 访问令牌无效或已过期，请重新配置".into(),
                403 => "GitHub 拒绝访问或请求频率超限，请检查令牌的仓库读取权限后重试".into(),
                404 => "尚无可访问的 Release，或当前私有仓库需要有读取权限的 GitHub 令牌".into(),
                code => format!("更新服务返回 HTTP {code}，请稍后重试"),
            });
        }
        return Ok(response);
    }
    Err("更新下载跳转次数过多".into())
}

async fn bytes(
    client: &Client,
    address: &str,
    accept: &str,
    credential: Option<&str>,
    limit: usize,
) -> Result<Vec<u8>> {
    let mut response = response(client, address, accept, credential).await?;
    if response
        .content_length()
        .is_some_and(|length| length > limit as u64)
    {
        return Err("更新响应超过允许大小".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| format!("更新下载中断：{}", error.without_url()))?
    {
        if bytes.len() + chunk.len() > limit {
            return Err("更新响应超过允许大小".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

fn client_builder() -> ClientBuilder {
    // Follow the device's proxy settings, as browsers do. Large downloads may
    // take more than three minutes; only a stalled read should time out.
    crate::http_client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("bBar/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(DOWNLOAD_IDLE_TIMEOUT)
}

async fn check(app: &AppHandle) -> Result<Option<Candidate>> {
    let (update_target, suffix) = target_for(std::env::consts::OS, std::env::consts::ARCH)
        .ok_or("当前平台尚未支持应用更新")?;
    #[cfg(target_os = "macos")]
    if !macos_bundle() {
        return Err("请从安装后的 bBar.app 检查更新，开发程序不支持应用内更新".into());
    }
    let options = options(app)?;
    let credential = token(app)?;
    let client = client_builder()
        .timeout(Duration::from_secs(180))
        .build()
        .map_err(|error| error.to_string())?;
    let raw = bytes(
        &client,
        &format!("{API}?per_page=100"),
        "application/vnd.github+json",
        credential.as_deref(),
        4 * 1024 * 1024,
    )
    .await?;
    let releases: Vec<Release> =
        serde_json::from_slice(&raw).map_err(|_| "GitHub Release 响应格式无效")?;
    let current = Version::parse(env!("CARGO_PKG_VERSION")).unwrap();
    let Some((version, release)) = selected_release(releases, &current, options.include_prerelease)
    else {
        return Ok(None);
    };
    let name = asset_name(&version, suffix);
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name == name)
        .cloned()
        .ok_or_else(|| format!("发现 {version}，但 Release 尚未提供 {update_target} 更新包"))?;
    if asset.size == 0 || asset.size > MAX_PACKAGE {
        return Err("更新安装包大小无效（最大 256 MiB）".into());
    }
    let signature_asset = release
        .assets
        .iter()
        .find(|asset| asset.name == format!("{name}.sig"))
        .ok_or_else(|| format!("发现 {version}，但 Release 缺少更新签名，暂不能自动安装"))?;
    let signature = bytes(
        &client,
        &asset_url(signature_asset.id),
        "application/octet-stream",
        credential.as_deref(),
        16 * 1024,
    )
    .await?;
    let signature = String::from_utf8(signature).map_err(|_| "更新签名编码无效")?;
    let info = ReleaseInfo {
        version: version.to_string(),
        notes: release.body.unwrap_or_default(),
        published_at: release.published_at,
        prerelease: release.prerelease || !version.pre.is_empty(),
        size: asset.size,
    };
    let target = app.clone();
    let exit_prepared = Arc::new(AtomicBool::new(false));
    let cleanup_started = exit_prepared.clone();
    let update = app.updater_builder().target(update_target).pubkey(PUBLIC_KEY.trim())
        .endpoints(vec![Url::parse(API).unwrap()]).map_err(|error| error.to_string())?
        .restart_after_install(true)
        .version_comparator(|current, release| release.version > current)
        .on_before_exit(move || {
            let state = target.state::<AppState>();
            state.quitting.store(true, Ordering::SeqCst);
            state.native.stop_all();
            state.development.stop();
            crate::super_panel::stop();
            crate::wake::stop();
            #[cfg(windows)]
            crate::windows::cleanup_taskbar(&target);
            cleanup_started.store(true, Ordering::SeqCst);
            target.cleanup_before_exit();
        })
        .build().map_err(|error| error.to_string())?
        .restore_update(json!({"version":info.version,"notes":info.notes,"platforms":{(update_target):{"url":asset_url(asset.id),"signature":signature.trim()}}}))
        .map_err(|error| format!("无法准备更新：{error}"))?
        .ok_or("更新版本不高于当前版本")?;
    Ok(Some(Candidate {
        info,
        asset,
        update,
        exit_prepared,
    }))
}

#[tauri::command]
pub async fn check_app_update(app: AppHandle, webview: Webview) -> Result<View> {
    crate::commands::host(&webview)?;
    let cancel = {
        let state = app.state::<UpdateState>();
        let mut session = state.session.lock().unwrap();
        let cancel = begin(&mut session, "checking")?;
        session.candidate = None;
        session.progress.total = 0;
        cancel
    };
    publish(&app);
    let result = tokio::select! { _ = cancel.cancelled() => Err(CANCELLED.into()), result = check(&app) => result };
    {
        let state = app.state::<UpdateState>();
        let mut session = state.session.lock().unwrap();
        session.operation = None;
        match result {
            Ok(candidate) => {
                session.progress.phase = if candidate.is_some() {
                    "available"
                } else {
                    "current"
                }
                .into();
                session.progress.total = candidate
                    .as_ref()
                    .map_or(0, |candidate| candidate.asset.size);
                session.candidate = candidate;
            }
            Err(error) => {
                session.progress.phase = if error == CANCELLED { "idle" } else { "error" }.into();
                session.progress.error = (error != CANCELLED).then_some(error);
            }
        }
    }
    publish(&app);
    view(&app)
}

fn verify_artifact(
    bytes: &[u8],
    encoded_signature: &str,
    encoded_key: &str,
    version: &str,
    filename: &str,
) -> Result<()> {
    let key = STANDARD
        .decode(encoded_key.trim())
        .map_err(|_| "更新公钥编码无效")?;
    let key = PublicKey::decode(std::str::from_utf8(&key).map_err(|_| "更新公钥格式无效")?)
        .map_err(|_| "更新公钥格式无效")?;
    let signature = STANDARD
        .decode(encoded_signature.trim())
        .map_err(|_| "更新签名编码无效")?;
    let signature =
        Signature::decode(std::str::from_utf8(&signature).map_err(|_| "更新签名格式无效")?)
            .map_err(|_| "更新签名格式无效")?;
    key.verify(bytes, &signature, true)
        .map_err(|_| "更新签名校验失败，安装包已损坏或并非由 bBar 发布")?;
    let comment = signature.trusted_comment();
    let signed_version = comment
        .split('\t')
        .find_map(|part| part.strip_prefix("version:"))
        .ok_or("更新签名未绑定版本，拒绝安装")?;
    if Version::parse(signed_version).map_err(|_| "签名中的版本无效")?
        != Version::parse(version).map_err(|_| "更新版本无效")?
    {
        return Err("签名绑定的版本与 Release 不一致，拒绝安装".into());
    }
    if comment
        .split('\t')
        .find_map(|part| part.strip_prefix("file:"))
        != Some(filename)
    {
        return Err("签名绑定的文件与 Windows x64 安装包不一致，拒绝安装".into());
    }
    Ok(())
}

async fn read_package(
    mut response: Response,
    expected_size: u64,
    mut on_progress: impl FnMut(u64),
) -> Result<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|length| length != expected_size)
    {
        return Err("安装包长度与 Release 不一致".into());
    }
    let mut bytes = Vec::with_capacity(expected_size as usize);
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        if error.is_timeout() {
            format!(
                "更新下载超时：连续 {} 秒未收到数据，请检查网络或系统代理后重试",
                DOWNLOAD_IDLE_TIMEOUT.as_secs()
            )
        } else {
            format!("更新下载中断：{}", error.without_url())
        }
    })? {
        if bytes.len() as u64 + chunk.len() as u64 > expected_size {
            return Err("安装包超过 Release 声明的大小".into());
        }
        bytes.extend_from_slice(&chunk);
        on_progress(bytes.len() as u64);
    }
    if bytes.len() as u64 != expected_size {
        return Err("安装包未下载完整，请重试".into());
    }
    Ok(bytes)
}

async fn download(app: &AppHandle, candidate: &Candidate) -> Result<Vec<u8>> {
    let credential = token(app)?;
    let client = client_builder()
        .build()
        .map_err(|error| error.to_string())?;
    let response = response(
        &client,
        &asset_url(candidate.asset.id),
        "application/octet-stream",
        credential.as_deref(),
    )
    .await?;
    let mut last_event = Instant::now();
    let bytes = read_package(response, candidate.asset.size, |downloaded| {
        app.state::<UpdateState>()
            .session
            .lock()
            .unwrap()
            .progress
            .downloaded = downloaded;
        if last_event.elapsed() >= Duration::from_millis(100) {
            publish(app);
            last_event = Instant::now();
        }
    })
    .await?;
    app.state::<UpdateState>()
        .session
        .lock()
        .unwrap()
        .progress
        .phase = "verifying".into();
    publish(app);
    verify_artifact(
        &bytes,
        &candidate.update.signature,
        PUBLIC_KEY,
        &candidate.info.version,
        &candidate.asset.name,
    )?;
    Ok(bytes)
}

#[tauri::command]
pub async fn download_app_update(app: AppHandle, webview: Webview) -> Result<View> {
    crate::commands::host(&webview)?;
    let (candidate, cancel) = {
        let state = app.state::<UpdateState>();
        let mut session = state.session.lock().unwrap();
        let candidate = session.candidate.clone().ok_or("请先检查更新")?;
        let cancel = begin(&mut session, "downloading")?;
        session.progress.total = candidate.asset.size;
        (candidate, cancel)
    };
    publish(&app);
    let result = tokio::select! { _ = cancel.cancelled() => Err(CANCELLED.into()), result = download(&app, &candidate) => result };
    let package = {
        let state = app.state::<UpdateState>();
        let mut session = state.session.lock().unwrap();
        finish_download(&mut session, &cancel, result)
    };
    publish(&app);
    if let Some(bytes) = package {
        // This continues even when the settings component has been unmounted.
        if let Err(error) = install(&app, candidate, bytes).await {
            let state = app.state::<UpdateState>();
            install_failed(&mut state.session.lock().unwrap(), error);
        }
        publish(&app);
    }
    view(&app)
}

#[tauri::command]
pub fn cancel_app_update(app: AppHandle, webview: Webview) -> Result<()> {
    crate::commands::host(&webview)?;
    if let Some(cancel) = &app.state::<UpdateState>().session.lock().unwrap().operation {
        cancel.cancel();
    }
    Ok(())
}

async fn install(app: &AppHandle, candidate: Candidate, bytes: Vec<u8>) -> Result<()> {
    if app.config().identifier != "dev.bbar.desktop" {
        return Err("验收宿主不执行正式安装，签名和下载可以正常验证".into());
    }
    if Version::parse(&candidate.info.version).map_err(|_| "更新版本无效")?
        <= app.package_info().version
    {
        return Err("不允许安装当前版本或旧版本".into());
    }
    let environment = app.env();
    #[cfg(target_os = "macos")]
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let result = candidate
            .update
            .install(bytes)
            .map_err(|error| format!("启动更新安装失败：{error}"));
        // The Windows updater calls our cleanup hook before ShellExecuteW.
        // Once resources are cleared, a failed launch must restart the host.
        if candidate.exit_prepared.load(Ordering::SeqCst)
            && let Err(error) = &result
        {
            rfd::MessageDialog::new()
                .set_title("bBar 更新未能启动")
                .set_description(format!(
                    "{error}\n\nbBar 将重新打开当前版本，请稍后重试。"
                ))
                .set_level(rfd::MessageLevel::Error)
                .set_buttons(rfd::MessageButtons::Ok)
                .show();
            tauri::process::restart(&environment);
        }
        #[cfg(target_os = "macos")]
        if result.is_ok() {
            // The macOS updater replaces the bundle but does not exit/relaunch.
            // Stop managed work only after replacement succeeds.
            let state = app.state::<AppState>();
            state.quitting.store(true, Ordering::SeqCst);
            state.native.stop_all();
            state.development.stop();
            crate::super_panel::stop();
            crate::wake::stop();
            app.restart();
        }
        result
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod download_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_download_hands_off_to_installation_without_an_idle_gap() {
        let fixture =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/app-update");
        let bytes = std::fs::read(fixture.join("package.bin")).unwrap();
        let signature = std::fs::read_to_string(fixture.join("package.sig")).unwrap();
        let key = std::fs::read_to_string(fixture.join("public-key.txt")).unwrap();
        verify_artifact(
            &bytes,
            &signature,
            &key,
            "0.1.0-alpha.999",
            "bBar_0.1.0-alpha.999_x64-setup.exe",
        )
        .unwrap();
        let mut session = Session::default();
        let cancel = begin(&mut session, "downloading").unwrap();
        session.progress.phase = "verifying".into();
        session.progress.downloaded = bytes.len() as u64;
        session.progress.total = bytes.len() as u64;
        assert_eq!(
            finish_download(&mut session, &cancel, Ok(bytes.clone())),
            Some(bytes)
        );
        assert_eq!(session.progress.phase, "installing");
        assert!(session.operation.is_none());
        assert!(begin(&mut session, "checking").is_err());
        assert!(begin(&mut session, "downloading").is_err());
    }

    #[test]
    fn cancellation_prevents_installation_even_when_download_has_finished() {
        for result in [Ok(vec![1, 2, 3]), Err(CANCELLED.into())] {
            let mut session = Session::default();
            let cancel = begin(&mut session, "downloading").unwrap();
            session.progress.downloaded = 3;
            cancel.cancel();
            assert!(finish_download(&mut session, &cancel, result).is_none());
            assert_eq!(session.progress.phase, "available");
            assert_eq!(session.progress.downloaded, 0);
            assert!(session.progress.error.is_none());
            assert!(begin(&mut session, "downloading").is_ok());
        }
    }

    #[test]
    fn download_or_signature_failure_never_reaches_the_installer() {
        let fixture =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/app-update");
        let signature = std::fs::read_to_string(fixture.join("package.sig")).unwrap();
        let key = std::fs::read_to_string(fixture.join("public-key.txt")).unwrap();
        let invalid_package = b"corrupt download".to_vec();
        let verification = verify_artifact(
            &invalid_package,
            &signature,
            &key,
            "0.1.0-alpha.999",
            "bBar_0.1.0-alpha.999_x64-setup.exe",
        )
        .map(|()| invalid_package);
        assert!(verification.is_err());
        for result in [verification, Err("更新下载中断".into())] {
            let mut session = Session::default();
            let cancel = begin(&mut session, "downloading").unwrap();
            assert!(finish_download(&mut session, &cancel, result).is_none());
            assert_eq!(session.progress.phase, "available");
            assert!(session.progress.error.is_some());
            assert!(begin(&mut session, "downloading").is_ok());
            assert!(session.progress.error.is_none());
        }
    }

    #[test]
    fn installer_failure_unlocks_retry_and_clears_download_progress() {
        let mut session = Session::default();
        let cancel = begin(&mut session, "downloading").unwrap();
        session.progress.downloaded = 3;
        assert!(finish_download(&mut session, &cancel, Ok(vec![1, 2, 3])).is_some());
        install_failed(&mut session, "启动更新安装失败".into());
        assert_eq!(session.progress.phase, "available");
        assert_eq!(session.progress.downloaded, 0);
        assert_eq!(session.progress.error.as_deref(), Some("启动更新安装失败"));
        assert!(begin(&mut session, "downloading").is_ok());
    }

    #[test]
    fn shipped_updater_configuration_initializes_with_the_release_key() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let updater: tauri_plugin_updater::Config =
            serde_json::from_value(config["plugins"]["updater"].clone())
                .expect("updater configuration must deserialize before Builder overrides run");
        assert_eq!(updater.pubkey.trim(), PUBLIC_KEY.trim());
        assert!(updater.require_signed_version);
        assert_eq!(updater.windows.unwrap().install_mode.to_string(), "passive");
        let key = STANDARD.decode(updater.pubkey.trim()).unwrap();
        PublicKey::decode(std::str::from_utf8(&key).unwrap()).unwrap();
    }

    fn release(version: &str, prerelease: bool, draft: bool) -> Release {
        Release {
            tag_name: version.into(),
            prerelease,
            draft,
            body: None,
            published_at: None,
            assets: vec![],
        }
    }
    #[test]
    fn channels_compare_semver_and_never_offer_a_downgrade() {
        let candidates = || {
            vec![
                release("v0.1.0-alpha.9", true, false),
                release("v0.1.0-alpha.11", true, false),
                release("v0.2.0", false, true),
                release("notes", false, false),
            ]
        };
        let current = Version::parse("0.1.0-alpha.10").unwrap();
        assert_eq!(
            selected_release(candidates(), &current, true).unwrap().0,
            Version::parse("0.1.0-alpha.11").unwrap()
        );
        assert!(selected_release(candidates(), &current, false).is_none());
        assert!(selected_release(candidates(), &Version::parse("0.1.0").unwrap(), true).is_none());
        assert_eq!(
            selected_release(vec![release("v0.1.0", false, false)], &current, false)
                .unwrap()
                .0,
            Version::parse("0.1.0").unwrap()
        );
    }
    #[test]
    fn downloads_stay_on_github_https_hosts() {
        for address in [
            "https://api.github.com/repos/baofm/bBar/releases/assets/123",
            "https://release-assets.githubusercontent.com/file?token=value",
        ] {
            assert!(download_host(&Url::parse(address).unwrap()));
        }
        for address in [
            "http://api.github.com/",
            "https://api.github.com.attacker.example/file",
            "https://user@api.github.com/",
            "file:///C:/file.exe",
        ] {
            assert!(!download_host(&Url::parse(address).unwrap()));
        }
    }
    #[test]
    fn signing_binds_package_version_and_platform_name() {
        let fixture =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/app-update");
        let bytes = std::fs::read(fixture.join("package.bin")).unwrap();
        let signature = std::fs::read_to_string(fixture.join("package.sig")).unwrap();
        let public_key = std::fs::read_to_string(fixture.join("public-key.txt")).unwrap();
        let filename = "bBar_0.1.0-alpha.999_x64-setup.exe";
        assert!(
            verify_artifact(&bytes, &signature, &public_key, "0.1.0-alpha.999", filename).is_ok()
        );
        assert!(verify_artifact(&bytes, &signature, &public_key, "9.9.9", filename).is_err());
        assert!(
            verify_artifact(
                &bytes,
                &signature,
                &public_key,
                "0.1.0-alpha.999",
                "bBar_0.1.0-alpha.999_arm64-setup.exe"
            )
            .is_err()
        );
        let mut modified = bytes;
        modified.push(0);
        assert!(
            verify_artifact(
                &modified,
                &signature,
                &public_key,
                "0.1.0-alpha.999",
                filename
            )
            .is_err()
        );
    }
}
