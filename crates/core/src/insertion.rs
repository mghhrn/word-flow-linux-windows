//! What every way of inserting text has in common.

use crate::joiner;
use serde::{Deserialize, Serialize};

/// How text reaches an app. Each system offers some of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum InsertionMethod {
    /// Linux: direct where a text field has announced itself, otherwise paste.
    #[default]
    Automatic,
    Direct,
    Paste,
    PasteInTerminal,
    /// Windows: typed as characters.
    Type,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InsertionResult {
    Inserted,
    /// Sent, but the app gives no receipt. Counts as inserted, and is never tried again: that could insert it twice.
    Unconfirmed,
    /// A password field or system prompt is active.
    Secure,
    /// The app did not take the text.
    Ignored,
}

pub trait TextInserter: Send {
    /// Returns when the text was delivered or given up. May wait for the hold key to be released.
    fn insert(&mut self, text: &str, language: &str, method: InsertionMethod) -> InsertionResult;
}

/// Whether dictated text needs a space to separate it from what is already there. `before` is the character left of the
/// cursor, empty at the start of a field, `None` when unknown. `continuing` says that the last dictation went into the
/// same app and the user has not typed since.
pub fn needs_space(before: Option<&str>, continuing: bool, text: &str, language: &str) -> bool {
    let is_word = |c: char| c.is_alphabetic() || c.is_numeric();
    if !joiner::uses_spaces(language) || !text.chars().next().is_some_and(is_word) {
        return false;
    }
    match before.map(|before| before.chars().next_back()) {
        None => continuing,
        Some(None) => false,
        Some(Some(last)) => is_word(last) || ".,!?;:…)]}%。؟،؛।”»".contains(last),
    }
}

/// Line breaks, tabs and other control characters become single spaces: a Return could send a message or run a command.
/// Invisible joiners stay, because Persian and Indian languages need them inside words.
pub fn single_line(text: &str) -> String {
    let is_separator = |c: char| c.is_control() || c == '\u{2028}' || c == '\u{2029}';
    text.split(is_separator).filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_before_continued_text() {
        assert!(needs_space(Some("."), false, "Next", "en"));
        assert!(needs_space(Some("a"), false, "Next", "en"));
        assert!(!needs_space(Some(""), true, "Next", "en"));
        assert!(!needs_space(Some(" "), true, "Next", "en"));
        assert!(!needs_space(Some("("), true, "Next", "en"));
        assert!(!needs_space(Some("\n"), true, "Next", "en"));
        assert!(needs_space(None, true, "Next", "en"));
        assert!(!needs_space(None, false, "Next", "en"));
        assert!(!needs_space(Some("。"), true, "再见", "zh-Hans"));
    }

    #[test]
    fn inserted_text_never_contains_return() {
        assert_eq!(single_line("one\ntwo\r\nthree\u{2028}four\tfive\u{3}"), "one two three four five");
        assert_eq!(single_line("\n\r\u{1b}\u{85}\u{7f}"), "");
    }

    #[test]
    fn persian_half_spaces_survive() {
        assert_eq!(single_line("می\u{200c}خواهم"), "می\u{200c}خواهم");
    }
}
