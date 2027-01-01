//! TinyASR behind `SpeechEngine`. The recording is recognized twice, as pieces cut at pauses and as longer passages,
//! and the two are combined word by word. See `splitter` and `joiner` in the core for why.
#![forbid(unsafe_code)]

pub mod speed;

use std::num::NonZero;
use std::path::PathBuf;
use std::thread;
use tinyasr::{DEFAULT_BEAM, Models, Transcription};
use wordflow_core::joiner::{self, RecognizedWord};
use wordflow_core::speech::{Draft, DraftKind, EngineError, SpeechEngine, SpeechModel};
use wordflow_core::splitter::{self, Passage, SAMPLE_RATE, Stretch};

/// Speech right at the start can be missed without a little silence before it.
const LEAD_IN: usize = SAMPLE_RATE * 3 / 10;

pub struct TinyAsrEngine {
    vad: PathBuf,
    threads: usize,
    loaded: Option<(SpeechModel, Models)>,
}

/// Four, or fewer on a small processor. More gains little and takes cores from the app that is being dictated into.
pub fn default_threads() -> usize {
    thread::available_parallelism().map_or(4, NonZero::get).min(4)
}

impl TinyAsrEngine {
    /// `vad` is the Silero model that tells speech from silence.
    pub fn new(vad: PathBuf, threads: usize) -> TinyAsrEngine {
        TinyAsrEngine { vad, threads, loaded: None }
    }

    fn models(&self) -> Result<&Models, EngineError> {
        self.loaded.as_ref().map(|(_, models)| models).ok_or(EngineError::Recognition("No model is loaded".into()))
    }
}

impl SpeechEngine for TinyAsrEngine {
    fn load(&mut self, model: &SpeechModel) -> Result<(), EngineError> {
        if self.loaded.as_ref().is_some_and(|(loaded, _)| loaded == model) {
            return Ok(());
        }
        // Free first: only one model is ever in memory.
        self.loaded = None;
        let mut models =
            Models::load_file(&model.file, &self.vad).map_err(|reason| EngineError::BadModel(reason.into()))?;
        let present = models.langs();
        if !model.codes.iter().all(|code| present.contains(&code.as_str())) {
            return Err(EngineError::BadModel(format!("Expected {:?}, found {present:?}", model.codes)));
        }
        models.set_threads(self.threads);
        self.loaded = Some((model.clone(), models));
        Ok(())
    }

