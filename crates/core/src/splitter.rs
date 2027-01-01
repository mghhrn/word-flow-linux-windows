//! Cuts a recording at its pauses. TinyASR can lose speech that follows a pause inside one recognition (issue #107),
//! so each stretch of speech is recognized on its own.

use std::ops::Range;

pub const SAMPLE_RATE: usize = 16_000;
/// 20 ms
const FRAME: usize = 320;
/// A pause at least this long is a cut: 0.32 s.
const PAUSE_FRAMES: usize = 16;
/// Shorter bursts are joined to a neighbour: alone they are too short to recognize. 0.16 s.
const SHORTEST_FRAMES: usize = 8;
/// Quiet kept around each piece: 0.24 s.
const MARGIN_FRAMES: usize = 12;
/// Someone who speaks without pausing is cut at the quietest moment between these lengths: 4 to 8 s.
const STEADY_FRAMES: (usize, usize) = (200, 400);

/// Part of a recording that is recognized on its own.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Stretch {
    pub range: Range<usize>,
    /// Cut without a pause, so what lies beyond must be heard too, to get the words at the edge right.
    pub starts_mid_speech: bool,
    pub ends_mid_speech: bool,
}

impl Stretch {
    /// How much is heard beyond such a cut.
    pub const CONTEXT: usize = SAMPLE_RATE * 3 / 2;

    pub fn with_context(&self, count: usize) -> Range<usize> {
        let start =
            if self.starts_mid_speech { self.range.start.saturating_sub(Self::CONTEXT) } else { self.range.start };
        let end = if self.ends_mid_speech { count.min(self.range.end + Self::CONTEXT) } else { self.range.end };
        start..end
    }
}

/// The pieces between pauses, in order. Empty when nobody spoke.
pub fn pieces(samples: &[f32]) -> Vec<Range<usize>> {
    stretches(samples).into_iter().map(|s| s.range).collect()
}

pub fn stretches(samples: &[f32]) -> Vec<Stretch> {
    let levels = levels(samples);
    let Some(threshold) = threshold(&levels) else { return Vec::new() };
    let mut speech: Vec<Range<usize>> = Vec::new();
    for (index, _) in levels.iter().enumerate().filter(|(_, level)| **level > threshold) {
        match speech.last_mut() {
            Some(last) if index - last.end < PAUSE_FRAMES => last.end = index + 1,
            _ => speech.push(index..index + 1),
        }
    }
    let speech = joining_short(&speech);

    let mut result = Vec::new();
    for (i, range) in speech.iter().enumerate() {
        // Never past the middle of a pause, so no sound is recognized twice.
        let floor = if i == 0 { 0 } else { (speech[i - 1].end + range.start) / 2 };
        let ceiling = if i == speech.len() - 1 { levels.len() } else { (range.end + speech[i + 1].start) / 2 };
        let start = floor.max(range.start.saturating_sub(MARGIN_FRAMES));
        let end = ceiling.min(range.end + MARGIN_FRAMES);
        let parts = cutting_steady_speech(start..end, &levels);
        let count = parts.len();
        result.extend(parts.into_iter().enumerate().map(|(i, part)| Stretch {
            range: part.start * FRAME..(part.end * FRAME).min(samples.len()),
            starts_mid_speech: i > 0,
            ends_mid_speech: i < count - 1,
        }));
    }
    result
}

/// Depends only on where the stretch begins, so the cuts stay where they are as more is heard.
fn cutting_steady_speech(range: Range<usize>, levels: &[f32]) -> Vec<Range<usize>> {
    const WINDOW: usize = 8; // 0.16 s, about the gap between two words
    let loudness = |at: usize| levels[at..at + WINDOW].iter().fold(0.0f32, |sum, level| sum + level);
    let mut result = Vec::new();
    let mut start = range.start;
    while range.end - start > STEADY_FRAMES.1 {
        let candidates = start + STEADY_FRAMES.0..=start + STEADY_FRAMES.1 - WINDOW;
        let quietest = candidates.min_by(|&a, &b| loudness(a).total_cmp(&loudness(b))).expect("never empty");
        result.push(start..quietest + WINDOW / 2);
        start = quietest + WINDOW / 2;
    }
    result.push(start..range.end);
    result
}

/// Neighbouring pieces that are recognized together for the sake of their punctuation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Passage {
    pub pieces: Vec<Stretch>,
    /// More speech cannot change it.
    pub is_closed: bool,
}

impl Passage {
    pub fn whole(&self) -> Stretch {
        let (first, last) = (&self.pieces[0], &self.pieces[self.pieces.len() - 1]);
        Stretch {
            range: first.range.start..last.range.end,
            starts_mid_speech: first.starts_mid_speech,
            ends_mid_speech: last.ends_mid_speech,
        }
    }
}

