//! Asks the accessibility bus whether the focused element is a password field. Only for apps that announce no text
//! field to the system, such as those running through XWayland. Reads roles and states, never text.

use gtk::gio::{self, prelude::*};
use gtk::glib::{Variant, VariantTy};
use std::time::{Duration, Instant};

/// After this the answer is "unknown": the microphone waits for it.
const LIMIT: Duration = Duration::from_millis(100);

// Numbers of the AT-SPI protocol.
const FOCUSED: u32 = 12;
const PASSWORD_TEXT: u32 = 40;
const ALL: i32 = 1;

type Object = (String, String);

pub struct Accessibility {
    bus: gio::DBusConnection,
}

impl Accessibility {
    pub fn connect(session: &gio::DBusConnection) -> Option<Accessibility> {
        let flags = gio::DBusCallFlags::NONE;
        let (name, path) = ("org.a11y.Bus", "/org/a11y/bus");
        let text = VariantTy::new("(s)").ok()?;
        let answer = session.call_sync(Some(name), path, name, "GetAddress", None, Some(text), flags, 1_000, NOBODY);
        let (address,): (String,) = answer.ok()?.get()?;
        let flags = gio::DBusConnectionFlags::AUTHENTICATION_CLIENT | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION;
        Some(Accessibility { bus: gio::DBusConnection::for_address_sync(&address, flags, None, NOBODY).ok()? })
    }

    pub fn is_usable(&self) -> bool {
        !self.bus.is_closed()
    }

    /// `None` if the app does not say, or not in time.
    pub fn is_password_field(&self, process: u32) -> Option<bool> {
        let end = Instant::now() + LIMIT;
        let root = ("org.a11y.atspi.Registry", "/org/a11y/atspi/accessible/root");
        let (apps,): (Vec<Object>,) =
            self.ask(root, "org.a11y.atspi.Accessible", "GetChildren", None, "(a(so))", end)?;
        let bus = ("org.freedesktop.DBus", "/org/freedesktop/DBus");
        let mut answer = None;
        // One process can appear several times, for example once for each toolkit in it.
        for (name, path) in apps {
            let asked = (name.as_str(),).to_variant();
            let owner = self.ask::<(u32,)>(bus, bus.0, "GetConnectionUnixProcessID", Some(&asked), "(u)", end);
            if owner != Some((process,)) {
                continue;
            }
            match self.focused_role(&name, &path, end) {
                Some(PASSWORD_TEXT) => return Some(true),
                Some(_) => answer = Some(false),
                None => {}
            }
        }
        answer
    }

    fn focused_role(&self, name: &str, root: &str, end: Instant) -> Option<u32> {
        let accessible = "org.a11y.atspi.Accessible";
        let rule = focused_rule();
        let found: Option<(Vec<Object>,)> =
            self.ask((name, root), "org.a11y.atspi.Collection", "GetMatches", Some(&rule), "(a(so))", end);
        if let Some((found,)) = found {
            let (name, path) = found.first()?;
            return self.ask::<(u32,)>((name, path), accessible, "GetRole", None, "(u)", end).map(|(role,)| role);
        }
        // Not every toolkit can search. This lists everything that the app shows.
        let cache = (name, "/org/a11y/atspi/cache");
        let items = self.call(cache, "org.a11y.atspi.Cache", "GetItems", None, None, end)?.child_value(0);
        // Each item ends with its role, its description and its states. Only the role and the states are read.
        items.iter().find_map(|item| {
            let last = item.n_children().checked_sub(1)?;
            let states: Vec<u32> = item.child_value(last).get()?;
            let role: u32 = item.child_value(last.checked_sub(2)?).get()?;
            (states.first()? >> FOCUSED & 1 == 1).then_some(role)
        })
    }

    fn ask<T: gtk::glib::variant::FromVariant>(
        &self,
        whom: (&str, &str),
        interface: &str,
        method: &str,
        arguments: Option<&Variant>,
        answer: &str,
        end: Instant,
    ) -> Option<T> {
        self.call(whom, interface, method, arguments, Some(answer), end)?.get()
    }

    fn call(
        &self,
        (name, path): (&str, &str),
        interface: &str,
        method: &str,
        arguments: Option<&Variant>,
        answer: Option<&str>,
        end: Instant,
    ) -> Option<Variant> {
        let left =
            i32::try_from(end.saturating_duration_since(Instant::now()).as_millis()).ok().filter(|ms| *ms > 0)?;
        let answer = answer.and_then(|answer| VariantTy::new(answer).ok());
        let flags = gio::DBusCallFlags::NO_AUTO_START;
        self.bus.call_sync(Some(name), path, interface, method, arguments, answer, flags, left, NOBODY).ok()
    }
}

const NOBODY: Option<&gio::Cancellable> = None;

/// Matches the one element that has the focus.
fn focused_rule() -> Variant {
    let none = Vec::<i32>::new;
    let attributes = std::collections::HashMap::<String, String>::new();
    let states = vec![1_i32 << FOCUSED, 0];
    let rule = (states, ALL, attributes, ALL, none(), ALL, Vec::<String>::new(), ALL, false);
    let any_order = 1_u32;
    (rule, any_order, 1_i32, true).to_variant()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rule_has_the_type_of_the_protocol() {
        assert_eq!(focused_rule().type_().as_str(), "((aiia{ss}iaiiasib)uib)");
    }
}