    fn work_ahead(
        &mut self,
        samples: &[f32],
        language: &str,
        words: &[String],
        draft: &Draft,
    ) -> Result<bool, EngineError> {
        let Ok(models) = self.models() else { return Ok(false) };
        let job = Job { models, samples, language, context: &words.join(" "), draft };
        let pieces = splitter::stretches(samples);
        let is_last_closed = splitter::is_last_closed(&pieces, samples);
        // What follows a cut in steady speech must have been heard as well.
        let is_heard = |s: &Stretch| !s.ends_mid_speech || s.range.end + Stretch::CONTEXT <= samples.len();

        let closed = if is_last_closed { pieces.len() } else { pieces.len().saturating_sub(1) };
        for stretch in &pieces[..closed] {
            if is_heard(stretch) && draft.words(DraftKind::Piece, stretch).is_none() {
                job.piece(stretch)?;
                return Ok(true);
            }
        }
        for passage in splitter::passages(&pieces, is_last_closed) {
            let whole = passage.whole();
            if passage.is_closed
                && passage.pieces.len() > 1
                && is_heard(&whole)
                && draft.words(DraftKind::Passage, &whole).is_none()
            {
                job.passage(&whole, false)?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn transcribe(
        &mut self,
        samples: &[f32],
        language: &str,
        words: &[String],
        draft: &Draft,
    ) -> Result<String, EngineError> {
        Job { models: self.models()?, samples, language, context: &words.join(" "), draft }.transcribe()
    }
}

/// One recording and how to recognize it.
struct Job<'a> {
    models: &'a Models,
    samples: &'a [f32],
    language: &'a str,
    /// Names and jargon to favour.
    context: &'a str,
    draft: &'a Draft,
}

impl Job<'_> {
    fn transcribe(&self) -> Result<String, EngineError> {
        let passages = splitter::passages(&splitter::stretches(self.samples), true);
        let count = passages.len();
        // Passages that meet in the middle of steady speech are put together before anything else.
        let mut runs: Vec<Vec<(Passage, bool)>> = Vec::new();
        for (i, passage) in passages.into_iter().enumerate() {
            let starts_mid_speech = passage.whole().starts_mid_speech;
            let passage = (passage, i + 1 == count);
            match runs.last_mut() {
                Some(run) if starts_mid_speech => run.push(passage),
                _ => runs.push(vec![passage]),
            }
        }
        let texts = runs.iter().map(|run| self.run(run)).collect::<Result<Vec<_>, _>>()?;
        Ok(joiner::join_passages(&texts, self.language))
    }

    fn run(&self, run: &[(Passage, bool)]) -> Result<String, EngineError> {
        let stretches: Vec<Stretch> = run.iter().flat_map(|(passage, _)| passage.pieces.clone()).collect();
        let pieces = stretches.iter().map(|s| self.piece(s)).collect::<Result<Vec<_>, _>>()?;
        let count = pieces.len();
        let joined = joiner::join(&self.texts(pieces, &stretches), self.language);
        if count < 2 {
            return Ok(joined);
        }
        // Pieces lose no words but end a sentence at every pause. A whole passage has better punctuation but can lose
        // the speech after a pause.
        let wholes = run
            .iter()
            .map(|(passage, is_last)| match passage.pieces.as_slice() {
                [only] => self.piece(only),
                _ => self.passage(&passage.whole(), *is_last),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let stretches: Vec<Stretch> = run.iter().map(|(passage, _)| passage.whole()).collect();
        let whole = joiner::join(&self.texts(wholes, &stretches), self.language);
        Ok(joiner::combine(&joined, &whole, self.language))
    }

    /// The text of each stretch, without what its neighbours in steady speech have heard too.
    fn texts(&self, mut words: Vec<Vec<RecognizedWord>>, stretches: &[Stretch]) -> Vec<String> {
        for i in 0..stretches.len().saturating_sub(1) {
            if stretches[i].ends_mid_speech {
                let cut = stretches[i].range.end as f64 / SAMPLE_RATE as f64;
                let (left, right) = (std::mem::take(&mut words[i]), std::mem::take(&mut words[i + 1]));
                (words[i], words[i + 1]) = joiner::overlap(left, right, cut);
            }
        }
        words.iter().map(|words| joiner::text(words, self.language)).collect()
    }

    fn passage(&self, stretch: &Stretch, is_last: bool) -> Result<Vec<RecognizedWord>, EngineError> {
        if let Some(words) = self.draft.words(DraftKind::Passage, stretch) {
            return Ok(words);
        }
        // The engine hears a little better with the quiet before and after the speech left in.
        let quiet = SAMPLE_RATE;
        let heard = stretch.with_context(self.samples.len());
        let start = if heard.start <= 2 * quiet { 0 } else { heard.start };
        let end = if is_last { self.samples.len().min(heard.end + quiet) } else { heard.end };
        let words = self.recognize(start, end, DEFAULT_BEAM)?;
        self.draft.note(DraftKind::Passage, stretch, &words);
        Ok(words)
    }

    fn piece(&self, stretch: &Stretch) -> Result<Vec<RecognizedWord>, EngineError> {
        if let Some(words) = self.draft.words(DraftKind::Piece, stretch) {
            return Ok(words);
        }
        let heard = stretch.with_context(self.samples.len());
        let mut words = self.recognize(heard.start, heard.end, DEFAULT_BEAM)?;
        // The wider search sometimes returns nothing where the simple one hears the words.
        if words.is_empty() {
            words = self.recognize(heard.start, heard.end, 1)?;
        }
        self.draft.note(DraftKind::Piece, stretch, &words);
        Ok(words)
    }

    /// The words between two samples, with their times in the whole recording.
    fn recognize(&self, start: usize, end: usize, beam: usize) -> Result<Vec<RecognizedWord>, EngineError> {
        let mut file = Transcription::new(self.models, self.language, beam).map_err(EngineError::Recognition)?;
        if !self.context.is_empty() {
            file.set_context(&[(self.context, 2.0)], 0.0);
        }
        let mut audio = vec![0.0; LEAD_IN];
        audio.extend_from_slice(&self.samples[start..end]);
        file.push(&audio);
        file.finish();
        let offset = (start as f64 - LEAD_IN as f64) / SAMPLE_RATE as f64;
        // The Mac app receives times rounded to 10 ms. Rounding here too keeps the two apps' choices the same.
        let place = |time: f32| (f64::from(time) * 100.0).round() / 100.0 + offset;
        Ok(file
            .flatten()
            .map(|word| RecognizedWord {
                text: word.text,
                start: place(word.start),
                end: place(word.end),
                join: word.join,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real engine must refuse a broken file with an error, not crash.
    #[test]
    fn damaged_model_is_an_error() {
        let file = std::env::temp_dir().join(format!("wordflow-test-{}.tzf", std::process::id()));
        std::fs::write(&file, "TZF7 not a model").unwrap();
        let mut engine = TinyAsrEngine::new("/none".into(), 1);
        let model = SpeechModel { id: "x".into(), file: file.clone(), codes: vec!["en".into()] };
        assert!(matches!(engine.load(&model), Err(EngineError::BadModel(_))));
        let result = engine.transcribe(&[0.0], "en", &[], &Draft::default());
        assert!(matches!(result, Err(EngineError::Recognition(_))));
        std::fs::remove_file(file).unwrap();
    }
}
