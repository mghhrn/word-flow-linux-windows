//! What the capsule at the bottom of the screen shows. Drawing it is up to each system.

use crate::dictation::Phase;
use std::time::Duration;

pub const MESSAGE: Duration = Duration::from_millis(2500);
pub const SAMPLE_EVERY: Duration = Duration::from_millis(40);
pub const FADE: Duration = Duration::from_millis(200);
/// Once from full to faint while the text is worked out. The way back takes as long.
pub const PULSE: Duration = Duration::from_millis(700);
const FAINT: f32 = 0.35;

/// The voice level in each of the nine bars is this many steps old.
const AGES: [usize; 9] = [4, 3, 2, 1, 0, 1, 2, 3, 4];
/// The height of a bar without sound, and of the loudest one, when the capsule is 34 high.
const LOWEST: f32 = 2.5;
const HIGHEST: f32 = 20.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Hidden,
    /// The language is empty until two have been used.
    Recording {
        language: String,
    },
    Processing {
        language: String,
    },
    Message(String),
}

/// Recording goes before messages, and messages before processing. Times count from any fixed moment.
#[derive(Debug)]
pub struct Capsule {
    phase: Phase,
    language: String,
    message: Option<(String, Duration)>,
    /// Newest first.
    levels: [f32; 5],
}

impl Default for Capsule {
    fn default() -> Self {
        Capsule { phase: Phase::Idle, language: String::new(), message: None, levels: [0.0; 5] }
    }
}

impl Capsule {
    pub fn set_phase(&mut self, phase: Phase, language: &str, now: Duration) {
        if phase == Phase::Recording {
            self.language = language.into();
            self.message = None;
            self.levels = [0.0; 5];
        } else if self.phase == Phase::Recording
            && let Some((_, until)) = &mut self.message
        {
            // It arrived during the recording, and nobody has seen it yet.
            *until = now + MESSAGE;
        }
        self.phase = phase;
    }

    pub fn show_message(&mut self, text: &str, now: Duration) {
        self.message = Some((text.into(), now + MESSAGE));
    }

    pub fn content(&self, now: Duration) -> Content {
        match (self.phase, &self.message) {
            (Phase::Recording, _) => Content::Recording { language: self.language.clone() },
            (_, Some((text, until))) if now < *until => Content::Message(text.clone()),
            (Phase::Processing, _) => Content::Processing { language: self.language.clone() },
            (Phase::Idle, _) => Content::Hidden,
        }
    }

    /// How long until the content changes by itself, or `None` if it does not.
    pub fn changes_in(&self, now: Duration) -> Option<Duration> {
        match (self.phase, &self.message) {
            (Phase::Idle | Phase::Processing, Some((_, until))) if now < *until => Some(*until - now),
            _ => None,
        }
    }

    pub fn push_level(&mut self, level: f32) {
        self.levels.rotate_right(1);
        self.levels[0] = if level.is_finite() { level.clamp(0.0, 1.0) } else { 0.0 };
    }

    /// From left to right. Each step outwards shows an older level and is 13% lower.
    pub fn bars(&self) -> [f32; 9] {
        AGES.map(|age| LOWEST + self.levels[age] * (HIGHEST - LOWEST) * (1.0 - age as f32 * 0.13))
    }
}

/// How strong the dots are after this long: gently between full and 35%.
pub fn pulse(elapsed: Duration) -> f32 {
    let steps = elapsed.as_secs_f32() / PULSE.as_secs_f32();
    let way = 1.0 - (steps % 2.0 - 1.0).abs();
    let eased = way * way * (3.0 - 2.0 * way);
    1.0 - (1.0 - FAINT) * eased
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(milliseconds: u64) -> Duration {
        Duration::from_millis(milliseconds)
    }

    fn message(text: &str) -> Content {
        Content::Message(text.into())
    }

    #[test]
    fn recording_before_messages_before_processing() {
        let mut capsule = Capsule::default();
        assert_eq!(capsule.content(ms(0)), Content::Hidden);
        capsule.set_phase(Phase::Processing, "EN", ms(0));
        capsule.show_message("Nothing heard", ms(0));
        assert_eq!(capsule.content(ms(10)), message("Nothing heard"));
        capsule.set_phase(Phase::Recording, "EN", ms(20));
        assert_eq!(capsule.content(ms(20)), Content::Recording { language: "EN".into() });
        capsule.set_phase(Phase::Processing, "EN", ms(30));
        assert_eq!(capsule.content(ms(30)), Content::Processing { language: "EN".into() });
    }

    #[test]
    fn a_message_leaves_after_its_time() {
        let mut capsule = Capsule::default();
        capsule.show_message("Nothing heard", ms(100));
        assert_eq!(capsule.changes_in(ms(600)), Some(ms(2000)));
        assert_eq!(capsule.content(ms(2599)), message("Nothing heard"));
        assert_eq!(capsule.content(ms(2600)), Content::Hidden);
        assert_eq!(capsule.changes_in(ms(2600)), None);
    }

    #[test]
    fn a_message_during_a_recording_waits_for_its_end() {
        let mut capsule = Capsule::default();
        capsule.set_phase(Phase::Recording, "", ms(0));
        capsule.show_message("Not inserted", ms(100));
        assert_eq!(capsule.content(ms(100)), Content::Recording { language: String::new() });
        assert_eq!(capsule.changes_in(ms(100)), None);
        capsule.set_phase(Phase::Processing, "", ms(9000));
        assert_eq!(capsule.content(ms(11_000)), message("Not inserted"));
        assert_eq!(capsule.content(ms(11_500)), Content::Processing { language: String::new() });
    }

    #[test]
    fn bars_are_tallest_in_the_middle_and_follow_the_voice() {
        let mut capsule = Capsule::default();
        assert_eq!(capsule.bars(), [2.5; 9]);
        (0..5).for_each(|_| capsule.push_level(1.0));
        let bars = capsule.bars();
        assert_eq!(bars[4], 20.0);
        assert!((bars[3] - (2.5 + 17.5 * 0.87)).abs() < 1e-4);
        assert!(bars[..5].windows(2).all(|pair| pair[0] < pair[1]));
        assert!((0..9).all(|i| bars[i] == bars[8 - i]));
        capsule.push_level(f32::NAN);
        assert_eq!(capsule.bars()[4], 2.5);
    }

    #[test]
    fn dots_fade_between_full_and_faint() {
        assert!((pulse(ms(0)) - 1.0).abs() < 1e-4);
        assert!((pulse(ms(700)) - 0.35).abs() < 1e-4);
        assert!((pulse(ms(1400)) - 1.0).abs() < 1e-3);
        assert!((0..3000).all(|time| (0.349..=1.001).contains(&pulse(ms(time)))));
    }
}
