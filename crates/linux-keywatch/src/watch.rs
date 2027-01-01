//! Decides what the app is told about the keyboard. Everything the service ever says comes from here.

use crate::keys::{self, ESC, F23, LEFT_META, LEFT_SHIFT, MODIFIERS};
use std::collections::HashMap;
use std::fmt;
use std::time::{Duration, Instant};

/// Everything that can be said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Say {
    Down {
        other_modifiers: bool,
    },
    Up,
    OtherKey,
    Escape,
    Typed,
    /// Answers to `watch`.
    Watching,
    /// Answers to `watch` and `record`: that key is needed for typing.
    Refused,
    /// Answer to `record`. The only message that names a key, and only one that `may_be_held`.
    Recorded(u16),
    RecordingEnded,
    /// Answers to `down?`.
    Held,
    Released,
}

impl fmt::Display for Say {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Say::Down { other_modifiers: false } => f.write_str("down"),
            Say::Down { other_modifiers: true } => f.write_str("down with modifier"),
            Say::Up => f.write_str("up"),
            Say::OtherKey => f.write_str("other key"),
            Say::Escape => f.write_str("escape"),
            Say::Typed => f.write_str("typed"),
            Say::Watching => f.write_str("watching"),
            Say::Refused => f.write_str("refused"),
            Say::Recorded(code) => write!(f, "recorded {code}"),
            Say::RecordingEnded => f.write_str("recording ended"),
            Say::Held => f.write_str("held"),
            Say::Released => f.write_str("released"),
        }
    }
}

impl Say {
    /// The app's side of the conversation.
    pub fn parse(line: &str) -> Option<Say> {
        Some(match line {
            "down" => Say::Down { other_modifiers: false },
            "down with modifier" => Say::Down { other_modifiers: true },
            "up" => Say::Up,
            "other key" => Say::OtherKey,
            "escape" => Say::Escape,
            "typed" => Say::Typed,
            "watching" => Say::Watching,
            "refused" => Say::Refused,
            "recording ended" => Say::RecordingEnded,
            "held" => Say::Held,
            "released" => Say::Released,
            _ => Say::Recorded(line.strip_prefix("recorded ")?.parse().ok()?),
        })
    }
}

/// Everything that can be asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Watch this hold key from now on.
    Watch(u16),
    /// Is the hold key really still down?
    IsDown,
    /// Tell me once when the user types something.
    WhenTyped,
    /// Name the next key pressed, if it may be held.
    Record,
}

impl fmt::Display for Ask {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Ask::Watch(code) => write!(f, "watch {code}"),
            Ask::IsDown => f.write_str("down?"),
            Ask::WhenTyped => f.write_str("typed?"),
            Ask::Record => f.write_str("record"),
        }
    }
}

impl Ask {
    pub fn parse(line: &str) -> Option<Ask> {
        Some(match line {
            "down?" => Ask::IsDown,
            "typed?" => Ask::WhenTyped,
            "record" => Ask::Record,
            _ => Ask::Watch(line.strip_prefix("watch ")?.parse().ok()?),
        })
    }
}

/// The modifiers that are down, on any keyboard.
#[derive(Default)]
pub struct Modifiers(HashMap<i32, Vec<u16>>);

impl Modifiers {
    /// `keyboard` is any number that tells the keyboards apart.
    pub fn key(&mut self, keyboard: i32, code: u16, is_down: bool) {
        if MODIFIERS.contains(&code) {
            let down = self.0.entry(keyboard).or_default();
            down.retain(|other| *other != code);
            if is_down {
                down.push(code);
            }
        }
    }

    pub fn forget(&mut self, keyboard: i32) {
        self.0.remove(&keyboard);
    }

    fn any_besides(&self, hold_key: u16) -> bool {
        // The Copilot key presses these two itself.
        let own = |code: u16| hold_key == F23 && (code == LEFT_META || code == LEFT_SHIFT);
        self.0.values().flatten().any(|code| *code != hold_key && !own(*code))
    }
}

/// How long the next key may be recorded.
pub const RECORDING_TIME: Duration = Duration::from_secs(10);

/// What one connected app has asked for.
#[derive(Default)]
pub struct Watch {
    hold_key: Option<u16>,
    is_held: bool,
    /// Another key was already reported in this hold. More would only tell how fast someone types.
    has_reported_other: bool,
    wants_typed: bool,
    recording_until: Option<Instant>,
}

