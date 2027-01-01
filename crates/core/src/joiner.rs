//! Turns recognized words and pieces into one text.

use std::collections::HashSet;
use unicode_normalization::UnicodeNormalization;
use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};
use unicode_segmentation::UnicodeSegmentation;

/// A word as the engine reports it, with its time in seconds. `join` means it is written without a space before it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct RecognizedWord {
    pub text: String,
    pub start: f64,
    pub end: f64,
    pub join: bool,
}

impl RecognizedWord {
    fn middle(&self) -> f64 {
        (self.start + self.end) / 2.0
    }
}

/// Languages written without spaces between sentences or words.
const UNSPACED: [&str; 3] = ["zh", "yue", "ja"];

pub fn uses_spaces(language: &str) -> bool {
    let base = language.split(['-', '_']).find(|part| !part.is_empty()).unwrap_or(language);
    !UNSPACED.contains(&base.to_lowercase().as_str())
}

/// Joins two recognitions of steady speech that overlap around a cut: goes over from one to the other at a word both
/// of them heard. A word right on the cut would otherwise get lost or be there twice.
pub fn overlap(
    left: Vec<RecognizedWord>,
    right: Vec<RecognizedWord>,
    cut: f64,
) -> (Vec<RecognizedWord>, Vec<RecognizedWord>) {
    let mut best: Option<(usize, usize, f64)> = None;
    for (i, l) in left.iter().enumerate() {
        if (l.middle() - cut).abs() >= 1.5 || bare(&l.text).is_empty() {
            continue;
        }
        for (j, r) in right.iter().enumerate() {
            if (l.middle() - r.middle()).abs() >= 0.3 || bare(&l.text) != bare(&r.text) {
                continue;
            }
            let cost = (l.middle() - cut).abs() + 2.0 * (l.middle() - r.middle()).abs();
            if best.is_none_or(|(_, _, lowest)| cost < lowest) {
                best = Some((i, j, cost));
            }
        }
    }
    match best {
        Some((i, j, _)) => (left.into_iter().take(i + 1).collect(), right.into_iter().skip(j + 1).collect()),
        None => (
            left.into_iter().filter(|w| w.middle() < cut).collect(),
            right.into_iter().filter(|w| w.middle() >= cut).collect(),
        ),
    }
}

pub fn text(words: &[RecognizedWord], language: &str) -> String {
    let mut text = String::new();
    for word in words {
        if !text.is_empty() && !word.join && needs_space(&text, &word.text, language) {
            text.push(' ');
        }
        text.push_str(&word.text);
    }
    text
}

pub fn join<S: AsRef<str>>(pieces: &[S], language: &str) -> String {
    let mut text = String::new();
    for piece in pieces.iter().map(|p| p.as_ref().trim()).filter(|p| !p.is_empty()) {
        if !text.is_empty() && needs_space(&text, piece, language) {
            text.push(' ');
        }
        text.push_str(piece);
    }
    text
}

/// Passages meet at a longer pause, where the engine may have written "..." although a new sentence follows.
pub fn join_passages(passages: &[String], language: &str) -> String {
    let ended: Vec<String> = passages
        .iter()
        .enumerate()
        .map(|(i, passage)| match passages.get(i + 1) {
            Some(next) if passage.ends_with("...") => {
                let new_sentence = next.chars().next().is_some_and(char::is_uppercase);
                format!("{}{}", without_hesitation(passage), if new_sentence { "." } else { "" })
            }
            _ => passage.clone(),
        })
        .collect();
    join(&ended, language)
}

