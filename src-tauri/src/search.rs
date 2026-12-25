use crate::instructions::TriggerMatching;
use crate::models::*;
use regex::Regex;
use std::{cmp::Reverse, collections::HashMap, sync::LazyLock};
use tauri::Url;

fn normalise(value: &str) -> String {
    value
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect()
}

mod prepared;
use prepared::match_normalized;
pub use prepared::{PreparedCommand, SearchIndex};

pub fn score(query: &str, value: &str) -> Option<u8> {
    match_normalized(&normalise(query), value).map(|found| found.rank)
}

#[derive(Eq, Ord, PartialEq, PartialOrd)]
struct SearchOrder {
    match_order: u8,
    pinned: usize,
    recent: usize,
    abbreviation_length: usize,
    title_length: usize,
    catalog_index: usize,
}

pub fn calculator(query: &str) -> Option<String> {
    let expression = query.trim().trim_start_matches('=');
    if expression.len() > 2000
        || !expression.chars().any(|c| c.is_ascii_digit())
        || !expression.contains(['+', '-', '*', '/', '%', '^', '(', ')'])
    {
        return None;
    }
    let result = meval::eval_str(expression).ok()?;
    result.is_finite().then(|| result.to_string())
}

fn command_source(command: &CommandItem) -> String {
    if command.kind == "plugin" {
        return command.subtitle.clone();
    }
    if command.id.starts_with("app:custom-") {
        "自定义启动"
    } else if command.kind == "app" {
        "本地应用"
    } else if command.id.starts_with("system:settings:") {
        "系统设置"
    } else if command.id.starts_with("builtin:") && !crate::host_tools::is_tool(&command.id) {
        "管理中心"
    } else {
        "内置功能"
    }
    .into()
}

#[cfg(test)]
pub fn search(
    query: &str,
    commands: &[CommandItem],
    records: &[PluginRecord],
    pinned: &[String],
    recent: &[String],
) -> Vec<SearchResult> {
    let prepared = SearchIndex::default().prepare(commands);
    search_prepared(query, commands, &prepared, records, pinned, recent)
}

