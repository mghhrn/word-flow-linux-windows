//! The user's choices, as they are written to the settings file. Nothing dictated is ever stored here.

use crate::audio::Microphone;
use crate::catalogue::{FALLBACK_LANGUAGE, PREINSTALLED_LANGUAGES};
use crate::insertion::{InsertionMethod, single_line};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The key you hold to dictate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum HoldKey {
    #[default]
    RightCtrl,
    RightAlt,
    Menu,
    Pause,
    ScrollLock,
    F13,
    Copilot,
    /// The system's own code for a key the user chose by pressing it.
    Other(u16),
}

impl HoldKey {
    /// What Settings offers, besides "Other…".
    pub const OFFERED: [HoldKey; 7] = [
        HoldKey::RightCtrl,
        HoldKey::RightAlt,
        HoldKey::Menu,
        HoldKey::Pause,
        HoldKey::ScrollLock,
        HoldKey::F13,
        HoldKey::Copilot,
    ];

    /// `None` for a key the user recorded: only the system knows what it is called.
    pub fn name(self) -> Option<&'static str> {
        Some(match self {
            HoldKey::RightCtrl => "Right Ctrl",
            HoldKey::RightAlt => "Right Alt",
            HoldKey::Menu => "Menu",
            HoldKey::Pause => "Pause",
            HoldKey::ScrollLock => "Scroll Lock",
            HoldKey::F13 => "F13",
            HoldKey::Copilot => "Copilot",
            HoldKey::Other(_) => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub hold_key: HoldKey,
    pub microphone: Microphone,
    pub plays_sounds: bool,
    pub language: String,
    /// Cycles through the installed languages. `None` when turned off.
    pub language_shortcut: Option<String>,
    /// Languages dictated in so far. The overlay names the language once there are two.
    pub used_languages: BTreeSet<String>,
    /// The languages in use whose files come with the app, besides English. Persian is here until the user removes it.
    pub added_languages: BTreeSet<String>,
    pub words: Vec<String>,
    /// App to insertion method, for apps that do not use the default.
    pub app_methods: BTreeMap<String, InsertionMethod>,
    pub has_finished_setup: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            hold_key: HoldKey::default(),
            microphone: Microphone::default(),
            plays_sounds: false,
            language: FALLBACK_LANGUAGE.into(),
            language_shortcut: Some("<Control><Alt>l".into()),
            used_languages: BTreeSet::new(),
            added_languages: PREINSTALLED_LANGUAGES.map(String::from).into(),
            words: Vec::new(),
            app_methods: BTreeMap::new(),
            has_finished_setup: false,
        }
    }
}

impl Settings {
    /// `None` when the file cannot be understood. The caller sets it aside and uses the defaults.
    pub fn from_json(text: &str) -> Option<Settings> {
        serde_json::from_str(text).ok()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("settings can always be written")
    }

    pub fn method(&self, app: Option<&str>) -> InsertionMethod {
        app.and_then(|app| self.app_methods.get(app)).copied().unwrap_or_default()
    }

    /// Newest first. Replaces the same word in another case. Returns false for an empty one.
    pub fn add_word(&mut self, word: &str) -> bool {
        // One line, because the engine gets all words in one string.
        let word = single_line(word).split_whitespace().collect::<Vec<_>>().join(" ");
        if word.is_empty() {
            return false;
        }
        let same = word.to_lowercase();
        self.words.retain(|old| old.to_lowercase() != same);
        self.words.insert(0, word);
        true
    }

    pub fn remove_word(&mut self, word: &str) {
        self.words.retain(|old| old != word);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persian_is_there_until_it_is_removed() {
        let mut settings = Settings::from_json("{}").unwrap();
        assert_eq!(settings.added_languages, ["fa".to_string()].into());
        settings.added_languages.clear();
        assert_eq!(Settings::from_json(&settings.to_json()), Some(settings));
    }

    #[test]
    fn the_microphone_of_the_system_until_another_is_chosen() {
        assert_eq!(Settings::from_json("{}").unwrap().microphone, Microphone::System);
        let chosen = Settings { microphone: Microphone::BuiltIn, ..Default::default() };
        assert_eq!(Settings::from_json(&chosen.to_json()), Some(chosen));
    }

    #[test]
    fn choices_are_remembered() {
        let changed = Settings {
            hold_key: HoldKey::Other(99),
            microphone: Microphone::Device("alsa_input.usb".into()),
            added_languages: ["uk", "ru"].map(String::from).into(),
            language_shortcut: None,
            app_methods: [("org.example".to_string(), InsertionMethod::PasteInTerminal)].into(),
            ..Default::default()
        };
        assert_eq!(Settings::from_json(&changed.to_json()), Some(changed));
    }

    #[test]
    fn words_are_newest_first_without_duplicates() {
        let mut settings = Settings::default();
        for word in ["Kubernetes", "Zürich", " kubernetes ", "", "  \n", "two\nwords"] {
            settings.add_word(word);
        }
        assert_eq!(settings.words, ["two words", "kubernetes", "Zürich"]);
        settings.add_word("ZÜRICH");
        settings.remove_word("two words");
        assert_eq!(settings.words, ["ZÜRICH", "kubernetes"]);
    }

    #[test]
    fn missing_keys_get_their_defaults() {
        let settings = Settings::from_json(r#"{"language": "fa", "unknown": 1}"#).unwrap();
        assert_eq!(settings, Settings { language: "fa".into(), ..Default::default() });
    }

    #[test]
    fn unreadable_settings_are_noticed() {
        assert_eq!(Settings::from_json("{\"language\": "), None);
        assert_eq!(Settings::from_json(r#"{"holdKey": "capsLock"}"#), None);
    }

    #[test]
    fn the_keys_have_the_agreed_names() {
        let json: serde_json::Value = serde_json::from_str(&Settings::default().to_json()).unwrap();
        let mut names: Vec<_> = json.as_object().unwrap().keys().map(String::as_str).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "addedLanguages",
                "appMethods",
                "hasFinishedSetup",
                "holdKey",
                "language",
                "languageShortcut",
                "microphone",
                "playsSounds",
                "usedLanguages",
                "words"
            ]
        );
    }
}
