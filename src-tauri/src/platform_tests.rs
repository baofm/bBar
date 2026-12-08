use crate::instructions::TriggerMatching;
use crate::{instructions::*, models::*, storage::Store};
use serde_json::{Value, json};

fn manifest() -> Manifest {
    serde_json::from_value(json!({"schemaVersion":2,"id":"test.platform","name":"测试工具","version":"1.0.0","engines":{"bbar":">=0.1.0-alpha.29, <1.0.0","api":"2"},"main":"index.html","permissions":["storage:plugin","files:binary","features:manage"],"features":[{"code":"format","title":"格式工具","instructions":[{"id":"open","label":"打开工具","trigger":{"type":"command"}},{"id":"json","label":"格式化 JSON","trigger":{"type":"text","format":"json","minLength":2,"maxLength":1000}},{"id":"directory","label":"处理文件夹","trigger":{"type":"files","fileType":"directory","maxLength":1}}]}]})).unwrap()
}
fn record(root: &std::path::Path) -> PluginRecord {
    PluginRecord {
        manifest: manifest(),
        preferences: Default::default(),
        dynamic_features: vec![],
        root: root.into(),
        enabled: true,
        source_type: "package".into(),
        development_path: None,
        auto_reload: false,
        issue: None,
    }
}

#[test]
fn identity_and_alias_survive_reordering_and_disabled_default_does_not_fall_through() {
    let mut record = record(std::path::Path::new("."));
    let feature = &record.manifest.features[0];
    let base = "plugin:test.platform:format".to_string();
    let open = "plugin:test.platform:format:open".to_string();
    record.preferences.insert(
        base.clone(),
        Preference {
            aliases: vec!["我的工具".into()],
            ..Default::default()
        },
    );
    assert_eq!(
        normalize_ids(&[base.clone(), open.clone()], std::slice::from_ref(&record)),
        [open.clone()]
    );
    assert_eq!(resolve(&record, &base).unwrap().1.id, "open");
    assert_eq!(
        preference(&record, feature, &default_instruction(feature).unwrap()).aliases,
        ["我的工具"]
    );
    record.manifest.features[0].instructions.reverse();
    assert_eq!(resolve(&record, &base).unwrap().1.id, "open");
    record.preferences.insert(
        open.clone(),
        Preference {
            enabled: false,
            ..Default::default()
        },
    );
    assert!(resolve(&record, &open).is_none());
    assert!(resolve(&record, &base).is_none());
    assert!(catalog(&record, true).is_empty());
}

#[test]
fn recent_history_excludes_all_match_types_and_preserves_commands_and_pins() {
    let directory = tempfile::tempdir().unwrap();
    let mut plugin = record(directory.path());
    let feature = &mut plugin.manifest.features[0];
    feature.instructions.extend([
        Instruction {
            id: "regex".into(),
            label: "正则".into(),
            trigger: Trigger::Regex {
                pattern: ".+".into(),
                min_length: None,
                max_length: None,
            },
        },
        Instruction {
            id: "image".into(),
            label: "图片".into(),
            trigger: Trigger::Image,
        },
        Instruction {
            id: "window".into(),
            label: "窗口".into(),
            trigger: Trigger::Window {
                apps: vec![],
                classes: vec![],
                title_pattern: None,
            },
        },
    ]);
    let path = directory.path().join("history.db");
    let store = Store::open(&path).unwrap();
    let base = "plugin:test.platform:format";
    store.record_use("app:editor").unwrap();
    store.record_use("builtin:settings").unwrap();
    store.record_use(base).unwrap();
    store.record_use(&format!("{base}:open")).unwrap();
    for item in &feature.instructions {
        store.record_use(&format!("{base}:{}", item.id)).unwrap();
    }
    store.set_pinned(&format!("{base}:json"), true).unwrap();
    drop(store);

    let store = Store::open(&path).unwrap();
    let mut recent = store.recent(std::slice::from_ref(&plugin)).unwrap();
    recent.sort();
    assert_eq!(
        recent,
        [
            "app:editor",
            "builtin:settings",
            "plugin:test.platform:format:open"
        ]
    );
    assert_eq!(store.pins().unwrap(), [format!("{base}:json")]);

    // A plugin update can change the trigger while keeping its instruction ID.
    plugin.manifest.features[0].instructions[0].trigger = Trigger::Image;
    assert!(
        !store
            .recent(&[plugin])
            .unwrap()
            .iter()
            .any(|id| id.starts_with("plugin:"))
    );
}

