use crate::storage::Result;
use serde_json::Value;

#[cfg(all(windows, not(test)))]
use {
    crate::isolated_worker::{Request, TIMEOUT, Worker},
    sha2::{Digest, Sha256},
    std::{collections::VecDeque, sync::Mutex},
};

/// Only successful content digests are retained, never compiled validators.
/// Process-local storage makes host/validator upgrades invalidate every entry.
pub fn schemas(schemas: &[&Value]) -> Result<()> {
    if schemas.is_empty() {
        return Ok(());
    }
    #[cfg(all(windows, not(test)))]
    {
        static VALIDATED: Mutex<VecDeque<[u8; 32]>> = Mutex::new(VecDeque::new());
        let bytes = serde_json::to_vec(schemas).map_err(|e| e.to_string())?;
        let key: [u8; 32] = Sha256::digest(bytes).into();
        let mut cache = VALIDATED.lock().map_err(|e| e.to_string())?;
        if cache.contains(&key) {
            return Ok(());
        }
        Worker::start()?.call(
            &Request::Schemas {
                schemas: schemas.iter().map(|v| (*v).clone()).collect(),
            },
            TIMEOUT,
            || false,
        )?;
        if cache.len() == 256 {
            cache.pop_front();
        }
        cache.push_back(key);
        Ok(())
    }
    // Unit tests run as Rust's test harness, not the application's worker entry.
    // Real Windows process behavior is covered by the executable acceptance test.
    #[cfg(any(not(windows), test))]
    {
        for schema in schemas {
            jsonschema::validator_for(schema).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

pub async fn instance(
    schema: Value,
    value: Value,
    cancel: tokio_util::sync::CancellationToken,
) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        if cancel.is_cancelled() {
            return Err("Schema 校验已取消".into());
        }
        #[cfg(all(windows, not(test)))]
        {
            Worker::start()?.call(&Request::Instance { schema, value }, TIMEOUT, || {
                cancel.is_cancelled()
            })?;
            Ok(())
        }
        #[cfg(any(not(windows), test))]
        {
            jsonschema::validator_for(&schema)
                .map_err(|e| e.to_string())?
                .validate(&value)
                .map_err(|e| e.to_string())
        }
    })
    .await
    .map_err(|e| e.to_string())?
}
