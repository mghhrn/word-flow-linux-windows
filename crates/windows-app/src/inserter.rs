//! Puts text into the app in front: by paste, or typed where pasting does not work or would lose what was copied.

use crate::clipboard::{Clipboard, Lent, Reader, Receipt};
use crate::focus::{self, Eyes, Front};
use crate::hook::{key_input, send};
use crate::keycodes::{LEFT_CTRL, MODIFIERS};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MapVirtualKeyW,
};
use wordflow_core::hold_key::Hands;
use wordflow_core::insertion::{InsertionMethod, InsertionResult, TextInserter, chunks, needs_space, single_line};

/// Windows names keys by their letter, so this is the key of "V" on every layout.
const KEY_V: u16 = 0x56;
/// How long other modifiers may stay down before the text is given up. They would turn the paste into something else.
const MODIFIER_PATIENCE: Duration = Duration::from_secs(3);
/// Some apps drop characters that arrive in one burst.
const TYPING_PAUSE: Duration = Duration::from_millis(4);

/// How an insertion went, for the report. Holds no text.
#[derive(Clone, Debug, Default)]
pub struct Details {
    pub app: String,
    pub method: InsertionMethod,
    pub receipt: Option<Receipt>,
    /// Why it was not done the usual way.
    pub problem: Option<String>,
}

pub struct WindowsInserter {
    hands: Arc<Hands>,
    eyes: Eyes,
    clipboard: Clipboard,
    /// The app that got the last text.
    last_app: Option<String>,
    note: Box<dyn Fn(Details, InsertionResult) + Send>,
}

enum Attempt {
    Done(InsertionResult),
    /// Another app came to the front at the last moment.
    Again,
}

impl WindowsInserter {
    /// `note` hears about every insertion.
    pub fn new(
        hands: Arc<Hands>,
        eyes: Eyes,
        clipboard: Clipboard,
        note: impl Fn(Details, InsertionResult) + Send + 'static,
    ) -> WindowsInserter {
        WindowsInserter { hands, eyes, clipboard, last_app: None, note: Box::new(note) }
    }

    fn attempt(&mut self, text: &str, language: &str, method: InsertionMethod, details: &mut Details) -> Attempt {
        // Windows would combine the held key with the shortcut. A new dictation may have begun already.
        self.hands.wait_until_released();
        let Some(front) = focus::front() else {
            details.problem = Some("no app in front".into());
            return Attempt::Done(InsertionResult::Ignored);
        };
        details.app = front.app.clone();
        if self.eyes.is_secure(Some(&front)) {
            return Attempt::Done(InsertionResult::Secure);
        }
        if front.is_above_us {
            details.problem = Some("runs as administrator".into());
            return Attempt::Done(InsertionResult::Ignored);
        }
        if !other_modifiers_are_up() {
            details.problem = Some("another modifier stayed down".into());
            return Attempt::Done(InsertionResult::Ignored);
        }
        let continuing = self.last_app.as_ref() == Some(&front.app) && !self.hands.has_typed();
        let mut text = single_line(text);
        if needs_space(self.eyes.before_cursor().as_deref(), continuing, &text, language) {
            text.insert(0, ' ');
        }
        let attempt = if method == InsertionMethod::Type {
            details.method = InsertionMethod::Type;
            self.type_text(&text, &front)
        } else {
            self.paste(&text, &front, details)
        };
        if let Attempt::Done(InsertionResult::Inserted | InsertionResult::Unconfirmed) = attempt {
            self.last_app = Some(front.app);
            self.hands.set_typed(false);
        }
        attempt
    }

    fn paste(&self, text: &str, front: &Front, details: &mut Details) -> Attempt {
        details.method = InsertionMethod::Paste;
        let (window, hands) = (front.window, self.hands.clone());
        let press = move || is_in_front(window) && !hands.is_held() && press_paste();
        match self.clipboard.lend(text, front.processes.clone(), press) {
            Lent::Pasted(receipt) => {
                let result = match receipt.reader {
                    Reader::App => InsertionResult::Inserted,
                    Reader::Another => InsertionResult::Unconfirmed,
                    Reader::Nobody => InsertionResult::Ignored,
                };
                details.receipt = Some(receipt);
                Attempt::Done(result)
            }
            Lent::NotPressed => Attempt::Again,
            // Typing touches no clipboard, so nothing of the user's is lost.
            Lent::Refused(reason) => {
                details.method = InsertionMethod::Type;
                details.problem = Some(format!("clipboard: {reason}"));
                self.type_text(text, front)
            }
        }
    }

    /// Types the text as characters. Return never comes up, because `single_line` leaves no control characters.
    fn type_text(&self, text: &str, front: &Front) -> Attempt {
        for (index, chunk) in chunks(text, 20).into_iter().enumerate() {
            self.hands.wait_until_released();
            if !is_in_front(front.window) {
                // What is already there cannot be taken back, and the rest belongs nowhere else.
                return if index == 0 { Attempt::Again } else { Attempt::Done(InsertionResult::Ignored) };
            }
            // Both halves of a character outside the basic plane go in one call, one after the other.
            let strokes: Vec<_> = chunk
                .encode_utf16()
                .flat_map(|unit| {
                    [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP].map(|flags| key_input(0, unit, flags))
                })
                .collect();
            if !send(&strokes) {
                return Attempt::Done(InsertionResult::Ignored);
            }
            thread::sleep(TYPING_PAUSE);
        }
        Attempt::Done(InsertionResult::Unconfirmed)
    }
}

impl TextInserter for WindowsInserter {
    fn insert(&mut self, text: &str, language: &str, method: InsertionMethod) -> InsertionResult {
        let mut details = Details::default();
        let mut result = InsertionResult::Ignored;
        for _ in 0..5 {
            details = Details::default();
            match self.attempt(text, language, method, &mut details) {
                Attempt::Done(done) => {
                    result = done;
                    break;
                }
                Attempt::Again => details.problem = Some("the app in front kept changing".into()),
            }
        }
        (self.note)(details, result);
        result
    }
}

fn is_in_front(window: isize) -> bool {
    focus::front().is_some_and(|front| front.window == window)
}

fn other_modifiers_are_up() -> bool {
    let until = Instant::now() + MODIFIER_PATIENCE;
    // SAFETY: only reads the state of keys.
    while MODIFIERS.into_iter().any(|code| unsafe { GetAsyncKeyState(code.into()) } < 0) {
        if Instant::now() > until {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
    true
}

fn press_paste() -> bool {
    // Some apps, such as virtual machines and games, look at the place of the key. SAFETY: only looks it up.
    let place = |code: u16| unsafe { MapVirtualKeyW(code.into(), MAPVK_VK_TO_VSC) } as u16;
    let down = KEYBD_EVENT_FLAGS(0);
    let strokes = [(LEFT_CTRL, down), (KEY_V, down), (KEY_V, KEYEVENTF_KEYUP), (LEFT_CTRL, KEYEVENTF_KEYUP)]
        .map(|(code, flags)| key_input(code, place(code), flags));
    send(&strokes)
}
