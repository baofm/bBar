use crate::models::CommandItem;
use pinyin::ToPinyin;
use std::sync::Arc;

#[derive(Debug, PartialEq)]
pub(super) struct TextMatch {
    pub(super) rank: u8,
    pub(super) abbreviation_length: usize,
    pub(super) ranges: Vec<[usize; 2]>,
}

#[derive(Default)]
struct SearchText {
    text: String,
    source: Vec<[usize; 2]>,
}

impl SearchText {
    fn push(&mut self, value: impl Iterator<Item = char>, range: [usize; 2]) {
        for c in value.filter(|c| !c.is_whitespace()) {
            self.text.push(c);
            self.source.push(range);
        }
    }

    fn find(&self, query: &str, transliterated: bool) -> Option<TextMatch> {
        if query.len() > self.text.len() {
            return None;
        }
        let byte_start = self.text.find(query)?;
        let start = self.text[..byte_start].chars().count();
        let end = start + query.chars().count();
        let mut ranges: Vec<[usize; 2]> = Vec::new();
        for range in &self.source[start..end] {
            if let Some(previous) = ranges.last_mut()
                && range[0] <= previous[1]
            {
                previous[1] = previous[1].max(range[1]);
            } else {
                ranges.push(*range);
            }
        }
        let rank = match (byte_start, self.text == query, transliterated) {
            (0, true, false) => 0,
            (0, _, false) => 1,
            (0, _, true) => 2,
            _ => 3,
        };
        Some(TextMatch {
            rank,
            abbreviation_length: 0,
            ranges,
        })
    }
}

pub(super) struct PreparedSearchText {
    title: SearchText,
    full: SearchText,
    initials: SearchText,
    pub(super) title_length: usize,
    abbreviation_length: usize,
}

impl PreparedSearchText {
    fn new(value: &str) -> Self {
        let mut title = SearchText::default();
        let mut full = SearchText::default();
        let mut initials = SearchText::default();
        let mut offset = 0;
        let mut latin_word = false;
        let mut literal_word = false;
        for (byte_offset, c) in value.char_indices() {
            let range = [offset, offset + c.len_utf16()];
            offset = range[1];
            let lower = c.to_lowercase();
            title.push(lower.clone(), range);
            if let Some(pinyin) = c.to_pinyin() {
                full.push(pinyin.plain().chars(), range);
                initials.push(pinyin.plain()[..1].chars(), range);
                latin_word = false;
            } else {
                full.push(lower.clone(), range);
                if c.is_ascii_alphanumeric() && !latin_word {
                    literal_word = !value[byte_offset..]
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric())
                        .any(|c| c.is_ascii_lowercase());
                }
                // Preserve abbreviations already written as capitals: VPN设置 -> vpnsz.
                if c.is_ascii_digit() || (c.is_ascii_alphabetic() && (!latin_word || literal_word))
                {
                    initials.push(lower, range);
                }
                latin_word = c.is_ascii_alphanumeric();
            }
        }
        Self {
            title_length: value.chars().count(),
            abbreviation_length: initials.text.chars().count(),
            title,
            full,
            initials,
        }
    }

    pub(super) fn find(&self, query: &str) -> Option<TextMatch> {
        if query.is_empty() {
            return Some(TextMatch {
                rank: 5,
                abbreviation_length: 0,
                ranges: vec![],
            });
        }
        let Self {
            title,
            full,
            initials,
            ..
        } = self;
        [
            title.find(query, false),
            full.find(query, true),
            initials.find(query, true).map(|mut found| {
                found.abbreviation_length = self.abbreviation_length;
                found
            }),
        ]
        .into_iter()
        .flatten()
        .min_by_key(|found| (found.rank, found.abbreviation_length))
    }
}

pub(super) fn match_normalized(query: &str, value: &str) -> Option<TextMatch> {
    PreparedSearchText::new(value).find(query)
}

pub struct PreparedCommand {
    pub(super) title: String,
    keywords: Vec<String>,
    pub(super) text: PreparedSearchText,
    pub(super) aliases: Vec<PreparedSearchText>,
}

#[derive(Default)]
pub struct SearchIndex {
    commands: Arc<[Arc<PreparedCommand>]>,
}

impl SearchIndex {
    pub fn prepare(&mut self, commands: &[CommandItem]) -> Arc<[Arc<PreparedCommand>]> {
        let same =
            |a: &PreparedCommand, b: &CommandItem| a.title == b.title && a.keywords == b.keywords;
        if self.commands.len() == commands.len()
            && self.commands.iter().zip(commands).all(|(a, b)| same(a, b))
        {
            return self.commands.clone();
        }
        self.commands = commands
            .iter()
            .enumerate()
            .map(|(index, command)| {
                if let Some(previous) = self
                    .commands
                    .get(index)
                    .filter(|previous| same(previous, command))
                {
                    return previous.clone();
                }
                Arc::new(PreparedCommand {
                    title: command.title.clone(),
                    keywords: command.keywords.clone(),
                    text: PreparedSearchText::new(&command.title),
                    aliases: command
                        .keywords
                        .iter()
                        .map(|word| PreparedSearchText::new(word))
                        .collect(),
                })
            })
            .collect();
        self.commands.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepared_unicode_matches_keep_utf16_offsets() {
        for (value, query, ranges) in [
            ("😀中文测试", "zw", vec![[2, 4]]),
            ("VPN设置", "vpnsz", vec![[0, 5]]),
            ("İ 设置", "i\u{307}", vec![[0, 1]]),
            ("Visual Studio Code", "vsc", vec![[0, 1], [7, 8], [14, 15]]),
        ] {
            assert_eq!(
                PreparedSearchText::new(value).find(query).unwrap().ranges,
                ranges
            );
        }
    }

    #[test]
    fn index_reuses_unchanged_text_but_updates_renames_aliases_and_removals() {
        let command = |title: &str| CommandItem {
            id: title.into(),
            title: title.into(),
            subtitle: String::new(),
            kind: "app".into(),
            icon: None,
            keywords: vec![],
        };
        let mut commands = vec![command("中文"), command("Visual Studio Code")];
        let mut index = SearchIndex::default();
        let first = index.prepare(&commands);
        assert!(Arc::ptr_eq(&first, &index.prepare(&commands)));
        commands[0].icon = Some("new icon".into());
        assert!(Arc::ptr_eq(&first, &index.prepare(&commands)));
        commands[0].title = "测试".into();
        commands[0].keywords.push("alias".into());
        let changed = index.prepare(&commands);
        assert!(!Arc::ptr_eq(&first[0], &changed[0]));
        assert!(Arc::ptr_eq(&first[1], &changed[1]));
        assert!(changed[0].text.find("zw").is_none());
        assert!(changed[0].text.find("cs").is_some());
        assert!(changed[0].aliases[0].find("alias").is_some());
        assert!(first[0].text.find("zw").is_some());
        commands.clear();
        assert!(index.prepare(&commands).is_empty());
    }
}
