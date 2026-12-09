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

fn dsh_dir(home: &Path) -> PathBuf {
    std::env::var_os("DSH_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".dsh"))
}

fn xdg_config_dir(home: &Path) -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"))
}

#[derive(Clone, Copy)]
enum JsonEntryKind {
    Http,
    UrlOnly,
    HttpUrl,
    OpenCodeRemote,
}

#[derive(Clone, Copy)]
enum ClientFormat {
    Json {
        section: &'static str,
        entry_kind: JsonEntryKind,
    },
    CodexToml,
    DeepSeekHarnessYaml,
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
            ClientFormat::DeepSeekHarnessYaml => "insert (mcp-bbar)".into(),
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
            ClientFormat::DeepSeekHarnessYaml => std::str::from_utf8(&bytes)
                .ok()
                .map(|text| {
                    find_dsh_managed_range(text).ok().flatten().is_some() || dsh_has_bbar_id(text)
                })
                .unwrap_or(false),
        }
    }
}

fn client_specs_for(
    home: &Path,
    app_config: &Path,
    codex: &Path,
    dsh: &Path,
    xdg_config: &Path,
) -> Vec<ClientSpec> {
    let vscode_user = app_config.join("Code").join("User");
    let gemini_dir = home.join(".gemini");
    let antigravity_dir = gemini_dir.join("config");
    let opencode_dir = xdg_config.join("opencode");
    let workbuddy_dir = home.join(".workbuddy");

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
            id: "vscode",
            name: "VS Code",
            path: vscode_user.join("mcp.json"),
            detect_dir: vscode_user,
            format: ClientFormat::Json {
                section: "servers",
                entry_kind: JsonEntryKind::Http,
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
                entry_kind: JsonEntryKind::UrlOnly,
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
            id: "workbuddy",
            name: "WorkBuddy",
            path: workbuddy_dir.join("mcp.json"),
            detect_dir: workbuddy_dir,
            format: ClientFormat::Json {
                section: "mcpServers",
                entry_kind: JsonEntryKind::Http,
            },
        },
        ClientSpec {
            id: "deepseek-harness",
            name: "DeepSeek Harness",
            path: dsh.join("cordis.patch.yml"),
            detect_dir: dsh.to_path_buf(),
            format: ClientFormat::DeepSeekHarnessYaml,
        },
    ]
}

fn client_specs() -> storage::Result<Vec<ClientSpec>> {
    let home = home_dir()?;
    let app_config = app_config_dir(&home);
    let codex = codex_dir(&home);
    let dsh = dsh_dir(&home);
    let xdg_config = xdg_config_dir(&home);
    Ok(client_specs_for(
        &home,
        &app_config,
        &codex,
        &dsh,
        &xdg_config,
    ))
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
        JsonEntryKind::HttpUrl => json!({"httpUrl": url, "headers": headers}),
        JsonEntryKind::OpenCodeRemote => {
            json!({"type": "remote", "url": url, "headers": headers, "enabled": true})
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

const DSH_BEGIN_MARKER: &str = "# BEGIN bbar MCP (managed by bBar)";
const DSH_END_MARKER: &str = "# END bbar MCP";

fn dsh_yaml_block(port: u16, secret: &str) -> String {
    format!(
        "{DSH_BEGIN_MARKER}\n\
         - insert:\n\
         \x20\x20\x20\x20- id: mcp-bbar\n\
         \x20\x20\x20\x20\x20\x20name: '@deepseek-ai/dsh-mcp-client'\n\
         \x20\x20\x20\x20\x20\x20config:\n\
         \x20\x20\x20\x20\x20\x20\x20\x20serverName: bbar\n\
         \x20\x20\x20\x20\x20\x20\x20\x20transport: streamable-http\n\
         \x20\x20\x20\x20\x20\x20\x20\x20url: http://127.0.0.1:{port}/mcp\n\
         \x20\x20\x20\x20\x20\x20\x20\x20headers:\n\
         \x20\x20\x20\x20\x20\x20\x20\x20\x20\x20Authorization: Bearer {secret}\n\
         {DSH_END_MARKER}\n"
    )
}

fn find_dsh_managed_range(text: &str) -> storage::Result<Option<(usize, usize)>> {
    let mut offset = 0usize;
    let mut begin: Option<usize> = None;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        let next_offset = offset + line.len();
        if begin.is_none() && trimmed == DSH_BEGIN_MARKER {
            begin = Some(offset);
        } else if let Some(start) = begin
            && trimmed == DSH_END_MARKER
        {
            return Ok(Some((start, next_offset)));
        }
        offset = next_offset;
    }
    if begin.is_some() {
        return Err("DeepSeek Harness 配置中的 bBar 区块不完整，未修改".into());
    }
    Ok(None)
}

fn dsh_has_bbar_id(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            return false;
        }
        let body = trimmed.strip_prefix('-').map(str::trim).unwrap_or(trimmed);
        matches!(body, "id: mcp-bbar" | "id: 'mcp-bbar'" | "id: \"mcp-bbar\"")
    })
}

