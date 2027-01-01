//! The shortcut that switches the language: how it is stored and how it is shown.

use std::fmt;

/// Written to the settings as `<Control><Alt>l`, the way GNOME writes shortcuts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shortcut {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    /// The Windows key.
    pub logo: bool,
    /// A letter or digit, or a name such as `F5`.
    pub key: String,
}

impl Shortcut {
    /// `None` if it cannot be understood, or has neither Ctrl, Alt nor the Windows key and would get in the way of
    /// typing.
    pub fn parse(text: &str) -> Option<Shortcut> {
        let mut shortcut = Shortcut::default();
        let mut rest = text.trim();
        while let Some((name, after)) = rest.strip_prefix('<').and_then(|rest| rest.split_once('>')) {
            match name.to_ascii_lowercase().as_str() {
                "control" | "ctrl" | "primary" => shortcut.control = true,
                "alt" => shortcut.alt = true,
                "shift" => shortcut.shift = true,
                "super" | "meta" => shortcut.logo = true,
                _ => return None,
            }
            rest = after;
        }
        shortcut.key = rest.into();
        (shortcut.is_allowed() && !rest.contains(['<', '>', ' '])).then_some(shortcut)
    }

    pub fn is_allowed(&self) -> bool {
        (self.control || self.alt || self.logo) && !self.key.is_empty()
    }

    /// For people, such as "Ctrl+Alt+L". `logo` is what this system calls that key.
    pub fn label(&self, logo: &str) -> String {
        let mut parts: Vec<&str> =
            [(self.control, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift"), (self.logo, logo)]
                .into_iter()
                .filter_map(|(held, name)| held.then_some(name))
                .collect();
        let key = if self.key.chars().count() == 1 { self.key.to_uppercase() } else { self.key.clone() };
        parts.push(&key);
        parts.join("+")
    }
}

impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let held = [(self.control, "<Control>"), (self.alt, "<Alt>"), (self.shift, "<Shift>"), (self.logo, "<Super>")];
        held.into_iter().filter(|(held, _)| *held).try_for_each(|(_, name)| f.write_str(name))?;
        f.write_str(&self.key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    #[test]
    fn the_default_is_ctrl_alt_l() {
        let text = Settings::default().language_shortcut.unwrap();
        let shortcut = Shortcut::parse(&text).unwrap();
        assert_eq!(shortcut.label("Win"), "Ctrl+Alt+L");
        assert_eq!(shortcut.to_string(), text);
    }

    #[test]
    fn survives_being_stored() {
        for text in ["<Control><Shift>F5", "<Super>k", "<Control><Alt><Shift><Super>1"] {
            assert_eq!(Shortcut::parse(text).unwrap().to_string(), text);
        }
        assert_eq!(Shortcut::parse("<Control><Shift>F5").unwrap().label("Win"), "Ctrl+Shift+F5");
    }

    #[test]
    fn needs_a_modifier_that_does_not_type() {
        for text in ["l", "<Shift>l", "<Control>", "", "<Hyper>l", "<Control>l <Alt>k"] {
            assert_eq!(Shortcut::parse(text), None, "{text}");
        }
    }
}
