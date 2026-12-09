use super::*;
use rusqlite::OptionalExtension;
use std::{
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Configuration {
    enabled: bool,
    port: u16,
}
impl Default for Configuration {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 53335,
        }
    }
}
fn configuration(state: &AppState) -> storage::Result<Configuration> {
    let raw: Option<String> = state
        .store
        .lock()
        .unwrap()
        .db
        .query_row(
            "SELECT value FROM metadata WHERE key='mcp.configuration'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    raw.map(|raw| serde_json::from_str(&raw).map_err(|e| e.to_string()))
        .transpose()
        .map(Option::unwrap_or_default)
}
fn save(state: &AppState, config: &Configuration) -> storage::Result<()> {
    state.store.lock().unwrap().db.execute(
        "INSERT INTO metadata(key,value) VALUES('mcp.configuration',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [serde_json::to_string(config).map_err(|e| e.to_string())?]
    ).map_err(|e| e.to_string())?;
    Ok(())
}
fn key(app: &AppHandle) -> storage::Result<String> {
    let state = app.state::<AppState>();
    let mut cached = state.mcp.secret.lock().unwrap();
    if let Some(value) = cached.as_ref() {
        return Ok(value.clone());
    }
    let stored =
        crate::credentials::host(&app.config().identifier, "mcp/key", "credentials.get", None)
            .map_err(|e| e.to_string())?;
    let value = match stored.as_str() {
        Some(value) if !value.is_empty() => value.to_string(),
        _ => {
            let value = format!(
                "{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            );
            crate::credentials::host(
                &app.config().identifier,
                "mcp/key",
                "credentials.set",
                Some(&value),
            )
            .map_err(|e| e.to_string())?;
            value
        }
    };
    *cached = Some(value.clone());
    Ok(value)
}
pub(super) fn status(state: &AppState) -> storage::Result<Value> {
    let config = configuration(state)?;
    let port = state.mcp.port.lock().unwrap().unwrap_or(config.port);
    Ok(
        json!({"enabled":config.enabled,"port":port,"running":state.mcp.listener.lock().unwrap().is_some(),
        "url":format!("http://127.0.0.1:{port}/mcp"),"error":state.mcp.error.lock().unwrap().clone(),
        "clients":state.mcp.sessions.lock().unwrap().len(),
        "activeRequests":state.mcp.requests.lock().unwrap().keys().cloned().collect::<Vec<_>>()}),
    )
}
pub(super) async fn set(
    app: &AppHandle,
    enabled: bool,
    port: Option<u16>,
) -> storage::Result<Value> {
    let state = app.state::<AppState>();
    let _control = state.mcp.control.lock().await;
    let previous = configuration(&state)?;
    let port = port.unwrap_or(previous.port);
    if port != 0 && port < 1024 {
        return Err("MCP端口应为1024～65535".into());
    }
    if !enabled {
        save(
            &state,
            &Configuration {
                enabled: false,
                port: if port == 0 { previous.port } else { port },
            },
        )?;
        super::stop(&state);
    } else if state.mcp.listener.lock().unwrap().is_some() {
        if *state.mcp.port.lock().unwrap() != Some(port) {
            return Err("修改端口前请停止MCP服务".into());
        }
    } else {
        key(app)?;
        let actual = super::listen(app.clone(), port).inspect_err(|error| {
            *state.mcp.error.lock().unwrap() = Some(error.clone());
        })?;
        if let Err(error) = save(
            &state,
            &Configuration {
                enabled: true,
                port: actual,
            },
        ) {
            super::stop(&state);
            return Err(error);
        }
    }
    *state.mcp.error.lock().unwrap() = None;
    status(&state)
}
pub fn start(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let operation = async {
            let config = configuration(&app.state::<AppState>())?;
            if config.enabled {
                set(&app, true, Some(config.port)).await?;
            }
            Ok::<_, String>(())
        }
        .await;
        if let Err(error) = operation {
            *app.state::<AppState>().mcp.error.lock().unwrap() = Some(error);
        }
    });
}
fn home_dir() -> storage::Result<PathBuf> {
    #[cfg(windows)]
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    #[cfg(not(windows))]
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    home.map(PathBuf::from).ok_or("无法定位用户配置目录".into())
}

fn app_config_dir(home: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("AppData").join("Roaming"))
    }
    #[cfg(target_os = "macos")]
    {
        home.join("Library").join("Application Support")
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
    }
}

