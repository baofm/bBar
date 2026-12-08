use crate::{
    commands::AppState,
    instructions,
    models::*,
    storage::{Result, Store},
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State, Webview};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Settings {
    pub browser_process_mode: crate::browser_profiles::Mode,
    pub node_path: Option<String>,
    pub auto_detach: bool,
    pub terminate_on_exit: bool,
    pub run_at_startup: bool,
    pub allow_search_push: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub search_push: bool,
    pub startup: bool,
}

pub fn capabilities(record: &PluginRecord) -> Capabilities {
    Capabilities {
        search_push: record.manifest.schema_version >= 2 && record.features().any(|f| f.search),
        startup: startup_instruction(record).is_some(),
    }
}

fn startup_instruction(record: &PluginRecord) -> Option<(&Feature, instructions::Instruction)> {
    record.features().find_map(|feature| {
        instructions::declarations(feature)
            .into_iter()
            .find(|item| {
                matches!(item.trigger, instructions::Trigger::Command)
                    && instructions::preference(record, feature, item).enabled
            })
            .map(|item| (feature, item))
    })
}

impl Store {
    pub fn search_provider_ids(
        &self,
        records: &[PluginRecord],
    ) -> Result<std::collections::HashSet<String>> {
        let candidates: std::collections::HashSet<_> = records
            .iter()
            .filter(|record| {
                record.runnable()
                    && record.manifest.schema_version == 2
                    && record.features().any(|feature| feature.search)
            })
            .map(|record| record.manifest.id.as_str())
            .collect();
        if candidates.is_empty() {
            return Ok(Default::default());
        }
        let mut statement = self
            .db
            .prepare("SELECT plugin_id,value FROM plugin_runtime_settings")
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        let mut enabled = std::collections::HashSet::new();
        for row in rows {
            let (id, raw) = row.map_err(|e| e.to_string())?;
            if candidates.contains(id.as_str())
                && serde_json::from_str::<Settings>(&raw)
                    .map_err(|e| e.to_string())?
                    .allow_search_push
            {
                enabled.insert(id);
            }
        }
        Ok(enabled)
    }

