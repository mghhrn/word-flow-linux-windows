//! Talks to the part of Word Flow inside GNOME Shell. May be used from any thread.

use crate::accessibility::Accessibility;
use gtk::gio::{self, prelude::*};
use gtk::glib::{self, Variant, VariantTy};
use std::sync::{Arc, Mutex};
use wordflow_core::dictation::Phase;
use wordflow_core::insertion::InsertionResult;

pub const NAME: &str = "io.github.mghhrn.wordflow.Shell";
pub const UUID: &str = "wordflow@mghhrn.github.io";
const PATH: &str = "/io/github/mghhrn/wordflow/Shell";
const INTERFACE: &str = "io.github.mghhrn.wordflow.Shell1";

/// Long enough for a busy desktop, short enough to notice that the extension is gone.
const PATIENCE: i32 = 2_000;

#[derive(Clone)]
pub struct Shell {
    bus: gio::DBusConnection,
    /// Connected when it is first needed.
    accessibility: Arc<Mutex<Option<Accessibility>>>,
}

/// What has the focus right now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Focus {
    pub app: String,
    pub is_x11: bool,
    /// The process that owns the window, 0 if unknown.
    pub process: u32,
    /// Whether a text field has announced itself.
    pub has_field: bool,
    pub is_secure: bool,
    /// "yes", "no" or "unknown", and where that comes from if the app did not announce it itself.
    pub password: String,
    /// The kind of field as IBus numbers, for the report.
    pub purpose: i32,
    pub hints: i32,
    pub layout: String,
    /// The character before the cursor, empty at the start, `None` if the app does not say.
    pub before: Option<String>,
}

impl Shell {
    pub fn new() -> Result<Shell, glib::Error> {
        Ok(Shell {
            bus: gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?,
            accessibility: Arc::default(),
        })
    }

    /// The versions of the extension and of GNOME Shell.
    pub fn version(&self) -> Result<(String, String), glib::Error> {
        let answer = self.call("GetVersion", None, "(ss)", PATIENCE)?;
        Ok(answer.get().unwrap_or_default())
    }

    /// What has the focus. An app that announces no text field is asked in another way whether it is a password field,
    /// which takes up to 100 ms.
    pub fn focus(&self) -> Result<Focus, glib::Error> {
        let mut focus = self.announced_focus()?;
        if !focus.has_field && !focus.is_secure && focus.process != 0 {
            match self.is_password_field(focus.process) {
                Some(true) => (focus.password, focus.is_secure) = ("yes, from accessibility".into(), true),
                Some(false) => focus.password = "no, from accessibility".into(),
                None => {}
            }
        }
        Ok(focus)
    }

    fn is_password_field(&self, process: u32) -> Option<bool> {
        let mut accessibility = self.accessibility.lock().unwrap();
        if !accessibility.as_ref().is_some_and(Accessibility::is_usable) {
            *accessibility = Accessibility::connect(&self.bus);
        }
        accessibility.as_ref()?.is_password_field(process)
    }

    /// What the extension knows.
    pub fn announced_focus(&self) -> Result<Focus, glib::Error> {
        let answer = self.call("GetFocus", None, "(a{sv})", PATIENCE)?;
        let about = glib::VariantDict::new(Some(&answer.child_value(0)));
        let text = |key| about.lookup::<String>(key).ok().flatten();
        let flag = |key| about.lookup::<bool>(key).ok().flatten().unwrap_or_default();
        let number = |key| about.lookup::<i32>(key).ok().flatten().unwrap_or(-1);
        Ok(Focus {
            app: text("app").unwrap_or_default(),
            is_x11: flag("x11"),
            process: u32::try_from(number("process")).unwrap_or_default(),
            has_field: flag("field"),
            is_secure: flag("secure"),
            password: text("password").unwrap_or_default(),
            purpose: number("purpose"),
            hints: number("hints"),
            layout: text("layout").unwrap_or_default(),
            before: text("before"),
        })
    }

    /// Direct insertion, without the clipboard.
    pub fn insert(&self, text: &str) -> InsertionResult {
        match self.answer("Insert", &(text,).to_variant(), PATIENCE).as_deref() {
            Ok("inserted") => InsertionResult::Inserted,
            Ok("unconfirmed") => InsertionResult::Unconfirmed,
            Ok("secure") => InsertionResult::Secure,
            _ => InsertionResult::Ignored,
        }
    }

    /// Presses the paste shortcut once no modifier is held any more, which can take as long as a dictation.
    /// `Ok` once it was pressed.
    pub fn press_paste(&self, key: u32, shift: bool) -> Result<(), InsertionResult> {
        match self.answer("PressPaste", &(key, shift).to_variant(), i32::MAX).as_deref() {
            Ok("sent") => Ok(()),
            Ok("secure") => Err(InsertionResult::Secure),
            _ => Err(InsertionResult::Ignored),
        }
    }

    pub fn copy(&self, text: &str) -> Result<(), glib::Error> {
        self.call("CopyText", Some(&(text,).to_variant()), "()", PATIENCE).map(drop)
    }

    pub fn show_phase(&self, phase: Phase, language: &str) {
        let phase = match phase {
            Phase::Idle => "idle",
            Phase::Recording => "recording",
            Phase::Processing => "processing",
        };
        self.tell("ShowPhase", &(phase, language).to_variant());
    }

    pub fn show_message(&self, text: &str) {
        self.tell("ShowMessage", &(text,).to_variant());
    }

    pub fn set_level(&self, level: f32) {
        self.tell("SetLevel", &(f64::from(level),).to_variant());
    }

    /// While recording, Escape reaches nobody but Word Flow. `modifiers` are the ones that the hold key itself adds.
    pub fn set_recording(&self, is_recording: bool, modifiers: &str) {
        self.tell("SetRecording", &(is_recording, modifiers).to_variant());
    }

    /// Asks another service of the same name and interface, such as the list of extensions.
    pub fn ask(&self, (name, path): (&str, &str), method: &str, arguments: &Variant) -> Result<Variant, glib::Error> {
        let flags = gio::DBusCallFlags::NONE;
        let nobody = gio::Cancellable::NONE;
        self.bus.call_sync(Some(name), path, name, method, Some(arguments), None, flags, PATIENCE, nobody)
    }

    fn answer(&self, method: &str, arguments: &Variant, patience: i32) -> Result<String, glib::Error> {
        let answer = self.call(method, Some(arguments), "(s)", patience)?;
        Ok(answer.get::<(String,)>().map(|(text,)| text).unwrap_or_default())
    }

    fn call(
        &self,
        method: &str,
        arguments: Option<&Variant>,
        answer: &str,
        patience: i32,
    ) -> Result<Variant, glib::Error> {
        let answer = VariantTy::new(answer).expect("a valid type");
        let flags = gio::DBusCallFlags::NO_AUTO_START;
        let nobody = gio::Cancellable::NONE;
        self.bus.call_sync(Some(NAME), PATH, INTERFACE, method, arguments, Some(answer), flags, patience, nobody)
    }

    /// Without waiting. Messages arrive in the order they were sent.
    fn tell(&self, method: &str, arguments: &Variant) {
        let message = gio::DBusMessage::new_method_call(Some(NAME), PATH, Some(INTERFACE), method);
        message.set_flags(gio::DBusMessageFlags::NO_REPLY_EXPECTED | gio::DBusMessageFlags::NO_AUTO_START);
        message.set_body(arguments);
        let _ = self.bus.send_message(&message, gio::DBusSendMessageFlags::NONE);
    }
}