fn codex_dir(home: &Path) -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"))
}

#[derive(Clone, Copy)]
enum JsonEntryKind {
    Http,
    UrlOnly,
    ServerUrl,
    HttpUrl,
    OpenCodeRemote,
    StreamableHttp,
}

#[derive(Clone, Copy)]
enum ClientFormat {
    Json {
        section: &'static str,
        entry_kind: JsonEntryKind,
    },
    CodexToml,
}

struct ClientSpec {
    id: &'static str,
    name: &'static str,
    path: PathBuf,
    detect_dir: PathBuf,
    format: ClientFormat,
}

impl ClientSpec {
    fn detected(&self) -> bool {
        self.path.is_file() || self.detect_dir.is_dir()
    }

    fn section_label(&self) -> String {
        match self.format {
            ClientFormat::Json { section, .. } => format!("{section}.bbar"),
            ClientFormat::CodexToml => "mcp_servers.bbar".into(),
        }
    }

    fn configured(&self) -> bool {
        let Ok(bytes) = std::fs::read(&self.path) else {
            return false;
        };
        if bytes.len() > 4 * 1024 * 1024 {
            return false;
        }
        match self.format {
            ClientFormat::Json { section, .. } => serde_json::from_slice::<Value>(&bytes)
                .ok()
                .and_then(|value| {
                    value
                        .get(section)
                        .and_then(Value::as_object)
                        .map(|servers| servers.contains_key("bbar"))
                })
                .unwrap_or(false),
            ClientFormat::CodexToml => std::str::from_utf8(&bytes)
                .ok()
                .and_then(|text| text.parse::<toml_edit::DocumentMut>().ok())
                .and_then(|doc| {
                    doc.get("mcp_servers")
                        .and_then(|item| item.as_table_like())
                        .map(|table| table.contains_key("bbar"))
                })
                .unwrap_or(false),
        }
    }
}

fn client_specs_for(home: &Path, app_config: &Path, codex: &Path) -> Vec<ClientSpec> {
    let vscode_user = app_config.join("Code").join("User");
    let trae_user = app_config.join("Trae").join("User");
    let trae_cn_user = app_config.join("Trae CN").join("User");
    let cline_root = vscode_user
        .join("globalStorage")
        .join("saoudrizwan.claude-dev");
    let roo_root = vscode_user
        .join("globalStorage")
        .join("rooveterinaryinc.roo-cline");
    let cursor_dir = home.join(".cursor");
    let windsurf_dir = home.join(".codeium").join("windsurf");
    let gemini_dir = home.join(".gemini");
    let antigravity_dir = gemini_dir.join("antigravity");
    let opencode_dir = home.join(".config").join("opencode");
    let kiro_dir = home.join(".kiro");

    vec![
        ClientSpec {
            id: "claude-code",
            name: "Claude Code",
            path: home.join(".claude.json"),
            detect_dir: home.join(".claude"),
            format: ClientFormat::Json {
                section: "mcpServers",
                entry_kind: JsonEntryKind::Http,
            },
        },
        ClientSpec {
            id: "codex",
            name: "Codex",
            path: codex.join("config.toml"),
            detect_dir: codex.to_path_buf(),
            format: ClientFormat::CodexToml,
        },
        ClientSpec {
            id: "cursor",
            name: "Cursor",
            path: cursor_dir.join("mcp.json"),
            detect_dir: cursor_dir,
            format: ClientFormat::Json {
                section: "mcpServers",
                entry_kind: JsonEntryKind::UrlOnly,
            },
        },
        ClientSpec {
            id: "vscode",
            name: "VS Code",
            path: vscode_user.join("mcp.json"),
            detect_dir: vscode_user.clone(),
            format: ClientFormat::Json {
                section: "servers",
                entry_kind: JsonEntryKind::Http,
            },
        },
        ClientSpec {
            id: "windsurf",
            name: "Windsurf",
            path: windsurf_dir.join("mcp_config.json"),
            detect_dir: windsurf_dir,
            format: ClientFormat::Json {
                section: "mcpServers",
                entry_kind: JsonEntryKind::ServerUrl,
            },
        },
        ClientSpec {
            id: "gemini-cli",
            name: "Gemini CLI",
            path: gemini_dir.join("settings.json"),
            detect_dir: gemini_dir,
            format: ClientFormat::Json {
                section: "mcpServers",
                entry_kind: JsonEntryKind::HttpUrl,
            },
        },
        ClientSpec {
            id: "antigravity",
            name: "Antigravity",
            path: antigravity_dir.join("mcp_config.json"),
            detect_dir: antigravity_dir,
            format: ClientFormat::Json {
                section: "mcpServers",
                entry_kind: JsonEntryKind::ServerUrl,
            },
        },
        ClientSpec {
            id: "opencode",
            name: "OpenCode",
            path: opencode_dir.join("opencode.json"),
            detect_dir: opencode_dir,
            format: ClientFormat::Json {
                section: "mcp",
                entry_kind: JsonEntryKind::OpenCodeRemote,
            },
        },
        ClientSpec {
            id: "cline",
            name: "Cline",
            path: cline_root.join("settings").join("cline_mcp_settings.json"),
            detect_dir: cline_root,
            format: ClientFormat::Json {
                section: "mcpServers",
                entry_kind: JsonEntryKind::StreamableHttp,
            },
        },
        ClientSpec {
            id: "roo-code",
            name: "Roo Code",
            path: roo_root.join("settings").join("mcp_settings.json"),
            detect_dir: roo_root,
            format: ClientFormat::Json {
                section: "mcpServers",
                entry_kind: JsonEntryKind::StreamableHttp,
            },
        },
        ClientSpec {
            id: "trae",
            name: "Trae",
            path: trae_user.join("mcp.json"),
            detect_dir: trae_user,
            format: ClientFormat::Json {
                section: "mcpServers",
                entry_kind: JsonEntryKind::UrlOnly,
            },
        },
        ClientSpec {
            id: "trae-cn",
            name: "Trae CN",
            path: trae_cn_user.join("mcp.json"),
            detect_dir: trae_cn_user,
            format: ClientFormat::Json {
                section: "mcpServers",
                entry_kind: JsonEntryKind::UrlOnly,
            },
        },
        ClientSpec {
            id: "kiro",
            name: "Kiro",
            path: kiro_dir.join("settings").join("mcp.json"),
            detect_dir: kiro_dir,
            format: ClientFormat::Json {
                section: "mcpServers",
                entry_kind: JsonEntryKind::UrlOnly,
            },
        },
    ]
}