pub fn search_prepared(
    query: &str,
    commands: &[CommandItem],
    prepared: &[std::sync::Arc<PreparedCommand>],
    records: &[PluginRecord],
    pinned: &[String],
    recent: &[String],
) -> Vec<SearchResult> {
    // Reversing preserves the first occurrence if persisted IDs contain duplicates.
    let pinned: HashMap<&str, usize> = pinned
        .iter()
        .enumerate()
        .rev()
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    let recent: HashMap<&str, usize> = recent
        .iter()
        .enumerate()
        .rev()
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    let raw_query = query;
    let query = query.trim();
    let normalized = normalise(query);
    let mut found: Vec<(SearchOrder, SearchResult)> = commands
        .iter()
        .enumerate()
        .filter_map(|(catalog_index, command)| {
            let prepared = &prepared[catalog_index];
            let title_match = prepared.text.find(&normalized);
            let alias_rank = prepared
                .aliases
                .iter()
                .filter_map(|word| word.find(&normalized).map(|found| found.rank))
                .min();
            let rank = title_match
                .as_ref()
                .map(|found| found.rank)
                .into_iter()
                .chain(alias_rank)
                .min()?;
            // At equal strength, a visible title match precedes a hidden keyword match.
            let match_order =
                rank * 2 + u8::from(title_match.as_ref().is_none_or(|found| found.rank > rank));
            let abbreviation_length = title_match
                .as_ref()
                .filter(|found| found.rank == rank)
                .map_or(0, |found| found.abbreviation_length);
            let matched_ranges = title_match.map(|found| found.ranges).unwrap_or_default();
            Some((
                SearchOrder {
                    match_order,
                    pinned: pinned
                        .get(command.id.as_str())
                        .copied()
                        .unwrap_or(usize::MAX),
                    recent: recent
                        .get(command.id.as_str())
                        .copied()
                        .unwrap_or(usize::MAX),
                    abbreviation_length,
                    title_length: prepared.text.title_length,
                    catalog_index,
                },
                SearchResult {
                    source: command_source(command),
                    command: command.clone(),
                    group: "direct".into(),
                    value: None,
                    matched_ranges,
                },
            ))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    let mut results: Vec<SearchResult> = found.into_iter().map(|r| r.1).collect();
    if let Some(value) = calculator(query) {
        results.insert(
            0,
            SearchResult {
                source: "计算器".into(),
                command: CommandItem {
                    id: "builtin:calculator".into(),
                    title: value.clone(),
                    subtitle: format!("{query} · 回车复制结果"),
                    kind: "calculator".into(),
                    icon: None,
                    keywords: vec![],
                },
                group: "direct".into(),
                value: Some(value),
                matched_ranges: Vec::new(),
            },
        );
    }
    for action in content_actions(raw_query, records) {
        if !results
            .iter()
            .any(|result| result.command.id == action.command.id)
        {
            results.push(action);
        }
    }
    results
}

pub fn is_plugin_action(result: &SearchResult) -> bool {
    result.group == "action" && result.command.kind == "plugin"
}

pub fn sort_actions_by_usage(results: &mut [SearchResult], usage_counts: &HashMap<String, i64>) {
    // Keep direct results and built-in actions first. Stable sorting preserves
    // plugin installation and instruction order when usage counts are equal.
    results.sort_by_key(|result| {
        let plugin_action = is_plugin_action(result);
        let uses = if plugin_action {
            usage_counts.get(&result.command.id).copied().unwrap_or(0)
        } else {
            0
        };
        (plugin_action, Reverse(uses))
    });
}

pub fn web_url(text: &str) -> Option<Url> {
    static BARE_ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?ix-u)\A
            (?:
                (?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+[a-z](?:[a-z0-9-]*[a-z0-9])?
              | (?:[0-9]{1,3}\.){3}[0-9]{1,3}
            )
            (?::[0-9]+)?\z",
        )
        .unwrap()
    });
    let text = text.trim();
    if text.contains(|c: char| c.is_whitespace() || c.is_control() || c == '\\') {
        return None;
    }
    let url = if let Some((scheme, rest)) = text.split_once("://") {
        if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
            || rest.starts_with('/')
        {
            return None;
        }
        Url::parse(text).ok()?
    } else {
        if !BARE_ADDRESS.is_match(text) {
            return None;
        }
        Url::parse(&format!("http://{text}")).ok()?
    };
    (url.has_host() && url.username().is_empty() && url.password().is_none()).then_some(url)
}

fn content_actions(query: &str, records: &[PluginRecord]) -> Vec<SearchResult> {
    let input = crate::instructions::TextInput::new(query);
    let mut results = Vec::new();
    if !query.is_empty() && query.len() <= 1024 * 1024 {
        if web_url(query).is_some() {
            results.push(SearchResult {
                source: "内置功能".into(),
                command: CommandItem {
                    id: "builtin:open-url".into(),
                    title: "打开网页".into(),
                    subtitle: query.trim().into(),
                    kind: "builtin".into(),
                    icon: None,
                    keywords: vec!["打开网址".into(), "浏览器".into(), "url".into()],
                },
                group: "action".into(),
                value: None,
                matched_ranges: Vec::new(),
            });
        }
        for record in records.iter().filter(|p| p.runnable()) {
            for feature in record.features() {
                for item in crate::instructions::declarations(feature) {
                    if item.trigger.matches_text_input(&input)
                        && crate::instructions::preference(record, feature, &item).enabled
                    {
                        results.push(SearchResult {
                            source: record.manifest.name.clone(),
                            command: crate::instructions::command(record, feature, &item),
                            group: "action".into(),
                            value: None,
                            matched_ranges: Vec::new(),
                        });
                    }
                }
            }
        }
    }
    results
}

