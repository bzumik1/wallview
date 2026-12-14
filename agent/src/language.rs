use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use serde_json::Value;

use crate::push;
use crate::storage::write_durably;

const LIST: &str = include_str!("../../ui/src/languages.json");
const CHOICE_FILE: &str = "/data/wallview/language-choice";
const LANGUAGE_FILE: &str = "/data/wallview/language";
const AUTOMATIC_KEY: &str = "automatic";
const AUTOMATIC_LABEL: &str = "Automatic";
const ENGLISH: usize = 0;
const MAX_TAG: usize = 35;

#[derive(Debug, PartialEq)]
pub struct Supported {
    pub code: String,
    pub name: String,
    pub locale: String,
}

fn parse(list: &str) -> Vec<Supported> {
    let entries = serde_json::from_str::<Value>(list).ok().and_then(|value| value.as_array().cloned()).unwrap_or_default();
    let text = |entry: &Value, key: &str| entry.get(key).and_then(Value::as_str).filter(|text| !text.is_empty()).map(str::to_string);
    let parsed: Vec<Supported> =
        entries.iter().filter_map(|entry| Some(Supported { code: text(entry, "code")?, name: text(entry, "name")?, locale: text(entry, "locale")? })).collect();
    if parsed.first().is_some_and(|first| first.code == "en") {
        parsed
    } else {
        vec![Supported { code: "en".into(), name: "English".into(), locale: "en_US.UTF-8".into() }]
    }
}

pub fn supported() -> &'static [Supported] {
    static SUPPORTED: OnceLock<Vec<Supported>> = OnceLock::new();
    SUPPORTED.get_or_init(|| parse(LIST))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    Automatic,
    Fixed(usize),
}

impl Choice {
    pub fn all() -> Vec<Choice> {
        std::iter::once(Choice::Automatic).chain((0..supported().len()).map(Choice::Fixed)).collect()
    }

    pub fn label(self) -> &'static str {
        match self {
            Choice::Automatic => AUTOMATIC_LABEL,
            Choice::Fixed(index) => &supported()[index].name,
        }
    }

    pub fn from_label(label: &str) -> Option<Choice> {
        Choice::all().into_iter().find(|choice| choice.label() == label)
    }

    fn key(self) -> &'static str {
        match self {
            Choice::Automatic => AUTOMATIC_KEY,
            Choice::Fixed(index) => &supported()[index].code,
        }
    }

    fn from_key(key: &str) -> Option<Choice> {
        Choice::all().into_iter().find(|choice| choice.key() == key)
    }
}

pub fn valid_tag(tag: &str) -> bool {
    (1..=MAX_TAG).contains(&tag.len()) && tag.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

pub fn resolve(tag: &str) -> usize {
    let tag = tag.to_ascii_lowercase().replace('_', "-");
    let primary = tag.split('-').next().unwrap_or_default();
    let list = supported();
    list.iter().position(|language| language.code == tag).or_else(|| list.iter().position(|language| language.code == primary)).unwrap_or(ENGLISH)
}

fn code_of_locale(locale: &str) -> Option<&'static str> {
    let primary = locale.split(['_', '-', '.', '@']).next().unwrap_or_default().to_ascii_lowercase();
    supported().iter().find(|language| language.code == primary).map(|language| language.code.as_str())
}

fn read(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|text| text.trim().to_string()).filter(|text| !text.is_empty())
}

struct State {
    choice: Choice,
    home_assistant: Option<String>,
}

struct Shared {
    choice_file: PathBuf,
    language_file: PathBuf,
    state: Mutex<State>,
    changes: AtomicU64,
}

#[derive(Clone)]
pub struct Language {
    shared: Arc<Shared>,
}

impl Language {
    pub fn load() -> Language {
        Language::at(Path::new(CHOICE_FILE), Path::new(LANGUAGE_FILE))
    }

    fn at(choice_file: &Path, language_file: &Path) -> Language {
        let choice = read(choice_file).and_then(|key| Choice::from_key(&key)).unwrap_or(Choice::Automatic);
        let state = Mutex::new(State { choice, home_assistant: None });
        Language { shared: Arc::new(Shared { choice_file: choice_file.into(), language_file: language_file.into(), state, changes: AtomicU64::new(0) }) }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.shared.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self) {
        self.shared.changes.fetch_add(1, Ordering::SeqCst);
    }