fn client_specs() -> storage::Result<Vec<ClientSpec>> {
    let home = home_dir()?;
    let app_config = app_config_dir(&home);
    let codex = codex_dir(&home);
    Ok(client_specs_for(&home, &app_config, &codex))
}

fn entry(port: u16, secret: &str) -> Value {
    json_entry(JsonEntryKind::Http, port, secret)
}

fn json_entry(kind: JsonEntryKind, port: u16, secret: &str) -> Value {
    let url = format!("http://127.0.0.1:{port}/mcp");
    let headers = json!({"Authorization": format!("Bearer {secret}")});
    match kind {
        JsonEntryKind::Http => json!({"type": "http", "url": url, "headers": headers}),
        JsonEntryKind::UrlOnly => json!({"url": url, "headers": headers}),
        JsonEntryKind::ServerUrl => json!({"serverUrl": url, "headers": headers}),
        JsonEntryKind::HttpUrl => json!({"httpUrl": url, "headers": headers}),
        JsonEntryKind::OpenCodeRemote => {
            json!({"type": "remote", "url": url, "headers": headers, "enabled": true})
        }
        JsonEntryKind::StreamableHttp => {
            json!({"type": "streamableHttp", "url": url, "headers": headers})
        }
    }
}

#[tauri::command]
pub fn get_mcp_connection(app: AppHandle, webview: Webview) -> storage::Result<Value> {
    crate::commands::host(&webview)?;
    let config = configuration(&app.state::<AppState>())?;
    let clients: Vec<Value> = client_specs()?
        .into_iter()
        .map(|spec| {
            let exists = spec.path.is_file();
            let detected = spec.detected();
            let configured = exists && spec.configured();
            json!({
                "id": spec.id,
                "name": spec.name,
                "path": spec.path,
                "section": spec.section_label(),
                "detected": detected,
                "exists": exists,
                "configured": configured,
            })
        })
        .collect();
    Ok(json!({
        "configuration": {"mcpServers": {"bbar": entry(config.port, &key(&app)?)}},
        "clients": clients,
    }))
}
#[tauri::command]
pub async fn rotate_mcp_key(app: AppHandle, webview: Webview) -> storage::Result<()> {
    crate::commands::host(&webview)?;
    let state = app.state::<AppState>();
    let _control = state.mcp.control.lock().await;
    let secret = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    crate::credentials::host(
        &app.config().identifier,
        "mcp/key",
        "credentials.set",
        Some(&secret),
    )
    .map_err(|e| e.to_string())?;
    *state.mcp.secret.lock().unwrap() = Some(secret);
    for request in state.mcp.requests.lock().unwrap().values() {
        request.cancel.cancel();
    }
    for (cancel, _) in state.mcp.sessions.lock().unwrap().values() {
        cancel.cancel();
    }
    state.mcp.sessions.lock().unwrap().clear();
    Ok(())
}

