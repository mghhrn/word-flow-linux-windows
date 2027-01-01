//! Windows' numbers for keys, and which of them may be a hold key.

use wordflow_core::settings::HoldKey;

pub const PAUSE: u16 = 0x13;
pub const ESCAPE: u16 = 0x1B;
/// The Windows keys.
pub const LEFT_WIN: u16 = 0x5B;
pub const RIGHT_WIN: u16 = 0x5C;
/// The Menu key.
pub const APPS: u16 = 0x5D;
pub const F13: u16 = 0x7C;
/// The Copilot key. It arrives as left Win + left Shift + F23.
pub const F23: u16 = 0x86;
pub const SCROLL_LOCK: u16 = 0x91;
pub const LEFT_SHIFT: u16 = 0xA0;
pub const RIGHT_SHIFT: u16 = 0xA1;
pub const LEFT_CTRL: u16 = 0xA2;
pub const RIGHT_CTRL: u16 = 0xA3;
pub const LEFT_ALT: u16 = 0xA4;
pub const RIGHT_ALT: u16 = 0xA5;
/// Assigned to nothing. Pressing it between Alt or Win going down and up keeps Windows from opening a menu.
pub const NOTHING: u16 = 0xE8;

pub const MODIFIERS: [u16; 8] =
    [LEFT_SHIFT, RIGHT_SHIFT, LEFT_CTRL, RIGHT_CTRL, LEFT_ALT, RIGHT_ALT, LEFT_WIN, RIGHT_WIN];

pub fn is_modifier(code: u16) -> bool {
    MODIFIERS.contains(&code)
}

/// Lists what is allowed, so a key nobody thought of is refused as one that may be needed for typing.
pub fn may_be_held(code: u16) -> bool {
    matches!(code,
        RIGHT_SHIFT | RIGHT_CTRL | RIGHT_ALT | RIGHT_WIN | APPS | PAUSE | SCROLL_LOCK
        | 0x70..=0x87 // F1 to F24
        | 0x21..=0x24 | 0x2C | 0x2D // Page Up, Page Down, End, Home, Print Screen, Insert
        | 0xA6..=0xB7) // browser, volume, media and programmable keys
}

pub fn code(key: HoldKey) -> u16 {
    match key {
        HoldKey::RightCtrl => RIGHT_CTRL,
        HoldKey::RightAlt => RIGHT_ALT,
        HoldKey::Menu => APPS,
        HoldKey::Pause => PAUSE,
        HoldKey::ScrollLock => SCROLL_LOCK,
        HoldKey::F13 => F13,
        HoldKey::Copilot => F23,
        HoldKey::Other(code) if may_be_held(code) => code,
        // From a settings file changed by hand.
        HoldKey::Other(_) => RIGHT_CTRL,
    }
}

/// A recorded key. The ones with a name of their own get it.
pub fn hold_key(recorded: u16) -> HoldKey {
    HoldKey::OFFERED.into_iter().find(|key| code(*key) == recorded).unwrap_or(HoldKey::Other(recorded))
}

/// Keys with names, besides letters, digits and F keys, that the language shortcut may use.
const NAMED: [(u16, &str); 10] = [
    (0x20, "Space"),
    (0x21, "Page_Up"),
    (0x22, "Page_Down"),
    (0x23, "End"),
    (0x24, "Home"),
    (0x25, "Left"),
    (0x26, "Up"),
    (0x27, "Right"),
    (0x28, "Down"),
    (0x2D, "Insert"),
];

/// The key of the language shortcut, as it is written in the settings.
pub fn shortcut_key(code: u16) -> Option<String> {
    match code {
        0x30..=0x39 | 0x41..=0x5A => Some(char::from(code as u8).to_ascii_lowercase().to_string()),
        0x70..=0x87 => Some(format!("F{}", code - 0x6F)),
        _ => NAMED.iter().find(|(named, _)| *named == code).map(|(_, name)| name.to_string()),
    }
}

/// The opposite of `shortcut_key`.
pub fn shortcut_code(key: &str) -> Option<u16> {
    (0..0x100).find(|code| shortcut_key(*code).is_some_and(|name| name.eq_ignore_ascii_case(key)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_for_typing_are_refused() {
        // Backspace, Tab, Enter, Caps Lock, the keys of input methods, Escape, Space, arrows, Delete
        let editing = [0x08, 0x09, 0x0D, 0x14, 0x1B, 0x20, 0x25, 0x26, 0x27, 0x28, 0x2E];
        // digits and letters, the number pad and Num Lock, punctuation in every layout, characters sent by programs
        let typing = (0x30..=0x5A).chain(0x5F..=0x6F).chain([0x90]).chain(0xBA..=0xFF);
        for code in editing.into_iter().chain(0x15..=0x1F).chain(typing).chain([LEFT_CTRL, LEFT_SHIFT, LEFT_ALT]) {
            assert!(!may_be_held(code), "{code:#x}");
        }
        assert!(!may_be_held(LEFT_WIN) && !may_be_held(0));
    }

    #[test]
    fn every_offered_key_is_allowed_and_found_again() {
        for key in HoldKey::OFFERED {
            assert!(may_be_held(code(key)));
            assert_eq!(hold_key(code(key)), key);
        }
        assert_eq!(hold_key(0x7D), HoldKey::Other(0x7D));
        assert_eq!(code(HoldKey::Other(0x41)), RIGHT_CTRL, "never a letter");
    }

    #[test]
    fn keys_of_the_language_shortcut_survive_the_settings_file() {
        for code in [0x4C, 0x31, 0x70, 0x87, 0x20, 0x28] {
            assert_eq!(shortcut_code(&shortcut_key(code).unwrap()), Some(code));
        }
        assert_eq!((shortcut_key(0x4C).as_deref(), shortcut_code("L")), (Some("l"), Some(0x4C)));
        // Backspace, Escape and modifiers are no keys for a shortcut.
        assert!([0x08, 0x1B, 0x11, 0xA3].into_iter().all(|code| shortcut_key(code).is_none()));
        assert_eq!(shortcut_code("nonsense"), None);
    }
}
