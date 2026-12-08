use crate::{
    commands::AppState,
    models::{ActivePlugin, Feature},
    sdk::{Error, Result},
};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

pub fn request(
    app: &AppHandle,
    active: &ActivePlugin,
    method: &str,
    payload: Value,
) -> Result<Value> {
    if !active.permissions.iter().any(|p| p == "features:manage") {
        return Err(Error::denied());
    }
    let state = app.state::<AppState>();
    let _mutation =
        crate::runtime::lock_session_mutation(&state.plugin_mutation, &active.cancellation)?;
    let store = state.store.lock().unwrap();
    let records = store.plugins()?;
    let record = records
        .iter()
        .find(|record| record.manifest.id == active.plugin_id && record.runnable())
        .ok_or_else(Error::closed)?;
    if record.manifest.schema_version != 2 {
        return Err(Error::new("UNSUPPORTED", "动态指令需要 schema 2"));
    }
    if method == "features.list" {
        let snapshot = store.platform_snapshot(&active.plugin_id)?;
        return Ok(json!({"revision":snapshot.revision,"features":record.dynamic_features}));
    }
    let expected = payload
        .get("revision")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::invalid("缺少 revision"))?;
    let revision = match method {
        "features.upsert" => {
            let feature: Feature = serde_json::from_value(
                payload
                    .get("feature")
                    .cloned()
                    .ok_or_else(|| Error::invalid("缺少 feature"))?,
            )
            .map_err(|e| Error::invalid(e.to_string()))?;
            if !crate::plugins::identifier(&feature.code)
                || feature.title.trim().is_empty()
                || record
                    .manifest
                    .features
                    .iter()
                    .any(|item| item.code == feature.code)
            {
                return Err(Error::invalid("动态功能编码无效或与静态功能冲突"));
            }
            crate::instructions::validate(&feature, &record.manifest.permissions)
                .map_err(Error::invalid)?;
            store.platform_update(&active.plugin_id, Some(expected), |snapshot| {
                let features = snapshot.entries.entry("features".into()).or_default();
                if features.len() >= 100 && !features.contains_key(&feature.code) {
                    return Err(Error::limit("最多 100 项动态功能"));
                }
                features.insert(feature.code.clone(), json!(feature));
                Ok(())
            })?
        }
        "features.remove" => {
            let code = payload
                .get("code")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::invalid("缺少 code"))?;
            store.platform_update(&active.plugin_id, Some(expected), |snapshot| {
                snapshot
                    .entries
                    .entry("features".into())
                    .or_default()
                    .remove(code);
                Ok(())
            })?
        }
        _ => return Err(Error::new("UNSUPPORTED", "未知动态功能操作")),
    };
    drop(store);
    crate::commands::catalog_changed(app);
    Ok(json!({"revision":revision}))
}