#[test]
fn removing_default_instruction_clears_legacy_ids_and_preserves_siblings() {
    let directory = tempfile::tempdir().unwrap();
    let plugin = record(directory.path());
    std::fs::write(directory.path().join("index.html"), "").unwrap();
    let mut store = Store::open(std::path::Path::new(":memory:")).unwrap();
    store.put_plugin(&plugin).unwrap();
    let base = "plugin:test.platform:format";
    let open = format!("{base}:open");
    let sibling = format!("{base}:json");
    for id in [base, &open, &sibling] {
        store.record_use(id).unwrap();
        store.set_pinned(id, true).unwrap();
    }
    store.set_pinned(&sibling, false).unwrap();
    assert!(store.pins().unwrap().iter().any(|id| id == base));
    store.set_pinned(&open, false).unwrap();
    assert!(store.pins().unwrap().is_empty());
    store.remove_recent(&open).unwrap();
    assert!(store.recent(&[plugin]).unwrap().is_empty());
    assert!(store.usage_counts().unwrap().contains_key(&sibling));
}

#[test]
fn matching_history_does_not_consume_the_twenty_four_recent_command_slots() {
    let directory = tempfile::tempdir().unwrap();
    let mut plugin = record(directory.path());
    let feature = &mut plugin.manifest.features[0];
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    for index in 0..30 {
        let mut item = feature.instructions[1].clone();
        item.id = format!("match-{index}");
        feature.instructions.push(item);
        store
            .db
            .execute(
                "INSERT INTO history VALUES(?1,1,?2)",
                rusqlite::params![
                    format!("plugin:test.platform:format:match-{index}"),
                    100 + index
                ],
            )
            .unwrap();
        store
            .db
            .execute(
                "INSERT INTO history VALUES(?1,1,?2)",
                rusqlite::params![format!("app:{index}"), index],
            )
            .unwrap();
    }
    let expected: Vec<_> = (6..30).rev().map(|index| format!("app:{index}")).collect();
    assert_eq!(
        store.recent(std::slice::from_ref(&plugin)).unwrap(),
        expected
    );
    store
        .record_use("plugin:test.platform:format:open")
        .unwrap();
    plugin.enabled = false;
    assert_eq!(store.recent(&[plugin]).unwrap(), expected);
}

#[test]
fn recent_history_supports_legacy_and_dynamic_commands() {
    let directory = tempfile::tempdir().unwrap();
    let mut legacy = record(directory.path());
    legacy.manifest.schema_version = 1;
    legacy.manifest.id = "test.legacy".into();
    legacy.manifest.features[0].instructions.clear();
    legacy.manifest.features[0].commands = vec!["legacy".into()];
    legacy.manifest.features[0].matches = vec![MatchRule::Image];
    let mut dynamic = record(directory.path());
    let mut feature = dynamic.manifest.features[0].clone();
    feature.code = "dynamic".into();
    dynamic.dynamic_features.push(feature);
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    for plugin in [&legacy, &dynamic] {
        for feature in plugin.features() {
            for item in declarations(feature) {
                store
                    .record_use(&command_id(plugin, feature, &item))
                    .unwrap();
            }
        }
    }
    let mut recent = store.recent(&[legacy, dynamic]).unwrap();
    recent.sort();
    assert_eq!(
        recent,
        [
            "plugin:test.legacy:format",
            "plugin:test.platform:dynamic:open",
            "plugin:test.platform:format:open"
        ]
    );
}

#[test]
fn unicode_text_and_typed_inputs_obey_exact_constraints() {
    let trigger = Trigger::Text {
        format: None,
        min_length: Some(2),
        max_length: Some(3),
        exclude: Some("秘密".into()),
    };
    assert!(trigger.matches_text("中😀"));
    assert!(!trigger.matches_text("中"));
    assert!(!trigger.matches_text("秘密"));
    assert!(trigger.matches_text("  "));
    let directory = tempfile::tempdir().unwrap();
    let input = crate::plugin_input::Selection::from_paths(vec![directory.path().into()]).unwrap();
    let record = record(directory.path());
    let item = record.manifest.features[0].instructions.last().unwrap();
    assert!(validate_invocation(item, "", Some(&input)).is_ok());
    assert!(validate_invocation(item, "", None).is_err());
    let json = record.manifest.features[0].instructions.get(1).unwrap();
    assert!(validate_invocation(json, "{\"a\":1}", None).is_ok());
    assert!(validate_invocation(json, " ", None).is_err());
    let mut manifest = manifest();
    manifest.features[0].instructions[1].trigger = Trigger::Regex {
        pattern: "[".into(),
        min_length: None,
        max_length: None,
    };
    assert!(crate::plugins::validate_manifest(&manifest).is_err());
}