fn dsh_first_non_comment_line(text: &str) -> Option<(usize, usize, &str)> {
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        let next_offset = offset + line.len();
        if !trimmed.is_empty() && !trimmed.starts_with('#') {
            return Some((offset, next_offset, trimmed));
        }
        offset = next_offset;
    }
    None
}

fn render_dsh_yaml(original: Option<&[u8]>, port: u16, secret: &str) -> storage::Result<Vec<u8>> {
    let block = dsh_yaml_block(port, secret);
    let Some(bytes) = original else {
        return Ok(block.into_bytes());
    };
    let text =
        std::str::from_utf8(bytes).map_err(|e| format!("客户端配置不是有效UTF-8，未修改：{e}"))?;
    if let Some((start, end)) = find_dsh_managed_range(text)? {
        let mut rendered = String::with_capacity(text.len() + block.len());
        rendered.push_str(&text[..start]);
        rendered.push_str(&block);
        rendered.push_str(&text[end..]);
        if !rendered.ends_with('\n') {
            rendered.push('\n');
        }
        return Ok(rendered.into_bytes());
    }
    if dsh_has_bbar_id(text) {
        return Err(
            "DeepSeek Harness 配置中已存在手动添加的 mcp-bbar 条目，请先手动移除后再自动配置"
                .into(),
        );
    }
    match dsh_first_non_comment_line(text) {
        None => {
            let mut rendered = text.to_string();
            if !rendered.is_empty() && !rendered.ends_with('\n') {
                rendered.push('\n');
            }
            rendered.push_str(&block);
            Ok(rendered.into_bytes())
        }
        Some((start, end, trimmed)) if trimmed == "[]" => {
            if dsh_first_non_comment_line(&text[end..]).is_some() {
                return Err("客户端配置不是有效YAML数组，未修改".into());
            }
            let mut rendered = String::with_capacity(text.len() + block.len());
            rendered.push_str(&text[..start]);
            rendered.push_str(&block);
            rendered.push_str(&text[end..]);
            if !rendered.ends_with('\n') {
                rendered.push('\n');
            }
            Ok(rendered.into_bytes())
        }
        Some((_, _, trimmed)) if trimmed == "-" || trimmed.starts_with("- ") => {
            let mut rendered = text.to_string();
            if !rendered.ends_with('\n') {
                rendered.push('\n');
            }
            if !rendered.ends_with("\n\n") {
                rendered.push('\n');
            }
            rendered.push_str(&block);
            Ok(rendered.into_bytes())
        }
        Some(_) => Err("客户端配置不是有效YAML数组，未修改".into()),
    }
}

