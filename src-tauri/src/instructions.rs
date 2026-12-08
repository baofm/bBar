use crate::{
    models::*,
    storage::{Result, Store},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};

pub use bbar_plugin_protocol::instructions::{Instruction, Trigger, validate};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preference {
    pub enabled: bool,
    pub aliases: Vec<String>,
    #[serde(default)]
    pub shortcut: Option<String>,
    #[serde(default)]
    pub panel: bool,
    #[serde(default)]
    pub order: i64,
    #[serde(default = "clipboard_mode", rename = "inputMode")]
    pub input_mode: String,
}
fn clipboard_mode() -> String {
    "clipboard".into()
}
impl Default for Preference {
    fn default() -> Self {
        Self {
            enabled: true,
            aliases: vec![],
            shortcut: None,
            panel: false,
            order: 0,
            input_mode: clipboard_mode(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstructionView {
    pub command_id: String,
    pub feature_code: String,
    pub feature_title: String,
    #[serde(flatten)]
    pub instruction: Instruction,
    #[serde(flatten)]
    pub preference: Preference,
    pub pinned: bool,
}

pub fn declarations(feature: &Feature) -> Vec<Instruction> {
    if !feature.instructions.is_empty() {
        return feature.instructions.clone();
    }
    let mut items = vec![Instruction {
        id: String::new(),
        label: feature.title.clone(),
        trigger: Trigger::Command,
    }];
    for rule in &feature.matches {
        let hash = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(rule).expect("serializable rule"))
        );
        let id = format!("match-{}", &hash[..16]);
        if items.iter().any(|item| item.id == id) {
            continue;
        }
        let trigger = match rule {
            MatchRule::Text { format } => Trigger::Text {
                format: format.clone(),
                min_length: Some(1),
                max_length: Some(1024 * 1024),
                exclude: None,
            },
            MatchRule::Regex { pattern } => Trigger::Regex {
                pattern: pattern.clone(),
                min_length: Some(1),
                max_length: Some(1024 * 1024),
            },
            MatchRule::Files { extensions } => Trigger::Files {
                file_type: Some("file".into()),
                extensions: extensions.clone(),
                pattern: None,
                min_length: None,
                max_length: None,
            },
            MatchRule::Image => Trigger::Image,
        };
        items.push(Instruction {
            id,
            label: feature.title.clone(),
            trigger,
        });
    }
    items
}

pub fn command_id(record: &PluginRecord, feature: &Feature, instruction: &Instruction) -> String {
    let base = format!("plugin:{}:{}", record.manifest.id, feature.code);
    if instruction.id.is_empty() {
        base
    } else {
        format!("{base}:{}", instruction.id)
    }
}

pub fn preference(
    record: &PluginRecord,
    feature: &Feature,
    instruction: &Instruction,
) -> Preference {
    record
        .preferences
        .get(&command_id(record, feature, instruction))
        .or_else(|| {
            (record.manifest.schema_version == 2
                && default_instruction(feature).is_some_and(|item| item.id == instruction.id))
            .then(|| {
                record
                    .preferences
                    .get(&format!("plugin:{}:{}", record.manifest.id, feature.code))
            })
            .flatten()
        })
        .cloned()
        .unwrap_or_default()
}

pub fn default_instruction(feature: &Feature) -> Option<Instruction> {
    declarations(feature)
        .into_iter()
        .filter(|item| matches!(item.trigger, Trigger::Command))
        .min_by_key(|item| (item.id != "open", item.id.clone()))
}

pub fn command(record: &PluginRecord, feature: &Feature, instruction: &Instruction) -> CommandItem {
    let mut command = command_metadata(record, feature, instruction);
    command.icon = crate::plugins::icon_data(record);
    command
}

fn command_metadata(
    record: &PluginRecord,
    feature: &Feature,
    instruction: &Instruction,
) -> CommandItem {
    let mut keywords = preference(record, feature, instruction).aliases;
    if record.manifest.schema_version == 1 {
        keywords.extend(feature.commands.clone());
    }
    CommandItem {
        id: command_id(record, feature, instruction),
        title: instruction.label.clone(),
        subtitle: record.manifest.name.clone(),
        kind: "plugin".into(),
        icon: None,
        keywords,
    }
}

pub fn catalog(record: &PluginRecord, commands_only: bool) -> Vec<CommandItem> {
    catalog_impl(record, commands_only, true)
}

pub fn search_catalog(record: &PluginRecord) -> Vec<CommandItem> {
    catalog_impl(record, true, false)
}

fn catalog_impl(record: &PluginRecord, commands_only: bool, icons: bool) -> Vec<CommandItem> {
    record
        .features()
        .flat_map(|feature| {
            declarations(feature)
                .into_iter()
                .filter(move |item| {
                    (!commands_only || matches!(item.trigger, Trigger::Command))
                        && preference(record, feature, item).enabled
                })
                .map(move |item| {
                    if icons {
                        command(record, feature, &item)
                    } else {
                        command_metadata(record, feature, &item)
                    }
                })
        })
        .collect()
}

pub fn resolve<'a>(record: &'a PluginRecord, id: &str) -> Option<(&'a Feature, Instruction)> {
    for feature in record.features() {
        let declarations = declarations(feature);
        if let Some(item) = declarations
            .iter()
            .find(|item| command_id(record, feature, item) == id)
        {
            return preference(record, feature, item)
                .enabled
                .then(|| (feature, item.clone()));
        }
        if record.manifest.schema_version == 2
            && id == format!("plugin:{}:{}", record.manifest.id, feature.code)
        {
            return default_instruction(feature)
                .filter(|item| preference(record, feature, item).enabled)
                .map(|item| (feature, item));
        }
    }
    None
}

fn length_matches(length: usize, min: Option<usize>, max: Option<usize>, default: usize) -> bool {
    (min.unwrap_or(1)..=max.unwrap_or(default)).contains(&length)
}
fn regex_matches(pattern: &str, text: &str) -> bool {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<BTreeMap<String, regex::Regex>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Mutex::default);
    let compiled = {
        let mut cache = cache.lock().unwrap();
        if let Some(regex) = cache.get(pattern) {
            regex.clone()
        } else {
            let Ok(regex) = regex::Regex::new(pattern) else {
                return false;
            };
            if cache.len() >= 1024 {
                cache.clear();
            }
            cache.insert(pattern.into(), regex.clone());
            regex
        }
    };
    compiled.is_match(text)
}