    pub fn plugin_runtime_settings(&self, id: &str) -> Result<Settings> {
        if crate::system_plugins::reserved(id) {
            return Ok(Settings::default());
        }
        self.db
            .query_row(
                "SELECT value FROM plugin_runtime_settings WHERE plugin_id=?1",
                [id],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .map(|raw| serde_json::from_str(&raw).map_err(|e| e.to_string()))
            .transpose()
            .map(Option::unwrap_or_default)
    }

    pub fn set_plugin_runtime_settings(&self, id: &str, settings: &Settings) -> Result<()> {
        self.db.execute(
            "INSERT INTO plugin_runtime_settings(plugin_id,value) VALUES(?1,?2) ON CONFLICT(plugin_id) DO UPDATE SET value=excluded.value",
            rusqlite::params![id, serde_json::to_string(settings).map_err(|e| e.to_string())?],
        ).map_err(|e| e.to_string())?;
        Ok(())
    }
}

#[tauri::command]
pub async fn set_plugin_runtime_settings(
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
    id: String,
    settings: Settings,
) -> Result<Settings> {
    crate::commands::host(&webview)?;
    crate::system_plugins::mutable(&id)?;
    #[cfg(all(debug_assertions, feature = "acceptance-tests"))]
    crate::acceptance::observe_concurrency("settings-entered")?;
    let _mutation = state.plugin_mutation.lock().unwrap();
    {
        let store = state.store.lock().unwrap();
        let records = store.plugins()?;
        let record = records
            .iter()
            .find(|p| p.manifest.id == id)
            .ok_or("插件不存在")?;
        let supported = capabilities(record);
        let previous = store.plugin_runtime_settings(&id)?;
        if settings.browser_process_mode == crate::browser_profiles::Mode::Shared
            && previous.browser_process_mode != settings.browser_process_mode
        {
            app.state::<crate::browser_profiles::Profiles>()
                .capability
                .lock()
                .unwrap()
                .clone()?;
        }
        // Node paths are validated and saved by the dedicated runtime command.
        let settings = Settings {
            node_path: previous.node_path.clone(),
            ..settings
        };
        if settings.allow_search_push && !supported.search_push && !previous.allow_search_push {
            return Err("此插件未声明动态搜索能力".into());
        }
        if settings.run_at_startup && !supported.startup && !previous.run_at_startup {
            return Err("此插件没有可无输入启动的已启用指令".into());
        }
        store.set_plugin_runtime_settings(&id, &settings)?;
    }
    state.dynamic_search.invalidate();
    crate::commands::catalog_changed(&app);
    state.store.lock().unwrap().plugin_runtime_settings(&id)
}

pub fn start(app: AppHandle) {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let records = match state.store.lock().unwrap().plugins() {
            Ok(records) => records,
            Err(error) => {
                crate::host_error!("读取插件启动设置失败：{error}");
                return;
            }
        };
        for record in records.iter() {
            let _mutation = state.plugin_mutation.lock().unwrap();
            let result = (|| {
                // Re-read after acquiring the mutation lock: a plugin may have been disabled or removed.
                let store = state.store.lock().unwrap();
                if !store
                    .plugin_runtime_settings(&record.manifest.id)?
                    .run_at_startup
                {
                    return Ok(());
                }
                let records = store.plugins()?;
                let Some(record) = records
                    .iter()
                    .find(|p| p.manifest.id == record.manifest.id && p.runnable())
                else {
                    return Ok(());
                };
                let Some((feature, instruction)) = startup_instruction(record) else {
                    return Ok(());
                };
                drop(store);
                if state
                    .active
                    .lock()
                    .unwrap()
                    .values()
                    .any(|active| active.plugin_id == record.manifest.id)
                {
                    return Ok(());
                }
                crate::windows::start_plugin(&app, record, feature, &instruction)?;
                Ok::<_, String>(())
            })();
            if let Err(error) = result {
                let _ = state.store.lock().unwrap().append_plugin_log(
                    &record.manifest.id,
                    "error",
                    "startup",
                    &error,
                );
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_providers_require_capability_permission_and_runnable_state() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.html"), "ready").unwrap();
        let store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let manifest: Manifest = serde_json::from_str(include_str!(
            "../../tests/fixtures/platform-v2-probe/bbar.json"
        ))
        .unwrap();
        let mut record = PluginRecord {
            manifest,
            root: dir.path().into(),
            enabled: true,
            preferences: Default::default(),
            dynamic_features: vec![],
            source_type: "directory".into(),
            development_path: None,
            auto_reload: false,
            issue: None,
        };
        // This fixture has multiple features; only one needs to declare search.
        record.manifest.features[0].search = true;
        store
            .db
            .execute(
                "INSERT INTO plugins VALUES(?1,?2,?3,1,'directory')",
                rusqlite::params![
                    record.manifest.id,
                    serde_json::to_string(&record.manifest).unwrap(),
                    dir.path().to_str().unwrap()
                ],
            )
            .unwrap();
        assert!(
            store
                .search_provider_ids(&[record.clone()])
                .unwrap()
                .is_empty()
        );
        store
            .set_plugin_runtime_settings(
                &record.manifest.id,
                &Settings {
                    allow_search_push: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            store
                .search_provider_ids(&[record.clone()])
                .unwrap()
                .contains(&record.manifest.id)
        );
        record.enabled = false;
        assert!(
            store
                .search_provider_ids(&[record.clone()])
                .unwrap()
                .is_empty()
        );
        record.enabled = true;
        for feature in &mut record.manifest.features {
            feature.search = false;
        }
        // An unrelated invalid runtime-settings row cannot break a search with no providers.
        store
            .db
            .execute("UPDATE plugin_runtime_settings SET value='invalid'", [])
            .unwrap();
        assert!(store.search_provider_ids(&[record]).unwrap().is_empty());
    }

    fn record() -> PluginRecord {
        PluginRecord {
            manifest: serde_json::from_str(include_str!(
                "../../tests/fixtures/platform-v2-probe/bbar.json"
            ))
            .unwrap(),
            preferences: Default::default(),
            dynamic_features: vec![],
            root: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../tests/fixtures/platform-v2-probe"),
            enabled: true,
            source_type: "package".into(),
            development_path: None,
            auto_reload: false,
            issue: None,
        }
    }

    #[test]
    fn runtime_settings_survive_reload_restart_and_are_removed_on_uninstall() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("runtime.db");
        let mut store = Store::open(&path).unwrap();
        let mut plugin = record();
        let id = plugin.manifest.id.clone();
        store.put_plugin(&plugin).unwrap();
        assert_eq!(
            store.plugin_runtime_settings(&id).unwrap(),
            Settings::default()
        );
        let settings = Settings {
            node_path: None,
            browser_process_mode: crate::browser_profiles::Mode::Shared,
            auto_detach: true,
            terminate_on_exit: true,
            run_at_startup: true,
            allow_search_push: true,
        };
        store.set_plugin_runtime_settings(&id, &settings).unwrap();
        plugin.manifest.version = "1.0.1".into();
        store.put_plugin(&plugin).unwrap();
        drop(store);
        let mut store = Store::open(&path).unwrap();
        assert_eq!(store.plugin_runtime_settings(&id).unwrap(), settings);
        assert!(
            store
                .set_plugin_runtime_settings("missing", &settings)
                .is_err()
        );
        store.remove_plugin(&id, false).unwrap();
        store.put_plugin(&plugin).unwrap();
        assert_eq!(
            store.plugin_runtime_settings(&id).unwrap(),
            Settings::default()
        );
    }

    #[test]
    fn runtime_backup_restore_and_undo_preserve_preferences_and_accept_old_backups() {
        let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
        let plugin = record();
        let id = &plugin.manifest.id;
        store.put_plugin(&plugin).unwrap();
        let settings = Settings {
            auto_detach: true,
            allow_search_push: true,
            ..Settings::default()
        };
        store.set_plugin_runtime_settings(id, &settings).unwrap();
        let backup = store.backup(None).unwrap();
        assert_eq!(backup.format_version, 5);
        let backup = crate::backup::parse(&serde_json::to_vec(&backup).unwrap()).unwrap();
        store
            .set_plugin_runtime_settings(id, &Settings::default())
            .unwrap();
        let selection = crate::backup::Selection {
            settings: false,
            pins: false,
            plugin_ids: vec![id.clone()],
        };
        let point = store.restore_backup(&backup, &selection, None).unwrap();
        assert_eq!(store.plugin_runtime_settings(id).unwrap(), settings);
        let undo = store.restore_point(&point).unwrap();
        store
            .restore_backup(&undo, &selection, Some(&point))
            .unwrap();
        assert_eq!(
            store.plugin_runtime_settings(id).unwrap(),
            Settings::default()
        );
        let mut old = backup;
        old.format_version = 3;
        old.plugin_data[0].runtime_settings = None;
        store.set_plugin_runtime_settings(id, &settings).unwrap();
        store.restore_backup(&old, &selection, None).unwrap();
        assert_eq!(store.plugin_runtime_settings(id).unwrap(), settings);
    }

    #[test]
    fn runtime_capabilities_require_search_and_no_input_command() {
        let mut plugin = record();
        assert!(capabilities(&plugin).search_push);
        assert!(capabilities(&plugin).startup);
        plugin.manifest.features.retain(|f| f.code == "search");
        assert!(!capabilities(&plugin).startup);
        plugin.manifest.features[0].search = false;
        assert!(!capabilities(&plugin).search_push);
        let mut feature = plugin.manifest.features[0].clone();
        feature.code = "dynamic".into();
        feature.search = true;
        plugin.dynamic_features.push(feature);
        assert!(capabilities(&plugin).search_push);
        plugin.manifest.schema_version = 1;
        assert!(!capabilities(&plugin).search_push);
        let mut plugin = record();
        for feature in &plugin.manifest.features {
            for item in instructions::declarations(feature) {
                plugin.preferences.insert(
                    instructions::command_id(&plugin, feature, &item),
                    instructions::Preference {
                        enabled: false,
                        ..Default::default()
                    },
                );
            }
        }
        assert!(!capabilities(&plugin).startup);
    }
}