fn render_dsh_yaml_remove(original: &[u8]) -> storage::Result<Vec<u8>> {
    let text = std::str::from_utf8(original)
        .map_err(|e| format!("客户端配置不是有效UTF-8，未修改：{e}"))?;
    let Some((start, end)) = find_dsh_managed_range(text)? else {
        if dsh_has_bbar_id(text) {
            return Err("mcp-bbar 条目并非由 bBar 自动写入，请手动编辑配置文件移除".into());
        }
        return Err("该客户端尚未配置 bBar".into());
    };
    let mut rendered = String::with_capacity(text.len());
    rendered.push_str(text[..start].trim_end_matches(['\r', '\n']));
    let suffix = text[end..].trim_start_matches(['\r', '\n']);
    if !rendered.is_empty() && !suffix.is_empty() {
        rendered.push('\n');
    }
    rendered.push_str(suffix);
    if dsh_first_non_comment_line(&rendered).is_none() {
        if !rendered.is_empty() && !rendered.ends_with('\n') {
            rendered.push('\n');
        }
        rendered.push_str("[]\n");
    } else if !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    Ok(rendered.into_bytes())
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

fn render_json_remove(original: &[u8], section: &str) -> storage::Result<Vec<u8>> {
    let mut value: Value = serde_json::from_slice(original)
        .map_err(|e| format!("客户端配置不是有效JSON，未修改：{e}"))?;
    let object = value.as_object_mut().ok_or("客户端配置应为JSON对象")?;
    let servers = object
        .get_mut(section)
        .and_then(Value::as_object_mut)
        .ok_or("该客户端尚未配置 bBar")?;
    if servers.remove("bbar").is_none() {
        return Err("该客户端尚未配置 bBar".into());
    }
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

fn render_codex_toml_remove(original: &[u8]) -> storage::Result<Vec<u8>> {
    let text = std::str::from_utf8(original)
        .map_err(|e| format!("客户端配置不是有效UTF-8，未修改：{e}"))?;
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| format!("客户端配置不是有效TOML，未修改：{e}"))?;
    let servers_item = doc.get_mut("mcp_servers").ok_or("该客户端尚未配置 bBar")?;
    let removed = if let Some(table) = servers_item.as_table_mut() {
        table.remove("bbar").is_some()
    } else if let Some(inline) = servers_item
        .as_value_mut()
        .and_then(|value| value.as_inline_table_mut())
    {
        inline.remove("bbar").is_some()
    } else {
        return Err("mcp_servers 应为表，未修改".into());
    };
    if !removed {
        return Err("该客户端尚未配置 bBar".into());
    }
    let mut rendered = doc.to_string();
    if !rendered.is_empty() && !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    Ok(rendered.into_bytes())
}

fn persist_atomic_with_backup(
    path: &Path,
    original: Option<Vec<u8>>,
    updated: &[u8],
) -> storage::Result<Option<PathBuf>> {
    let parent = path.parent().ok_or("配置文件路径无效")?;
    if !parent.exists() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    temporary.write_all(updated).map_err(|e| e.to_string())?;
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

fn write_client_spec(
    spec: &ClientSpec,
    port: u16,
    secret: &str,
) -> storage::Result<Option<PathBuf>> {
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
        ClientFormat::DeepSeekHarnessYaml => render_dsh_yaml(original.as_deref(), port, secret)?,
    };

    persist_atomic_with_backup(path, original, &updated)
}

fn remove_client_spec(spec: &ClientSpec) -> storage::Result<Option<PathBuf>> {
    let path = &spec.path;
    if path.is_dir() {
        return Err("配置文件路径是目录，未修改".into());
    }
    if !path.is_file() {
        return Err("该客户端尚未配置 bBar".into());
    }
    let original = std::fs::read(path).map_err(|e| e.to_string())?;
    if original.len() > 4 * 1024 * 1024 {
        return Err("客户端配置超过4MiB，未修改".into());
    }

    let updated = match spec.format {
        ClientFormat::Json { section, .. } => render_json_remove(&original, section)?,
        ClientFormat::CodexToml => render_codex_toml_remove(&original)?,
        ClientFormat::DeepSeekHarnessYaml => render_dsh_yaml_remove(&original)?,
    };

    persist_atomic_with_backup(path, Some(original), &updated)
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

#[tauri::command]
pub async fn remove_mcp_client(
    app: AppHandle,
    webview: Webview,
    client: String,
) -> storage::Result<Value> {
    crate::commands::host(&webview)?;
    let spec = client_specs()?
        .into_iter()
        .find(|spec| spec.id == client)
        .ok_or("暂不支持自动移除此客户端配置，请手动编辑配置文件")?;
    let state = app.state::<AppState>();
    let _control = state.mcp.control.lock().await;
    let backup = remove_client_spec(&spec)?;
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

    fn test_specs(home: &Path) -> Vec<ClientSpec> {
        client_specs_for(
            home,
            &home.join("appdata"),
            &home.join(".codex"),
            &home.join(".dsh"),
            &home.join(".config"),
        )
    }

    fn find_spec<'a>(specs: &'a [ClientSpec], id: &str) -> &'a ClientSpec {
        specs.iter().find(|spec| spec.id == id).unwrap()
    }

    #[test]
    fn client_list_contains_only_supported_agents() {
        let dir = tempfile::tempdir().unwrap();
        let specs = test_specs(dir.path());
        let ids: Vec<&str> = specs.iter().map(|spec| spec.id).collect();
        assert_eq!(
            ids,
            vec![
                "claude-code",
                "codex",
                "vscode",
                "gemini-cli",
                "antigravity",
                "opencode",
                "workbuddy",
                "deepseek-harness",
            ]
        );
    }

    #[test]
    fn client_merge_and_remove_preserve_existing_settings_and_keep_backup() {
        let dir = tempfile::tempdir().unwrap();
        let specs = test_specs(dir.path());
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

        let remove_backup = remove_client_spec(claude).unwrap().unwrap();
        assert!(remove_backup.is_file());
        assert!(!claude.configured());
        let after: Value = serde_json::from_slice(&std::fs::read(&claude.path).unwrap()).unwrap();
        assert_eq!(after["theme"], "dark");
        assert!(after["mcpServers"].get("other").is_some());
        assert!(after["mcpServers"].get("bbar").is_none());
        assert!(remove_client_spec(claude).is_err());
    }

    #[test]
    fn malformed_client_configuration_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let specs = test_specs(dir.path());
        let claude = find_spec(&specs, "claude-code");
        for text in ["broken", "[]", r#"{"mcpServers":[]}"#] {
            std::fs::write(&claude.path, text).unwrap();
            assert!(write_client_spec(claude, 53335, "test").is_err());
            assert_eq!(std::fs::read_to_string(&claude.path).unwrap(), text);
        }
    }

    #[test]
    fn configures_even_when_client_dir_not_detected() {
        let dir = tempfile::tempdir().unwrap();
        let specs = test_specs(dir.path());

        let workbuddy = find_spec(&specs, "workbuddy");
        assert!(!workbuddy.detected());
        assert!(!workbuddy.configured());
        let backup = write_client_spec(workbuddy, 53335, "sec").unwrap();
        assert!(backup.is_none());
        assert!(workbuddy.detected());
        assert!(workbuddy.configured());
        let value: Value =
            serde_json::from_slice(&std::fs::read(&workbuddy.path).unwrap()).unwrap();
        assert_eq!(
            value["mcpServers"]["bbar"],
            json!({"type": "http", "url": "http://127.0.0.1:53335/mcp", "headers": {"Authorization": "Bearer sec"}})
        );
    }

    #[test]
    fn vscode_gemini_antigravity_opencode_workbuddy_write_expected_paths_and_schemas() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let specs = test_specs(home);

        // VS Code uses top-level "servers"
        let vscode = find_spec(&specs, "vscode");
        write_client_spec(vscode, 53335, "sec").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&vscode.path).unwrap()).unwrap();
        assert_eq!(value["servers"]["bbar"]["type"], "http");
        assert_eq!(
            value["servers"]["bbar"]["url"],
            "http://127.0.0.1:53335/mcp"
        );
        assert!(vscode.configured());

        // Gemini CLI uses "httpUrl"
        let gemini = find_spec(&specs, "gemini-cli");
        write_client_spec(gemini, 53335, "sec").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&gemini.path).unwrap()).unwrap();
        assert_eq!(
            value["mcpServers"]["bbar"]["httpUrl"],
            "http://127.0.0.1:53335/mcp"
        );

        // Antigravity uses ~/.gemini/config/mcp_config.json with "url"
        let antigravity = find_spec(&specs, "antigravity");
        assert_eq!(
            antigravity.path,
            home.join(".gemini").join("config").join("mcp_config.json")
        );
        write_client_spec(antigravity, 53335, "sec").unwrap();
        let value: Value =
            serde_json::from_slice(&std::fs::read(&antigravity.path).unwrap()).unwrap();
        assert_eq!(
            value["mcpServers"]["bbar"]["url"],
            "http://127.0.0.1:53335/mcp"
        );
        assert!(value["mcpServers"]["bbar"].get("serverUrl").is_none());

        // OpenCode uses "mcp" with "type": "remote" and "enabled": true
        let opencode = find_spec(&specs, "opencode");
        write_client_spec(opencode, 53335, "sec").unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&opencode.path).unwrap()).unwrap();
        assert_eq!(value["mcp"]["bbar"]["type"], "remote");
        assert_eq!(value["mcp"]["bbar"]["enabled"], true);
        assert!(opencode.configured());
    }

    #[test]
    fn codex_toml_preserves_comments_other_servers_and_supports_remove() {
        let dir = tempfile::tempdir().unwrap();
        let specs = test_specs(dir.path());
        let codex = find_spec(&specs, "codex");
        std::fs::create_dir_all(&codex.detect_dir).unwrap();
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

        // Remove keeps comment and other servers intact
        remove_client_spec(codex).unwrap().unwrap();
        assert!(!codex.configured());
        let after = std::fs::read_to_string(&codex.path).unwrap();
        assert!(after.contains("# user comment"));
        let doc: toml_edit::DocumentMut = after.parse().unwrap();
        assert_eq!(doc["mcp_servers"]["other"]["command"].as_str(), Some("npx"));
        assert!(doc["mcp_servers"].get("bbar").is_none());

        // Malformed TOML is never overwritten
        let broken = "model = [unterminated";
        std::fs::write(&codex.path, broken).unwrap();
        assert!(write_client_spec(codex, 53335, "sec").is_err());
        assert_eq!(std::fs::read_to_string(&codex.path).unwrap(), broken);
    }

    #[test]
    fn deepseek_harness_yaml_handles_empty_array_existing_entries_and_remove() {
        let dir = tempfile::tempdir().unwrap();
        let specs = test_specs(dir.path());
        let dsh = find_spec(&specs, "deepseek-harness");

        // Fresh write when ~/.dsh does not exist
        assert!(!dsh.detected());
        assert!(!dsh.configured());
        assert!(write_client_spec(dsh, 53335, "sec1").unwrap().is_none());
        assert!(dsh.configured());
        let content = std::fs::read_to_string(&dsh.path).unwrap();
        assert!(content.contains("id: mcp-bbar"));
        assert!(content.contains("Authorization: Bearer sec1"));

        // Updating replaces in-place
        write_client_spec(dsh, 54000, "sec2").unwrap().unwrap();
        let updated = std::fs::read_to_string(&dsh.path).unwrap();
        assert!(updated.contains("http://127.0.0.1:54000/mcp"));
        assert!(updated.contains("Authorization: Bearer sec2"));
        assert!(!updated.contains("sec1"));

        // Removing when it was the only entry writes valid empty YAML array `[]`
        remove_client_spec(dsh).unwrap().unwrap();
        assert!(!dsh.configured());
        assert_eq!(std::fs::read_to_string(&dsh.path).unwrap().trim(), "[]");

        // Preserves user comments and !!js entries on configure and remove
        let existing =
            "# custom dsh patch\n- id: custom\n  config:\n    token: !!js process.env.TOKEN\n";
        std::fs::write(&dsh.path, existing).unwrap();
        write_client_spec(dsh, 53335, "sec3").unwrap().unwrap();
        let merged = std::fs::read_to_string(&dsh.path).unwrap();
        assert!(merged.contains("# custom dsh patch"));
        assert!(merged.contains("token: !!js process.env.TOKEN"));
        assert!(merged.contains("Authorization: Bearer sec3"));

        remove_client_spec(dsh).unwrap().unwrap();
        let restored = std::fs::read_to_string(&dsh.path).unwrap();
        assert!(restored.contains("# custom dsh patch"));
        assert!(restored.contains("token: !!js process.env.TOKEN"));
        assert!(!restored.contains("mcp-bbar"));

        // Replaces empty `[]` with comments cleanly
        std::fs::write(&dsh.path, "# header comment\n[]\n").unwrap();
        write_client_spec(dsh, 53335, "sec4").unwrap().unwrap();
        let from_empty = std::fs::read_to_string(&dsh.path).unwrap();
        assert!(from_empty.contains("# header comment"));
        assert!(!from_empty.contains("[]"));
        assert!(from_empty.contains("Authorization: Bearer sec4"));

        // Rejects non-array YAML without modifying
        let bad = "foo: bar\n";
        std::fs::write(&dsh.path, bad).unwrap();
        assert!(write_client_spec(dsh, 53335, "sec5").is_err());
        assert_eq!(std::fs::read_to_string(&dsh.path).unwrap(), bad);
    }
}