impl Watch {
    /// `is_down` looks at the keyboards themselves.
    pub fn ask(&mut self, ask: Ask, now: Instant, is_down: impl Fn(u16) -> bool) -> Option<Say> {
        match ask {
            Ask::Watch(code) if keys::may_be_held(code) => {
                *self = Watch { hold_key: Some(code), ..Watch::default() };
                Some(Say::Watching)
            }
            Ask::Watch(_) => Some(Say::Refused),
            Ask::IsDown => Some(if self.hold_key.is_some_and(is_down) { Say::Held } else { Say::Released }),
            Ask::WhenTyped => {
                self.wants_typed = true;
                None
            }
            Ask::Record => {
                self.recording_until = Some(now + RECORDING_TIME);
                None
            }
        }
    }

    /// A key went down or up. `modifiers` already includes it. Key repeat must not arrive here.
    pub fn key(&mut self, code: u16, is_down: bool, modifiers: &Modifiers) -> Option<Say> {
        if self.recording_until.is_some() {
            return self.record(code, is_down);
        }
        if Some(code) == self.hold_key {
            let was_held = std::mem::replace(&mut self.is_held, is_down);
            self.has_reported_other = false;
            return match is_down {
                true => Some(Say::Down { other_modifiers: modifiers.any_besides(code) }),
                false => was_held.then_some(Say::Up),
            };
        }
        if !is_down {
            return None;
        }
        if self.is_held {
            if code == ESC {
                return Some(Say::Escape);
            }
            return (!std::mem::replace(&mut self.has_reported_other, true)).then_some(Say::OtherKey);
        }
        if self.wants_typed && !MODIFIERS.contains(&code) {
            self.wants_typed = false;
            return Some(Say::Typed);
        }
        None
    }

    fn record(&mut self, code: u16, is_down: bool) -> Option<Say> {
        // These two may be the beginning of the Copilot key. Alone, they end with their release.
        let may_be_copilot = code == LEFT_META || code == LEFT_SHIFT;
        if is_down == may_be_copilot {
            return None;
        }
        self.recording_until = None;
        Some(if is_down && keys::may_be_held(code) { Say::Recorded(code) } else { Say::Refused })
    }

    /// A keyboard was unplugged while its hold key may have been down.
    pub fn keyboard_gone(&mut self, is_down: impl Fn(u16) -> bool) -> Option<Say> {
        let released = self.is_held && !self.hold_key.is_some_and(is_down);
        self.is_held &= !released;
        released.then_some(Say::Up)
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.recording_until
    }

