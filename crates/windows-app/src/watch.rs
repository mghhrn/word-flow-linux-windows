//! Decides what each key event means. It sees every key, keeps none of them, and says only what `Answer` can hold.

use crate::keycodes::{self as keys, is_modifier, may_be_held};
use std::time::Duration;
use wordflow_core::hold_key::Event;

/// One event of the keyboard, without those that Word Flow made itself.
#[derive(Clone, Copy, Debug)]
pub struct Key {
    pub code: u16,
    pub scan: u32,
    pub is_down: bool,
}

/// What follows from a key event.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Answer {
    pub event: Option<Event>,
    /// Keep the event from every other app.
    pub swallow: bool,
    /// Press a key that does nothing, so that releasing the hold key opens no menu.
    pub mask: bool,
    /// The hold key was released so soon that this keyboard cannot hold it.
    pub cannot_be_held: bool,
    /// The user typed something. Which key it was is not said.
    pub typed: bool,
    /// The key for "Other…", or `None` if it is needed for typing.
    pub recorded: Option<Option<u16>>,
}

/// On layouts with AltGr, Windows sends a left Ctrl with this scan code before right Alt.
const FALSE_CTRL: u32 = 0x21D;
/// Some keyboards release the Copilot key at once, even while it is held.
const TOO_SOON: Duration = Duration::from_millis(50);
/// A held key repeats at least this often once it has begun to.
const REPEATS_WITHIN: Duration = Duration::from_secs(1);
pub const RECORDING_TIME: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug)]
struct Hold {
    since: Duration,
    /// No other app was told. Windows then does not know that the key is down either.
    is_swallowed: bool,
    last_repeat: Option<Duration>,
    /// It began with another modifier, so it is a shortcut of the app in front.
    is_shortcut: bool,
}

#[derive(Debug)]
pub struct Watch {
    code: u16,
    hold: Option<Hold>,
    /// Keys whose press was swallowed. Their release must be too.
    swallowed: Vec<u16>,
    is_false_ctrl_down: bool,
    recording_until: Option<Duration>,
}

impl Watch {
    pub fn new(code: u16) -> Watch {
        Watch { code, hold: None, swallowed: Vec::new(), is_false_ctrl_down: false, recording_until: None }
    }

    pub fn code(&self) -> u16 {
        self.code
    }

    pub fn is_held(&self) -> bool {
        self.hold.is_some()
    }

    /// Forgets a hold, after sleep or when the key was changed.
    pub fn reset(&mut self, code: u16) {
        (self.code, self.hold, self.is_false_ctrl_down) = (code, None, false);
    }

    /// The next key is the answer.
    pub fn record(&mut self, now: Duration) {
        self.recording_until = Some(now + RECORDING_TIME);
    }

    pub fn stop_recording(&mut self) {
        self.recording_until = None;
    }

    /// `is_down` asks Windows. Times count from any fixed moment.
    pub fn key(&mut self, key: Key, now: Duration, is_down: impl Fn(u16) -> bool) -> Answer {
        if !key.is_down && self.swallowed.contains(&key.code) {
            self.swallowed.retain(|code| *code != key.code);
            let answer = if key.code == self.code { self.released(now) } else { Answer::default() };
            return Answer { swallow: true, ..answer };
        }
        if key.code == keys::LEFT_CTRL && key.scan == FALSE_CTRL {
            self.is_false_ctrl_down = key.is_down;
            return Answer::default();
        }
        if self.recording_until.take_if(|until| *until <= now).is_none() && self.recording_until.is_some() {
            return self.recorded(key);
        }
        match (key.code == self.code, key.is_down) {
            (true, true) => self.pressed(now, is_down),
            (true, false) => self.released(now),
            (false, true) => self.other(key.code),
            (false, false) => Answer::default(),
        }
    }

