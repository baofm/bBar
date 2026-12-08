use super::*;

#[tauri::command]
pub(crate) async fn search_commands(
    webview: Webview,
    query: String,
    scope: Option<String>,
    context_path: Option<String>,
    context_text: Option<String>,
    input_id: Option<String>,
) -> Result<Vec<SearchResult>> {
    host(&webview)?;
    let app = webview.app_handle().clone();
    tauri::async_runtime::spawn_blocking(move || {
        run(
            &app.state::<AppState>(),
            query,
            scope,
            context_path,
            context_text,
            input_id,
        )
    })
    .await
    .map_err(|error| error.to_string())?
}

fn run(
    state: &AppState,
    query: String,
    scope: Option<String>,
    context_path: Option<String>,
    context_text: Option<String>,
    input_id: Option<String>,
) -> Result<Vec<SearchResult>> {
    if query.len() > 1024 * 1024
        || context_path
            .as_ref()
            .is_some_and(|path| path.len() > 1024 * 1024)
        || context_text
            .as_ref()
            .is_some_and(|text| text.len() > 1024 * 1024)
    {
        return Err("输入内容超过 1 MB，请在插件中打开".into());
    }
    let (mut snapshot, records) = catalog::search_data(state)?;
    if scope.as_deref() == Some("apps") {
        snapshot.commands.retain(|command| command.kind == "app");
        let prepared = state
            .search_index
            .lock()
            .unwrap()
            .prepare(&snapshot.commands);
        return Ok(search::search_prepared(
            &query,
            &snapshot.commands,
            &prepared,
            &[],
            &snapshot.pinned_ids,
            &snapshot.recent_ids,
        )
        .into_iter()
        .filter(|result| result.command.kind == "app")
        .collect());
    }
    if scope.as_deref().is_some_and(|scope| scope != "all") {
        return Err("不支持的搜索范围".into());
    }
    let mut results = if let Some(id) = input_id {
        let input = selected_input(state, &id)?;
        search::input_actions(&input, &query, &records)
    } else {
        (|| -> Result<Vec<SearchResult>> {
            if let Some(text) = context_text {
                return Ok(search::text_actions(&text, &query, &records));
            }
            let source = context_path.as_deref().unwrap_or(&query);
            if let Some(target) = paths::resolve(source) {
                let filter = if context_path.is_some() { &query } else { "" };
                return Ok(search::path_actions(
                    &target.path.to_string_lossy(),
                    target.is_file,
                    filter,
                    &records,
                ));
            }
            if context_path.is_some() {
                return Err("文件或文件夹不存在或无法访问".into());
            }
            let prepared = state
                .search_index
                .lock()
                .unwrap()
                .prepare(&snapshot.commands);
            let mut results = search::search_prepared(
                &query,
                &snapshot.commands,
                &prepared,
                &records,
                &snapshot.pinned_ids,
                &snapshot.recent_ids,
            );
            results.extend(crate::instructions::window_actions(&query, &records));
            Ok(results)
        })()?
    };
    if results.iter().any(search::is_plugin_action) {
        let usage_counts = state.lock_store()?.usage_counts()?;
        search::sort_actions_by_usage(&mut results, &usage_counts);
    }
    catalog::hydrate_plugin_icons(state, &mut results)?;
    Ok(results)
}
