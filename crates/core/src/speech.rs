//! What the app needs from a speech recognizer.

use crate::joiner::RecognizedWord;
use crate::splitter::{SAMPLE_RATE, Stretch};
use std::fmt;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A language model on disk and the codes it must contain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpeechModel {
    pub id: String,
    pub file: PathBuf,
    pub codes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineError {
    /// The file cannot be read, is damaged, or does not hold the expected languages.
    BadModel(String),
    Recognition(String),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            EngineError::BadModel(reason) => write!(f, "unusable model: {reason}"),
            EngineError::Recognition(reason) => write!(f, "recognition failed: {reason}"),
        }
    }
}

impl std::error::Error for EngineError {}

/// One model is loaded at a time. Runs on one thread of its own.
pub trait SpeechEngine: Send {
    /// Makes this the loaded model, replacing the previous one. Does nothing if it already is.
    fn load(&mut self, model: &SpeechModel) -> Result<(), EngineError>;
    /// Does one step of the work on a recording that is still going on and notes it in the draft.
    /// Returns false when there is nothing to do yet.
    fn work_ahead(
        &mut self,
        samples: &[f32],
        language: &str,
        words: &[String],
        draft: &Draft,
    ) -> Result<bool, EngineError>;
    /// Turns 16 kHz mono audio into text. `words` are names and jargon to favour.
    /// The draft only saves time: whatever in it no longer fits the finished recording is done again.
    fn transcribe(
        &mut self,
        samples: &[f32],
        language: &str,
        words: &[String],
        draft: &Draft,
    ) -> Result<String, EngineError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DraftKind {
    Piece,
    Passage,
}

/// Stretches of one dictation that were recognized while it was still being spoken. In memory only.
#[derive(Default)]
pub struct Draft {
    entries: Mutex<Vec<(DraftKind, Stretch, Vec<RecognizedWord>)>>,
    reused: AtomicUsize,
}

/// The edges of a stretch move a little as more is heard. They lie in silence, so this much is harmless.
const TOLERANCE: usize = SAMPLE_RATE / 10;

impl Draft {
    /// How many stretches were recognized.
    pub fn recognized(&self) -> usize {
        self.entries.lock().unwrap().len()
    }

    /// How often one was used again.
    pub fn reused(&self) -> usize {
        self.reused.load(Ordering::Relaxed)
    }

    pub fn words(&self, kind: DraftKind, stretch: &Stretch) -> Option<Vec<RecognizedWord>> {
        let entries = self.entries.lock().unwrap();
        let (_, _, words) = entries.iter().rev().find(|(entry_kind, known, _)| {
            *entry_kind == kind
                && known.starts_mid_speech == stretch.starts_mid_speech
                && known.ends_mid_speech == stretch.ends_mid_speech
                && known.range.start.abs_diff(stretch.range.start) <= TOLERANCE
                && known.range.end.abs_diff(stretch.range.end) <= TOLERANCE
        })?;
        self.reused.fetch_add(1, Ordering::Relaxed);
        Some(words.clone())
    }

    pub fn note(&self, kind: DraftKind, stretch: &Stretch, words: &[RecognizedWord]) {
        self.entries.lock().unwrap().push((kind, stretch.clone(), words.to_vec()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_forgives_small_shifts_only() {
        let stretch = |range, ends_mid_speech| Stretch { range, starts_mid_speech: false, ends_mid_speech };
        let draft = Draft::default();
        let one = RecognizedWord { text: "one".into(), ..Default::default() };
        draft.note(DraftKind::Piece, &stretch(16_000..32_000, false), std::slice::from_ref(&one));
        assert_eq!(draft.words(DraftKind::Piece, &stretch(16_800..31_000, false)), Some(vec![one]));
        assert_eq!(draft.words(DraftKind::Piece, &stretch(16_000..36_000, false)), None);
        assert_eq!(draft.words(DraftKind::Passage, &stretch(16_000..32_000, false)), None);
        // A pause that turned out not to be one.
        assert_eq!(draft.words(DraftKind::Piece, &stretch(16_000..32_000, true)), None);
        assert_eq!((draft.recognized(), draft.reused()), (1, 1));
    }
}
