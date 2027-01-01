//! Notices the hold key. Windows calls the hook for every key, on a thread of its own that does nothing else, and waits
//! for it, so it only decides and passes on. Ordinary keys are neither kept nor passed on: see `watch`.

use crate::keycodes as keys;
use crate::watch::{Answer, Key, RECORDING_TIME, Watch};
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyNameTextW, GetKeyboardLayoutList, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS,
    KEYBDINPUT, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VkKeyScanExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, KillTimer, LLKHF_UP, MSG, PM_NOREMOVE,
    PeekMessageW, PostThreadMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_APP,
    WM_TIMER,
};
use wordflow_core::hold_key::{Action, CHECK_EVERY, Event, Hands, HoldKeyMachine};

/// Marks the keys that Word Flow presses itself, so that the hook leaves them alone.
pub const OWN: usize = 0x5744_464C;

const SET_KEY: u32 = WM_APP + 1;
const RECORD: u32 = WM_APP + 2;
const STOP_RECORDING: u32 = WM_APP + 3;
const INTERRUPT: u32 = WM_APP + 4;
const RENEW: u32 = WM_APP + 5;
const MASK: u32 = WM_APP + 6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum News {
    Action(Action),
    /// A hold ended after this time, whatever it was used for.
    Released(Duration),
    /// A hold began as part of a shortcut.
    Shortcut,
    /// The regular check found the key up although no release had arrived.
    MissedRelease,
    /// This keyboard releases the key at once, even while it is held.
    CannotBeHeld,
    /// The key for "Other…", or `None` if it is needed for typing.
    Recorded(Option<u16>),
    /// No key was pressed in time.
    NothingRecorded,
    /// Whether Windows lets the app notice keys at all.
    Working(bool),
}

#[derive(Clone)]
pub struct Keys {
    thread: u32,
    pub hands: Arc<Hands>,
}

struct Hook {
    watch: Watch,
    machine: HoldKeyMachine,
    hands: Arc<Hands>,
    hook: Option<HHOOK>,
    begin: Instant,
    pressed: Instant,
    timer: usize,
    tell: Box<dyn Fn(News)>,
}

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

impl Keys {
    /// `tell` is called on the thread of the hook and must return at once.
    pub fn watch(code: u16, tell: impl Fn(News) + Send + 'static) -> Keys {
        let hands = Arc::new(Hands::default());
        let (ready, is_ready) = mpsc::channel();
        let its_hands = hands.clone();
        thread::Builder::new()
            .name("keys".into())
            .spawn(move || {
                // SAFETY: looking for a message creates the queue, so that none sent from now on is lost.
                unsafe {
                    let _ = PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE);
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
                    let _ = ready.send(GetCurrentThreadId());
                }
                let now = Instant::now();
                HOOK.set(Some(Hook {
                    watch: Watch::new(code),
                    machine: HoldKeyMachine::default(),
                    hands: its_hands,
                    hook: None,
                    begin: now,
                    pressed: now,
                    timer: 0,
                    tell: Box::new(tell),
                }));
                with(Hook::renew);
                run();
            })
            .expect("a thread for the keys");
        Keys { thread: is_ready.recv().unwrap_or_default(), hands }
    }

    fn post(&self, message: u32, value: usize) {
        // SAFETY: only sends numbers to the thread.
        let _ = unsafe { PostThreadMessageW(self.thread, message, WPARAM(value), LPARAM(0)) };
    }

    pub fn set_hold_key(&self, code: u16) {
        self.post(SET_KEY, code.into());
    }

    /// The next key pressed is the answer, as `News::Recorded`.
    pub fn record(&self) {
        self.post(RECORD, 0);
    }

    pub fn stop_recording(&self) {
        self.post(STOP_RECORDING, 0);
    }

    /// The computer goes to sleep or gets locked.
    pub fn interrupt(&self) {
        self.post(INTERRUPT, 0);
    }

    /// Windows drops a hook without a word when it was too slow once, for example around sleep.
    pub fn renew(&self) {
        self.post(RENEW, 0);
    }
}

fn with<T>(work: impl FnOnce(&mut Hook) -> T) -> Option<T> {
    HOOK.with(|hook| hook.try_borrow_mut().ok()?.as_mut().map(work))
}

fn is_down(code: u16) -> bool {
    // SAFETY: only reads the state of a key.
    unsafe { GetAsyncKeyState(code.into()) < 0 }
}

fn run() {
    let mut message = MSG::default();
    // SAFETY: an ordinary message loop. Windows calls `on_key` while it waits.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        match message.message {
            SET_KEY => with(|hook| hook.forget(Some(message.wParam.0 as u16))),
            INTERRUPT => with(|hook| hook.forget(None)),
            RENEW => with(Hook::renew),
            RECORD => with(|hook| {
                hook.watch.record(hook.begin.elapsed());
                hook.set_timer(RECORDING_TIME);
            }),
            STOP_RECORDING => with(|hook| hook.watch.stop_recording()),
            MASK => {
                press(&[(keys::NOTHING, true), (keys::NOTHING, false)]);
                None
            }
            WM_TIMER => with(Hook::time),
            _ => None,
        };
    }
}

/// Presses and releases keys, marked as our own. Returns false if Windows did not accept them.
pub fn press(strokes: &[(u16, bool)]) -> bool {
    let inputs: Vec<INPUT> = strokes
        .iter()
        .map(|(code, is_down)| key_input(*code, 0, if *is_down { KEYBD_EVENT_FLAGS(0) } else { KEYEVENTF_KEYUP }))
        .collect();
    send(&inputs)
}