/// Groups pieces into passages, so that little is left to do when a long dictation ends. A passage ends at a longer
/// pause once it has some length, or at any pause when it gets too long.
pub fn passages(pieces: &[Stretch], is_last_closed: bool) -> Vec<Passage> {
    let mut result: Vec<Passage> = Vec::new();
    for (i, piece) in pieces.iter().enumerate() {
        match result.last_mut() {
            Some(last) if !last.is_closed => last.pieces.push(piece.clone()),
            _ => result.push(Passage { pieces: vec![piece.clone()], is_closed: false }),
        }
        let next = pieces.get(i + 1);
        if next.is_none() && !is_last_closed {
            break;
        }
        let passage = result.last_mut().expect("just added");
        let length = passage.whole().range.len();
        let pause = next.map_or(0, |next| next.range.start - piece.range.end);
        passage.is_closed = length >= 12 * SAMPLE_RATE || (length >= 8 * SAMPLE_RATE && pause >= SAMPLE_RATE / 4);
    }
    result
}

/// Whether a pause already follows the last piece, so that it is complete.
pub fn is_last_closed(pieces: &[Stretch], samples: &[f32]) -> bool {
    pieces.last().is_some_and(|last| samples.len() - last.range.end >= (PAUSE_FRAMES - MARGIN_FRAMES) * FRAME)
}

fn joining_short(ranges: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut result: Vec<Range<usize>> = Vec::new();
    let mut pending_start = None;
    for (i, range) in ranges.iter().enumerate() {
        let start = pending_start.take().unwrap_or(range.start);
        if range.len() >= SHORTEST_FRAMES || ranges.len() == 1 {
            result.push(start..range.end);
            continue;
        }
        // Join to the nearer neighbour.
        let before = result.last().map_or(usize::MAX, |last| range.start - last.end);
        let after = ranges.get(i + 1).map_or(usize::MAX, |next| next.start - range.end);
        if after < before {
            pending_start = Some(start);
        } else if let Some(last) = result.last_mut() {
            last.end = range.end;
        } else {
            result.push(start..range.end);
        }
    }
    result
}

/// Loudness of each 20 ms frame in dBFS.
fn levels(samples: &[f32]) -> Vec<f32> {
    samples
        .chunks(FRAME)
        .map(|frame| {
            let energy = frame.iter().fold(0.0f32, |sum, s| sum + s * s);
            10.0 * (energy / frame.len() as f32).max(1e-10).log10()
        })
        .collect()
}