fn render_json_config(
    original: Option<&[u8]>,
    section: &str,
    server: Value,
) -> storage::Result<Vec<u8>> {
    let mut value: Value = match original {
        Some(bytes) => serde_json::from_slice(bytes)
            .map_err(|e| format!("客户端配置不是有效JSON，未修改：{e}"))?,
        None => json!({}),
    };
    let object = value.as_object_mut().ok_or("客户端配置应为JSON对象")?;
    let servers = object
        .entry(section)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| format!("{section} 应为对象，未修改"))?;
    servers.insert("bbar".into(), server);
    let rendered = format!(
        "{}\n",
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?
    );
    Ok(rendered.into_bytes())
}

fn render_codex_toml(original: Option<&[u8]>, port: u16, secret: &str) -> storage::Result<Vec<u8>> {
    let text = match original {
        Some(bytes) => std::str::from_utf8(bytes)
            .map_err(|e| format!("客户端配置不是有效UTF-8，未修改：{e}"))?,
        None => "",
    };
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| format!("客户端配置不是有效TOML，未修改：{e}"))?;
    let servers_item = doc.entry("mcp_servers").or_insert_with(|| {
        let mut table = toml_edit::Table::new();
        table.set_implicit(true);
        toml_edit::Item::Table(table)
    });
    let mut bbar = toml_edit::Table::new();
    bbar["url"] = toml_edit::value(format!("http://127.0.0.1:{port}/mcp"));
    let mut headers = toml_edit::InlineTable::new();
    headers.insert("Authorization", format!("Bearer {secret}").into());
    bbar["http_headers"] = toml_edit::value(headers);

    if let Some(table) = servers_item.as_table_mut() {
        table.insert("bbar", toml_edit::Item::Table(bbar));
    } else if let Some(inline) = servers_item
        .as_value_mut()
        .and_then(|value| value.as_inline_table_mut())
    {
        let mut entry_inline = toml_edit::InlineTable::new();
        entry_inline.insert("url", format!("http://127.0.0.1:{port}/mcp").into());
        let mut headers_inline = toml_edit::InlineTable::new();
        headers_inline.insert("Authorization", format!("Bearer {secret}").into());
        entry_inline.insert(
            "http_headers",
            toml_edit::Value::InlineTable(headers_inline),
        );
        inline.insert("bbar", toml_edit::Value::InlineTable(entry_inline));
    } else {
        return Err("mcp_servers 应为表，未修改".into());
    }

    let mut rendered = doc.to_string();
    if !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    Ok(rendered.into_bytes())
}

