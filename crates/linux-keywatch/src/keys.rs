//! Key codes from linux/input-event-codes.h, and which of them may be a hold key.

pub const ESC: u16 = 1;
pub const A: u16 = 30;
pub const LEFT_CTRL: u16 = 29;
pub const LEFT_SHIFT: u16 = 42;
pub const RIGHT_SHIFT: u16 = 54;
pub const LEFT_ALT: u16 = 56;
pub const SCROLL_LOCK: u16 = 70;
pub const RIGHT_CTRL: u16 = 97;
pub const RIGHT_ALT: u16 = 100;
pub const PAUSE: u16 = 119;
pub const LEFT_META: u16 = 125;
pub const RIGHT_META: u16 = 126;
/// The Menu key.
pub const COMPOSE: u16 = 127;
pub const F13: u16 = 183;
/// The Copilot key. It arrives as left Super + left Shift + F23.
pub const F23: u16 = 193;

pub const MODIFIERS: [u16; 8] =
    [LEFT_CTRL, LEFT_SHIFT, RIGHT_SHIFT, LEFT_ALT, RIGHT_CTRL, RIGHT_ALT, LEFT_META, RIGHT_META];

/// The keys offered by name in Settings.
pub const OFFERED: [(u16, &str); 7] = [
    (RIGHT_CTRL, "Right Ctrl"),
    (RIGHT_ALT, "Right Alt"),
    (COMPOSE, "Menu"),
    (PAUSE, "Pause"),
    (SCROLL_LOCK, "Scroll Lock"),
    (F13, "F13"),
    (F23, "Copilot"),
];

/// Whether a key may be watched or named. Lists what is allowed, so a key nobody thought of is refused: otherwise an
/// app could ask for one letter after another and read what is typed.
pub fn may_be_held(code: u16) -> bool {
    matches!(code,
        RIGHT_SHIFT | RIGHT_CTRL | RIGHT_ALT | RIGHT_META | COMPOSE | PAUSE | SCROLL_LOCK
        | 59..=68 | 87 | 88 | 183..=194 // F1 to F10, F11, F12, F13 to F24
        | 99 | 102 | 104 | 107 | 109 | 110 // SysRq, Home, Page Up, End, Page Down, Insert
        | 113..=115 | 163..=166 // volume and media keys
        | 148 | 149 | 202 | 203) // programmable keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_for_typing_are_refused() {
        // Escape, digits, punctuation, Backspace, Tab, letters, Enter, left Ctrl and Shift, Space, left Alt, Caps Lock
        let typing = (1..=53).chain(55..=58);
        // Num Lock and the number pad, the extra keys of European and Asian keyboards, more of the number pad,
        // arrows, Delete, left Super, number pad brackets
        let more =
            [69, 71, 83, 85, 86, 89, 90, 92, 93, 94, 95, 96, 98, 103, 105, 106, 108, 111, 117, 121, 122, 123, 124];
        for code in typing.chain(more).chain(72..=82).chain([LEFT_META, 179, 180]) {
            assert!(!may_be_held(code), "{code}");
        }
    }

    #[test]
    fn every_offered_key_is_allowed() {
        assert!(OFFERED.iter().all(|(code, _)| may_be_held(*code)));
    }
}
