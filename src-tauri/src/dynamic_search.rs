use crate::{
    commands::AppState,
    models::*,
    sdk::{Error, Result},
    storage,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Mutex, time::Duration};
use tauri::{AppHandle, Manager, State, Webview};
use tokio::{
    sync::oneshot,
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Item {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    #[serde(default)]
    pub data: Value,
    #[serde(default)]
    pub open: bool,
}
struct Pending {
    token: String,
    sender: oneshot::Sender<Result<Value>>,
    progress: Option<tokio::sync::mpsc::Sender<Value>>,
}

struct DispatchGuard {
    app: AppHandle,
    id: String,
    token: String,
}
impl Drop for DispatchGuard {
    fn drop(&mut self) {
        let removed = self
            .app
            .state::<AppState>()
            .dynamic_search
            .pending
            .lock()
            .unwrap()
            .remove(&self.id)
            .is_some();
        if removed && let Some(view) = self.app.get_webview(&self.token) {
            let _ = view.eval(format!(
                "window.__bbarPlatformCancel?.({});",
                json!(self.id)
            ));
        }
    }
}
#[derive(Clone)]
struct Choice {
    command: String,
    query: String,
    input: Option<crate::plugin_input::Selection>,
    item: Item,
    token: String,
}
#[derive(Default)]
struct Query {
    revision: u64,
    cancellation: CancellationToken,
    choices: HashMap<String, Choice>,
}
#[derive(Default)]
pub struct SearchManager {
    query: Mutex<Query>,
    pending: Mutex<HashMap<String, Pending>>,
}

impl SearchManager {
    pub fn invalidate(&self) {
        let mut query = self.query.lock().unwrap();
        query.cancellation.cancel();
        query.choices.clear();
    }
    fn begin(&self, revision: u64) -> Result<CancellationToken> {
        let mut query = self.query.lock().unwrap();
        if revision < query.revision {
            return Err(Error::cancelled());
        }
        query.cancellation.cancel();
        *query = Query {
            revision,
            ..Query::default()
        };
        Ok(query.cancellation.clone())
    }
    pub fn cancel(&self, revision: u64) {
        let mut query = self.query.lock().unwrap();
        if revision >= query.revision {
            query.revision = revision;
            query.cancellation.cancel();
            query.choices.clear();
        }
    }
    pub fn progress(&self, token: &str, payload: Value) -> Result<()> {
        let id = payload
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::invalid("缺少请求 ID"))?;
        let pending = self.pending.lock().unwrap();
        let request = pending
            .get(id)
            .filter(|request| request.token == token)
            .ok_or_else(Error::denied)?;
        let value = payload
            .get("progress")
            .cloned()
            .ok_or_else(|| Error::invalid("缺少进度"))?;
        if value
            .get("progress")
            .and_then(Value::as_f64)
            .is_none_or(|v| v < 0.0 || !v.is_finite())
            || value
                .get("message")
                .and_then(Value::as_str)
                .is_some_and(|message| message.len() > 2000)
        {
            return Err(Error::invalid("进度数据无效"));
        }
        if let Some(sender) = &request.progress {
            let _ = sender.try_send(value);
        }
        Ok(())
    }
    pub fn respond(&self, token: &str, payload: Value) -> Result<()> {
        let id = payload
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::invalid("缺少请求 ID"))?;
        let mut pending = self.pending.lock().unwrap();
        if pending
            .get(id)
            .is_some_and(|request| request.token != token)
        {
            return Err(Error::denied());
        }
        if let Some(request) = pending.remove(id) {
            let result = if let Some(error) = payload.get("error").and_then(Value::as_str) {
                Err(Error::new("INTERNAL_ERROR", error))
            } else {
                Ok(payload.get("value").cloned().unwrap_or(Value::Null))
            };
            let _ = request.sender.send(result);
        }
        Ok(())
    }
}

pub async fn dispatch(
    app: &AppHandle,
    token: &str,
    kind: &str,
    payload: Value,
    cancellation: &CancellationToken,
    budget: Duration,
) -> Result<Value> {
    dispatch_with_progress(app, token, kind, payload, cancellation, budget, None).await
}