fn write_client_spec(
    spec: &ClientSpec,
    port: u16,
    secret: &str,
) -> storage::Result<Option<PathBuf>> {
    if !spec.detected() {
        return Err(format!(
            "未检测到 {} 的配置目录，请先安装或启动一次该客户端",
            spec.name
        ));
    }
    let path = &spec.path;
    if path.is_dir() {
        return Err("配置文件路径是目录，未修改".into());
    }
    let original = if path.is_file() {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        if bytes.len() > 4 * 1024 * 1024 {
            return Err("客户端配置超过4MiB，未修改".into());
        }
        Some(bytes)
    } else {
        None
    };

    let updated = match spec.format {
        ClientFormat::Json {
            section,
            entry_kind,
        } => render_json_config(
            original.as_deref(),
            section,
            json_entry(entry_kind, port, secret),
        )?,
        ClientFormat::CodexToml => render_codex_toml(original.as_deref(), port, secret)?,
    };

    let parent = path.parent().ok_or("配置文件路径无效")?;
    if !parent.exists() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    temporary.write_all(&updated).map_err(|e| e.to_string())?;
    temporary.as_file().sync_all().map_err(|e| e.to_string())?;

    if let Some(original_bytes) = original {
        if std::fs::read(path).map_err(|e| e.to_string())? != original_bytes {
            return Err("客户端正在修改配置，请稍后重试".into());
        }
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("配置文件路径无效")?;
        let backup = parent.join(format!(
            "{file_name}.bbar-backup-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::write(&backup, original_bytes).map_err(|e| e.to_string())?;
        temporary.persist(path).map_err(|e| e.to_string())?;
        Ok(Some(backup))
    } else {
        if path.exists() {
            return Err("客户端正在修改配置，请稍后重试".into());
        }
        temporary.persist(path).map_err(|e| e.to_string())?;
        Ok(None)
    }
}

#[tauri::command]
pub async fn configure_mcp_client(
    app: AppHandle,
    webview: Webview,
    client: String,
) -> storage::Result<Value> {
    crate::commands::host(&webview)?;
    let spec = client_specs()?
        .into_iter()
        .find(|spec| spec.id == client)
        .ok_or("暂不支持自动配置此客户端，请复制JSON手动添加")?;
    let state = app.state::<AppState>();
    let _control = state.mcp.control.lock().await;
    let config = configuration(&state)?;
    let backup = write_client_spec(&spec, config.port, &key(&app)?)?;
    Ok(json!({
        "id": spec.id,
        "name": spec.name,
        "path": spec.path,
        "backup": backup,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find_spec<'a>(specs: &'a [ClientSpec], id: &str) -> &'a ClientSpec {
        specs.iter().find(|spec| spec.id == id).unwrap()
    }

    #[test]
    fn client_merge_preserves_existing_settings_and_keeps_exact_backup() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let specs = client_specs_for(home, &home.join("appdata"), &home.join(".codex"));
        let claude = find_spec(&specs, "claude-code");
        let original =
            br#"{"theme":"dark","projects":{"x":{}},"mcpServers":{"other":{"url":"http://localhost:1"}}}"#;
        std::fs::write(&claude.path, original).unwrap();
        assert!(claude.detected());
        assert!(!claude.configured());
        let backup = write_client_spec(claude, 53335, "test-secret")
            .unwrap()
            .unwrap();
        assert_eq!(std::fs::read(&backup).unwrap(), original);
        assert!(
            backup
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with(".claude.json.bbar-backup-")
        );
        assert!(claude.configured());
        let value: Value = serde_json::from_slice(&std::fs::read(&claude.path).unwrap()).unwrap();
        assert_eq!(value["theme"], "dark");
        assert_eq!(value["projects"], json!({"x":{}}));
        assert!(value["mcpServers"].get("other").is_some());
        assert_eq!(
            value["mcpServers"]["bbar"]["headers"]["Authorization"],
            "Bearer test-secret"
        );
    }

    #[test]
    fn malformed_client_configuration_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let specs = client_specs_for(home, &home.join("appdata"), &home.join(".codex"));
        let claude = find_spec(&specs, "claude-code");
        for text in ["broken", "[]", r#"{"mcpServers":[]}"#] {
            std::fs::write(&claude.path, text).unwrap();
            assert!(write_client_spec(claude, 53335, "test").is_err());
            assert_eq!(std::fs::read_to_string(&claude.path).unwrap(), text);
        }
    }

    #[test]
    fn creates_new_config_when_client_dir_detected_without_file() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let app_config = home.join("appdata");
        let specs = client_specs_for(home, &app_config, &home.join(".codex"));

        // Cursor: ~/.cursor exists, mcp.json does not yet exist
        let cursor = find_spec(&specs, "cursor");
        assert!(!cursor.detected());
        assert!(write_client_spec(cursor, 53335, "sec").is_err());

        std::fs::create_dir_all(&cursor.detect_dir).unwrap();
        assert!(cursor.detected());
        assert!(!cursor.configured());
        let backup = write_client_spec(cursor, 53335, "sec").unwrap();
        assert!(backup.is_none());
        assert!(cursor.configured());
        let value: Value = serde_json::from_slice(&std::fs::read(&cursor.path).unwrap()).unwrap();
        assert_eq!(
            value["mcpServers"]["bbar"],
            json!({"url": "http://127.0.0.1:53335/mcp", "headers": {"Authorization": "Bearer sec"}})
        );
    }

    #[test]
    fn vscode_windsurf_gemini_opencode_cline_write_expected_schemas() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let app_config = home.join("appdata");
        let specs = client_specs_for(home, &app_config, &home.join(".codex"));

        // VS Code uses top-level "servers"
        let vscode = find_spec(&specs, "vscode");
        std::fs::create_dir_all(&vscode.detect_dir).unwrap();
        write_client_spec(vscode, 53335, "sec").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&vscode.path).unwrap()).unwrap();
        assert_eq!(value["servers"]["bbar"]["type"], "http");
        assert_eq!(
            value["servers"]["bbar"]["url"],
            "http://127.0.0.1:53335/mcp"
        );
        assert!(vscode.configured());

        // Windsurf uses "serverUrl"
        let windsurf = find_spec(&specs, "windsurf");
        std::fs::create_dir_all(&windsurf.detect_dir).unwrap();
        write_client_spec(windsurf, 53335, "sec").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&windsurf.path).unwrap()).unwrap();
        assert_eq!(
            value["mcpServers"]["bbar"]["serverUrl"],
            "http://127.0.0.1:53335/mcp"
        );

        // Gemini CLI uses "httpUrl"
        let gemini = find_spec(&specs, "gemini-cli");
        std::fs::create_dir_all(&gemini.detect_dir).unwrap();
        write_client_spec(gemini, 53335, "sec").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&gemini.path).unwrap()).unwrap();
        assert_eq!(
            value["mcpServers"]["bbar"]["httpUrl"],
            "http://127.0.0.1:53335/mcp"
        );

        // OpenCode uses "mcp" with "type": "remote" and "enabled": true
        let opencode = find_spec(&specs, "opencode");
        std::fs::create_dir_all(&opencode.detect_dir).unwrap();
        write_client_spec(opencode, 53335, "sec").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&opencode.path).unwrap()).unwrap();
        assert_eq!(value["mcp"]["bbar"]["type"], "remote");
        assert_eq!(value["mcp"]["bbar"]["enabled"], true);
        assert!(opencode.configured());

        // Cline uses "streamableHttp" and creates nested settings/ dir
        let cline = find_spec(&specs, "cline");
        std::fs::create_dir_all(&cline.detect_dir).unwrap();
        write_client_spec(cline, 53335, "sec").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&cline.path).unwrap()).unwrap();
        assert_eq!(value["mcpServers"]["bbar"]["type"], "streamableHttp");
    }

    #[test]
    fn codex_toml_preserves_comments_and_other_servers() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let codex_home = home.join(".codex");
        let specs = client_specs_for(home, &home.join("appdata"), &codex_home);
        let codex = find_spec(&specs, "codex");
        std::fs::create_dir_all(&codex_home).unwrap();
        let original =
            b"# user comment\nmodel = \"gpt-5\"\n\n[mcp_servers.other]\ncommand = \"npx\"\n";
        std::fs::write(&codex.path, original).unwrap();
        assert!(codex.detected());
        assert!(!codex.configured());

        let backup = write_client_spec(codex, 53335, "codex-secret")
            .unwrap()
            .unwrap();
        assert_eq!(std::fs::read(&backup).unwrap(), original);
        assert!(codex.configured());

        let content = std::fs::read_to_string(&codex.path).unwrap();
        assert!(content.contains("# user comment"));
        let doc: toml_edit::DocumentMut = content.parse().unwrap();
        assert_eq!(doc["model"].as_str(), Some("gpt-5"));
        assert_eq!(doc["mcp_servers"]["other"]["command"].as_str(), Some("npx"));
        assert_eq!(
            doc["mcp_servers"]["bbar"]["url"].as_str(),
            Some("http://127.0.0.1:53335/mcp")
        );
        assert_eq!(
            doc["mcp_servers"]["bbar"]["http_headers"]["Authorization"].as_str(),
            Some("Bearer codex-secret")
        );

        // Malformed TOML is never overwritten
        let broken = "model = [unterminated";
        std::fs::write(&codex.path, broken).unwrap();
        assert!(write_client_spec(codex, 53335, "sec").is_err());
        assert_eq!(std::fs::read_to_string(&codex.path).unwrap(), broken);
    }
}