/// The whole recording has the better sentences, the pieces have every word. Takes the whole recording's text and puts
/// back the words that only the pieces have.
pub fn combine(pieces: &str, whole: &str, language: &str) -> String {
    if !separates_words(language) {
        return if length(whole, language) >= length(pieces, language) { whole } else { pieces }.to_string();
    }
    let split = |text: &str| -> Vec<String> { text.split(' ').filter(|w| !w.is_empty()).map(String::from).collect() };
    let (whole, pieces) = (split(whole), split(pieces));
    let bare_whole: Vec<String> = whole.iter().map(|w| bare(w)).collect();
    let bare_pieces: Vec<String> = pieces.iter().map(|w| bare(w)).collect();
    let (only_whole, only_pieces) = difference(&bare_whole, &bare_pieces);

    let mut result: Vec<String> = Vec::new();
    let (mut w, mut p) = (0, 0);
    while w < whole.len() || p < pieces.len() {
        // A stretch where the two disagree, up to the next word they share.
        let from_whole = (w..whole.len()).take_while(|i| only_whole.contains(i)).count();
        let from_pieces = (p..pieces.len()).take_while(|i| only_pieces.contains(i)).count();
        let spoken = |words: &[String]| words.iter().filter(|word| !word.is_empty()).count();
        if spoken(&bare_pieces[p..p + from_pieces]) > spoken(&bare_whole[w..w + from_whole]) {
            // The sentence may have ended just before the words that were lost.
            if p > 0
                && let Some(last) = result.last_mut()
                && !ends_in_punctuation(last)
                && bare(last) == bare_pieces[p - 1]
            {
                *last = without_hesitation(&pieces[p - 1]).to_string();
            }
            result.extend(
                pieces[p..p + from_pieces]
                    .iter()
                    .map(|word| without_hesitation(word).to_string())
                    .filter(|word| !word.is_empty()),
            );
        } else {
            result.extend_from_slice(&whole[w..w + from_whole]);
        }
        w += from_whole;
        p += from_pieces;
        if w < whole.len() && p < pieces.len() {
            result.push(whole[w].clone());
        }
        w += 1;
        p += 1;
    }
    result.join(" ")
}

/// Which positions only `old` has and which only `new` has. Often several answers are equally short. This follows the
/// steps of Swift's `difference(from:)` (stdlib/public/core/Diffing.swift, Apache 2.0), a Myers search that meets in the
/// middle, and so picks the same answer as the Mac app.
fn difference(old: &[String], new: &[String]) -> (HashSet<usize>, HashSet<usize>) {
    let (mut only_old, mut only_new) = (HashSet::new(), HashSet::new());
    let everything = Area { left: 0, top: 0, right: old.len() as isize, bottom: new.len() as isize };
    let mut open = vec![everything.shrunk(old, new)];
    while let Some(area) = open.pop() {
        let (edit, snake) = match (area.width(), area.height()) {
            (0, 0) => continue,
            (1, 0) => (Edit::Removal(area.left), None),
            (0, 1) => (Edit::Insertion(area.top), None),
            _ => {
                let (edit, snake) = area.middle_snake(old, new);
                (edit, Some(snake))
            }
        };
        match edit {
            Edit::Removal(at) => only_old.insert(at as usize),
            Edit::Insertion(at) => only_new.insert(at as usize),
        };
        if let Some(snake) = snake {
            open.push(Area { left: snake.right, top: snake.bottom, ..area }.shrunk(old, new));
            open.push(Area { right: snake.left, bottom: snake.top, ..area }.shrunk(old, new));
        }
    }
    (only_old, only_new)
}

#[derive(Clone, Copy)]
enum Edit {
    Removal(isize),
    Insertion(isize),
}

/// Part of the grid that has `old` along its width and `new` along its height.
#[derive(Clone, Copy)]
struct Area {
    left: isize,
    top: isize,
    right: isize,
    bottom: isize,
}

impl Area {
    fn width(&self) -> isize {
        self.right - self.left
    }

    fn height(&self) -> isize {
        self.bottom - self.top
    }

    /// Without the equal words at both ends.
    fn shrunk(mut self, old: &[String], new: &[String]) -> Area {
        let same = |x: isize, y: isize| old[x as usize] == new[y as usize];
        while self.left < self.right && self.top < self.bottom && same(self.left, self.top) {
            self.left += 1;
            self.top += 1;
        }
        while self.left < self.right && self.top < self.bottom && same(self.right - 1, self.bottom - 1) {
            self.right -= 1;
            self.bottom -= 1;
        }
        self
    }