pub async fn dispatch_with_progress(
    app: &AppHandle,
    token: &str,
    kind: &str,
    payload: Value,
    cancellation: &CancellationToken,
    budget: Duration,
    progress: Option<tokio::sync::mpsc::Sender<Value>>,
) -> Result<Value> {
    let state = app.state::<AppState>();
    let active = state
        .active
        .lock()
        .unwrap()
        .get(token)
        .cloned()
        .ok_or_else(Error::closed)?;
    let _work = crate::runtime::WorkGuard::new(&active);
    let id = uuid::Uuid::new_v4().to_string();
    let (sender, receiver) = oneshot::channel();
    state.dynamic_search.pending.lock().unwrap().insert(
        id.clone(),
        Pending {
            token: token.into(),
            sender,
            progress,
        },
    );
    let _pending = DispatchGuard {
        app: app.clone(),
        id: id.clone(),
        token: token.into(),
    };
    let operation = async {
        loop {
            let ready = {
                let active = state.active.lock().unwrap();
                let active = active.get(token).ok_or_else(Error::closed)?;
                if active.cancellation.is_cancelled() {
                    return Err(Error::closed());
                }
                active.health.state == crate::runtime::RuntimeStatus::Ready
                    && !active.preparing
                    && active.instance.initialized
            };
            if ready {
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
        let view = app.get_webview(token).ok_or_else(Error::closed)?;
        view.eval(format!(
            "window.__bbarPlatformDispatch?.({});",
            json!({"id":id,"type":kind,"payload":payload})
        ))
        .map_err(|e| Error::new("IO_ERROR", e.to_string()))?;
        receiver.await.map_err(|_| Error::closed())?
    };
    let result = tokio::select! {
        _ = active.cancellation.cancelled() => Err(Error::closed()),
        _ = cancellation.cancelled() => Err(Error::cancelled()),
        result = timeout(budget, operation) => result.unwrap_or_else(|_|Err(Error::new("TIMEOUT", "插件响应超时"))),
    };
    result
}

#[tauri::command]
pub fn cancel_dynamic_search(
    webview: Webview,
    state: State<'_, AppState>,
    revision: u64,
) -> storage::Result<()> {
    crate::commands::host(&webview)?;
    state.dynamic_search.cancel(revision);
    Ok(())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri IPC / window lifecycle arguments are kept explicit.
pub async fn get_dynamic_results(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    query: String,
    context_path: Option<String>,
    context_text: Option<String>,
    input_id: Option<String>,
    revision: u64,
) -> storage::Result<Vec<SearchResult>> {
    crate::commands::host(&webview)?;
    let cancellation = state
        .dynamic_search
        .begin(revision)
        .map_err(|e| e.to_string())?;
    let text = context_text.or(context_path).unwrap_or(query);
    if text.len() > 1024 * 1024 {
        return Err("输入超过 1 MiB".into());
    }
    let input = if let Some(id) = input_id {
        Some(crate::commands::selected_input(&state, &id)?)
    } else {
        None
    };
    let provider_app = app.clone();
    let (records, enabled) = tauri::async_runtime::spawn_blocking(move || {
        let state = provider_app.state::<AppState>();
        let store = state.lock_store()?;
        let records = store.plugins()?;
        let enabled = store.search_provider_ids(&records)?;
        Ok::<_, String>((records, enabled))
    })
    .await
    .map_err(|error| error.to_string())??;
    let mut providers = vec![];
    for record in records
        .iter()
        .filter(|record| enabled.contains(&record.manifest.id))
    {
        for feature in record.features().filter(|feature| feature.search) {
            if let Some(item) =
                crate::instructions::declarations(feature)
                    .into_iter()
                    .find(|item| {
                        crate::instructions::preference(record, feature, item).enabled
                            && crate::instructions::validate_invocation(item, &text, input.as_ref())
                                .is_ok()
                            && (!matches!(item.trigger, crate::instructions::Trigger::Command)
                                || crate::search::score(&text, &item.label).is_some())
                    })
            {
                providers.push((record.clone(), feature.clone(), item));
            }
        }
    }
    providers.truncate(4);
    let mut jobs = tokio::task::JoinSet::new();
    for (record, feature, instruction) in providers {
        let app = app.clone();
        let cancellation = cancellation.clone();
        let text = text.clone();
        let input = input.clone();
        jobs.spawn(async move {
            let session = {
                let state = app.state::<AppState>();
                let _mutation = state.plugin_mutation.lock().unwrap();
                if cancellation.is_cancelled() { return Err(Error::cancelled()); }
                if !state.store.lock().unwrap().plugin_runtime_settings(&record.manifest.id)?.allow_search_push { return Err(Error::cancelled()); }
                let command = crate::instructions::command_id(&record, &feature, &instruction);
                let records = state.store.lock().unwrap().plugins()?;
                let current = records.iter().find(|current| current.manifest.id == record.manifest.id && current.runnable()).ok_or_else(Error::closed)?;
                let (current_feature, current_instruction) = crate::instructions::resolve(current, &command).filter(|(feature, _)| feature.search).ok_or_else(Error::closed)?;
                crate::instructions::validate_invocation(&current_instruction, &text, input.as_ref()).map_err(Error::invalid)?;
                let pending = state.active.lock().unwrap().iter().find(|(_,active)|active.plugin_id == record.manifest.id && !active.instance.initialized && !active.cancellation.is_cancelled()).map(|(token,_)|token.clone());
                if let Some(token) = pending { crate::windows::sessions::session(&app,&token) }
                else { crate::windows::open_background_instruction(&app,current,current_feature,&current_instruction,&text,input.clone(),"search") }
            }.map_err(Error::from)?;
            let response = dispatch(&app,&session.token,"search",json!({"query":text,"code":feature.code,"instructionId":instruction.id,"revision":revision}),&cancellation,Duration::from_secs(3)).await?;
            let items: Vec<Item> = serde_json::from_value(response).map_err(|e|Error::invalid(e.to_string()))?;
            if items.len()>50 { return Err(Error::limit("每个提供者最多 50 条结果")); }
            let mut ids = std::collections::HashSet::new();
            let mut results = vec![];
            for item in items {
                if item.id.is_empty() || item.id.len()>200 || !ids.insert(item.id.clone()) || item.title.trim().is_empty() || item.title.len()>200 || item.subtitle.len()>1000 || item.data.to_string().len()>65536 { return Err(Error::invalid("动态结果内容无效")); }
                use sha2::{Digest,Sha256};
                let id = format!("dynamic:{:x}",Sha256::digest(format!("{}:{}:{}:{}",record.manifest.id,feature.code,instruction.id,item.id)));
                let result = SearchResult { command:CommandItem { id:id.clone(),title:item.title.clone(),subtitle:item.subtitle.clone(),kind:"plugin".into(),icon:crate::plugins::icon_data(&record),keywords:vec![] },source:record.manifest.name.clone(),group:"dynamic".into(),value:None,matched_ranges:vec![] };
                let state = app.state::<AppState>();
                let mut query = state.dynamic_search.query.lock().unwrap();
                if cancellation.is_cancelled() || query.revision != revision { return Err(Error::cancelled()); }
                query.choices.insert(id,Choice { command:crate::instructions::command_id(&record,&feature,&instruction),query:text.clone(),input:input.clone(),item,token:session.token.clone() });
                results.push(result);
            }
            Ok::<_,Error>(results)
        });
    }
    let mut results = vec![];
    while let Some(result) = jobs.join_next().await {
        match result {
            Ok(Ok(items)) => results.extend(items),
            Ok(Err(error)) if error.code != "CANCELLED" => {
                let _ = state.store.lock().unwrap().append_plugin_log(
                    "bbar.platform",
                    "warn",
                    "search",
                    &error.to_string(),
                );
            }
            _ => (),
        }
    }
    if cancellation.is_cancelled() {
        results.clear();
    }
    Ok(results)
}

pub async fn execute(app: &AppHandle, id: &str) -> Result<ExecuteResult> {
    let state = app.state::<AppState>();
    let choice = state
        .dynamic_search
        .query
        .lock()
        .unwrap()
        .choices
        .remove(id)
        .ok_or_else(|| Error::new("NOT_FOUND", "搜索结果已过期"))?;
    let records = state.store.lock().unwrap().plugins()?;
    let (record, feature, instruction) = records
        .iter()
        .filter(|p| p.runnable())
        .find_map(|record| {
            crate::instructions::resolve(record, &choice.command)
                .map(|(feature, item)| (record, feature, item))
        })
        .ok_or_else(|| Error::new("NOT_FOUND", "指令已删除或禁用"))?;
    if !feature.search
        || !state
            .store
            .lock()
            .unwrap()
            .plugin_runtime_settings(&record.manifest.id)?
            .allow_search_push
    {
        return Err(Error::new("NOT_FOUND", "插件搜索推送已关闭"));
    }
    crate::instructions::validate_invocation(&instruction, &choice.query, choice.input.as_ref())?;
    let mut result = ExecuteResult::action("launched");
    let mut selection_token = choice.token.clone();
    if choice.item.open {
        let session = crate::windows::open_instruction(
            app,
            record,
            feature,
            &instruction,
            &choice.query,
            choice.input,
            "main",
        )?;
        // Multiple-instance plugins create a new visible page. dispatch waits
        // for its initialization before delivering the selected result.
        selection_token = session.token.clone();
        result.kind = "plugin".into();
        result.plugin = Some(session);
    }
    dispatch(
        app,
        &selection_token,
        "select",
        json!({"code":feature.code,"query":choice.query,"result":choice.item}),
        &CancellationToken::new(),
        Duration::from_secs(15),
    )
    .await?;
    state.store.lock().unwrap().record_use(&choice.command)?;
    Ok(result)
}
