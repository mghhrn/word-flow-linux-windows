//! What every way of inserting text has in common.

use crate::joiner;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use unicode_segmentation::UnicodeSegmentation;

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

/// How long dictated text stays on the clipboard, counted from the paste shortcut. `since_read` is the time since an app
/// last read it. Something else may look at the clipboard first, so the app in front always gets a moment.
pub fn is_loan_over(waited: Duration, since_read: Option<Duration>) -> bool {
    const LEAST: Duration = Duration::from_millis(400);
    const QUIET: Duration = Duration::from_millis(150);
    waited >= LONGEST_LOAN || (waited >= LEAST && since_read.is_some_and(|time| time >= QUIET))
}

pub const LONGEST_LOAN: Duration = Duration::from_millis(1500);
/// More than this is not copied back and forth when the clipboard is borrowed.
pub const LARGEST_CLIPBOARD: usize = 64 << 20;

/// Pieces of at most `limit` UTF-16 units for typing. Never cuts through a character, even one made of several parts,
/// unless it is longer than the limit by itself.
pub fn chunks(text: &str, limit: usize) -> Vec<&str> {
    let units = |text: &str| text.encode_utf16().count();
    let mut chunks = Vec::new();
    let (mut start, mut size) = (0, 0);
    for (at, character) in text.grapheme_indices(true) {
        let more = units(character);
        if size > 0 && size + more > limit {
            chunks.push(&text[start..at]);
            (start, size) = (at, 0);
        }
        size += more;
    }
    if size > 0 {
        chunks.push(&text[start..]);
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clipboard_comes_back_after_it_was_read() {
        let ms = Duration::from_millis;
        assert!(!is_loan_over(ms(399), Some(ms(390))));
        assert!(is_loan_over(ms(400), Some(ms(150))));
        assert!(!is_loan_over(ms(900), Some(ms(149))));
        assert!(!is_loan_over(ms(1499), None));
        assert!(is_loan_over(ms(1500), None));
        assert!(is_loan_over(ms(1500), Some(ms(1))));
    }

    #[test]
    fn typing_never_cuts_through_a_character() {
        assert_eq!(chunks("abcdef", 4), ["abcd", "ef"]);
        // A family of four and a flag: several code points each.
        let family = "👨‍👩‍👧‍👦";
        assert_eq!(chunks(&format!("ab{family}🇮🇷"), 12), ["ab", family, "🇮🇷"]);
        assert!(chunks("", 20).is_empty());
        let text = "سلام دنیا، می\u{200c}خواهم 😀 تایپ کنم";
        assert_eq!(chunks(text, 5).concat(), text);
    }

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