    /// Searches from both corners at once. Returns the edit where the two searches meet and the area it covers,
    /// together with the equal words that follow it.
    fn middle_snake(&self, old: &[String], new: &[String]) -> (Edit, Area) {
        let same = |x: isize, y: isize| old[x as usize] == new[y as usize];
        let delta = self.width() - self.height();
        let is_odd = delta % 2 != 0;
        let size = self.width() + self.height();
        let at = |k: isize| (k + size) as usize;
        // How far right, and how far up, each diagonal was followed.
        let mut forward = vec![0; 2 * size as usize + 1];
        let mut backward = forward.clone();
        forward[at(1)] = self.left;
        backward[at(1)] = self.bottom;

        for depth in 0..=(size + 1) / 2 {
            for k in (-depth..=depth).rev().step_by(2) {
                let down = k == -depth || (k != depth && forward[at(k - 1)] < forward[at(k + 1)]);
                let left = if down { forward[at(k + 1)] } else { forward[at(k - 1)] };
                let mut right = if down { left } else { left + 1 };
                let mut bottom = self.top + (right - self.left) - k;
                let edit = if down { Edit::Insertion(bottom - 1) } else { Edit::Removal(left) };
                let top = if depth == 0 || !down { bottom } else { bottom - 1 };
                while right < self.right && bottom < self.bottom && same(right, bottom) {
                    right += 1;
                    bottom += 1;
                }
                forward[at(k)] = right;
                let c = k - delta;
                if is_odd && c.abs() < depth && bottom >= backward[at(c)] {
                    return (edit, Area { left, top, right, bottom });
                }
            }
            for c in (-depth..=depth).rev().step_by(2) {
                let k = c + delta;
                let leftwards = c == -depth || (c != depth && backward[at(c - 1)] > backward[at(c + 1)]);
                let bottom = if leftwards { backward[at(c + 1)] } else { backward[at(c - 1)] };
                let mut top = if leftwards { bottom } else { bottom - 1 };
                let mut left = self.left + (top - self.top) + k;
                let edit = if leftwards { Edit::Removal(left) } else { Edit::Insertion(top) };
                let right = if depth == 0 || !leftwards { left } else { left + 1 };
                while left > self.left && top > self.top && same(left - 1, top - 1) {
                    left -= 1;
                    top -= 1;
                }
                backward[at(c)] = top;
                if !is_odd && k.abs() <= depth && left <= forward[at(k)] {
                    return (edit, Area { left, top, right, bottom });
                }
            }
        }
        unreachable!("the two searches always meet")
    }
}

fn is_letter_or_number(character: &str) -> bool {
    character.chars().next().is_some_and(|c| c.is_alphabetic() || c.is_numeric())
}

fn ends_in_punctuation(word: &str) -> bool {
    word.graphemes(true)
        .next_back()
        .and_then(|last| last.chars().next())
        .is_some_and(|c| c.general_category_group() == GeneralCategoryGroup::Punctuation)
}

/// A word without case and punctuation, to compare two transcripts.
fn bare(word: &str) -> String {
    word.to_lowercase().graphemes(true).filter(|g| is_letter_or_number(g)).flat_map(|g| g.nfc()).collect()
}

/// The engine writes "..." where a piece stops in the middle of a sentence.
fn without_hesitation(word: &str) -> &str {
    word.strip_suffix("...").or_else(|| word.strip_suffix('…')).unwrap_or(word)
}

fn separates_words(language: &str) -> bool {
    uses_spaces(language) && !["th", "lo", "km", "my"].contains(&language)
}

/// How much was said: words, or characters where words are not separated.
pub fn length(text: &str, language: &str) -> usize {
    if !separates_words(language) {
        return text.graphemes(true).filter(|g| is_letter_or_number(g)).count();
    }
    let mut count = 0;
    let mut in_word = false;
    for character in text.graphemes(true) {
        let belongs = is_letter_or_number(character) || character == "'" || character == "’";
        count += usize::from(belongs && !in_word);
        in_word = belongs;
    }
    count
}

