//! Decides what a hold of the dictation key means. Pure: it is told the time and what happened.

use std::sync::{Condvar, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    Down {
        other_modifiers: bool,
    },
    Up,
    /// Any other key, including other modifiers.
    OtherKey,
    Escape,
    /// The computer slept or locked, the user changed, or the hold key was changed.
    Interrupted,
    /// Regular check while holding.
    Tick {
        still_down: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Start,
    Finish,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Idle,
    Holding {
        since: Duration,
    },
    /// The key is still down, but this hold is over.
    Spent,
}

pub const MINIMUM_HOLD: Duration = Duration::from_millis(250);
pub const MAXIMUM_HOLD: Duration = Duration::from_secs(5 * 60);
/// How often to check during a hold that the key is really still down. Nothing runs while idle.
pub const CHECK_EVERY: Duration = Duration::from_millis(250);

#[derive(Debug)]
pub struct HoldKeyMachine {
    state: State,
}

impl Default for HoldKeyMachine {
    fn default() -> Self {
        HoldKeyMachine { state: State::Idle }
    }
}

impl HoldKeyMachine {
    pub fn is_holding(&self) -> bool {
        matches!(self.state, State::Holding { .. })
    }

    /// `now` is the time since any fixed moment.
    pub fn handle(&mut self, event: Event, now: Duration) -> Option<Action> {
        let (state, action) = match (self.state, event) {
            // With another modifier already down this is the start of a shortcut, not a dictation.
            (State::Idle | State::Spent, Event::Down { other_modifiers: true }) => (State::Spent, None),
            (State::Idle | State::Spent, Event::Down { other_modifiers: false }) => {
                (State::Holding { since: now }, Some(Action::Start))
            }
            (State::Holding { since }, Event::Up | Event::Tick { still_down: false }) => {
                let long_enough = now.saturating_sub(since) >= MINIMUM_HOLD;
                (State::Idle, Some(if long_enough { Action::Finish } else { Action::Cancel }))
            }
            (State::Holding { since }, Event::Tick { still_down: true })
                if now.saturating_sub(since) >= MAXIMUM_HOLD =>
            {
                (State::Spent, Some(Action::Finish))
            }
            (State::Holding { .. }, Event::OtherKey | Event::Escape) => (State::Spent, Some(Action::Cancel)),
            (State::Holding { .. }, Event::Interrupted) => (State::Idle, Some(Action::Cancel)),
            (State::Spent, Event::Up | Event::Interrupted) => (State::Idle, None),
            (state, _) => (state, None),
        };
        self.state = state;
        action
    }
}

/// Whether the hold key is down, and whether the user typed since the last insertion. Shared between threads.
#[derive(Default)]
pub struct Hands {
    state: Mutex<(bool, bool)>,
    changed: Condvar,
}

impl Hands {
    pub fn set_held(&self, held: bool) {
        self.state.lock().unwrap().0 = held;
        self.changed.notify_all();
    }

    pub fn wait_until_released(&self) {
        drop(self.changed.wait_while(self.state.lock().unwrap(), |(held, _)| *held).unwrap());
    }

    pub fn is_held(&self) -> bool {
        self.state.lock().unwrap().0
    }

    pub fn has_typed(&self) -> bool {
        self.state.lock().unwrap().1
    }

    pub fn set_typed(&self, typed: bool) {
        self.state.lock().unwrap().1 = typed;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOWN: Event = Event::Down { other_modifiers: false };
    const HELD: Event = Event::Tick { still_down: true };
    const GONE: Event = Event::Tick { still_down: false };

    fn run(steps: &[(Event, f64)]) -> Vec<Action> {
        let mut machine = HoldKeyMachine::default();
        steps.iter().filter_map(|&(event, at)| machine.handle(event, Duration::from_secs_f64(at))).collect()
    }

    #[test]
    fn hold_and_release_dictates() {
        assert_eq!(run(&[(DOWN, 0.0), (Event::Up, 2.0)]), [Action::Start, Action::Finish]);
    }

    #[test]
    fn recording_starts_at_once() {
        assert_eq!(run(&[(DOWN, 0.0)]), [Action::Start]);
    }

    #[test]
    fn short_tap_is_discarded() {
        assert_eq!(run(&[(DOWN, 0.0), (Event::Up, 0.2)]), [Action::Start, Action::Cancel]);
        assert_eq!(run(&[(DOWN, 0.0), (Event::Up, 0.25)]), [Action::Start, Action::Finish]);
    }

    #[test]
    fn another_key_cancels_once_and_stays_cancelled() {
        let steps = [(DOWN, 0.0), (Event::OtherKey, 1.0), (Event::OtherKey, 1.1), (HELD, 1.2), (Event::Up, 3.0)];
        assert_eq!(run(&steps), [Action::Start, Action::Cancel]);
    }

    #[test]
    fn escape_cancels() {
        assert_eq!(run(&[(DOWN, 0.0), (Event::Escape, 1.0), (Event::Up, 2.0)]), [Action::Start, Action::Cancel]);
    }

    #[test]
    fn other_modifier_first_means_shortcut() {
        assert_eq!(run(&[(Event::Down { other_modifiers: true }, 0.0), (Event::Up, 2.0)]), []);
    }

    #[test]
    fn works_again_after_each_ending() {
        let mut machine = HoldKeyMachine::default();
        let endings: [&[Event]; 6] = [
            &[Event::Up],
            &[Event::OtherKey, Event::Up],
            &[Event::Escape, Event::Up],
            &[Event::Interrupted],
            &[GONE],
            &[Event::OtherKey],
        ];
        for ending in endings {
            assert_eq!(machine.handle(DOWN, Duration::ZERO), Some(Action::Start));
            for &event in ending {
                machine.handle(event, Duration::from_secs(1));
            }
        }
        assert_eq!(machine.handle(DOWN, Duration::ZERO), Some(Action::Start));
    }

    #[test]
    fn missed_release_is_noticed_by_the_next_check() {
        assert_eq!(run(&[(DOWN, 0.0), (HELD, 1.0), (GONE, 1.25), (Event::Up, 9.0)]), [Action::Start, Action::Finish]);
    }

    #[test]
    fn finishes_after_five_minutes() {
        let steps = [(DOWN, 0.0), (HELD, 299.0), (HELD, 300.0), (HELD, 301.0), (Event::Up, 400.0)];
        assert_eq!(run(&steps), [Action::Start, Action::Finish]);
    }

    #[test]
    fn sleep_or_lock_discards() {
        assert_eq!(run(&[(DOWN, 0.0), (Event::Interrupted, 5.0), (Event::Up, 6.0)]), [Action::Start, Action::Cancel]);
    }

    #[test]
    fn stray_events_do_nothing_when_idle() {
        let steps =
            [(Event::Up, 0.0), (Event::OtherKey, 1.0), (Event::Escape, 2.0), (Event::Interrupted, 3.0), (GONE, 4.0)];
        assert_eq!(run(&steps), []);
    }
}
