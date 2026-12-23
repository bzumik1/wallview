use std::sync::OnceLock;

use serde_json::{Map, Value};

const TABLES: [(&str, &str); 3] =
    [("en", include_str!("strings/en.json")), ("cs", include_str!("strings/cs.json")), ("es", include_str!("strings/es.json"))];

const ENGLISH_INDEX: usize = 0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Language(usize);

impl Language {
    pub const ENGLISH: Language = Language(ENGLISH_INDEX);

    pub fn all() -> impl Iterator<Item = Language> {
        (0..TABLES.len()).map(Language)
    }

    pub fn code(self) -> &'static str {
        TABLES[self.0].0
    }

    pub fn from_code(code: &str) -> Option<Language> {
        Language::all().find(|language| language.code() == code)
    }

    pub fn strings(self) -> &'static Strings {
        static LOADED: OnceLock<Vec<Strings>> = OnceLock::new();
        &LOADED.get_or_init(load_all)[self.0]
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PluralRule {
    OneOther,
    OneFewOther,
}

impl PluralRule {
    fn from_name(name: &str) -> Option<PluralRule> {
        match name {
            "one-other" => Some(PluralRule::OneOther),
            "one-few-other" => Some(PluralRule::OneFewOther),
            _ => None,
        }
    }

    pub fn categories(self) -> &'static [&'static str] {
        match self {
            PluralRule::OneOther => &["one", "other"],
            PluralRule::OneFewOther => &["one", "few", "other"],
        }
    }

    pub fn category(self, count: usize) -> &'static str {
        match (self, count) {
            (_, 1) => "one",
            (PluralRule::OneFewOther, 2..=4) => "few",
            _ => "other",
        }
    }
}

#[derive(Debug)]
pub struct Plural(Vec<(&'static str, &'static str)>);

impl Plural {
    fn pick(&self, category: &str) -> &'static str {
        self.0
            .iter()
            .find(|(name, _)| *name == category)
            .or_else(|| self.0.iter().find(|(name, _)| *name == "other"))
            .map_or("", |(_, text)| *text)
    }
}