    fn pressed(&mut self, now: Duration, is_down: impl Fn(u16) -> bool) -> Answer {
        if let Some(hold) = &mut self.hold {
            hold.last_repeat = Some(now);
            return Answer { swallow: hold.is_swallowed, ..Answer::default() };
        }
        let other_modifiers = keys::MODIFIERS
            .into_iter()
            .filter(|code| *code != self.code && !self.is_part_of_hold_key(*code))
            .filter(|code| !(*code == keys::LEFT_CTRL && self.is_false_ctrl_down))
            .any(&is_down);
        let is_swallowed = !other_modifiers && !is_modifier(self.code);
        if is_swallowed {
            self.swallowed.push(self.code);
        }
        self.hold = Some(Hold { since: now, is_swallowed, last_repeat: None, is_shortcut: other_modifiers });
        let opens_menu = match self.code {
            keys::RIGHT_ALT | keys::RIGHT_WIN => true,
            _ => self.code == keys::F23 && is_down(keys::LEFT_WIN),
        };
        Answer {
            event: Some(Event::Down { other_modifiers }),
            swallow: is_swallowed,
            mask: opens_menu && !other_modifiers,
            ..Answer::default()
        }
    }

    fn released(&mut self, now: Duration) -> Answer {
        let Some(hold) = self.hold.take() else { return Answer::default() };
        let cannot_be_held = self.code == keys::F23 && now.saturating_sub(hold.since) < TOO_SOON;
        Answer { event: Some(Event::Up), cannot_be_held, ..Answer::default() }
    }

    fn other(&mut self, code: u16) -> Answer {
        match self.hold {
            None => Answer { typed: !is_modifier(code), ..Answer::default() },
            // The Copilot key may repeat its own modifiers.
            Some(_) if self.is_part_of_hold_key(code) => Answer::default(),
            Some(hold) if code == keys::ESCAPE && !hold.is_shortcut => {
                if !self.swallowed.contains(&code) {
                    self.swallowed.push(code);
                }
                Answer { event: Some(Event::Escape), swallow: true, ..Answer::default() }
            }
            Some(_) => Answer { event: Some(Event::OtherKey), typed: !is_modifier(code), ..Answer::default() },
        }
    }

    fn recorded(&mut self, key: Key) -> Answer {
        // These two may be the beginning of the Copilot key. Alone, they end with their release.
        let may_be_copilot = key.code == keys::LEFT_WIN || key.code == keys::LEFT_SHIFT;
        if key.is_down == may_be_copilot {
            return Answer::default();
        }
        self.recording_until = None;
        let accepted = (key.is_down && may_be_held(key.code)).then_some(key.code);
        // It was meant for Word Flow. Modifiers pass, or the system would think them still down.
        let swallow = key.is_down && !is_modifier(key.code);
        if swallow {
            self.swallowed.push(key.code);
        }
        Answer { recorded: Some(accepted), swallow, mask: accepted == Some(keys::F23), ..Answer::default() }
    }

    fn is_part_of_hold_key(&self, code: u16) -> bool {
        self.code == keys::F23 && (code == keys::LEFT_WIN || code == keys::LEFT_SHIFT)
    }

    /// The regular check during a hold. `None` while nothing is held.
    pub fn check(&mut self, now: Duration, is_down: impl Fn(u16) -> bool) -> Option<Event> {
        let hold = self.hold?;
        let still_down = match (hold.is_swallowed, hold.last_repeat) {
            (false, _) => is_down(self.code),
            // Windows does not know. A key that had begun to repeat and stopped is up.
            (true, Some(last)) => now.saturating_sub(last) < REPEATS_WITHIN,
            (true, None) => true,
        };
        if !still_down {
            self.hold = None;
        }
        Some(Event::Tick { still_down })
    }

    /// Whether recording a key ran out of time.
    pub fn recording_ended(&mut self, now: Duration) -> bool {
        self.recording_until.take_if(|until| *until <= now).is_some()
    }