pub fn input_actions(
    input: &crate::plugin_input::Selection,
    filter: &str,
    records: &[PluginRecord],
) -> Vec<SearchResult> {
    let mut results = Vec::new();
    if input.can_preview_image() {
        for (id, title, subtitle, keywords) in [
            (
                "save-image",
                "保存为图片文件",
                "将剪贴板图片保存为 PNG",
                vec!["保存图片", "另存为", "save", "png"],
            ),
            (
                "preview-image",
                "悬浮预览",
                "置顶显示图片，可拖动、旋转和复制",
                vec!["图片预览", "悬浮", "preview", "pin"],
            ),
        ] {
            if id == "save-image" && input.image.is_none() {
                continue;
            }
            results.push(SearchResult {
                source: "内置功能".into(),
                command: CommandItem {
                    id: format!("builtin:{id}"),
                    title: title.into(),
                    subtitle: subtitle.into(),
                    kind: "builtin".into(),
                    icon: None,
                    keywords: keywords.into_iter().map(String::from).collect(),
                },
                group: "direct".into(),
                value: None,
                matched_ranges: Vec::new(),
            });
        }
    }
    let files = input
        .files
        .iter()
        .map(|file| file.info.clone())
        .collect::<Vec<_>>();
    for record in records.iter().filter(|record| record.runnable()) {
        for feature in record.features() {
            for item in crate::instructions::declarations(feature) {
                if item.trigger.matches_files(&files, input.image.is_some())
                    && crate::instructions::preference(record, feature, &item).enabled
                {
                    results.push(SearchResult {
                        source: record.manifest.name.clone(),
                        command: crate::instructions::command(record, feature, &item),
                        group: "action".into(),
                        value: None,
                        matched_ranges: vec![],
                    });
                }
            }
        }
    }
    filter_actions(results, filter)
}

pub fn text_actions(text: &str, filter: &str, records: &[PluginRecord]) -> Vec<SearchResult> {
    filter_actions(content_actions(text, records), filter)
}

pub fn path_actions(
    path: &str,
    is_file: bool,
    filter: &str,
    records: &[PluginRecord],
) -> Vec<SearchResult> {
    let application = !is_file && crate::paths::is_application(std::path::Path::new(path));
    let mut results = vec![SearchResult {
        source: "本地文件".into(),
        command: CommandItem {
            id: "builtin:open-directory".into(),
            title: if application {
                "在访达中显示"
            } else {
                "前往文件夹"
            }
            .into(),
            subtitle: path.into(),
            kind: "directory".into(),
            icon: None,
            keywords: vec!["打开文件夹".into(), "folder".into(), "directory".into()],
        },
        group: "direct".into(),
        value: Some(path.into()),
        matched_ranges: Vec::new(),
    }];
    if is_file || application {
        results.insert(
            0,
            SearchResult {
                source: "本地文件".into(),
                command: CommandItem {
                    id: "builtin:open-file".into(),
                    title: if application {
                        "打开应用"
                    } else {
                        "打开文件"
                    }
                    .into(),
                    subtitle: path.into(),
                    kind: "file".into(),
                    icon: None,
                    keywords: if application {
                        vec!["app".into(), "启动应用".into()]
                    } else {
                        vec!["file".into(), "openfile".into()]
                    },
                },
                group: "direct".into(),
                value: Some(path.into()),
                matched_ranges: Vec::new(),
            },
        );
    }
    results.extend(content_actions(path, records));
    if let Ok(input) = crate::plugin_input::Selection::from_paths(vec![path.into()]) {
        results.extend(input_actions(&input, "", records));
    }
    filter_actions(results, filter)
}

