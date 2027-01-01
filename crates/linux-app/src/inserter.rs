//! Puts text into the app in front: directly where it can, otherwise through the clipboard.

use crate::clipboard::{Clipboard, Receipt};
use crate::keys::Keys;
use crate::shell::{Focus, Shell};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use wordflow_core::insertion::{InsertionMethod, InsertionResult, TextInserter, needs_space, single_line};
use xkbcommon::xkb;

/// Terminals paste with Ctrl+Shift+V. Most say what they are; these are also known by name.
const TERMINALS: [&str; 10] = [
    "org.gnome.Ptyxis",
    "org.gnome.Terminal",
    "org.gnome.Console",
    "kitty",
    "Alacritty",
    "foot",
    "org.wezfurlong.wezterm",
    "com.mitchellh.ghostty",
    "org.kde.konsole",
    "com.gexperts.Tilix",
];

/// How IBus numbers the kind of field that a terminal announces.
const TERMINAL: i32 = 10;

/// The V key of an ordinary keyboard.
const KEY_V: u32 = 47;

pub struct LinuxInserter {
    shell: Shell,
    keys: Keys,
    clipboard: Option<Clipboard>,
    /// The app that got the last text.
    last_app: Option<String>,
    /// How the last insertion went, for the report.
    pub last: Details,
}

#[derive(Clone, Debug, Default)]
pub struct Details {
    pub focus: Focus,
    pub method: Option<InsertionMethod>,
    pub added_space: bool,
    pub receipt: Option<Receipt>,
    pub problem: Option<String>,
}

impl LinuxInserter {
    pub fn new(shell: Shell, keys: Keys) -> LinuxInserter {
        LinuxInserter { shell, keys, clipboard: None, last_app: None, last: Details::default() }
    }

    /// The app in front, and how to paste there.
    pub fn app_in_front(&self) -> (String, InsertionMethod) {
        let focus = self.shell.announced_focus().unwrap_or_default();
        let method = Self::paste_method(&focus);
        (focus.app, method)
    }

    fn paste_method(focus: &Focus) -> InsertionMethod {
        let is_terminal = focus.purpose == TERMINAL || TERMINALS.contains(&focus.app.as_str());
        if is_terminal { InsertionMethod::PasteInTerminal } else { InsertionMethod::Paste }
    }

    fn resolve(method: InsertionMethod, focus: &Focus) -> InsertionMethod {
        match method {
            InsertionMethod::Automatic if focus.has_field => InsertionMethod::Direct,
            InsertionMethod::Automatic => Self::paste_method(focus),
            other => other,
        }
    }

    fn paste(&mut self, text: &str, layout: &str, in_terminal: bool) -> InsertionResult {
        let secure = Arc::new(AtomicBool::new(false));
        let (shell, is_secure, key) = (self.shell.clone(), secure.clone(), key_for_v(layout));
        let press = move || match shell.press_paste(key, in_terminal) {
            Ok(()) => true,
            Err(reason) => {
                is_secure.store(reason == InsertionResult::Secure, Ordering::SeqCst);
                false
            }
        };
        let result = match &self.clipboard {
            Some(clipboard) => clipboard.lend(text, press),
            None => Clipboard::connect().and_then(|new| self.clipboard.insert(new).lend(text, press)),
        };
        match result {
            Ok(receipt) => {
                let taken = receipt.taken;
                self.last.receipt = Some(receipt);
                match (secure.load(Ordering::SeqCst), taken) {
                    (true, _) => InsertionResult::Secure,
                    (_, true) => InsertionResult::Inserted,
                    _ => InsertionResult::Ignored,
                }
            }
            Err(error) => {
                self.last.problem = Some(error.to_string());
                self.clipboard = None; // the connection may be broken
                InsertionResult::Ignored
            }
        }
    }
}

impl TextInserter for LinuxInserter {
    fn insert(&mut self, text: &str, language: &str, method: InsertionMethod) -> InsertionResult {
        self.last = Details::default();
        let Ok(mut focus) = self.shell.focus() else {
            self.last.problem = Some("The desktop extension did not answer".into());
            return InsertionResult::Ignored;
        };
        if Self::resolve(method, &focus) != InsertionMethod::Direct && self.keys.hands.is_held() {
            // The system would combine the held key with the paste shortcut. By then another app may be in front.
            self.keys.hands.wait_until_released();
            focus = self.shell.focus().unwrap_or(focus);
        }
        let method = Self::resolve(method, &focus);
        self.last.focus = focus.clone();
        self.last.method = Some(method);
        if focus.is_secure {
            return InsertionResult::Secure;
        }
        let continuing = self.last_app.as_ref() == Some(&focus.app) && !self.keys.hands.has_typed();
        let mut text = single_line(text);
        if needs_space(focus.before.as_deref(), continuing, &text, language) {
            self.last.added_space = true;
            text.insert(0, ' ');
        }
        let result = match method {
            InsertionMethod::Direct => self.shell.insert(&text),
            InsertionMethod::Paste => self.paste(&text, &focus.layout, false),
            InsertionMethod::PasteInTerminal => self.paste(&text, &focus.layout, true),
            _ => InsertionResult::Ignored,
        };
        if matches!(result, InsertionResult::Inserted | InsertionResult::Unconfirmed) {
            self.last_app = Some(focus.app);
            self.keys.forget_typing();
        }
        result
    }
}

/// The key that types "v" on this layout, or the one where V usually is on layouts without Latin letters: there, apps
/// find the shortcut by the place of the key.
pub fn key_for_v(layout: &str) -> u32 {
    let (layout, variant) = layout.split_once('+').unwrap_or((layout, ""));
    if layout.is_empty() {
        return KEY_V;
    }
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let flags = xkb::KEYMAP_COMPILE_NO_FLAGS;
    let Some(keymap) = xkb::Keymap::new_from_names(&context, "evdev", "pc105", layout, variant, None, flags) else {
        return KEY_V;
    };
    let mut found = None;
    keymap.key_for_each(|keymap, key| {
        if keymap.key_get_syms_by_level(key, 0, 0) == [xkb::Keysym::v] {
            found.get_or_insert(key.raw() - 8); // X11 counts eight higher than the kernel
        }
    });
    found.unwrap_or(KEY_V)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_paste_key() {
        assert_eq!(key_for_v("us"), KEY_V);
        assert_eq!(key_for_v("de"), KEY_V);
        assert_eq!(key_for_v("us+dvorak"), 52);
        assert_eq!(key_for_v("ir"), KEY_V);
        assert_eq!(key_for_v("no such layout"), KEY_V);
        assert_eq!(key_for_v(""), KEY_V);
    }

    #[test]
    fn automatic_prefers_direct_and_knows_terminals() {
        let focus = |app: &str, has_field| Focus { app: app.into(), has_field, ..Focus::default() };
        let resolve = |focus| LinuxInserter::resolve(InsertionMethod::Automatic, &focus);
        assert_eq!(resolve(focus("org.gnome.TextEditor", true)), InsertionMethod::Direct);
        assert_eq!(resolve(focus("org.gnome.TextEditor", false)), InsertionMethod::Paste);
        assert_eq!(resolve(focus("org.gnome.Ptyxis", false)), InsertionMethod::PasteInTerminal);
        assert_eq!(resolve(focus("org.gnome.Ptyxis", true)), InsertionMethod::Direct);
        let unknown_terminal = Focus { purpose: TERMINAL, ..focus("new.Terminal", false) };
        assert_eq!(resolve(unknown_terminal), InsertionMethod::PasteInTerminal);
    }
}