pub struct TextInput<'a> {
    text: &'a str,
    length: std::cell::OnceCell<usize>,
    json: std::cell::OnceCell<bool>,
}
impl<'a> TextInput<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            length: Default::default(),
            json: Default::default(),
        }
    }
    fn length(&self) -> usize {
        *self.length.get_or_init(|| self.text.chars().count())
    }
    fn is_json(&self) -> bool {
        *self
            .json
            .get_or_init(|| serde_json::from_str::<serde::de::IgnoredAny>(self.text).is_ok())
    }
}

pub trait TriggerMatching {
    fn matches_text_input(&self, input: &TextInput<'_>) -> bool;
    fn matches_text(&self, text: &str) -> bool;
    fn matches_files(&self, files: &[crate::plugin_input::PluginFile], image: bool) -> bool;
    fn matches_window(&self, context: &crate::system_context::WindowContext) -> bool;
}

impl TriggerMatching for Trigger {
    fn matches_text(&self, text: &str) -> bool {
        self.matches_text_input(&TextInput::new(text))
    }
    fn matches_text_input(&self, input: &TextInput<'_>) -> bool {
        let text = input.text;
        match self {
            Self::Text {
                format,
                min_length,
                max_length,
                exclude,
            } => {
                length_matches(input.length(), *min_length, *max_length, 10000)
                    && exclude
                        .as_ref()
                        .is_none_or(|pattern| !regex_matches(pattern, text))
                    && (format.is_none() || input.is_json())
            }
            Self::Regex {
                pattern,
                min_length,
                max_length,
            } => {
                length_matches(input.length(), *min_length, *max_length, 10000)
                    && regex_matches(pattern, text)
            }
            _ => false,
        }
    }
    fn matches_files(&self, files: &[crate::plugin_input::PluginFile], image: bool) -> bool {
        match self {
            Self::Image => image,
            Self::Files {
                file_type,
                extensions,
                pattern,
                min_length,
                max_length,
            } if !image => {
                length_matches(files.len(), *min_length, *max_length, 64)
                    && files.iter().all(|file| {
                        file_type.as_ref().is_none_or(|kind| kind == &file.kind)
                            && pattern
                                .as_ref()
                                .is_none_or(|pattern| regex_matches(pattern, &file.name))
                            && (extensions.is_empty()
                                || std::path::Path::new(&file.name)
                                    .extension()
                                    .and_then(|value| value.to_str())
                                    .is_some_and(|ext| {
                                        extensions
                                            .iter()
                                            .any(|allowed| ext.eq_ignore_ascii_case(allowed))
                                    }))
                    })
            }
            _ => false,
        }
    }
    fn matches_window(&self, context: &crate::system_context::WindowContext) -> bool {
        match self {
            Self::Window {
                apps,
                classes,
                title_pattern,
            } => {
                (apps.is_empty()
                    || apps
                        .iter()
                        .any(|app| app.eq_ignore_ascii_case(&context.app)))
                    && (classes.is_empty() || classes.contains(&context.class_name))
                    && title_pattern
                        .as_ref()
                        .is_none_or(|pattern| regex_matches(pattern, &context.title))
            }
            _ => false,
        }
    }
}

impl Store {
    pub fn instruction_preferences(&self, id: &str) -> Result<BTreeMap<String, Preference>> {
        let mut statement = self.db.prepare("SELECT command_id,enabled,aliases,routing FROM instruction_preferences WHERE plugin_id=?1").map_err(|e|e.to_string())?;
        let rows = statement
            .query_map([id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, bool>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        rows.map(|row| {
            let (id, enabled, aliases, routing) = row.map_err(|e| e.to_string())?;
            let mut preference: Preference =
                serde_json::from_str(&routing).map_err(|e| e.to_string())?;
            preference.enabled = enabled;
            preference.aliases = serde_json::from_str(&aliases).map_err(|e| e.to_string())?;
            Ok((id, preference))
        })
        .collect()
    }
    pub fn set_instruction_preferences(
        &self,
        plugin: &str,
        id: &str,
        preference: &Preference,
    ) -> Result<()> {
        crate::system_plugins::mutable(plugin)?;
        if preference.aliases.len() > 20
            || preference
                .aliases
                .iter()
                .any(|alias| alias.trim().is_empty() || alias.len() > 200)
        {
            return Err("最多 20 个别名，每项为 1～200 字节".into());
        }
        self.db.execute("INSERT INTO instruction_preferences(plugin_id,command_id,enabled,aliases,routing) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(plugin_id,command_id) DO UPDATE SET enabled=excluded.enabled,aliases=excluded.aliases,routing=excluded.routing",rusqlite::params![plugin,id,preference.enabled,serde_json::to_string(&preference.aliases).map_err(|e|e.to_string())?,serde_json::to_string(preference).map_err(|e|e.to_string())?]).map_err(|e|e.to_string())?;
        Ok(())
    }
}

pub fn views(
    record: &PluginRecord,
    pins: &[String],
    panel_pins: &[String],
) -> Vec<InstructionView> {
    let pins = normalize_ids(pins, std::slice::from_ref(record));
    let pins = &pins;
    record
        .features()
        .flat_map(|feature| {
            declarations(feature).into_iter().map(move |item| {
                let command_id = command_id(record, feature, &item);
                let mut preference = preference(record, feature, &item);
                preference.panel = panel_pins.contains(&command_id);
                InstructionView {
                    pinned: pins.contains(&command_id),
                    preference,
                    command_id,
                    feature_code: feature.code.clone(),
                    feature_title: feature.title.clone(),
                    instruction: item,
                }
            })
        })
        .collect()
}

pub fn normalize_legacy_id(id: &str, records: &[PluginRecord]) -> Option<String> {
    let (plugin_id, code) = id.strip_prefix("plugin:")?.split_once(':')?;
    if code.contains(':') {
        return None;
    }
    let record = records
        .iter()
        .find(|record| record.manifest.id == plugin_id && record.manifest.schema_version == 2)?;
    let feature = record.features().find(|feature| feature.code == code)?;
    Some(command_id(record, feature, &default_instruction(feature)?))
}

pub fn normalize_ids(ids: &[String], records: &[PluginRecord]) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.iter()
        .map(|id| normalize_legacy_id(id, records).unwrap_or_else(|| id.clone()))
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

pub fn validate_invocation(
    instruction: &Instruction,
    query: &str,
    input: Option<&crate::plugin_input::Selection>,
) -> Result<()> {
    let matches = match &instruction.trigger {
        Trigger::Command => input.is_none(),
        Trigger::Text { .. } | Trigger::Regex { .. } => {
            input.is_none() && instruction.trigger.matches_text(query)
        }
        Trigger::Files { .. } | Trigger::Image => input.is_some_and(|input| {
            instruction.trigger.matches_files(
                &input
                    .files
                    .iter()
                    .map(|file| file.info.clone())
                    .collect::<Vec<_>>(),
                input.image.is_some(),
            )
        }),
        Trigger::Window { .. } => crate::system_context::current()
            .is_some_and(|window| instruction.trigger.matches_window(&window)),
    };
    if matches {
        Ok(())
    } else {
        Err(format!(
            "“{}”需要符合规则的{}输入",
            instruction.label,
            instruction.trigger.kind()
        ))
    }
}

pub fn window_actions(filter: &str, records: &[PluginRecord]) -> Vec<SearchResult> {
    let Some(window) = crate::system_context::current() else {
        return vec![];
    };
    let mut results = vec![];
    for record in records.iter().filter(|record| record.runnable()) {
        for feature in record.features() {
            for item in declarations(feature) {
                if item.trigger.matches_window(&window)
                    && preference(record, feature, &item).enabled
                {
                    let command = command(record, feature, &item);
                    if crate::search::score(filter, &command.title).is_some()
                        || command
                            .keywords
                            .iter()
                            .any(|alias| crate::search::score(filter, alias).is_some())
                    {
                        results.push(SearchResult {
                            source: record.manifest.name.clone(),
                            command,
                            group: "action".into(),
                            value: None,
                            matched_ranges: vec![],
                        });
                    }
                }
            }
        }
    }
    results
}

#[tauri::command]
pub fn get_plugin_instructions(
    webview: tauri::Webview,
    state: tauri::State<'_, crate::commands::AppState>,
    id: String,
) -> Result<Vec<InstructionView>> {
    crate::commands::host(&webview)?;
    let store = state.store.lock().unwrap();
    let records = store.plugins()?;
    let record = records
        .iter()
        .find(|record| record.manifest.id == id)
        .ok_or("插件不存在")?;
    Ok(views(
        record,
        &store.pins()?,
        &store.settings.super_panel.pins,
    ))
}

#[tauri::command]
pub async fn set_instruction_preferences(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    state: tauri::State<'_, crate::commands::AppState>,
    id: String,
    command_id: String,
    enabled: bool,
    aliases: Vec<String>,
) -> Result<Vec<InstructionView>> {
    crate::commands::host(&webview)?;
    let _mutation = state.plugin_mutation.lock().unwrap();
    let result = {
        let store = state.store.lock().unwrap();
        let records = store.plugins()?;
        let mut record = records
            .iter()
            .find(|record| record.manifest.id == id)
            .cloned()
            .ok_or("插件不存在")?;
        if !record.features().any(|feature| {
            declarations(feature)
                .iter()
                .any(|item| self::command_id(&record, feature, item) == command_id)
        }) {
            return Err("插件指令不存在".into());
        }
        let preference = Preference {
            enabled,
            aliases: aliases
                .into_iter()
                .map(|alias| alias.trim().to_string())
                .collect(),
            ..record
                .preferences
                .get(&command_id)
                .cloned()
                .unwrap_or_default()
        };
        store.set_instruction_preferences(&id, &command_id, &preference)?;
        record.preferences.insert(command_id, preference);
        views(&record, &store.pins()?, &store.settings.super_panel.pins)
    };
    crate::commands::catalog_changed(&app);
    Ok(result)
}

#[cfg(test)]
mod text_input_tests {
    use super::*;

    #[test]
    fn json_triggers_reuse_validation_and_reject_incomplete_or_trailing_input() {
        let trigger = Trigger::Text {
            format: Some("json".into()),
            min_length: None,
            max_length: Some(1024 * 1024),
            exclude: None,
        };
        let input = TextInput::new(r#"{"text":"??","items":[true,null,3]}"#);
        assert!(input.json.get().is_none());
        assert!(trigger.matches_text_input(&input));
        assert_eq!(input.json.get(), Some(&true));
        assert!(trigger.matches_text_input(&input));
        for text in ["{", "{} trailing", "[1,]", "", "true false"] {
            assert!(!trigger.matches_text(text), "{text}");
        }
        for text in ["null", "123", "[]", "  {}  "] {
            assert!(trigger.matches_text(text), "{text}");
        }
    }
}