fn filter_actions(mut results: Vec<SearchResult>, filter: &str) -> Vec<SearchResult> {
    let normalized = normalise(filter);
    results.retain_mut(|result| {
        if let Some(matched) = match_normalized(&normalized, &result.command.title) {
            result.matched_ranges = matched.ranges;
            true
        } else {
            result
                .command
                .keywords
                .iter()
                .any(|keyword| match_normalized(&normalized, keyword).is_some())
        }
    });
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_actions_rank_by_persisted_instruction_usage_with_stable_ties() {
        let records = ["earlier", "later", "unused"].map(|id| {
            let mut manifest: Manifest = serde_json::from_str(include_str!(
                "../../tests/fixtures/platform-v2-probe/bbar.json"
            ))
            .unwrap();
            manifest.id = id.into();
            manifest.features = serde_json::from_value(serde_json::json!([{
                "code": "main",
                "title": "内容工具",
                "instructions": [
                    {"id": "open", "label": "内容工具", "trigger": {"type": "command"}},
                    {"id": "text", "label": "处理文本", "trigger": {"type": "text"}},
                    {"id": "regex", "label": "处理网址", "trigger": {"type": "regex", "pattern": "^https?://"}},
                    {"id": "files", "label": "处理文件", "trigger": {"type": "files"}},
                    {"id": "image", "label": "处理图片", "trigger": {"type": "image"}}
                ]
            }]))
            .unwrap();
            PluginRecord {
                manifest,
                preferences: Default::default(),
                dynamic_features: vec![],
                root: std::path::PathBuf::new(),
                enabled: true,
                source_type: "directory".into(),
                development_path: None,
                auto_reload: false,
                issue: None,
            }
        });
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("history.db");
        let store = crate::storage::Store::open(&database).unwrap();
        for (id, uses) in [
            ("plugin:later:main:text", 3),
            ("plugin:earlier:main:text", 2),
            ("plugin:earlier:main:regex", 1),
            ("plugin:later:main:regex", 1),
            ("plugin:later:main:files", 1),
            ("plugin:later:main:image", 1),
            ("plugin:unused:main:open", 10),
        ] {
            for _ in 0..uses {
                store.record_use(id).unwrap();
            }
        }
        drop(store);
        let store = crate::storage::Store::open(&database).unwrap();
        let usage_counts = store.usage_counts().unwrap();
        let ranked_ids = |mut results: Vec<SearchResult>| {
            sort_actions_by_usage(&mut results, &usage_counts);
            results
                .into_iter()
                .map(|result| result.command.id)
                .collect::<Vec<_>>()
        };
        let link = "https://example.com";
        for results in [
            search(link, &[], &records, &[], &[]),
            text_actions(link, "", &records),
        ] {
            assert_eq!(
                ranked_ids(results),
                [
                    "builtin:open-url",
                    "plugin:later:main:text",
                    "plugin:earlier:main:text",
                    "plugin:earlier:main:regex",
                    "plugin:later:main:regex",
                    "plugin:unused:main:text",
                    "plugin:unused:main:regex",
                ]
            );
        }
        let image =
            crate::plugin_input::Selection::from_image(image::RgbaImage::new(2, 2)).unwrap();
        assert_eq!(
            ranked_ids(input_actions(&image, "", &records)),
            [
                "builtin:save-image",
                "builtin:preview-image",
                "plugin:later:main:image",
                "plugin:earlier:main:image",
                "plugin:unused:main:image",
            ]
        );
        let path = directory.path().join("example.txt");
        std::fs::write(&path, "test").unwrap();
        let input = crate::plugin_input::Selection::from_paths(vec![path.clone()]).unwrap();
        for results in [
            input_actions(&input, "", &records),
            path_actions(&path.to_string_lossy(), true, "处理文件", &records),
        ] {
            assert_eq!(
                ranked_ids(results),
                [
                    "plugin:later:main:files",
                    "plugin:earlier:main:files",
                    "plugin:unused:main:files",
                ]
            );
        }
        let commands = records
            .iter()
            .flat_map(|record| crate::instructions::catalog(record, true))
            .collect::<Vec<_>>();
        let mut results = search("内容工具", &commands, &records, &[], &[]);
        let direct_ids = |results: &[SearchResult]| {
            results
                .iter()
                .filter(|result| result.group == "direct")
                .map(|result| result.command.id.clone())
                .collect::<Vec<_>>()
        };
        let original = direct_ids(&results);
        sort_actions_by_usage(&mut results, &usage_counts);
        assert_eq!(direct_ids(&results), original);
    }

    #[test]
    fn web_addresses_match_from_clipboard_and_search() {
        let link = "https://example.com:8443/a%2Fb?q=a%26b&x=2#section";
        assert_eq!(web_url(link).unwrap().as_str(), link);
        assert_eq!(
            web_url("  WWW.Example.com  ").unwrap().as_str(),
            "http://www.example.com/"
        );
        assert_eq!(
            web_url("127.0.0.1:8080").unwrap().as_str(),
            "http://127.0.0.1:8080/"
        );
        assert!(web_url("HTTP://localhost:3000/中文").is_some());
        for filter in ["", "网页", "打开网址", "dkwy"] {
            let results = text_actions(link, filter, &[]);
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].command.id, "builtin:open-url");
            assert_eq!(results[0].command.subtitle, link);
        }
        assert!(text_actions(link, "保存图片", &[]).is_empty());
        assert_eq!(
            search(link, &[], &[], &[], &[])[0].command.id,
            "builtin:open-url"
        );
    }

    #[test]
    fn other_text_is_not_opened_as_a_web_address() {
        for text in [
            "普通文字",
            "查看 https://example.com",
            "https://one.com\nhttps://two.com",
            "example.com/path",
            "user@example.com",
            "0.1.3",
            "https:///path",
            "https://example.com:99999",
            "https://user:pass@example.com",
            "file:///C:/test",
            "mailto:test@example.com",
            "javascript:alert(1)",
            r"C:\docs\example.com",
            r"https:\\example.com",
        ] {
            assert!(web_url(text).is_none(), "{text}");
        }
    }

    #[test]
    fn clipboard_text_matches_original_content_and_filters_action_names() {
        let mut record = PluginRecord {
            preferences: Default::default(),
            dynamic_features: vec![],
            manifest: serde_json::from_str(include_str!(
                "../../tests/fixtures/platform-probe/bbar.json"
            ))
            .unwrap(),
            root: std::path::PathBuf::new(),
            enabled: true,
            source_type: "directory".into(),
            development_path: None,
            auto_reload: false,
            issue: None,
        };
        record.manifest.features = vec![Feature {
            instructions: vec![],
            search: false,
            background: false,
            code: "json".into(),
            title: "格式化 JSON".into(),
            commands: vec!["format".into()],
            matches: vec![MatchRule::Text {
                format: Some("json".into()),
            }],
        }];
        let records = [record];
        let original = "{\n  \"name\": \"测试\"\n}";
        assert_eq!(text_actions(original, "", &records).len(), 1);
        let filtered = text_actions(original, "格式化", &records);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].matched_ranges, vec![[0, 3]]);
        assert_eq!(filtered[0].group, "action");
        assert_eq!(text_actions(original, "gsh", &records).len(), 1);
        assert_eq!(text_actions(original, "format", &records).len(), 1);
        assert!(text_actions("设置", "格式化", &records).is_empty());
        assert!(text_actions(original, "设置", &records).is_empty());
        assert!(text_actions("1+2", "", &[]).is_empty());
        let mut disabled = records;
        disabled[0].enabled = false;
        assert!(text_actions(original, "", &disabled).is_empty());
    }

    #[test]
    fn clipboard_images_have_builtin_actions_without_plugins_and_filter_by_name() {
        let input =
            crate::plugin_input::Selection::from_image(image::RgbaImage::new(2, 2)).unwrap();
        let results = input_actions(&input, "", &[]);
        assert_eq!(
            results
                .iter()
                .map(|result| result.command.id.as_str())
                .collect::<Vec<_>>(),
            ["builtin:save-image", "builtin:preview-image"]
        );
        assert!(results.iter().all(|result| result.group == "direct"));
        for query in ["保存", "bc", "save"] {
            let results = input_actions(&input, query, &[]);
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].command.id, "builtin:save-image");
        }
        assert_eq!(
            input_actions(&input, "悬浮", &[])[0].command.id,
            "builtin:preview-image"
        );
        assert!(input_actions(&input, "不存在的动作", &[]).is_empty());
    }

    #[test]
    fn single_svg_file_has_preview_for_clipboard_and_path_searches() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("image.svg");
        std::fs::write(
            &path,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="16"/>"#,
        )
        .unwrap();
        let input = crate::plugin_input::Selection::from_paths(vec![path.clone()]).unwrap();
        let results = input_actions(&input, "", &[]);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].command.id, "builtin:preview-image");
        for query in ["悬浮", "xf", "preview"] {
            assert_eq!(input_actions(&input, query, &[]).len(), 1);
        }
        assert!(input_actions(&input, "save", &[]).is_empty());
        let results = path_actions(&path.to_string_lossy(), true, "preview", &[]);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].command.id, "builtin:preview-image");
        let multiple =
            crate::plugin_input::Selection::from_paths(vec![path.clone(), path]).unwrap();
        assert!(input_actions(&multiple, "", &[]).is_empty());
    }

    #[test]
    fn chinese_initials_and_names_match() {
        assert_eq!(score("wx", "微信"), Some(2));
        assert_eq!(score("weixin", "微信"), Some(2));
        assert_eq!(score("微信", "微信"), Some(0));
        assert_eq!(score("vsc", "Visual Studio Code"), Some(2));
        assert_eq!(score("no-such-app", "微信"), None);
    }

    #[test]
    fn short_queries_do_not_match_unrelated_subsequences() {
        assert!(score("wx", "Windows PowerShell (x86)").is_none());
        assert!(score("vscode", "Visual Studio Code").is_none());
        assert_eq!(score("jsb", "记事本"), Some(2));
        assert_eq!(score("sz", "实时字幕"), Some(3));
        assert!(score("vs", "VPN设置").is_none());
        assert_eq!(score("vpnsz", "VPN设置"), Some(2));
    }

    #[test]
    fn highlights_map_back_to_title_utf16_positions() {
        assert_eq!(
            match_normalized("code", "Visual Studio Code")
                .unwrap()
                .ranges,
            vec![[14, 18]]
        );
        assert_eq!(
            match_normalized("vsc", "Visual Studio Code")
                .unwrap()
                .ranges,
            vec![[0, 1], [7, 8], [14, 15]]
        );
        assert_eq!(match_normalized("wx", "微信").unwrap().ranges, vec![[0, 2]]);
        assert_eq!(
            match_normalized("weixin", "💡微信").unwrap().ranges,
            vec![[2, 4]]
        );
    }

    #[test]
    fn calculator_only_returns_finite_expressions() {
        assert_eq!(calculator("1+2*3"), Some("7".into()));
        assert_eq!(calculator("= (8 - 2) / 3"), Some("2".into()));
        assert!(calculator("1/0").is_none());
        assert!(calculator("alert(123)").is_none());
        assert!(calculator("2026").is_none());
    }

    #[test]
    fn directory_action_filters_the_label_and_keeps_the_original_path() {
        let path = r"D:\备份 文件夹";
        let results = path_actions(path, false, "文件", &[]);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].command.id, "builtin:open-directory");
        assert_eq!(results[0].command.subtitle, path);
        assert_eq!(results[0].value.as_deref(), Some(path));
        assert_eq!(results[0].matched_ranges, vec![[2, 4]]);
        assert_eq!(path_actions(path, false, "qwwjj", &[]).len(), 1);
        assert_eq!(path_actions(path, false, "folder", &[]).len(), 1);
        assert!(path_actions(path, false, "not-a-folder-action", &[]).is_empty());
        assert!(path_actions(path, false, "1+2", &[]).is_empty());
    }

    #[test]
    fn file_actions_prioritize_opening_and_keep_the_file_when_selecting_its_folder() {
        let path = r"D:\备份\报告 2026.txt";
        let results = path_actions(path, true, "文件", &[]);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].command.id, "builtin:open-file");
        assert_eq!(results[1].command.id, "builtin:open-directory");
        for result in results {
            assert_eq!(result.value.as_deref(), Some(path));
            assert_eq!(result.matched_ranges, vec![[2, 4]]);
        }
        let filtered = path_actions(path, true, "前往", &[]);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].command.id, "builtin:open-directory");
        let filtered = path_actions(path, true, "openfile", &[]);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].command.id, "builtin:open-file");
        assert!(path_actions(path, true, "不存在的动作", &[]).is_empty());
    }

    #[test]
    fn directory_plugin_matching_uses_path_while_filtering_uses_action_names() {
        let record = PluginRecord {
            preferences: Default::default(),
            dynamic_features: vec![],
            manifest: Manifest {
                tools: Vec::new(),
                schema: None,
                native: None,
                data: None,
                instance: None,
                development: None,
                schema_version: 1,
                id: "test.path-actions".into(),
                name: "测试路径动作".into(),
                version: "0.1.0".into(),
                description: String::new(),
                author: String::new(),
                engines: Engines {
                    node: None,
                    bbar: "*".into(),
                    api: "1".into(),
                },
                main: "index.html".into(),
                icon: None,
                permissions: vec![],
                features: vec![Feature {
                    instructions: vec![],
                    search: false,
                    background: false,
                    code: "handle-path".into(),
                    title: "处理路径".into(),
                    commands: vec!["path-action".into()],
                    matches: vec![MatchRule::Regex {
                        pattern: r"^D:\\".into(),
                    }],
                }],
            },
            root: std::path::PathBuf::new(),
            enabled: true,
            source_type: "directory".into(),
            development_path: None,
            auto_reload: false,
            issue: None,
        };
        let records = [record];
        let results = path_actions(r"D:\backup", false, "", &records);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].command.id, "builtin:open-directory");
        assert_eq!(results[1].group, "action");
        let filtered = path_actions(r"D:\backup", false, "处理", &records);
        assert_eq!(filtered.len(), 1);
        assert_eq!(
            filtered[0].command.id,
            crate::instructions::command_id(
                &records[0],
                &records[0].manifest.features[0],
                &crate::instructions::declarations(&records[0].manifest.features[0])[1]
            )
        );
        assert_eq!(filtered[0].matched_ranges, vec![[0, 2]]);
        assert!(path_actions(r"C:\backup", false, "处理", &records).is_empty());
        let file_results = path_actions(r"D:\backup\file.txt", true, "处理", &records);
        assert_eq!(file_results.len(), 1);
        assert_eq!(file_results[0].command.id, filtered[0].command.id);
        let mut disabled = records;
        disabled[0].enabled = false;
        assert_eq!(path_actions(r"D:\backup", false, "", &disabled).len(), 1);
    }

    #[test]
    fn exact_hit_beats_a_pinned_partial_match() {
        let commands = ["json tools", "json"].map(|title| CommandItem {
            id: title.into(),
            title: title.into(),
            subtitle: String::new(),
            kind: "builtin".into(),
            icon: None,
            keywords: vec![],
        });
        let results = search("json", &commands, &[], &["json tools".into()], &[]);
        assert_eq!(results[0].command.id, "json");
    }

    #[test]
    fn typed_inputs_filter_plugins_by_all_files_and_action_query() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("one.PNG");
        let txt = dir.path().join("two.txt");
        std::fs::write(&png, [1]).unwrap();
        std::fs::write(&txt, [2]).unwrap();
        let mut records = vec![PluginRecord {
            preferences: Default::default(),
            dynamic_features: vec![],
            manifest: serde_json::from_str(include_str!(
                "../../tests/fixtures/platform-probe/bbar.json"
            ))
            .unwrap(),
            root: dir.path().into(),
            enabled: true,
            source_type: "directory".into(),
            development_path: None,
            auto_reload: false,
            issue: None,
        }];
        let input = crate::plugin_input::Selection::from_paths(vec![png.clone()]).unwrap();
        let results = input_actions(&input, "", &records);
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].command.id, "builtin:preview-image");
        assert_eq!(
            input_actions(&input, "图片", &records)
                .iter()
                .find(|result| result.group == "action")
                .unwrap()
                .command
                .title,
            "验收输入图片"
        );
        let mixed = crate::plugin_input::Selection::from_paths(vec![png, txt]).unwrap();
        assert_eq!(input_actions(&mixed, "", &records).len(), 1);
        assert!(input_actions(&mixed, "图片", &records).is_empty());
        records[0].enabled = false;
        let results = input_actions(&input, "", &records);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].command.id, "builtin:preview-image");
    }

    #[test]
    fn title_match_beats_an_equally_ranked_pinned_keyword() {
        let application = CommandItem {
            id: "vsc".into(),
            title: "Visual Studio Code".into(),
            subtitle: String::new(),
            kind: "app".into(),
            icon: None,
            keywords: vec![],
        };
        let plugin = CommandItem {
            id: "url".into(),
            title: "URL 编解码".into(),
            subtitle: String::new(),
            kind: "plugin".into(),
            icon: None,
            keywords: vec!["urlencode".into()],
        };
        let results = search("code", &[plugin, application], &[], &["url".into()], &[]);
        assert_eq!(results[0].command.id, "vsc");
        assert_eq!(results[0].matched_ranges, vec![[14, 18]]);
        assert_eq!(results[1].command.id, "url");
        assert!(results[1].matched_ranges.is_empty());
    }

    #[test]
    fn abbreviated_names_rank_by_remaining_abbreviation_before_title_length() {
        let commands = [
            "Visual Studio 2022",
            "Visual Studio Code",
            "Visual Studio Installer",
            "Developer Command Prompt for VS 2022",
            "Developer PowerShell for VS 2022",
        ]
        .map(|title| CommandItem {
            id: title.into(),
            title: title.into(),
            subtitle: String::new(),
            kind: "app".into(),
            icon: None,
            keywords: vec![],
        });
        let titles = |query| {
            search(query, &commands, &[], &[], &[])
                .into_iter()
                .map(|item| item.command.title)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            titles("vs"),
            [
                "Visual Studio Code",
                "Visual Studio Installer",
                "Visual Studio 2022",
                "Developer PowerShell for VS 2022",
                "Developer Command Prompt for VS 2022",
            ]
        );
        assert_eq!(titles("visual")[0], "Visual Studio 2022");
        assert_eq!(titles("vs2022")[0], "Visual Studio 2022");
    }

    #[test]
    #[cfg(windows)]
    fn settings_keep_catalog_order_between_equal_length_matches() {
        let app = |id: &str, title: &str, kind: &str| CommandItem {
            id: id.into(),
            title: title.into(),
            kind: kind.into(),
            subtitle: String::new(),
            icon: None,
            keywords: vec![],
        };
        let mut commands = vec![app("builtin:settings", "设置", "builtin")];
        commands.extend(crate::system_settings::commands());
        commands.push(app("app:settings", "设置", "app"));
        commands.push(app("app:microphone", "智能麦克风设置", "app"));
        let results = search("设置", &commands, &[], &[], &[]);
        assert_eq!(results.len(), 63);
        assert_eq!(results[0].command.id, "builtin:settings");
        assert_eq!(results[1].command.id, "app:settings");
        let titles: Vec<_> = results
            .iter()
            .skip(2)
            .take(7)
            .map(|r| r.command.title.as_str())
            .collect();
        assert_eq!(
            titles,
            [
                "笔设置",
                "存储设置",
                "账户设置",
                "鼠标设置",
                "输入设置",
                "音频设置",
                "显示设置"
            ]
        );
        let position = |id| {
            results
                .iter()
                .position(|result| result.command.id == id)
                .unwrap()
        };
        assert!(position("app:microphone") < position("system:settings:project"));
        // Renamed device entries still match their old setting names, after visible title hits.
        assert_eq!(
            results[results.len() - 2..]
                .iter()
                .map(|result| result.command.id.as_str())
                .collect::<Vec<_>>(),
            ["system:settings:sound", "system:settings:bluetooth"]
        );
        assert_eq!(
            search("鼠标设置", &commands, &[], &[], &[])[0]
                .command
                .title,
            "鼠标设置"
        );
    }
}
