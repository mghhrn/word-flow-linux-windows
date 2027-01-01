//! What the user chose and which languages are here, kept in step with each other.

use crate::catalogue::{FALLBACK_LANGUAGE, Language, Pack};
use crate::dictation::{DictationPlan, Notice};
use crate::languages::{LanguageStore, PackState};
use crate::settings::Settings;
use crate::speech::SpeechModel;
use std::sync::Mutex;

pub struct Choices {
    pub languages: LanguageStore,
    settings: Mutex<Settings>,
    save: Box<dyn Fn(&Settings) + Send + Sync>,
}

impl Choices {
    /// `save` is called after every change, from any thread.
    pub fn new(
        settings: Settings,
        languages: LanguageStore,
        save: impl Fn(&Settings) + Send + Sync + 'static,
    ) -> Choices {
        Choices { languages, settings: Mutex::new(settings), save: Box::new(save) }
    }

    pub fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    /// Takes effect at once. Nothing is written if nothing changed.
    pub fn change(&self, change: impl FnOnce(&mut Settings)) {
        let mut settings = self.settings.lock().unwrap();
        let before = settings.clone();
        change(&mut settings);
        if *settings != before {
            (self.save)(&settings);
        }
    }

    /// The language to dictate in.
    pub fn language(&self) -> Language {
        let catalogue = self.languages.catalogue();
        let code = self.settings.lock().unwrap().language.clone();
        catalogue.language(&code).or_else(|| catalogue.language(FALLBACK_LANGUAGE)).expect("English is there").clone()
    }

    pub fn model(&self) -> SpeechModel {
        let pack = self.languages.catalogue().pack_containing(&self.language().code);
        self.languages.model(pack.expect("every language has a pack"))
    }

    pub fn select(&self, language: &Language) {
        self.change(|settings| settings.language = language.code.clone());
    }

    /// Selects the next installed language, in alphabetical order.
    pub fn select_next(&self) -> Language {
        let installed = self.languages.installed_languages();
        let current = self.language();
        let next = installed.iter().position(|language| *language == current).map_or(0, |index| index + 1);
        let next = installed[next % installed.len()].clone();
        self.select(&next);
        next
    }

    /// For a language whose file came with the app.
    pub fn add(&self, language: &Language) {
        self.languages.add(language);
        self.change(|settings| settings.added_languages = self.languages.added());
    }

    /// The opposite of `add`. Returns what to tell the user if the active language is gone.
    pub fn remove(&self, language: &Language) -> Option<Notice> {
        if !self.languages.is_optional(language) {
            return None;
        }
        let was_active = self.language() == *language;
        self.languages.remove_added(language);
        self.change(|settings| settings.added_languages = self.languages.added());
        was_active.then(|| self.fall_back(Notice::LanguageRemoved, &language.name))
    }

    /// Deletes a downloaded pack with every language in it.
    pub fn remove_pack(&self, pack: &Pack) -> Option<Notice> {
        let active = self.language();
        self.languages.remove(pack);
        let is_gone = self.languages.pack_state(pack) != PackState::Installed;
        (is_gone && pack.languages.contains(&active)).then(|| self.fall_back(Notice::LanguageRemoved, &active.name))
    }

    /// The engine could not use this model. Several waiting dictations can fail for the same reason: `None` after the
    /// first.
    pub fn model_failed(&self, model: &SpeechModel) -> Option<Notice> {
        let pack = self.languages.catalogue().packs.iter().find(|pack| pack.id == model.id)?;
        if pack.is_bundled() {
            return Some(Notice::AppDamaged);
        }
        self.languages.mark_damaged(pack);
        let active = self.language();
        pack.languages.contains(&active).then(|| self.fall_back(Notice::LanguageDamaged, &active.name))
    }

    /// At startup: is the saved language still here?
    pub fn check_language(&self) -> Option<Notice> {
        let saved = self.settings.lock().unwrap().language.clone();
        match self.languages.catalogue().language(&saved) {
            Some(language) if self.languages.state(language) == PackState::Installed => None,
            Some(language) => Some(self.fall_back(Notice::LanguageMissing, &language.name)),
            None => Some(self.fall_back(Notice::LanguageMissing, &saved)),
        }
    }

    fn fall_back(&self, notice: impl FnOnce(String) -> Notice, name: &str) -> Notice {
        self.change(|settings| settings.language = FALLBACK_LANGUAGE.into());
        notice(name.into())
    }

    /// The plan for a dictation that starts now.
    pub fn plan(&self) -> DictationPlan {
        let language = self.language().code;
        let model = self.model();
        self.change(|settings| {
            settings.used_languages.insert(language.clone());
        });
        let settings = self.settings();
        DictationPlan { microphone: settings.microphone, language, model, words: settings.words }
    }