macro_rules! strings {
    (texts: [$($text:ident),* $(,)?], unread: [$($unread:ident),* $(,)?], lists: [$($list:ident: $length:literal),* $(,)?], plurals: [$($plural:ident),* $(,)?] $(,)?) => {
        pub struct Strings {
            pub other_language: &'static str,
            pub plural_rule: PluralRule,
            pub decimal_separator: &'static str,
            $(pub $text: &'static str,)*
            $(#[allow(dead_code)] pub $unread: &'static str,)*
            $(pub $list: [&'static str; $length],)*
            $(pub $plural: Plural,)*
        }

        #[cfg(test)]
        const TEXT_KEYS: &[&str] = &[$(stringify!($text),)* $(stringify!($unread)),*];
        #[cfg(test)]
        const LIST_KEYS: &[(&str, usize)] = &[$((stringify!($list), $length)),*];
        #[cfg(test)]
        const PLURAL_KEYS: &[&str] = &[$(stringify!($plural)),*];

        fn build(table: &Table, other_language: &'static str) -> Strings {
            let plural_rule = table.plural_rule();
            Strings {
                other_language,
                plural_rule,
                decimal_separator: table.text("decimal_separator"),
                $($text: table.text(stringify!($text)),)*
                $($unread: table.text(stringify!($unread)),)*
                $($list: table.list(stringify!($list)),)*
                $($plural: table.plural(stringify!($plural), plural_rule),)*
            }
        }

        #[cfg(test)]
        impl Strings {
            pub fn texts(&self) -> Vec<&'static str> {
                let mut texts = vec![self.other_language, $(self.$text,)* $(self.$unread,)*];
                $(texts.extend(self.$list);)*
                $(texts.extend(self.$plural.0.iter().map(|(_, text)| *text));)*
                texts
            }
        }
    };
}

strings! {
    texts: [
        cc_brightness,
        cc_auto,
        cc_off,
        cc_button,
        cc_wake_word,
        cc_mute,
        cc_muted,
        cc_mic_off,
        cc_display_off,
        cc_close,
        boot_wifi,
        boot_wifi_unknown,
        boot_home_assistant,
        boot_dashboard,
        offline_home_assistant,
        offline_wifi,
        offline_wifi_unknown,
        offline_retrying,
        date,
        date_analog,
        info_wifi,
        info_home_assistant,
        info_time,
        info_version,
        info_address,
        signal_strong,
        signal_good,
        signal_weak,
        not_connected,
        connected,
        not_added,
        synchronised,
        not_synchronised,
        update_good,
        update_rolled_back,
        update_failed,
        no_address,
        diagnosis_overheating,
        diagnosis_storage,
        restart_hint,
        restart_hint_compact,
        wifi_title,
        wifi_body,
        wifi_note,
        in_range,
        home_assistant_title,
        home_assistant_body,
        dashboard_title,
        dashboard_body,
        signed_out_waiting,
        signed_out_title,
        signed_out_body,
        dashboard_problem_title,
        dashboard_problem_page,
        dashboard_problem_no_answer,
        dashboard_problem_browser,
        dashboard_problem_certificate,
        voice_listening,
        voice_listening_again,
        voice_thinking,
        voice_thinking_long,
        voice_announcement,
        voice_timer,
        voice_no_speech,
        voice_not_understood,
        voice_failed,
        voice_unreachable,
        voice_microphone_off,
        voice_microphone_failed,
        voice_off,
        voice_busy,
        voice_words,
    ],
    unread: [voice_badge],
    lists: [weekdays: 7, months: 12, step_labels: 3, step_names: 3],
    plurals: [in_range_more, in_range_count],
}

impl Strings {
    pub fn in_range_more(&self, count: usize) -> &'static str {
        self.in_range_more.pick(self.plural_rule.category(count))
    }

    pub fn in_range_count(&self, count: usize) -> &'static str {
        self.in_range_count.pick(self.plural_rule.category(count))
    }

    pub fn decimal(&self, value: f64, places: usize) -> String {
        format!("{value:.places$}").replace('.', self.decimal_separator)
    }
}

struct Table<'a> {
    own: Map<String, Value>,
    english: &'a Map<String, Value>,
}

fn leak(text: &str) -> &'static str {
    Box::leak(text.to_string().into_boxed_str())
}

fn text_of(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str).filter(|text| !text.is_empty())
}

impl Table<'_> {
    fn text(&self, key: &str) -> &'static str {
        leak(text_of(self.own.get(key)).or_else(|| text_of(self.english.get(key))).unwrap_or_default())
    }

    fn list<const LENGTH: usize>(&self, key: &str) -> [&'static str; LENGTH] {
        let usable = |value: Option<&Value>| -> Option<[&'static str; LENGTH]> {
            let items = value?.as_array()?;
            let texts: Vec<&'static str> = items.iter().map(|item| text_of(Some(item)).map(leak)).collect::<Option<_>>()?;
            texts.try_into().ok()
        };
        usable(self.own.get(key)).or_else(|| usable(self.english.get(key))).unwrap_or([""; LENGTH])
    }

    fn plural_rule(&self) -> PluralRule {
        text_of(self.own.get("plural_rule")).and_then(PluralRule::from_name).unwrap_or(PluralRule::OneOther)
    }

    fn plural(&self, key: &str, rule: PluralRule) -> Plural {
        let own = self.own.get(key);
        let english = self.english.get(key);
        let form = |category: &str| {
            text_of(own.and_then(|forms| forms.get(category)))
                .or_else(|| text_of(own.and_then(|forms| forms.get("other"))))
                .or_else(|| text_of(english.and_then(|forms| forms.get("other"))))
                .unwrap_or_default()
        };
        Plural(rule.categories().iter().map(|category| (*category, leak(form(category)))).collect())
    }
}

