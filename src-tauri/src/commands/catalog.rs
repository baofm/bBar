use super::*;

pub(super) struct SearchData {
    pub commands: Vec<CommandItem>,
    pub pinned_ids: Vec<String>,
    pub recent_ids: Vec<String>,
}

pub(super) fn search_data(
    state: &AppState,
) -> Result<(SearchData, std::sync::Arc<[PluginRecord]>)> {
    let store = state.lock_store()?;
    let records = store.plugins()?;
    let mut commands = crate::host_catalog::catalog(state, &store.settings);
    for record in records
        .iter()
        .filter(|p| p.runnable() && !crate::system_plugins::trusted_record(p))
    {
        commands.extend(crate::instructions::search_catalog(record));
    }
    Ok((
        SearchData {
            commands,
            pinned_ids: crate::instructions::normalize_ids(&store.pins()?, &records),
            recent_ids: store.recent(&records)?,
        },
        records,
    ))
}

pub(crate) fn command_exists(state: &AppState, id: &str) -> Result<bool> {
    let store = state.lock_store()?;
    if crate::host_catalog::catalog(state, &store.settings)
        .iter()
        .any(|command| command.id == id)
    {
        return Ok(true);
    }
    Ok(store
        .plugins()?
        .iter()
        .filter(|record| record.runnable() && !crate::system_plugins::trusted_record(record))
        .any(|record| {
            crate::instructions::resolve(record, id).is_some_and(|(feature, instruction)| {
                crate::instructions::command_id(record, feature, &instruction) == id
            })
        }))
}

pub(super) fn hydrate_plugin_icons(state: &AppState, results: &mut [SearchResult]) -> Result<()> {
    if !results
        .iter()
        .any(|result| result.command.kind == "plugin" && result.command.icon.is_none())
    {
        return Ok(());
    }
    let records = state.lock_store()?.plugins()?;
    let mut icons = HashMap::new();
    for result in results
        .iter_mut()
        .filter(|result| result.command.kind == "plugin" && result.command.icon.is_none())
    {
        if let Some(record) = records
            .iter()
            .find(|record| crate::instructions::resolve(record, &result.command.id).is_some())
        {
            result.command.icon = icons
                .entry(&record.manifest.id)
                .or_insert_with(|| plugins::icon_data(record))
                .clone();
        }
    }
    Ok(())
}

pub(crate) fn snapshot(state: &AppState) -> Result<Snapshot> {
    let (records, settings, pinned_ids, recent_ids, has_search_providers) = {
        let store = state.lock_store()?;
        let records = store.plugins()?;
        let pinned_ids = crate::instructions::normalize_ids(&store.pins()?, &records);
        let recent_ids = store.recent(&records)?;
        let has_search_providers = !store.search_provider_ids(&records)?.is_empty();
        (
            records,
            store.settings.clone(),
            pinned_ids,
            recent_ids,
            has_search_providers,
        )
    };
    let mut commands = crate::host_catalog::catalog(state, &settings);
    for record in records
        .iter()
        .filter(|p| p.runnable() && !crate::system_plugins::trusted_record(p))
    {
        commands.extend(crate::instructions::catalog(record, false));
    }
    Ok(Snapshot {
        has_search_providers,
        platform: crate::platform::info(),
        version: env!("CARGO_PKG_VERSION"),
        settings,
        shortcut_error: state.shortcut_error.lock().unwrap().clone(),
        autostart_error: state.autostart_error.lock().unwrap().clone(),
        commands,
        plugins: records
            .iter()
            .map(|record| {
                let mut info = plugins::info(record);
                info.native_running = state.native.running(&record.manifest.id);
                info
            })
            .collect(),
        pinned_ids,
        recent_ids,
        data_dir: state.data_dir.to_string_lossy().into_owned(),
    })
}