    /// For the capsule: names the language once two have been used, and is empty before.
    pub fn label(&self) -> String {
        if self.settings.lock().unwrap().used_languages.len() > 1 {
            self.language().short_code()
        } else {
            String::new()
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::catalogue::Catalogue;
    use crate::languages::{Cancellation, InstallError, Interruption, PackDownloader, PackStorage};
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use std::sync::Arc;

    /// A disk and a network that exist only in memory.
    #[derive(Clone, Default)]
    pub(crate) struct Fakes(pub(crate) Arc<Mutex<BTreeSet<String>>>);

    impl PackDownloader for Fakes {
        fn download(&self, _: &str, _: &dyn Fn(f64), _: &Cancellation) -> Result<PathBuf, Interruption> {
            Ok("/none".into())
        }
    }

    impl PackStorage for Fakes {
        fn file(&self, pack: &Pack) -> PathBuf {
            PathBuf::from("/downloaded").join(pack.file_name())
        }
        fn is_installed(&self, pack: &Pack) -> bool {
            self.0.lock().unwrap().contains(&pack.id)
        }
        fn remove_leftovers(&self) {}
        fn check_space(&self, _: &Pack) -> Result<(), InstallError> {
            Ok(())
        }
        fn install(&self, _: PathBuf, pack: &Pack, _: &Cancellation) -> Result<(), Interruption> {
            self.0.lock().unwrap().insert(pack.id.clone());
            Ok(())
        }
        fn remove(&self, pack: &Pack) {
            self.0.lock().unwrap().remove(&pack.id);
        }
    }

    pub(crate) fn choices(settings: Settings, installed: &[&str]) -> (Choices, Arc<Mutex<Vec<Settings>>>) {
        let fakes = Fakes(Arc::new(Mutex::new(installed.iter().map(|id| id.to_string()).collect())));
        let languages = LanguageStore::new(
            Catalogue::shared().clone(),
            "/app".into(),
            settings.added_languages.clone(),
            Box::new(fakes.clone()),
            Box::new(fakes),
            Box::new(|| {}),
        );
        let saved = Arc::new(Mutex::new(Vec::new()));
        let saves = saved.clone();
        (Choices::new(settings, languages, move |settings| saves.lock().unwrap().push(settings.clone())), saved)
    }

    pub(crate) fn language(code: &str) -> Language {
        Catalogue::shared().language(code).unwrap().clone()
    }

    fn pack(code: &str) -> Pack {
        Catalogue::shared().pack_containing(code).unwrap().clone()
    }

    fn speaking(code: &str) -> Settings {
        Settings { language: code.into(), ..Default::default() }
    }

    #[test]
    fn the_shortcut_goes_round_the_installed_languages() {
        let (choices, _) = choices(Settings::default(), &["fr-de"]);
        let round: Vec<String> = (0..5).map(|_| choices.select_next().name).collect();
        assert_eq!(round, ["French", "German", "Persian", "English", "French"]);
        assert_eq!(choices.settings().language, "fr");
    }

    #[test]
    fn persian_is_removed_and_added_without_a_download() {
        let (choices, saved) = choices(speaking("fa"), &[]);
        let persian = language("fa");
        assert_eq!(choices.remove(&persian), Some(Notice::LanguageRemoved("Persian".into())));
        assert_eq!(choices.language().code, "en");
        assert!(saved.lock().unwrap().last().unwrap().added_languages.is_empty());
        choices.add(&persian);
        assert_eq!(choices.settings().added_languages, ["fa".to_string()].into());
        assert_eq!(choices.language().code, "en", "adding does not select");
        assert_eq!(choices.remove(&persian), None, "it was not in use");
    }

    #[test]
    fn english_cannot_be_removed() {
        let (choices, _) = choices(Settings::default(), &[]);
        assert_eq!(choices.remove(&language("en")), None);
        assert_eq!(choices.remove_pack(&pack("en")), None);
        assert_eq!(choices.languages.state(&language("en")), PackState::Installed);
    }

    #[test]
    fn removing_a_pack_takes_every_language_in_it() {
        let (choices, _) = choices(speaking("de"), &["fr-de"]);
        assert_eq!(choices.remove_pack(&pack("fr")), Some(Notice::LanguageRemoved("German".into())));
        assert_eq!(choices.language().code, "en");
        assert_eq!(choices.languages.state(&language("fr")), PackState::Available);
    }

    #[test]
    fn a_missing_language_is_noticed_at_startup() {
        let check = |code: &str, installed: &[&str]| choices(speaking(code), installed).0.check_language();
        assert_eq!(check("de", &[]), Some(Notice::LanguageMissing("German".into())));
        assert_eq!(check("xx", &[]), Some(Notice::LanguageMissing("xx".into())));
        assert_eq!(check("de", &["fr-de"]), None);
        assert_eq!(check("fa", &[]), None);
        assert_eq!(check("en", &[]), None);
        let without = Settings { added_languages: BTreeSet::new(), ..speaking("fa") };
        assert_eq!(choices(without, &[]).0.check_language(), Some(Notice::LanguageMissing("Persian".into())));
    }

    #[test]
    fn a_damaged_language_is_said_once() {
        let (choices, _) = choices(speaking("de"), &["fr-de"]);
        let model = choices.model();
        assert_eq!(choices.model_failed(&model), Some(Notice::LanguageDamaged("German".into())));
        assert_eq!(choices.model_failed(&model), None);
        assert_eq!(choices.languages.state(&language("de")), PackState::Failed(InstallError::Damaged));
        assert_eq!(choices.model_failed(&choices.model()), Some(Notice::AppDamaged));
    }

    #[test]
    fn a_plan_is_fixed_and_the_language_is_named_after_two() {
        let settings = Settings { words: vec!["Kubernetes".into()], ..Default::default() };
        let (choices, saved) = choices(settings, &[]);
        let plan = choices.plan();
        assert_eq!((plan.language.as_str(), plan.model.file), ("en", PathBuf::from("/app").join("en-ru-uk.tzf")));
        assert_eq!(plan.words, ["Kubernetes"]);
        assert_eq!(choices.label(), "");
        choices.plan();
        assert_eq!(saved.lock().unwrap().len(), 1, "nothing new, so nothing is written");
        choices.select(&language("fa"));
        assert_eq!(choices.plan().model.id, "fa");
        assert_eq!(choices.label(), "FA");
    }
}