pub fn key_input(code: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    let key = KEYBDINPUT { wVk: VIRTUAL_KEY(code), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: OWN };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: key } }
}

pub fn send(inputs: &[INPUT]) -> bool {
    // SAFETY: the size is that of one element.
    unsafe { SendInput(inputs, size_of::<INPUT>() as i32) == inputs.len() as u32 }
}

extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: Windows hands over a valid structure with this code.
        let key = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if key.dwExtraInfo != OWN {
            let is_down = !key.flags.contains(LLKHF_UP);
            let key = Key { code: key.vkCode as u16, scan: key.scanCode, is_down };
            if with(|hook| hook.key(key)).unwrap_or(false) {
                return LRESULT(1);
            }
        }
    }
    // SAFETY: passes on what arrived.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

impl Hook {
    /// Returns whether to keep the key from everyone else.
    fn key(&mut self, key: Key) -> bool {
        let was_held = self.watch.is_held();
        let Answer { event, swallow, mask, cannot_be_held, typed, recorded } =
            self.watch.key(key, self.begin.elapsed(), is_down);
        if typed {
            self.hands.set_typed(true);
        }
        if self.watch.is_held() != was_held {
            self.hands.set_held(!was_held);
            if was_held {
                (self.tell)(News::Released(self.pressed.elapsed()));
            } else {
                self.pressed = Instant::now();
                self.set_timer(CHECK_EVERY);
            }
        }
        if mask {
            // Not from inside the hook, which would call it again. SAFETY: only sends a number to this thread.
            let _ = unsafe { PostThreadMessageW(GetCurrentThreadId(), MASK, WPARAM(0), LPARAM(0)) };
        }
        if event == Some(Event::Down { other_modifiers: true }) {
            (self.tell)(News::Shortcut);
        }
        if let Some(event) = event {
            self.happened(event);
        }
        if cannot_be_held {
            (self.tell)(News::CannotBeHeld);
        }
        if let Some(code) = recorded {
            (self.tell)(News::Recorded(code));
        }
        swallow
    }

    fn happened(&mut self, event: Event) {
        if let Some(action) = self.machine.handle(event, self.begin.elapsed()) {
            (self.tell)(News::Action(action));
        }
    }

    /// The regular check. It ends with the hold, so that nothing runs while idle.
    fn time(&mut self) {
        let now = self.begin.elapsed();
        if let Some(event) = self.watch.check(now, is_down) {
            if event == (Event::Tick { still_down: false }) {
                self.hands.set_held(false);
                (self.tell)(News::MissedRelease);
            }
            self.happened(event);
        }
        if self.watch.recording_ended(now) {
            (self.tell)(News::NothingRecorded);
        }
        if !self.watch.is_held() && !self.watch.is_recording() {
            self.stop_timer();
        }
    }

    fn set_timer(&mut self, every: Duration) {
        self.stop_timer();
        // A little later than asked, so that the time is really over. SAFETY: a timer of this thread, without a function.
        self.timer = unsafe { SetTimer(None, 0, every.as_millis() as u32 + 1, None) };
    }

    fn stop_timer(&mut self) {
        if self.timer != 0 {
            // SAFETY: the timer was set by this thread.
            let _ = unsafe { KillTimer(None, self.timer) };
            self.timer = 0;
        }
    }

    fn forget(&mut self, new_key: Option<u16>) {
        self.watch.reset(new_key.unwrap_or(self.watch.code()));
        self.hands.set_held(false);
        self.happened(Event::Interrupted);
    }

    fn renew(&mut self) {
        self.forget(None);
        // SAFETY: the function lives as long as the program, and the hook is removed before it is set again.
        unsafe {
            if let Some(old) = self.hook.take() {
                let _ = UnhookWindowsHookEx(old);
            }
            self.hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), Some(crate::win::instance()), 0).ok();
        }
        (self.tell)(News::Working(self.hook.is_some()));
    }
}

/// Whether right Alt types characters on this layout.
pub fn uses_alt_gr(layout: HKL) -> bool {
    // Ctrl and Alt are bits 2 and 4 of the upper byte. SAFETY: only looks up keys.
    (0x21..0x250u16).any(|unit| unsafe { VkKeyScanExW(unit, layout) } >> 8 & 7 == 6)
}

/// Whether any layout the user has does.
pub fn has_alt_gr() -> bool {
    let mut layouts = vec![HKL::default(); 32];
    // SAFETY: the size is that of the list.
    let count = unsafe { GetKeyboardLayoutList(Some(&mut layouts)) };
    layouts.iter().take(count.max(0) as usize).any(|layout| uses_alt_gr(*layout))
}

/// What Windows calls a key on this keyboard.
pub fn key_name(code: u16) -> String {
    let mut name = [0u16; 64];
    // SAFETY: only looks up a name.
    unsafe {
        let scan = MapVirtualKeyW(code.into(), MAPVK_VK_TO_VSC_EX);
        // Some keys differ from others only in a mark of their own.
        let is_extended = scan & 0xFF00 != 0 || matches!(code, 0x21..=0x28 | 0x2C..=0x2E | 0x5B..=0x5D);
        let place = (scan & 0xFF) << 16 | u32::from(is_extended) << 24;
        GetKeyNameTextW(place as i32, &mut name);
    }
    let name = crate::win::text(&name);
    if name.is_empty() { format!("Key {code}") } else { name }
}
