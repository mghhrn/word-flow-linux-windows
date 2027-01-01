//! The parts of the self-test report that are the same on every system. Nothing dictated ever gets in here.

use crate::dictation::{Notice, Timing};
use crate::insertion::InsertionResult;
use std::collections::VecDeque;
use std::fmt::Write;
use std::time::Duration;

/// Enough for a test round, and small enough to read.
const KEPT: usize = 400;

/// How the last dictations went. In memory only: durations and kinds of errors, never words.
#[derive(Debug, Default)]
pub struct Diary {
    lines: VecDeque<String>,
}

impl Diary {
    pub fn timing(&mut self, timing: Timing) {
        self.line(match timing {
            Timing::MicrophoneOn(after) => format!("Microphone on after {} ms", after.as_millis()),
            Timing::SoundArriving(after) => format!("  sound after {} ms", after.as_millis()),
            Timing::TextReady { speech, after, ahead, at_end } => format!(
                "  {} of speech: text {} ms after release ({ahead} steps before, {at_end} after)",
                seconds(speech),
                after.as_millis()
            ),
            Timing::Inserted { after, result } => {
                format!("  {} {} ms after release", result_name(result), after.as_millis())
            }
        });
    }

    pub fn notice(&mut self, notice: &Notice) {
        self.line(format!("  message: {}", notice.kind()));
    }

    /// `line` must not hold anything dictated, a window title or a name.
    pub fn line(&mut self, line: String) {
        if self.lines.len() == KEPT {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    pub fn write(&self) -> String {
        self.lines.iter().fold(String::new(), |mut text, line| {
            let _ = writeln!(text, "{line}");
            text
        })
    }
}

pub fn seconds(time: Duration) -> String {
    format!("{:.2} s", time.as_secs_f64())
}

pub fn result_name(result: InsertionResult) -> &'static str {
    match result {
        InsertionResult::Inserted => "confirmed",
        InsertionResult::Unconfirmed => "sent, no receipt",
        InsertionResult::Secure => "refused, secure field",
        InsertionResult::Ignored => "not taken",
    }
}

/// Device names can hold the name of a person ("Anna's headphones"). `kept` is never touched.
pub fn remove_names(text: &str, names: &[String], kept: &str) -> String {
    let mut text = text.to_string();
    for name in names.iter().filter(|name| name.chars().count() > 2 && *name != "Unknown" && !kept.contains(*name)) {
        let (lower, name) = (text.to_lowercase(), name.to_lowercase());
        if lower.len() != text.len() {
            text = text.replace(&name, "…"); // rare letters change their length in lower case
            continue;
        }
        let places: Vec<usize> = lower.match_indices(&name).map(|(at, _)| at).collect();
        for at in places.into_iter().rev() {
            if text.is_char_boundary(at) && text.is_char_boundary(at + name.len()) {
                text.replace_range(at..at + name.len(), "…");
            }
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_removed_whatever_their_case() {
        let names = ["anna".to_string(), "Smith".into(), "al".into(), "flow".into()];
        assert_eq!(
            remove_names("Anna's headphones, ANNA SMITH, metal, wordflow", &names, "wordflow"),
            "…'s headphones, … …, metal, wordflow"
        );
    }

    #[test]
    fn the_diary_keeps_the_newest_and_says_no_language_names() {
        let mut diary = Diary::default();
        (0..KEPT + 1).for_each(|i| diary.line(format!("{i}")));
        diary.timing(Timing::MicrophoneOn(Duration::from_millis(12)));
        diary.notice(&Notice::NotInserted);
        let text = diary.write();
        assert!(!text.starts_with("0\n") && text.ends_with("Microphone on after 12 ms\n  message: not inserted\n"));
        assert_eq!(text.lines().count(), KEPT);
    }
}