    pub fn is_recording(&self) -> bool {
        self.recording_until.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keycodes::*;
    use std::collections::BTreeSet;
    use wordflow_core::hold_key::{Action, HoldKeyMachine};

    const A: u16 = 0x41;

    /// A keyboard, what Windows believes is down, and everything that follows.
    struct Desk {
        watch: Watch,
        machine: HoldKeyMachine,
        down: BTreeSet<u16>,
        now: Duration,
        actions: Vec<Action>,
        /// What the app in front receives: key and whether it went down.
        passed: Vec<(u16, bool)>,
        last: Answer,
    }

    impl Desk {
        fn new(code: u16) -> Desk {
            Desk {
                watch: Watch::new(code),
                machine: HoldKeyMachine::default(),
                down: BTreeSet::new(),
                now: Duration::from_secs(100),
                actions: vec![],
                passed: vec![],
                last: Answer::default(),
            }
        }

        fn key(&mut self, code: u16, scan: u32, is_down: bool) -> &mut Desk {
            let down = self.down.clone();
            self.last = self.watch.key(Key { code, scan, is_down }, self.now, |code| down.contains(&code));
            if !self.last.swallow {
                self.passed.push((code, is_down));
                if is_down {
                    self.down.insert(code)
                } else {
                    self.down.remove(&code)
                };
            }
            self.feed(self.last.event);
            self
        }

        fn feed(&mut self, event: Option<Event>) {
            self.actions.extend(event.and_then(|event| self.machine.handle(event, self.now)));
        }

        fn down(&mut self, code: u16) -> &mut Desk {
            self.key(code, 0, true)
        }

        fn up(&mut self, code: u16) -> &mut Desk {
            self.key(code, 0, false)
        }

        fn wait(&mut self, milliseconds: u64) -> &mut Desk {
            self.now += Duration::from_millis(milliseconds);
            self
        }

        fn check(&mut self) -> &mut Desk {
            let down = self.down.clone();
            let event = self.watch.check(self.now, |code| down.contains(&code));
            self.feed(event);
            self
        }
    }

    #[test]
    fn right_ctrl_dictates_and_still_reaches_the_app() {
        let mut desk = Desk::new(RIGHT_CTRL);
        desk.down(RIGHT_CTRL).wait(500).down(RIGHT_CTRL).wait(500).check().up(RIGHT_CTRL);
        assert_eq!(desk.actions, [Action::Start, Action::Finish]);
        assert_eq!(desk.passed.len(), 3);
        assert!(!desk.watch.is_held());
    }

    #[test]
    fn a_shortcut_with_the_hold_key_is_no_dictation() {
        let mut desk = Desk::new(RIGHT_CTRL);
        desk.down(RIGHT_CTRL).wait(300).down(0x43).up(0x43).wait(300).up(RIGHT_CTRL);
        assert_eq!(desk.actions, [Action::Start, Action::Cancel]);
        assert!(desk.passed.contains(&(0x43, true)), "the app still copies");
        let mut desk = Desk::new(RIGHT_CTRL);
        desk.down(LEFT_SHIFT).down(RIGHT_CTRL).wait(500).up(RIGHT_CTRL).up(LEFT_SHIFT);
        assert!(desk.actions.is_empty());
    }

    #[test]
    fn escape_cancels_and_reaches_nobody() {
        let mut desk = Desk::new(RIGHT_CTRL);
        desk.down(RIGHT_CTRL).wait(300).down(ESCAPE).down(ESCAPE).up(ESCAPE).up(RIGHT_CTRL);
        assert_eq!(desk.actions, [Action::Start, Action::Cancel]);
        assert!(!desk.passed.iter().any(|(code, _)| *code == ESCAPE));
        desk.down(ESCAPE).up(ESCAPE);
        assert_eq!(desk.passed.iter().filter(|(code, _)| *code == ESCAPE).count(), 2, "only during a hold");
    }

    #[test]
    fn escape_released_after_the_hold_key_is_swallowed_too() {
        let mut desk = Desk::new(RIGHT_CTRL);
        desk.down(RIGHT_CTRL).wait(300).down(ESCAPE).up(RIGHT_CTRL).up(ESCAPE);
        assert!(!desk.passed.iter().any(|(code, _)| *code == ESCAPE));
    }

    #[test]
    fn keys_that_are_no_modifiers_are_swallowed_whole() {
        for code in [APPS, PAUSE, SCROLL_LOCK, F13] {
            let mut desk = Desk::new(code);
            desk.down(code).wait(400).down(code).wait(100).check().up(code);
            assert_eq!(desk.actions, [Action::Start, Action::Finish], "{code:#x}");
            assert!(desk.passed.is_empty(), "{code:#x}");
            // As part of a shortcut it belongs to the app.
            desk.down(LEFT_CTRL).down(code).up(code).up(LEFT_CTRL);
            assert_eq!(desk.passed.len(), 4, "{code:#x}");
            assert_eq!(desk.actions.len(), 2);
        }
    }

    #[test]
    fn a_missed_release_is_noticed() {
        let mut desk = Desk::new(RIGHT_CTRL);
        desk.down(RIGHT_CTRL).wait(500);
        desk.down.clear();
        desk.check();
        assert_eq!(desk.actions, [Action::Start, Action::Finish]);
        // Windows never knew that this one was down, but it stopped repeating.
        let mut desk = Desk::new(F13);
        desk.down(F13).wait(900).check().wait(100).down(F13).wait(500).check();
        assert_eq!(desk.actions, [Action::Start]);
        desk.wait(600).check();
        assert_eq!(desk.actions, [Action::Start, Action::Finish]);
        assert!(!desk.watch.is_held());
    }

    #[test]
    fn alt_gr_is_right_alt_alone() {
        let mut desk = Desk::new(RIGHT_ALT);
        desk.key(LEFT_CTRL, 0x21D, true).down(RIGHT_ALT);
        assert!(desk.last.mask, "or the app in front would open its menu");
        desk.wait(500).key(LEFT_CTRL, 0x21D, true).down(RIGHT_ALT).wait(200);
        desk.key(LEFT_CTRL, 0x21D, false).up(RIGHT_ALT);
        assert_eq!(desk.actions, [Action::Start, Action::Finish]);
        // The real one counts.
        let mut desk = Desk::new(RIGHT_ALT);
        desk.key(LEFT_CTRL, 0x1D, true).down(RIGHT_ALT).wait(500).up(RIGHT_ALT);
        assert!(desk.actions.is_empty());
    }

    #[test]
    fn the_copilot_key_brings_its_own_modifiers() {
        let mut desk = Desk::new(F23);
        desk.down(LEFT_WIN).down(LEFT_SHIFT).down(F23);
        assert!(desk.last.mask, "or releasing Win would open the Start menu");
        desk.wait(500).down(LEFT_WIN).down(LEFT_SHIFT).down(F23).wait(300);
        desk.up(F23);
        assert!(!desk.last.cannot_be_held);
        desk.up(LEFT_SHIFT).up(LEFT_WIN);
        assert_eq!(desk.actions, [Action::Start, Action::Finish]);
        assert!(!desk.passed.iter().any(|(code, _)| *code == F23));
    }

    #[test]
    fn a_copilot_key_that_cannot_be_held_is_noticed() {
        let mut desk = Desk::new(F23);
        desk.down(LEFT_WIN).down(LEFT_SHIFT).down(F23).wait(20).up(F23);
        assert!(desk.last.cannot_be_held);
        assert_eq!(desk.actions, [Action::Start, Action::Cancel]);
    }

    #[test]
    fn typing_is_noticed_without_saying_what() {
        let mut desk = Desk::new(RIGHT_CTRL);
        desk.down(A);
        assert_eq!(desk.last, Answer { typed: true, ..Answer::default() });
        desk.up(A).down(LEFT_SHIFT);
        assert_eq!(desk.last, Answer::default());
    }

    #[test]
    fn records_one_key_and_refuses_those_for_typing() {
        let mut desk = Desk::new(RIGHT_CTRL);
        desk.watch.record(desk.now);
        desk.down(0x7D);
        assert_eq!(desk.last.recorded, Some(Some(0x7D)));
        desk.up(0x7D);
        assert!(desk.passed.is_empty() && desk.actions.is_empty());
        for code in [A, ESCAPE, 0x20, LEFT_CTRL] {
            desk.watch.record(desk.now);
            desk.down(code);
            assert_eq!(desk.last.recorded, Some(None), "{code:#x}");
            desk.up(code);
        }
        // The modifiers of the Copilot key are not the answer yet. Alone, they are one that is refused.
        desk.watch.record(desk.now);
        desk.down(LEFT_WIN).down(LEFT_SHIFT).down(F23);
        assert_eq!(desk.last.recorded, Some(Some(F23)));
        desk.up(F23).up(LEFT_SHIFT).up(LEFT_WIN);
        desk.watch.record(desk.now);
        desk.down(LEFT_SHIFT).up(LEFT_SHIFT);
        assert_eq!(desk.last.recorded, Some(None));
    }

    #[test]
    fn recording_ends_by_itself() {
        let mut desk = Desk::new(RIGHT_CTRL);
        desk.watch.record(desk.now);
        assert!(!desk.watch.recording_ended(desk.now));
        desk.wait(10_000);
        desk.down(A);
        assert_eq!(desk.last.recorded, None);
        assert!(!desk.watch.is_recording());
    }
}