/// Chinese and Japanese take no space, except between two words in Latin letters.
fn needs_space(before: &str, after: &str, language: &str) -> bool {
    if uses_spaces(language) {
        return true;
    }
    let (Some(last), Some(first)) = (before.chars().next_back(), after.chars().next()) else { return false };
    first.is_ascii_alphanumeric() && (last.is_ascii_alphanumeric() || ".,!?;:".contains(last))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(list: &[(&str, bool)]) -> Vec<RecognizedWord> {
        list.iter().map(|&(text, join)| RecognizedWord { text: text.into(), join, ..Default::default() }).collect()
    }

    #[test]
    fn spaced_languages() {
        assert_eq!(join(&["Hello there.", "", "  How are you? "], "en"), "Hello there. How are you?");
        assert_eq!(join(&["Привет.", "Как дела?"], "ru"), "Привет. Как дела?");
        assert_eq!(join(&["안녕하세요.", "반갑습니다."], "ko"), "안녕하세요. 반갑습니다.");
        assert_eq!(join(&["สวัสดี", "ครับ"], "th"), "สวัสดี ครับ");
    }

    #[test]
    fn unspaced_languages() {
        for language in ["zh-Hans", "zh-Hant", "yue", "ja", "ja-Hira"] {
            assert_eq!(join(&["你好。", "再见。"], language), "你好。再见。");
        }
    }

    #[test]
    fn latin_words_inside_chinese() {
        assert_eq!(join(&["我用Mac", "mini。"], "zh-Hans"), "我用Mac mini。");
        assert_eq!(join(&["我用", "Mac"], "zh-Hans"), "我用Mac");
    }

    #[test]
    fn length_counts_what_was_said() {
        assert_eq!(length("It's ten, maybe 11.", "en"), 4);
        assert_eq!(length("今天天氣很好。", "zh-Hant"), 6);
        assert_eq!(length("", "en"), 0);
    }

    #[test]
    fn combining_keeps_every_word() {
        for (pieces, whole, expected) in [
            // Same words: the whole recording's sentences win.
            (
                "We left early... And took the bus.",
                "We left early and took the bus.",
                "We left early and took the bus.",
            ),
            // Same number of words: the whole recording heard them in context.
            ("Move it at noon.", "Move it to noon.", "Move it to noon."),
            // A small word lost, and one swallowed by its neighbour.
            ("And then... I had some soup.", "And then add some soup.", "And then I had some soup."),
            ("We are at home. I'm reading now.", "We are at home reading now.", "We are at home. I'm reading now."),
            // Everything after a pause lost.
            ("Bring the blue one. Or the red one.", "Bring the blue one", "Bring the blue one. Or the red one."),
            ("Good morning. Bring the... Blue one.", "Bring the blue one.", "Good morning. Bring the blue one."),
            // Words only the whole recording has are kept too.
            ("Bring one.", "Bring the blue one.", "Bring the blue one."),
            ("Hello.", "", "Hello."),
            ("", "Hello.", "Hello."),
            ("", "", ""),
        ] {
            assert_eq!(combine(pieces, whole, "en"), expected);
        }
    }

    #[test]
    fn passages_end_as_sentences() {
        let passages = ["It rained...", "Then it stopped...", "for good..."].map(String::from);
        assert_eq!(join_passages(&passages, "en"), "It rained. Then it stopped for good...");
    }

    #[test]
    fn combining_without_words_uses_the_longer_text() {
        assert_eq!(combine("你好。再见。", "你好，再见。", "zh-Hans"), "你好，再见。");
        assert_eq!(combine("你好。再见。", "你好。", "zh-Hans"), "你好。再见。");
    }

    #[test]
    fn join_flag_wins() {
        assert_eq!(text(&words(&[("ខ្មែ", false), ("រ", true), ("ល្អ", false)]), "km"), "ខ្មែរ ល្អ");
        assert_eq!(text(&words(&[("今", false), ("天", true), ("好", true)]), "zh-Hans"), "今天好");
    }

    #[test]
    fn steady_speech_is_joined_at_a_word_both_sides_heard() {
        fn heard(list: &[(&str, f64)]) -> Vec<RecognizedWord> {
            list.iter()
                .map(|&(text, start)| RecognizedWord { text: text.into(), start, end: start + 0.2, join: false })
                .collect()
        }
        fn joined(left: &[(&str, f64)], right: &[(&str, f64)]) -> String {
            let (left, right) = overlap(heard(left), heard(right), 5.0);
            left.iter().chain(&right).map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
        }
        // "saw" lies on the cut, a little later for one side than for the other.
        assert_eq!(
            joined(
                &[("we", 4.4), ("saw", 4.95), ("that", 5.3)],
                &[("we", 4.4), ("saw", 4.85), ("that", 5.3), ("it", 5.6)]
            ),
            "we saw that it"
        );
        // The outermost words of each side are the least certain.
        assert_eq!(
            joined(&[("we", 4.4), ("saw", 4.8), ("the", 6.0)], &[("he", 4.4), ("saw", 4.8), ("that", 5.3)]),
            "we saw that"
        );
        // Nothing in common: everything up to the cut, and everything after it.
        assert_eq!(joined(&[("one", 4.2), ("two", 5.2)], &[("ten", 4.3), ("six", 5.3)]), "one six");
        // The same word at another time is another word.
        assert_eq!(joined(&[("so", 4.0)], &[("so", 5.4), ("it", 5.7)]), "so so it");
        assert_eq!(joined(&[], &[]), "");
    }
}
