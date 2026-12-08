use crate::sdk::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

pub const FEATURES: &[&str] = &[
    "request-cancel",
    "events",
    "tasks",
    "task-cancel",
    #[cfg(windows)]
    "dialog-owner",
];

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub state: &'static str,
    pub protocol_version: Option<u32>,
    pub features: Option<Vec<String>>,
}

impl Capabilities {
    pub fn unverified(version: Option<u32>) -> Self {
        Self {
            state: if version.is_some() {
                "unverified"
            } else {
                "legacy"
            },
            protocol_version: version,
            features: None,
        }
    }
    pub fn supports(&self, feature: &str) -> bool {
        self.features
            .as_ref()
            .is_some_and(|features| features.iter().any(|item| item == feature))
    }
    pub fn negotiated(value: Value) -> Result<Self> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Hello {
            protocol_version: u32,
            features: Vec<String>,
        }
        let hello: Hello = serde_json::from_value(value)
            .map_err(|error| Error::new("NATIVE_ERROR", format!("原生协议握手无效：{error}")))?;
        if hello.protocol_version != 1 {
            return Err(Error::new("UNSUPPORTED", "原生程序返回了不支持的协议版本"));
        }
        let set: HashSet<_> = hello.features.iter().map(String::as_str).collect();
        if set.len() != hello.features.len()
            || (set.contains("tasks") && (!set.contains("events") || !set.contains("task-cancel")))
        {
            return Err(Error::new(
                "NATIVE_ERROR",
                "原生能力声明矛盾：任务需要 events 和 task-cancel",
            ));
        }
        Ok(Self {
            state: "ready",
            protocol_version: Some(1),
            features: Some(
                hello
                    .features
                    .into_iter()
                    .filter(|feature| FEATURES.contains(&feature.as_str()))
                    .collect(),
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn legacy_unverified_and_negotiated_capabilities_have_distinct_meaning() {
        assert!(Capabilities::unverified(None).features.is_none());
        assert_eq!(Capabilities::unverified(Some(1)).state, "unverified");
        let value = Capabilities::negotiated(
            json!({"protocolVersion":1,"features":["events","unknown-future-feature"]}),
        )
        .unwrap();
        assert!(value.supports("events"));
        assert!(!value.supports("unknown-future-feature"));
        assert!(!value.supports("tasks"));
        assert!(
            Capabilities::negotiated(json!({"protocolVersion":1,"features":["tasks","events"]}))
                .is_err()
        );
        assert!(Capabilities::negotiated(json!({"protocolVersion":2,"features":[]})).is_err());
    }
}