    pub fn changes(&self) -> u64 {
        self.shared.changes.load(Ordering::SeqCst)
    }

    pub fn choice(&self) -> Choice {
        self.lock().choice
    }

    pub fn code(&self) -> &'static str {
        read(&self.shared.language_file).and_then(|locale| code_of_locale(&locale)).unwrap_or(&supported()[ENGLISH].code)
    }

    pub fn refused(&self) {
        self.changed();
    }

    pub fn select(&self, choice: Choice) -> bool {
        let mut state = self.lock();
        if state.choice != choice {
            if let Err(error) = write_durably(&self.shared.choice_file, format!("{}\n", choice.key()).as_bytes()) {
                crate::log_warning!("language: cannot store the choice {}: {error}", choice.key());
                self.changed();
                return false;
            }
            crate::log_info!("language: {} chosen", choice.key());
            state.choice = choice;
        }
        self.changed();
        self.enforce_locked(&state)
    }

    pub fn home_assistant(&self, tag: &str) -> bool {
        if !valid_tag(tag) {
            crate::log_notice!("language: Home Assistant's language was refused: not a language tag");
            return false;
        }
        let mut state = self.lock();
        state.home_assistant = Some(tag.to_string());
        self.enforce_locked(&state)
    }

    pub fn enforce(&self) -> bool {
        let state = self.lock();
        self.enforce_locked(&state)
    }

    fn enforce_locked(&self, state: &State) -> bool {
        let index = match (state.choice, &state.home_assistant) {
            (Choice::Fixed(index), _) => index,
            (Choice::Automatic, Some(tag)) => resolve(tag),
            (Choice::Automatic, None) => return false,
        };
        let language = &supported()[index];
        if read(&self.shared.language_file).as_deref() == Some(language.locale.as_str()) {
            return false;
        }
        match write_durably(&self.shared.language_file, format!("{}\n", language.locale).as_bytes()) {
            Ok(()) => {
                crate::log_info!("language: the panel now uses {}", language.code);
                push::notify();
                true
            }
            Err(error) => {
                crate::log_warning!("language: cannot write {}: {error}", self.shared.language_file.display());
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Directory(PathBuf);

    impl Directory {
        fn new(name: &str) -> Directory {
            let path = std::env::temp_dir().join(format!("wallview-language-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Directory(path)
        }

        fn language(&self) -> Language {
            Language::at(&self.0.join("language-choice"), &self.0.join("language"))
        }

        fn read(&self, name: &str) -> Option<String> {
            read(&self.0.join(name))
        }

        fn write(&self, name: &str, text: &str) {
            fs::write(self.0.join(name), text).unwrap();
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn czech() -> usize {
        supported().iter().position(|language| language.code == "cs").unwrap()
    }

    #[test]
    fn the_list_comes_from_the_ui_and_starts_with_english() {
        let list = supported();
        assert_eq!(list[ENGLISH], Supported { code: "en".into(), name: "English".into(), locale: "en_US.UTF-8".into() });
        assert_eq!(list[czech()], Supported { code: "cs".into(), name: "Čeština".into(), locale: "cs_CZ.UTF-8".into() });
        let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/../ui/src/strings");
        for language in list {
            assert!(Path::new(directory).join(format!("{}.json", language.code)).is_file(), "{} has a string table", language.code);
        }
        assert_eq!(parse("not json"), vec![Supported { code: "en".into(), name: "English".into(), locale: "en_US.UTF-8".into() }]);
    }

    #[test]
    fn every_locale_is_generated_in_the_image() {
        let defconfig = fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../buildroot/configs/wallview_defconfig")).unwrap();
        let generated = defconfig.lines().find_map(|line| line.strip_prefix("BR2_GENERATE_LOCALE=")).unwrap().trim_matches('"');
        for language in supported() {
            assert!(generated.split_whitespace().any(|locale| locale == language.locale), "{} in BR2_GENERATE_LOCALE", language.locale);
        }
    }

    #[test]
    fn the_select_offers_automatic_and_every_language_by_its_own_name() {
        let labels: Vec<&str> = Choice::all().into_iter().map(Choice::label).collect();
        assert_eq!(labels[..3], ["Automatic", "English", "Čeština"]);
        for choice in Choice::all() {
            assert_eq!(Choice::from_label(choice.label()), Some(choice));
            assert_eq!(Choice::from_key(choice.key()), Some(choice));
        }
        assert_eq!(Choice::from_label("Czech"), None);
        assert_eq!(Choice::from_key("de"), None);
    }

    #[test]
    fn home_assistant_languages_match_the_whole_tag_then_the_language() {
        assert_eq!(resolve("cs"), czech());
        assert_eq!(resolve("CS"), czech());
        assert_eq!(resolve("cs-CZ"), czech());
        assert_eq!(resolve("cs_CZ"), czech());
        assert_eq!(resolve("en-GB"), ENGLISH);
        assert_eq!(resolve("de"), ENGLISH);
        assert_eq!(resolve("zh-Hant"), ENGLISH);
        assert_eq!(resolve("csb"), ENGLISH);
        assert_eq!(resolve(""), ENGLISH);
    }

    #[test]
    fn only_short_language_tags_are_taken() {
        for tag in ["cs", "en-GB", "zh-Hant", "pt_BR", "es-419"] {
            assert!(valid_tag(tag), "{tag}");
        }
        for tag in ["", "cs;rm -rf", "cs CZ", "cs\n", "cs.UTF-8", &"a".repeat(36)] {
            assert!(!valid_tag(tag), "{tag:?}");
        }
    }

    #[test]
    fn a_new_panel_is_automatic_and_waits_for_home_assistant() {
        let directory = Directory::new("automatic");
        let language = directory.language();
        assert_eq!(language.choice(), Choice::Automatic);
        assert_eq!(language.code(), "en");
        assert!(!language.enforce());
        assert_eq!(directory.read("language"), None);
        assert!(language.home_assistant("cs-CZ"));
        assert_eq!(directory.read("language").as_deref(), Some("cs_CZ.UTF-8"));
        assert_eq!(language.code(), "cs");
        assert!(!language.home_assistant("cs"));
        assert!(language.home_assistant("de"));
        assert_eq!(directory.read("language").as_deref(), Some("en_US.UTF-8"));
        assert!(!language.home_assistant("cs;rm"));
        assert_eq!(directory.read("language").as_deref(), Some("en_US.UTF-8"));
        assert_eq!(directory.read("language-choice"), None);
    }

    #[test]
    fn a_fixed_choice_wins_over_home_assistant_and_is_kept() {
        let directory = Directory::new("fixed");
        let language = directory.language();
        let before = language.changes();
        assert!(language.select(Choice::Fixed(czech())));
        assert!(language.changes() > before);
        assert_eq!(directory.read("language-choice").as_deref(), Some("cs"));
        assert_eq!(directory.read("language").as_deref(), Some("cs_CZ.UTF-8"));
        assert!(!language.home_assistant("en"));
        assert_eq!(directory.read("language").as_deref(), Some("cs_CZ.UTF-8"));
        assert!(!language.select(Choice::Fixed(czech())));
        let reloaded = directory.language();
        assert_eq!(reloaded.choice(), Choice::Fixed(czech()));
        assert!(language.select(Choice::Automatic));
        assert_eq!(directory.read("language-choice").as_deref(), Some("automatic"));
        assert_eq!(directory.read("language").as_deref(), Some("en_US.UTF-8"));
    }

    #[test]
    fn automatic_without_home_assistant_keeps_the_last_language() {
        let directory = Directory::new("keeps");
        directory.write("language", "cs_CZ.UTF-8\n");
        let language = directory.language();
        assert!(!language.select(Choice::Automatic));
        assert_eq!(directory.read("language").as_deref(), Some("cs_CZ.UTF-8"));
        assert_eq!(language.code(), "cs");
    }

    #[test]
    fn a_hand_written_file_is_corrected_to_the_fixed_choice() {
        let directory = Directory::new("hand-written");
        directory.write("language-choice", "cs\n");
        directory.write("language", "cs\n");
        let language = directory.language();
        assert_eq!(language.code(), "cs");
        assert!(language.enforce());
        assert_eq!(directory.read("language").as_deref(), Some("cs_CZ.UTF-8"));
        directory.write("language-choice", "klingon\n");
        assert_eq!(directory.language().choice(), Choice::Automatic);
    }

    #[test]
    fn an_unknown_language_in_the_file_reads_as_english() {
        let directory = Directory::new("unknown");
        directory.write("language", "de_DE.UTF-8\n");
        assert_eq!(directory.language().code(), "en");
        directory.write("language", "C.UTF-8\n");
        assert_eq!(directory.language().code(), "en");
    }
}