fn parse(json: &str) -> Map<String, Value> {
    match serde_json::from_str(json) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

fn load_all() -> Vec<Strings> {
    let english = parse(TABLES[ENGLISH_INDEX].1);
    let tables: Vec<Table> = TABLES.iter().map(|(_, json)| Table { own: parse(json), english: &english }).collect();
    tables
        .iter()
        .enumerate()
        .map(|(index, table)| {
            let next = &tables[(index + 1) % tables.len()];
            build(table, next.text("language_button"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    const META_KEYS: [&str; 3] = ["language_button", "plural_rule", "decimal_separator"];

    fn table(language: Language) -> Map<String, Value> {
        let map = parse(TABLES[language.0].1);
        assert!(!map.is_empty(), "{}.json is a JSON object", language.code());
        map
    }

    fn placeholders(text: &str) -> BTreeSet<String> {
        let mut found = BTreeSet::new();
        let mut rest = text;
        while let Some(start) = rest.find('{') {
            let Some(length) = rest[start..].find('}') else {
                found.insert(format!("unclosed {}", &rest[start..]));
                break;
            };
            found.insert(rest[start + 1..start + length].to_string());
            rest = &rest[start + length + 1..];
        }
        found
    }

    fn all_texts(value: &Value) -> Vec<&str> {
        match value {
            Value::String(text) => vec![text.as_str()],
            Value::Array(items) => items.iter().flat_map(all_texts).collect(),
            Value::Object(map) => map.values().flat_map(all_texts).collect(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn codes_round_trip_and_english_comes_first() {
        for language in Language::all() {
            assert_eq!(Language::from_code(language.code()), Some(language));
        }
        assert_eq!(Language::ENGLISH.code(), "en");
        assert_eq!(Language::from_code("xx"), None);
        let codes: BTreeSet<&str> = Language::all().map(Language::code).collect();
        assert_eq!(codes.len(), TABLES.len());
    }

    #[test]
    fn every_table_file_is_listed() {
        let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/src/strings");
        let files: BTreeSet<String> = std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "json"))
            .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        let listed: BTreeSet<String> = Language::all().map(|language| language.code().to_string()).collect();
        assert_eq!(files, listed);
    }

    #[test]
    fn the_tables_follow_the_list_of_languages() {
        let list: Value = serde_json::from_str(include_str!("languages.json")).expect("languages.json is valid JSON");
        let entries = list.as_array().expect("languages.json is a list");
        let codes: Vec<&str> = entries.iter().map(|entry| entry["code"].as_str().expect("every language has a code")).collect();
        let tables: Vec<&str> = Language::all().map(Language::code).collect();
        assert_eq!(codes, tables, "languages.json and TABLES list the same languages in the same order");
        for entry in entries {
            let code = entry["code"].as_str().unwrap();
            assert!((2..=3).contains(&code.len()) && code.bytes().all(|byte| byte.is_ascii_lowercase()), "{code}");
            assert!(text_of(entry.get("name")).is_some(), "{code}: name");
            let locale = text_of(entry.get("locale")).unwrap_or_default();
            assert!(locale.starts_with(&format!("{code}_")) && locale.ends_with(".UTF-8"), "{code}: locale {locale}");
            assert_eq!(entry.as_object().unwrap().len(), 3, "{code}: only code, name and locale");
        }
    }

    #[test]
    fn every_language_has_exactly_the_keys_of_english() {
        let english: BTreeSet<String> = table(Language::ENGLISH).keys().cloned().collect();
        let mut expected: BTreeSet<String> = META_KEYS.iter().map(|key| key.to_string()).collect();
        expected.extend(TEXT_KEYS.iter().map(|key| key.to_string()));
        expected.extend(LIST_KEYS.iter().map(|(key, _)| key.to_string()));
        expected.extend(PLURAL_KEYS.iter().map(|key| key.to_string()));
        assert_eq!(english, expected, "en.json");
        for language in Language::all() {
            let keys: BTreeSet<String> = table(language).keys().cloned().collect();
            let missing: Vec<&String> = expected.difference(&keys).collect();
            let unknown: Vec<&String> = keys.difference(&expected).collect();
            assert!(missing.is_empty() && unknown.is_empty(), "{}.json: missing {missing:?}, unknown {unknown:?}", language.code());
        }
    }

    #[test]
    fn every_value_has_its_shape() {
        for language in Language::all() {
            let map = table(language);
            let code = language.code();
            for key in META_KEYS.iter().chain(TEXT_KEYS) {
                assert!(text_of(map.get(*key)).is_some(), "{code}.json: {key} is a non-empty text");
            }
            let rule = text_of(map.get("plural_rule")).and_then(PluralRule::from_name);
            assert!(rule.is_some(), "{code}.json: plural_rule is one-other or one-few-other");
            assert!(matches!(text_of(map.get("decimal_separator")), Some("." | ",")), "{code}.json: decimal_separator");
            for (key, length) in LIST_KEYS {
                let items = map[*key].as_array().unwrap_or_else(|| panic!("{code}.json: {key} is a list"));
                assert_eq!(items.len(), *length, "{code}.json: {key}");
                assert!(items.iter().all(|item| text_of(Some(item)).is_some()), "{code}.json: {key} holds non-empty texts");
            }
            for key in PLURAL_KEYS {
                let forms = map[*key].as_object().unwrap_or_else(|| panic!("{code}.json: {key} is an object of plural forms"));
                let categories: BTreeSet<&str> = forms.keys().map(String::as_str).collect();
                let wanted: BTreeSet<&str> = rule.unwrap().categories().iter().copied().collect();
                assert_eq!(categories, wanted, "{code}.json: {key}");
                assert!(forms.values().all(|form| text_of(Some(form)).is_some()), "{code}.json: {key} holds non-empty texts");
            }
        }
    }

    #[test]
    fn every_language_has_the_placeholders_of_english() {
        let english = table(Language::ENGLISH);
        for language in Language::all() {
            let map = table(language);
            let code = language.code();
            for key in TEXT_KEYS {
                let wanted = placeholders(english[*key].as_str().unwrap());
                assert_eq!(placeholders(map[*key].as_str().unwrap()), wanted, "{code}.json: {key}");
            }
            for key in PLURAL_KEYS {
                let wanted = placeholders(english[*key]["other"].as_str().unwrap());
                for (category, form) in map[*key].as_object().unwrap() {
                    assert_eq!(placeholders(form.as_str().unwrap()), wanted, "{code}.json: {key}.{category}");
                }
            }
            for key in META_KEYS.iter().copied().chain(LIST_KEYS.iter().map(|(key, _)| *key)) {
                for text in all_texts(&map[key]) {
                    assert!(placeholders(text).is_empty(), "{code}.json: {key} has no placeholders: {text}");
                }
            }
            for text in all_texts(&Value::Object(map)) {
                assert_eq!(text.matches('*').count() % 2, 0, "{code}.json: emphasis is closed: {text}");
            }
        }
    }

    #[test]
    fn a_missing_string_falls_back_to_english() {
        let english = parse(TABLES[ENGLISH_INDEX].1);
        let partial = parse(
            r#"{"plural_rule": "one-few-other", "boot_wifi": "Wi-Fi {ssid}", "weekdays": ["1"], "in_range_count": {"one": "{count} one", "other": "{count} many"}}"#,
        );
        let strings = build(&Table { own: partial, english: &english }, "Next");
        let english_strings = Language::ENGLISH.strings();
        assert_eq!(strings.boot_wifi, "Wi-Fi {ssid}");
        assert_eq!(strings.offline_retrying, english_strings.offline_retrying);
        assert_eq!(strings.weekdays, english_strings.weekdays);
        assert_eq!(strings.decimal_separator, ".");
        assert_eq!(strings.in_range_count(3), "{count} many");
        assert_eq!(strings.in_range_count(1), "{count} one");
        assert_eq!(strings.in_range_more(1), english_strings.in_range_more(5));
        assert_eq!(strings.other_language, "Next");
        let broken = build(&Table { own: parse("not json"), english: &english }, "Next");
        assert_eq!(broken.restart_hint, english_strings.restart_hint);
        assert_eq!(broken.plural_rule, PluralRule::OneOther);
    }

    #[test]
    fn czech_has_three_plural_forms_and_english_two() {
        let czech = Language::from_code("cs").unwrap().strings();
        let forms: Vec<&str> = [0, 1, 2, 4, 5, 11, 21, 22, 25].iter().map(|count| czech.in_range_count(*count)).collect();
        assert_eq!(
            forms,
            [
                "{count}\u{a0}sítí",
                "{count}\u{a0}síť",
                "{count}\u{a0}sítě",
                "{count}\u{a0}sítě",
                "{count}\u{a0}sítí",
                "{count}\u{a0}sítí",
                "{count}\u{a0}sítí",
                "{count}\u{a0}sítí",
                "{count}\u{a0}sítí"
            ]
        );
        assert_eq!(czech.in_range_more(3), "+{count}\u{a0}další");
        assert_eq!(czech.in_range_more(7), "+{count}\u{a0}dalších");
        let english = Language::ENGLISH.strings();
        assert_eq!(english.in_range_count(1), "{count}\u{a0}network");
        assert_eq!(english.in_range_count(0), "{count}\u{a0}networks");
        assert_eq!(english.in_range_count(3), "{count}\u{a0}networks");
    }

    #[test]
    fn numbers_use_the_decimal_separator_of_the_language() {
        assert_eq!(Language::ENGLISH.strings().decimal(2.4, 1), "2.4");
        assert_eq!(Language::from_code("cs").unwrap().strings().decimal(2.4, 1), "2,4");
        assert_eq!(Language::from_code("cs").unwrap().strings().decimal(21.0, 0), "21");
    }

    #[test]
    fn the_language_button_offers_the_next_language() {
        assert_eq!(Language::ENGLISH.strings().other_language, "Česky");
        assert_eq!(Language::from_code("cs").unwrap().strings().other_language, "Español");
        assert_eq!(Language::from_code("es").unwrap().strings().other_language, "English");
    }

    #[test]
    fn names_units_and_czech_one_letter_words_never_end_a_line() {
        const UNITS: [&str; 13] =
            ["s", "GHz", "%", "°C", "{month}", "more", "další", "dalších", "network", "networks", "síť", "sítě", "sítí"];
        for language in Language::all() {
            let czech = language.code() == "cs";
            for text in language.strings().texts() {
                let words: Vec<&str> = text.split(' ').collect();
                for pair in words.windows(2) {
                    let left = pair[0].trim_matches(['*', '(', '„', '“']).trim_end_matches(['.', ',']);
                    let right = pair[1].trim_matches(['*', '(', '„', '“']).trim_end_matches(['.', ',', '…']);
                    let last = left.rsplit('\u{a0}').next().unwrap_or(left);
                    assert!(!(last.ends_with("Home") && right.starts_with("Assistant")), "{text}");
                    assert!(!(last.ends_with("HOME") && right.starts_with("ASSISTANT")), "{text}");
                    let number = last.chars().last().is_some_and(|end| end.is_ascii_digit() || end == '}');
                    assert!(!(number && UNITS.contains(&right)), "{text}");
                    if czech {
                        let unit = left
                            .strip_suffix(last)
                            .is_some_and(|before| before.trim_end_matches('\u{a0}').ends_with(|end: char| end.is_ascii_digit()));
                        assert!(unit || !(last.chars().count() == 1 && last.chars().all(char::is_alphabetic)), "{text}");
                    }
                }
                assert!(!text.contains('\''), "{text}");
                assert!(!text.contains("..."), "{text}");
            }
        }
    }
}
