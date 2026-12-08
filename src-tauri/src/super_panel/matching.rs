use crate::{
    instructions::{self, Trigger},
    models::{CommandItem, PluginRecord},
};
use std::{cmp::Reverse, collections::HashMap};

fn priority(trigger: &Trigger) -> u8 {
    match trigger {
        Trigger::Text { format: None, .. } => 1,
        Trigger::Files {
            file_type,
            extensions,
            pattern,
            ..
        } if extensions.is_empty()
            && pattern.is_none()
            && file_type.as_deref().is_none_or(|kind| kind == "any") =>
        {
            1
        }
        _ => 0,
    }
}

pub fn commands(
    records: &[PluginRecord],
    usage: &HashMap<String, i64>,
    matches: impl Fn(&Trigger) -> bool,
) -> (Vec<CommandItem>, Vec<CommandItem>) {
    let mut content = vec![];
    let mut windows = vec![];
    for record in records.iter().filter(|record| record.runnable()) {
        for feature in record.features() {
            // One entry per feature per list. Prefer the most specific enabled
            // instruction, then declaration order to preserve the human label.
            for window in [false, true] {
                let mut candidates: Vec<_> = instructions::declarations(feature)
                    .into_iter()
                    .filter(|item| matches!(item.trigger, Trigger::Window { .. }) == window)
                    .filter_map(|item| {
                        let preference = instructions::preference(record, feature, &item);
                        (preference.enabled && matches(&item.trigger)).then(|| {
                            (
                                priority(&item.trigger),
                                preference.order,
                                instructions::command(record, feature, &item),
                            )
                        })
                    })
                    .collect();
                let uses = candidates.iter().fold(0i64, |total, (_, _, command)| {
                    total.saturating_add(usage.get(&command.id).copied().unwrap_or(0).max(0))
                });
                candidates.sort_by_key(|(rank, order, _)| (*rank, *order));
                if let Some((rank, order, command)) = candidates.into_iter().next() {
                    let list = if window { &mut windows } else { &mut content };
                    list.push(((rank, order, Reverse(uses)), command));
                }
            }
        }
    }
    // Stable ties preserve catalog order. Explicit ordering remains effective
    // within each match class, before the automatic usage ordering.
    type RankedCommand = ((u8, i64, Reverse<i64>), CommandItem);
    let sorted = |mut items: Vec<RankedCommand>| {
        items.sort_by_key(|(key, _)| *key);
        items.into_iter().map(|(_, command)| command).collect()
    };
    (sorted(content), sorted(windows))
}

fn timestamp(text: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let text = text.trim();
    // Recognize common contemporary seconds/milliseconds, not arbitrary numbers.
    if ![10, 13].contains(&text.len()) || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value: i64 = text.parse().ok()?;
    let millis = if text.len() == 10 {
        value.checked_mul(1000)?
    } else {
        value
    };
    (946684800000..4102444800000)
        .contains(&millis)
        .then(|| chrono::DateTime::from_timestamp_millis(millis))
        .flatten()
}

pub fn timestamp_preview(text: &str) -> Option<String> {
    timestamp(text).map(|date| {
        date.with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{instructions::TriggerMatching, models::Manifest};
    use serde_json::json;

    fn record(id: &str) -> PluginRecord {
        let mut manifest: Manifest = serde_json::from_str(include_str!(
            "../../../tests/fixtures/platform-v2-probe/bbar.json"
        ))
        .unwrap();
        manifest.id = id.into();
        manifest.features = serde_json::from_value(json!([
            {"code":"translate","title":"翻译","instructions":[
                {"id":"text","label":"翻译","trigger":{"type":"text"}},
                {"id":"alias","label":"fjyi","trigger":{"type":"text"}}
            ]},
            {"code":"json","title":"Json","instructions":[
                {"id":"generic","label":"通用","trigger":{"type":"text"}},
                {"id":"json","label":"Json","trigger":{"type":"text","format":"json"}}
            ]}
        ]))
        .unwrap();
        PluginRecord {
            manifest,
            preferences: Default::default(),
            dynamic_features: vec![],
            root: Default::default(),
            enabled: true,
            source_type: "directory".into(),
            development_path: None,
            auto_reload: false,
            issue: None,
        }
    }

    #[test]
    fn specific_first_aliases_merge_and_usage_breaks_stable_ties() {
        let records = [record("first"), record("second")];
        let usage = HashMap::from([("plugin:second:translate:alias".into(), 99)]);
        let (items, _) = commands(&records, &usage, |t| t.matches_text("{\"x\":1}"));
        assert_eq!(
            items.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            [
                "plugin:first:json:json",
                "plugin:second:json:json",
                "plugin:second:translate:text",
                "plugin:first:translate:text"
            ]
        );
        assert_eq!(items[2].title, "翻译");
        let mut disabled = record("first");
        disabled.preferences.insert(
            "plugin:first:translate:text".into(),
            instructions::Preference {
                enabled: false,
                ..Default::default()
            },
        );
        let (items, _) = commands(&[disabled], &HashMap::new(), |t| t.matches_text("hello"));
        assert_eq!(items[0].id, "plugin:first:translate:alias");
    }

    #[test]
    fn timestamp_seconds_milliseconds_and_bounds() {
        let date = timestamp("1700000000").unwrap();
        assert_eq!(date, timestamp(" 1700000000000 ").unwrap());
        assert_eq!(
            date.with_timezone(&chrono::FixedOffset::east_opt(8 * 3600).unwrap())
                .format("%Y-%m-%d %H:%M:%S")
                .to_string(),
            "2023-11-15 06:13:20"
        );
        for text in [
            "123",
            "0123456789",
            "17000000000000",
            "1700000000.5",
            "-1700000000",
            "4102444800",
            "abcdefghij",
        ] {
            assert!(timestamp_preview(text).is_none(), "{text}");
        }
    }
}