    pub fn time(&mut self, now: Instant) -> Option<Say> {
        self.recording_until.take_if(|until| *until <= now).map(|_| Say::RecordingEnded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::*;

    /// A keyboard and one app watching it.
    struct Desk {
        modifiers: Modifiers,
        watch: Watch,
    }

    impl Desk {
        fn new(hold_key: u16) -> Desk {
            let mut desk = Desk { modifiers: Modifiers::default(), watch: Watch::default() };
            assert_eq!(desk.ask(Ask::Watch(hold_key)), Some(Say::Watching));
            desk
        }

        fn ask(&mut self, ask: Ask) -> Option<Say> {
            self.watch.ask(ask, Instant::now(), |_| false)
        }

        /// Positive numbers press a key, negative ones release it.
        fn keys(&mut self, keys: &[i32]) -> Vec<Say> {
            keys.iter()
                .filter_map(|key| {
                    let code = key.unsigned_abs() as u16;
                    self.modifiers.key(0, code, *key > 0);
                    self.watch.key(code, *key > 0, &self.modifiers)
                })
                .collect()
        }
    }

    const DOWN: Say = Say::Down { other_modifiers: false };
    const SHORTCUT: Say = Say::Down { other_modifiers: true };

    #[test]
    fn reports_the_hold_key() {
        assert_eq!(Desk::new(RIGHT_CTRL).keys(&[97, -97]), [DOWN, Say::Up]);
    }

    #[test]
    fn says_nothing_about_typing() {
        let all: Vec<i32> = (1..768).filter(|code| *code != 97).flat_map(|code| [code, -code]).collect();
        assert_eq!(Desk::new(RIGHT_CTRL).keys(&all), []);
    }

    /// Whatever is pressed during a hold, the answer is the same and comes once.
    #[test]
    fn never_says_which_other_key() {
        for code in (1..768).filter(|code| *code != 97 && *code != i32::from(ESC)) {
            assert_eq!(Desk::new(RIGHT_CTRL).keys(&[97, code, -code, 30, -30, -97]), [DOWN, Say::OtherKey, Say::Up]);
        }
        assert_eq!(Desk::new(RIGHT_CTRL).keys(&[97, 1, -1, -97]), [DOWN, Say::Escape, Say::Up]);
    }

    #[test]
    fn another_modifier_makes_it_a_shortcut() {
        for modifier in MODIFIERS.map(i32::from).into_iter().filter(|code| *code != 97) {
            assert_eq!(Desk::new(RIGHT_CTRL).keys(&[modifier, 97, -97, -modifier, 97]), [SHORTCUT, Say::Up, DOWN]);
        }
        // Caps Lock being pressed is not a shortcut.
        assert_eq!(Desk::new(RIGHT_CTRL).keys(&[58, 97]), [DOWN]);
    }

    #[test]
    fn modifiers_count_on_every_keyboard() {
        let mut desk = Desk::new(RIGHT_CTRL);
        desk.modifiers.key(7, LEFT_ALT, true);
        assert_eq!(desk.keys(&[97, -97]), [SHORTCUT, Say::Up]);
        desk.modifiers.forget(7);
        assert_eq!(desk.keys(&[97]), [DOWN]);
    }

    #[test]
    fn copilot_brings_its_own_modifiers() {
        assert_eq!(Desk::new(F23).keys(&[125, 42, 193, -193, -42, -125]), [DOWN, Say::Up]);
        assert_eq!(Desk::new(F23).keys(&[29, 125, 42, 193]), [SHORTCUT]);
    }

    #[test]
    fn typing_is_reported_once_and_only_when_asked() {
        let mut desk = Desk::new(RIGHT_CTRL);
        assert_eq!(desk.keys(&[30, -30]), []);
        desk.ask(Ask::WhenTyped);
        assert_eq!(desk.keys(&[42, 30, -30, -42, 31, -31]), [Say::Typed]);
    }

    #[test]
    fn only_keys_that_may_be_held_are_watched_or_recorded() {
        for code in 0..=u16::MAX {
            let mut desk = Desk::new(RIGHT_CTRL);
            let watching = desk.ask(Ask::Watch(code)) == Some(Say::Watching);
            assert_eq!(watching, may_be_held(code));
        }
        for code in 1..768u16 {
            let mut desk = Desk::new(RIGHT_CTRL);
            desk.ask(Ask::Record);
            let said = desk.keys(&[i32::from(code), -i32::from(code), 59, -59]);
            assert_eq!(said, [if may_be_held(code) { Say::Recorded(code) } else { Say::Refused }], "{code}");
        }
    }

    #[test]
    fn recording_waits_for_the_whole_copilot_key() {
        let mut desk = Desk::new(RIGHT_CTRL);
        desk.ask(Ask::Record);
        assert_eq!(desk.keys(&[125, 42, 193, -193, -42, -125]), [Say::Recorded(F23)]);
        desk.ask(Ask::Record);
        assert_eq!(desk.keys(&[42, 30, -30, -42]), [Say::Refused]);
    }

    #[test]
    fn recording_ends_by_itself() {
        let mut watch = Watch::default();
        let start = Instant::now();
        watch.ask(Ask::Record, start, |_| false);
        assert_eq!(watch.time(start + Duration::from_secs(9)), None);
        assert_eq!(watch.time(start + RECORDING_TIME), Some(Say::RecordingEnded));
        assert_eq!(watch.key(RIGHT_CTRL, true, &Modifiers::default()), None);
    }

    #[test]
    fn unplugging_the_keyboard_releases_the_key() {
        let mut desk = Desk::new(RIGHT_CTRL);
        desk.keys(&[97]);
        assert_eq!(desk.watch.keyboard_gone(|_| true), None); // held on another one
        assert_eq!(desk.watch.keyboard_gone(|_| false), Some(Say::Up));
        assert_eq!(desk.watch.keyboard_gone(|_| false), None);
    }

    #[test]
    fn both_sides_understand_each_other() {
        let mut everything = vec![DOWN, SHORTCUT, Say::Up, Say::OtherKey, Say::Escape, Say::Typed, Say::Watching];
        everything.extend([Say::Refused, Say::Recorded(183), Say::RecordingEnded, Say::Held, Say::Released]);
        assert!(everything.iter().all(|say| Say::parse(&say.to_string()) == Some(*say)));
        assert!(
            [Ask::Watch(97), Ask::IsDown, Ask::WhenTyped, Ask::Record]
                .iter()
                .all(|ask| Ask::parse(&ask.to_string()) == Some(*ask))
        );
        assert_eq!(Ask::parse("watch -1"), None);
        assert_eq!(Ask::parse(""), None);
    }
}
