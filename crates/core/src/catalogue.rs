//! Every language the app knows. `catalogue.json` is written by scripts/generate-catalogue.py.

use serde::Deserialize;
use std::sync::LazyLock;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Language {
    pub code: String,
    pub name: String,
    pub native_name: String,
}

impl Language {
    /// Ignores case and accents.
    pub fn matches(&self, query: &str) -> bool {
        let query = plain(query);
        plain(&self.name).contains(&query)
            || plain(&self.native_name).contains(&query)
            || plain(&self.code).starts_with(&query)
    }

    /// A short form for the overlay, such as "EN" or "AR-EG".
    pub fn short_code(&self) -> String {
        self.code.to_uppercase()
    }
}

fn plain(text: &str) -> String {
    text.nfd().filter(|c| !is_combining_mark(*c)).collect::<String>().to_lowercase()
}

/// One downloadable file, holding one or more languages.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Pack {
    pub id: String,
    /// Of the gzipped download, in bytes.
    pub size: u64,
    pub sha256: String,
    pub languages: Vec<Language>,
}

impl Pack {
    pub fn file_name(&self) -> String {
        format!("{}.tzf", self.id)
    }

    pub fn is_bundled(&self) -> bool {
        BUNDLED_PACKS.contains(&self.id.as_str())
    }
}

/// Installed with the app on every system. scripts/fetch-engine.sh gets the files.
pub const BUNDLED_PACKS: [&str; 2] = ["en-ru-uk", "fa"];
/// Installed from the start, besides English. The user can remove these, and add them back without a download.
pub const PREINSTALLED_LANGUAGES: [&str; 1] = ["fa"];
pub const FALLBACK_LANGUAGE: &str = "en";

#[derive(Clone, Debug, Deserialize)]
pub struct Catalogue {
    pub revision: String,
    pub packs: Vec<Pack>,
}

static SHARED: LazyLock<Catalogue> =
    LazyLock::new(|| serde_json::from_str(include_str!("catalogue.json")).expect("the catalogue is valid"));

impl Catalogue {
    pub fn shared() -> &'static Catalogue {
        &SHARED
    }

    pub fn languages(&self) -> impl Iterator<Item = &Language> {
        self.packs.iter().flat_map(|pack| &pack.languages)
    }

    pub fn language(&self, code: &str) -> Option<&Language> {
        self.languages().find(|language| language.code == code)
    }

    pub fn pack_containing(&self, code: &str) -> Option<&Pack> {
        self.packs.iter().find(|pack| pack.languages.iter().any(|language| language.code == code))
    }

    pub fn download_url(&self, pack: &Pack) -> String {
        format!(
            "https://huggingface.co/TelegramMessenger/TinyASR/resolve/{}/models/{}.gz",
            self.revision,
            pack.file_name()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_language_appears_once() {
        let codes: Vec<_> = Catalogue::shared().languages().map(|l| &l.code).collect();
        assert_eq!(codes.iter().collect::<HashSet<_>>().len(), codes.len());
        assert_eq!(codes.len(), 94);
        assert_eq!(Catalogue::shared().packs.len(), 37);
    }

    #[test]
    fn entries_are_complete() {
        for pack in &Catalogue::shared().packs {
            assert!(pack.sha256.len() == 64 && pack.sha256.chars().all(|c| c.is_ascii_hexdigit()));
            assert!(pack.size > 20_000_000);
            assert!(!pack.languages.is_empty());
            assert!(pack.languages.iter().all(|l| !l.name.is_empty() && !l.native_name.is_empty()));
        }
    }

    #[test]
    fn chosen_packs() {
        let catalogue = Catalogue::shared();
        assert_eq!(catalogue.pack_containing("bn").unwrap().id, "bn");
        assert_eq!(catalogue.pack_containing("fa").unwrap().id, "fa");
        let bundled = catalogue.pack_containing("en").unwrap();
        assert!(bundled.is_bundled());
        assert_eq!(bundled.sha256, "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53");
        assert!(!catalogue.packs.iter().any(|pack| pack.id == "en-fa"));
    }

    #[test]
    fn preinstalled_languages_are_bundled() {
        let catalogue = Catalogue::shared();
        for id in BUNDLED_PACKS {
            assert!(catalogue.packs.iter().any(|pack| pack.id == id));
        }
        for code in PREINSTALLED_LANGUAGES {
            assert!(catalogue.pack_containing(code).unwrap().is_bundled());
        }
        assert!(!catalogue.pack_containing("de").unwrap().is_bundled());
    }

    #[test]
    fn download_address_is_pinned() {
        let catalogue = Catalogue::shared();
        assert_eq!(
            catalogue.download_url(catalogue.pack_containing("de").unwrap()),
            "https://huggingface.co/TelegramMessenger/TinyASR/resolve/0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239/models/fr-de.tzf.gz"
        );
    }

    #[test]
    fn search_matches_names_and_codes() {
        let found = |query: &str| -> Vec<&str> {
            Catalogue::shared().languages().filter(|l| l.matches(query)).map(|l| l.code.as_str()).collect()
        };
        assert_eq!(found("persian"), ["fa"]);
        assert_eq!(found("فارسی"), ["fa"]);
        assert_eq!(found("espanol"), ["es"]);
        assert!(found("DE").contains(&"de"));
        assert_eq!(found("ar-eg"), ["ar-EG"]);
        assert_eq!(found("arabic").len(), 12);
        assert!(found("zzz").is_empty());
    }
}
