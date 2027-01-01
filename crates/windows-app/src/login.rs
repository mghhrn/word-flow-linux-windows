//! Start at login, through the current user's `Run` key.

use crate::win::{delete_registry_value, registry_bytes, registry_text, set_registry_text};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Windows remembers what the user turned off in Task Manager or in its settings.
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
/// Shown in Task Manager.
const NAME: &str = "Word Flow";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Login {
    Off,
    On,
    /// Turned on here, but turned off in Windows. Only the user may change that, and only there.
    Blocked,
}

pub fn state() -> Login {
    let is_here = registry_text(HKEY_CURRENT_USER, RUN, NAME).is_some();
    // An odd first byte means off.
    let is_off = registry_bytes(HKEY_CURRENT_USER, APPROVED, NAME)
        .is_some_and(|bytes| bytes.first().is_some_and(|first| first % 2 == 1));
    match (is_here, is_off) {
        (false, _) => Login::Off,
        (true, false) => Login::On,
        (true, true) => Login::Blocked,
    }
}

pub fn set(is_wanted: bool) {
    if !is_wanted {
        return delete_registry_value(HKEY_CURRENT_USER, RUN, NAME);
    }
    if let Ok(program) = std::env::current_exe() {
        set_registry_text(HKEY_CURRENT_USER, RUN, NAME, &format!("\"{}\" --background", program.display()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Uses the real key of the user, so it leaves things as they were.
    #[test]
    fn can_be_turned_on_and_off() {
        if state() != Login::Off {
            return;
        }
        set(true);
        let written = registry_text(HKEY_CURRENT_USER, RUN, NAME).unwrap_or_default();
        let while_on = state();
        set(false);
        assert!(written.starts_with('"') && written.ends_with("\" --background"), "{written}");
        assert_eq!((while_on, state()), (Login::On, Login::Off));
    }
}
