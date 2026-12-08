use crate::{
    commands::AppState,
    models::PluginInspection,
    sdk::{Error, Result},
    storage,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use ed25519_dalek::Verifier;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::Mutex, time::Duration};
use tauri::{AppHandle, Manager, State, Webview};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Source {
    pub id: String,
    pub name: String,
    pub url: String,
    pub public_key: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub publisher: String,
    pub url: String,
    pub sha256: String,
    pub signature: String,
    pub engines: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub entries: Vec<Entry>,
    pub signature: String,
}
#[derive(Default)]
pub struct Distribution {
    downloads: Mutex<HashMap<String, CancellationToken>>,
    catalogs: Mutex<HashMap<String, Vec<Entry>>>,
}
fn sources(state: &AppState) -> Result<Vec<Source>> {
    let raw: Option<String> = state
        .store
        .lock()
        .unwrap()
        .db
        .query_row(
            "SELECT value FROM metadata WHERE key='catalog.sources'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
    raw.map(|raw| serde_json::from_str(&raw).map_err(|e| Error::invalid(e.to_string())))
        .transpose()
        .map(Option::unwrap_or_default)
}
fn validate_url(address: &str) -> Result<reqwest::Url> {
    let url = reqwest::Url::parse(address).map_err(|e| Error::invalid(e.to_string()))?;
    if !url.username().is_empty()
        || url.password().is_some()
        || !(url.scheme() == "https"
            || (url.scheme() == "http"
                && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))))
    {
        return Err(Error::invalid("目录需要HTTPS，本地测试服务允许HTTP"));
    }
    Ok(url)
}
fn verify(key: &str, signature: &str, data: &[u8]) -> Result<()> {
    let bytes: [u8; 32] = STANDARD
        .decode(key)
        .map_err(|_| Error::invalid("公钥需Base64编码"))?
        .try_into()
        .map_err(|_| Error::invalid("Ed25519公钥应为32字节"))?;
    let key = ed25519_dalek::VerifyingKey::from_bytes(&bytes)
        .map_err(|e| Error::invalid(e.to_string()))?;
    let signature = ed25519_dalek::Signature::from_slice(
        &STANDARD
            .decode(signature)
            .map_err(|_| Error::invalid("签名编码无效"))?,
    )
    .map_err(|e| Error::invalid(e.to_string()))?;
    key.verify(data, &signature)
        .map_err(|_| Error::new("PERMISSION_DENIED", "目录或插件签名验证失败"))
}
async fn download(url: &str, limit: usize, cancel: &CancellationToken) -> Result<Vec<u8>> {
    let client = crate::http_client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| Error::new("NETWORK_ERROR", e.to_string()))?;
    let operation = async {
        let mut response = client
            .get(validate_url(url)?)
            .send()
            .await
            .map_err(|e| Error::new("NETWORK_ERROR", e.to_string()))?;
        if !response.status().is_success() {
            return Err(Error::new(
                "NETWORK_ERROR",
                format!("下载返回{}，不自动跟随重定向", response.status()),
            ));
        }
        if response
            .content_length()
            .is_some_and(|length| length > limit as u64)
        {
            return Err(Error::limit("下载大小超限"));
        }
        let mut data = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| Error::new("NETWORK_ERROR", e.to_string()))?
        {
            if data.len() + chunk.len() > limit {
                return Err(Error::limit("下载大小超限"));
            }
            data.extend_from_slice(&chunk);
        }
        Ok(data)
    };
    tokio::select! {_=cancel.cancelled()=>Err(Error::cancelled()),result=operation=>result}
}
#[tauri::command]
pub fn get_catalog_sources(
    webview: Webview,
    state: State<'_, AppState>,
) -> storage::Result<Vec<Source>> {
    crate::commands::host(&webview)?;
    sources(&state).map_err(|e| e.to_string())
}
#[tauri::command]
pub fn save_catalog_source(
    webview: Webview,
    state: State<'_, AppState>,
    source: Source,
) -> storage::Result<()> {
    crate::commands::host(&webview)?;
    validate_url(&source.url).map_err(|e| e.to_string())?;
    if !crate::plugins::identifier(&source.id) || source.name.trim().is_empty() {
        return Err("目录名称或ID无效".into());
    }
    let bytes: [u8; 32] = STANDARD
        .decode(&source.public_key)
        .map_err(|e| e.to_string())?
        .try_into()
        .map_err(|_| "公钥应为32字节")?;
    ed25519_dalek::VerifyingKey::from_bytes(&bytes).map_err(|e| e.to_string())?;
    let mut sources = sources(&state).map_err(|e| e.to_string())?;
    sources.retain(|item| item.id != source.id);
    if sources.len() >= 20 {
        return Err("最多20个目录源".into());
    }
    sources.push(source);
    state.store.lock().unwrap().db.execute("INSERT INTO metadata(key,value) VALUES('catalog.sources',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[serde_json::to_string(&sources).map_err(|e|e.to_string())?]).map_err(|e|e.to_string())?;
    state.distribution.catalogs.lock().unwrap().clear();
    Ok(())
}
#[tauri::command]
pub fn remove_catalog_source(
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
) -> storage::Result<()> {
    crate::commands::host(&webview)?;
    let mut sources = sources(&state).map_err(|e| e.to_string())?;
    sources.retain(|item| item.id != id);
    state
        .store
        .lock()
        .unwrap()
        .db
        .execute(
            "UPDATE metadata SET value=?1 WHERE key='catalog.sources'",
            [serde_json::to_string(&sources).map_err(|e| e.to_string())?],
        )
        .map_err(|e| e.to_string())?;
    state.distribution.catalogs.lock().unwrap().remove(&id);
    Ok(())
}
#[tauri::command]
pub async fn fetch_catalog(
    app: AppHandle,
    webview: Webview,
    source_id: String,
) -> storage::Result<Vec<Entry>> {
    crate::commands::host(&webview)?;
    let state = app.state::<AppState>();
    let source = sources(&state)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|source| source.id == source_id)
        .ok_or("目录源不存在")?;
    let bytes = download(&source.url, 4 * 1024 * 1024, &CancellationToken::new())
        .await
        .map_err(|e| e.to_string())?;
    let catalog: Catalog = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if catalog.entries.len() > 10000 {
        return Err("目录最多10000条".into());
    }
    verify(
        &source.public_key,
        &catalog.signature,
        &serde_json::to_vec(&catalog.entries).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let mut ids = std::collections::HashSet::new();
    for entry in &catalog.entries {
        validate_url(&entry.url).map_err(|e| e.to_string())?;
        if !crate::plugins::identifier(&entry.id)
            || !ids.insert((&entry.id, &entry.version))
            || entry.sha256.len() != 64
        {
            return Err("目录包含无效或重复插件".into());
        }
        semver::Version::parse(&entry.version).map_err(|e| e.to_string())?;
        semver::VersionReq::parse(&entry.engines).map_err(|e| e.to_string())?;
    }
    state
        .distribution
        .catalogs
        .lock()
        .unwrap()
        .insert(source_id, catalog.entries.clone());
    Ok(catalog.entries)
}
#[tauri::command]
pub async fn download_catalog_plugin(
    app: AppHandle,
    webview: Webview,
    source_id: String,
    id: String,
    version: String,
    request_id: String,
) -> storage::Result<PluginInspection> {
    crate::commands::host(&webview)?;
    let state = app.state::<AppState>();
    let source = sources(&state)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|source| source.id == source_id)
        .ok_or("目录源不存在")?;
    let entry = state
        .distribution
        .catalogs
        .lock()
        .unwrap()
        .get(&source_id)
        .and_then(|entries| {
            entries
                .iter()
                .find(|entry| entry.id == id && entry.version == version)
        })
        .cloned()
        .ok_or("请先刷新已验证的目录")?;
    let cancel = CancellationToken::new();
    {
        let mut downloads = state.distribution.downloads.lock().unwrap();
        if downloads.len() >= 2 || downloads.contains_key(&request_id) {
            return Err("已有下载正在进行".into());
        }
        downloads.insert(request_id.clone(), cancel.clone());
    }
    let result = async {
        let bytes = download(
            &entry.url,
            crate::plugins::MAX_PACKAGE_BYTES as usize,
            &cancel,
        )
        .await
        .map_err(|e| e.to_string())?;
        if format!("{:x}", Sha256::digest(&bytes)) != entry.sha256 {
            return Err("插件下载摘要不符".into());
        }
        verify(
            &source.public_key,
            &entry.signature,
            entry.sha256.as_bytes(),
        )
        .map_err(|e| e.to_string())?;
        let temporary = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
        std::fs::write(temporary.path(), &bytes).map_err(|e| e.to_string())?;
        let staged = crate::plugins::stage(temporary.path(), &state.data_dir.join("staging"))?;
        let manifest = crate::plugins::read_manifest(staged.path())?;
        if manifest.id != entry.id
            || manifest.version != entry.version
            || manifest.engines.bbar != entry.engines
        {
            return Err("插件包身份、版本或宿主要求与签名目录不一致".into());
        }
        if cancel.is_cancelled() {
            return Err("下载已取消".into());
        }
        crate::commands::prepare_online_install(&app, staged, &source.name, &entry.publisher)
    }
    .await;
    state
        .distribution
        .downloads
        .lock()
        .unwrap()
        .remove(&request_id);
    result
}
#[tauri::command]
pub fn cancel_catalog_download(
    webview: Webview,
    state: State<'_, AppState>,
    request_id: String,
) -> storage::Result<()> {
    crate::commands::host(&webview)?;
    if let Some(cancel) = state
        .distribution
        .downloads
        .lock()
        .unwrap()
        .get(&request_id)
    {
        cancel.cancel();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::Signer;
    #[test]
    fn signatures_bind_exact_catalog_and_package_digest() {
        let key = ed25519_dalek::SigningKey::from_bytes(&[7; 32]);
        let public = STANDARD.encode(key.verifying_key().as_bytes());
        let signature = STANDARD.encode(key.sign(b"catalog").to_bytes());
        assert!(verify(&public, &signature, b"catalog").is_ok());
        assert!(verify(&public, &signature, b"changed").is_err());
        assert!(validate_url("http://example.com/plugin").is_err());
        assert!(validate_url("http://127.0.0.1:54321/catalog.json").is_ok());
    }
}