#[test]
fn platform_transactions_backup_preferences_and_rollback_are_atomic() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("index.html"), "<!doctype html>").unwrap();
    let mut store = Store::open(&directory.path().join("test.db")).unwrap();
    let mut plugin = record(directory.path());
    store.put_plugin(&plugin).unwrap();
    let id = &plugin.manifest.id;
    let command = "plugin:test.platform:format:json";
    store
        .set_instruction_preferences(
            id,
            command,
            &Preference {
                enabled: false,
                aliases: vec!["私有别名".into()],
                ..Default::default()
            },
        )
        .unwrap();
    let first=store.platform_update(id,Some(""),|snapshot|{snapshot.entries.entry("documents".into()).or_default().insert("你好".into(),json!({"text":"内容","number":42}));snapshot.entries.entry("attachments".into()).or_default().insert(crate::documents::attachment_key("你好","附件.bin"),json!({"documentId":"你好","name":"附件.bin","mime":"application/octet-stream","data":"AAEC/w==","size":4}));Ok(())}).unwrap();
    assert_eq!(
        store
            .platform_update(id, Some(""), |_| Ok(()))
            .unwrap_err()
            .code,
        "STATE_CONFLICT"
    );
    let failed = store.platform_update(id, Some(&first), |snapshot| {
        snapshot
            .entries
            .entry("documents".into())
            .or_default()
            .insert("bad".into(), Value::Null);
        Err(crate::sdk::Error::invalid("failed"))
    });
    assert!(failed.is_err());
    assert!(!store.platform_snapshot(id).unwrap().entries["documents"].contains_key("bad"));
    let backup = store.backup(None).unwrap();
    assert_eq!(backup.format_version, 5);
    let parsed = crate::backup::parse(&serde_json::to_vec(&backup).unwrap()).unwrap();
    assert!(!parsed.plugin_data[0].preferences[command].enabled);
    assert_eq!(
        parsed.plugin_data[0].platform.entries["documents"]["你好"]["number"],
        42
    );
    let old = plugin.clone();
    let next = directory.path().join("next");
    std::fs::create_dir(&next).unwrap();
    std::fs::write(next.join("index.html"), "").unwrap();
    plugin.root = next;
    plugin.manifest.version = "2.0.0".into();
    store
        .switch_plugin_version(&plugin, Some(&old), "update", None, false)
        .unwrap();
    store
        .platform_update(id, None, |snapshot| {
            snapshot.entries.get_mut("documents").unwrap().clear();
            snapshot.entries.get_mut("attachments").unwrap().clear();
            Ok(())
        })
        .unwrap();
    let history = store.plugin_history(id).unwrap().remove(0);
    store
        .switch_plugin_version(
            &history.record,
            Some(&plugin),
            "rollback",
            Some(&history.id),
            true,
        )
        .unwrap();
    assert_eq!(
        store.platform_snapshot(id).unwrap().entries["documents"]["你好"]["number"],
        42
    );
}

#[test]
fn directory_capabilities_are_revocable_and_cannot_escape_the_grant() {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("safe.txt"), "safe").unwrap();
    let grants = crate::plugin_input::Grants::default();
    let info = grants.open_path(root.path().into()).unwrap();
    assert!(grants.directory(&info.id, "safe.txt", true).is_ok());
    for path in [
        "../escape.txt",
        "C:/Windows/win.ini",
        "safe.txt:secret",
        "sub/../../escape",
    ] {
        assert!(grants.directory(&info.id, path, false).is_err(), "{path}");
    }
    assert!(grants.read(&info.id, 0, 1).is_err());
    let child = grants
        .open_path(grants.directory(&info.id, "safe.txt", true).unwrap())
        .unwrap();
    assert_eq!(grants.read(&child.id, 0, 4).unwrap(), b"safe");
    grants.clear();
    assert!(grants.directory(&info.id, "", true).is_err());
    assert!(grants.read(&child.id, 0, 4).is_err());
}