/// The level that separates speech from the room, from the recording's own quiet and loud parts.
fn threshold(levels: &[f32]) -> Option<f32> {
    if levels.is_empty() {
        return None;
    }
    let mut sorted = levels.to_vec();
    sorted.sort_by(f32::total_cmp);
    let quiet = sorted[sorted.len() / 10];
    let loud = sorted[sorted.len() * 95 / 100];
    if loud <= -60.0 {
        return None; // nothing but room noise
    }
    // Weak consonants sit well below the vowels, so stay close to the noise, but never so far below the voice that
    // breath or hum counts as speech.
    Some((quiet + 8.0).min(loud - 12.0).max(loud - 32.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds recordings out of "speech" (a loud tone) and room noise.
    fn audio_with(parts: &[(bool, f64)], voice: f32, noise: f32) -> Vec<f32> {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut samples = Vec::new();
        for &(speech, seconds) in parts {
            for i in 0..(seconds * 16_000.0) as usize {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let hiss = ((seed >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0) * noise;
                samples.push(if speech { hiss + voice * (i as f32 * 0.08).sin() } else { hiss });
            }
        }
        samples
    }

    fn audio(parts: &[(bool, f64)]) -> Vec<f32> {
        audio_with(parts, 0.1, 0.001)
    }

    #[test]
    fn cuts_at_pauses_only() {
        let pieces = pieces(&audio(&[(true, 1.0), (false, 0.2), (true, 1.0), (false, 0.5), (true, 1.0)]));
        assert_eq!(pieces.len(), 2);
        assert!(pieces[0].end.abs_diff((2.44 * 16_000.0) as usize) < 800);
    }

    #[test]
    fn pieces_are_ordered_and_never_overlap() {
        let parts = [(false, 0.5), (true, 0.6), (false, 0.33), (true, 0.6), (false, 2.0), (true, 0.6), (false, 1.0)];
        let samples = audio(&parts);
        let pieces = pieces(&samples);
        assert_eq!(pieces.len(), 3);
        assert!(pieces.windows(2).all(|p| p[0].end <= p[1].start));
        assert!(pieces.iter().all(|p| p.end <= samples.len() && !p.is_empty()));
    }

    #[test]
    fn keeps_speech_that_starts_and_ends_abruptly() {
        let samples = audio(&[(true, 1.0), (false, 0.6), (true, 1.0)]);
        let pieces = pieces(&samples);
        assert_eq!(pieces.first().unwrap().start, 0);
        assert_eq!(pieces.last().unwrap().end, samples.len());
    }

    #[test]
    fn short_burst_joins_its_neighbour() {
        let pieces = pieces(&audio(&[(true, 1.0), (false, 0.4), (true, 0.1), (false, 1.0), (true, 1.0)]));
        assert_eq!(pieces.len(), 2);
        assert!(pieces[0].end >= 24_000);
    }

    /// Six seconds, a gap too short to be a pause, and again.
    #[test]
    fn steady_speech_is_cut_between_words() {
        let all = audio(&[(true, 6.0), (false, 0.2), (true, 6.0), (false, 0.2), (true, 6.0)]);
        let found = pieces(&all);
        assert_eq!(found.len(), 3);
        assert!(found.windows(2).all(|p| p[0].end == p[1].start));
        assert!((96_000..=99_200).contains(&found[0].end));
        assert!((195_200..=198_400).contains(&found[1].end));
        let stretches = stretches(&all);
        assert_eq!(stretches.iter().map(|s| s.starts_mid_speech).collect::<Vec<_>>(), [false, true, true]);
        assert_eq!(stretches.iter().map(|s| s.ends_mid_speech).collect::<Vec<_>>(), [true, true, false]);
        assert_eq!(stretches[1].with_context(all.len()), found[1].start - 24_000..found[1].end + 24_000);
        assert_eq!(stretches[2].with_context(all.len()).end, found[2].end);
        // The first cut is already there, in the same place, once enough was heard.
        assert_eq!(pieces(&all[..160_000])[0], found[0]);
    }

    #[test]
    fn lone_short_word_is_kept() {
        assert_eq!(pieces(&audio(&[(false, 0.5), (true, 0.12), (false, 0.5)])).len(), 1);
    }

    #[test]
    fn quiet_voice_is_still_speech() {
        let samples = audio_with(&[(false, 0.5), (true, 1.0), (false, 0.5), (true, 1.0)], 0.006, 0.0004);
        assert_eq!(pieces(&samples).len(), 2);
    }

    #[test]
    fn silence_and_empty_give_nothing() {
        assert!(pieces(&[]).is_empty());
        assert!(pieces(&[0.0; 16_000]).is_empty());
        assert!(pieces(&audio_with(&[(false, 2.0)], 0.1, 0.0005)).is_empty());
    }

    fn at(seconds: &[(f64, f64)]) -> Vec<Stretch> {
        seconds
            .iter()
            .map(|(a, b)| Stretch { range: (a * 16_000.0) as usize..(b * 16_000.0) as usize, ..Default::default() })
            .collect()
    }

    fn shape(passages: &[Passage]) -> Vec<(usize, bool)> {
        passages.iter().map(|p| (p.pieces.len(), p.is_closed)).collect()
    }

    #[test]
    fn short_dictation_is_one_passage() {
        let all = at(&[(0.0, 3.0), (3.5, 7.0)]);
        assert_eq!(passages(&all, true), [Passage { pieces: all.clone(), is_closed: false }]);
        assert!(passages(&[], true).is_empty());
    }

    #[test]
    fn passage_ends_at_a_longer_pause_or_when_too_long() {
        let long = passages(&at(&[(0.0, 5.0), (5.1, 9.0), (9.5, 12.0)]), false);
        assert_eq!(shape(&long), [(2, true), (1, false)]);
        let steady = passages(&at(&[(0.0, 9.0), (9.1, 17.0), (17.1, 20.0)]), false);
        assert_eq!(shape(&steady), [(2, true), (1, false)]);
    }

    /// What was closed early must stay the same as more is heard, or the early work would be wasted.
    #[test]
    fn closed_passages_never_change() {
        let all = at(&[(0.0, 4.0), (4.3, 9.0), (9.1, 11.0), (11.6, 15.0), (15.1, 21.0), (21.1, 29.0), (29.5, 30.0)]);
        let complete = passages(&all, true);
        assert_eq!(complete.iter().flat_map(|p| p.pieces.clone()).collect::<Vec<_>>(), all);
        for count in 1..=all.len() {
            for closed in [false, true] {
                let early: Vec<_> = passages(&all[..count], closed).into_iter().filter(|p| p.is_closed).collect();
                assert_eq!(complete[..early.len()], early);
            }
        }
    }
}
