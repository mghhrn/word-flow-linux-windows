//! The rows of the Languages tab, in the order and with the words that every system shows.

use crate::catalogue::{Language, Pack};
use crate::choices::Choices;
use crate::languages::PackState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowAction {
    Select,
    /// The file is here already.
    Add,
    Download,
    TryAgain,
    Cancel,
}

impl RowAction {
    pub fn label(self) -> &'static str {
        match self {
            RowAction::Select => "Select",
            RowAction::Add => "Add",
            RowAction::Download => "Download",
            RowAction::TryAgain => "Try Again",
            RowAction::Cancel => "Cancel",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub language: Language,
    pub state: PackState,
    /// `None` for the language in use.
    pub action: Option<RowAction>,
    pub can_remove: bool,
    /// The native name, the size, what else comes with it, or what went wrong.
    pub detail: String,
}

impl Row {
    pub fn is_installed(&self) -> bool {
        self.state == PackState::Installed
    }
}

/// The languages that match, installed ones first, each part sorted by name.
pub fn rows(choices: &Choices, query: &str) -> Vec<Row> {
    let query = query.trim();
    let active = choices.language();
    let packs = &choices.languages.catalogue().packs;
    let mut rows: Vec<Row> = packs
        .iter()
        .flat_map(|pack| pack.languages.iter().map(move |language| (pack, language)))
        .filter(|(_, language)| query.is_empty() || language.matches(query))
        .map(|(pack, language)| row(choices, pack, language, *language == active))
        .collect();
    rows.sort_by(|a, b| (!a.is_installed(), &a.language.name).cmp(&(!b.is_installed(), &b.language.name)));
    rows
}

fn row(choices: &Choices, pack: &Pack, language: &Language, is_active: bool) -> Row {
    let is_optional = choices.languages.is_optional(language);
    let state = choices.languages.state(language);
    let action = match state {
        PackState::Installed => (!is_active).then_some(RowAction::Select),
        PackState::Available if is_optional => Some(RowAction::Add),
        PackState::Available => Some(RowAction::Download),
        PackState::Downloading(_) => Some(RowAction::Cancel),
        PackState::Failed(_) => Some(RowAction::TryAgain),
    };
    let can_remove = state == PackState::Installed && (is_optional || !pack.is_bundled());
    Row { language: language.clone(), state, action, can_remove, detail: detail(pack, language, state, is_optional) }
}

fn detail(pack: &Pack, language: &Language, state: PackState, is_optional: bool) -> String {
    let mut parts = Vec::new();
    if language.native_name != language.name {
        // The mark keeps the numbers after a name from right to left in their place.
        let is_from_the_right = language.native_name.chars().any(|c| matches!(c, '\u{590}'..='\u{8FF}'));
        parts.push(format!("{}{}", language.native_name, if is_from_the_right { "\u{200E}" } else { "" }));
    }
    let size = format!("{:.0} MB", pack.size as f64 / 1e6);
    match state {
        PackState::Failed(error) => return error.message().into(),
        PackState::Downloading(done) => parts.push(format!("Downloading, {:.0}%", done * 100.0)),
        PackState::Installed if pack.is_bundled() => parts.push("Built in".into()),
        PackState::Installed => parts.push(size),
        PackState::Available if is_optional => parts.push("No download needed".into()),
        PackState::Available => {
            parts.push(size);
            let others: Vec<&Language> = pack.languages.iter().filter(|other| *other != language).collect();
            if !others.is_empty() {
                parts.push(format!("Includes {}", names(&others)));
            }
        }
    }
    parts.join(" · ")
}

/// "A", "A and B", "A, B and C" or "A, B and 4 more".
pub fn names(languages: &[&Language]) -> String {
    let names: Vec<&str> = languages.iter().map(|language| language.name.as_str()).collect();
    match names.as_slice() {
        [] => String::new(),
        [only] => (*only).into(),
        [first, second] => format!("{first} and {second}"),
        [first, second, third] => format!("{first}, {second} and {third}"),
        [first, second, ..] => format!("{first}, {second} and {} more", names.len() - 2),
    }
}

/// The question before a downloaded pack is removed. It names every language, because they all go.
pub fn removal_question(pack: &Pack) -> (String, &'static str) {
    let all: Vec<&str> = pack.languages.iter().map(|language| language.name.as_str()).collect();
    let all = match all.split_last() {
        Some((last, [])) => last.to_string(),
        Some((last, others)) => format!("{} and {last}", others.join(", ")),
        None => String::new(),
    };
    let about = if pack.languages.len() > 1 {
        "They share one download. You can download it again at any time."
    } else {
        "You can download it again at any time."
    };
    (format!("Remove {all}?"), about)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalogue::Catalogue;
    use crate::choices::tests::{choices, language};
    use crate::settings::Settings;

    fn find(rows: &[Row], code: &str) -> Row {
        rows.iter().find(|row| row.language.code == code).unwrap().clone()
    }

    #[test]
    fn installed_first_then_by_name() {
        let (choices, _) = choices(Settings::default(), &["fr-de"]);
        let rows = rows(&choices, "");
        assert_eq!(rows.len(), 94);
        let names: Vec<&str> = rows.iter().map(|row| row.language.name.as_str()).collect();
        assert_eq!(names[..4], ["English", "French", "German", "Persian"]);
        assert!(names[4..].is_sorted());
        assert!(rows[..4].iter().all(Row::is_installed) && !rows[4].is_installed());
    }

    #[test]
    fn each_row_offers_what_makes_sense() {
        let (choices, _) = choices(Settings::default(), &["fr-de"]);
        let all = rows(&choices, "");
        let offer = |code: &str| {
            let row = find(&all, code);
            (row.action, row.can_remove, row.detail)
        };
        assert_eq!(offer("en"), (None, false, "Built in".into()));
        assert_eq!(offer("fa"), (Some(RowAction::Select), true, "فارسی\u{200E} · Built in".into()));
        assert_eq!(offer("uk"), (Some(RowAction::Add), false, "Українська · No download needed".into()));
        assert!(offer("de").1 && offer("de").2.starts_with("Deutsch · ") && offer("de").2.ends_with(" MB"));
        let spanish = offer("es");
        assert_eq!((spanish.0, spanish.1), (Some(RowAction::Download), false));
        assert_eq!(spanish.2, "Español · 32 MB · Includes Italian and Portuguese");
        choices.remove(&language("fa"));
        assert_eq!(find(&rows(&choices, ""), "fa").action, Some(RowAction::Add));
    }

    #[test]
    fn a_broken_language_says_what_to_do() {
        let (choices, _) = choices(Settings { language: "de".into(), ..Default::default() }, &["fr-de"]);
        choices.model_failed(&choices.model());
        let row = find(&rows(&choices, "german"), "de");
        assert_eq!(row.action, Some(RowAction::TryAgain));
        assert_eq!(row.detail, "This language is damaged. Download it again.");
    }

    #[test]
    fn search_ignores_spaces_around_it() {
        let (choices, _) = choices(Settings::default(), &[]);
        assert_eq!(rows(&choices, "  espanol ").len(), 1);
        assert!(rows(&choices, "zzz").is_empty());
    }

    #[test]
    fn the_question_names_every_language() {
        let catalogue = Catalogue::shared();
        let (question, about) = removal_question(catalogue.pack_containing("de").unwrap());
        assert_eq!(question, "Remove French and German?");
        assert!(about.starts_with("They share"));
        for pack in &catalogue.packs {
            let (question, _) = removal_question(pack);
            assert!(pack.languages.iter().all(|language| question.contains(&language.name)));
        }
        let some: Vec<&Language> = catalogue.languages().take(5).collect();
        assert!(names(&some).ends_with("and 3 more"));
    }
}
