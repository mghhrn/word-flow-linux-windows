//! Tests with real windows, keys and the real clipboard. They need a desktop that nobody else is using, so they run only
//! when asked: `cargo test -p wordflow-windows-app --test desktop -- --ignored --test-threads=1`
#![cfg(windows)]

use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::DataExchange::{
    CloseClipboard, CountClipboardFormats, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEINPUT, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DispatchMessageW, ES_AUTOHSCROLL, ES_MULTILINE, ES_PASSWORD, GetForegroundWindow, GetMessageW,
    MSG, PostThreadMessageW, SendMessageW, SetCursorPos, SetForegroundWindow, TranslateMessage, WINDOW_STYLE,
    WM_GETTEXT, WM_GETTEXTLENGTH, WM_QUIT, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};
use windows::core::w;
use wordflow_core::dictation::Phase;
use wordflow_core::hold_key::{Action, Hands};
use wordflow_core::insertion::{InsertionMethod, InsertionResult, TextInserter};
use wordflow_windows_app::clipboard::Clipboard;
use wordflow_windows_app::focus::{self, Eyes};
use wordflow_windows_app::hook::{Keys, News};
use wordflow_windows_app::inserter::{Details, WindowsInserter};
use wordflow_windows_app::keycodes::{F13, RIGHT_CTRL};
use wordflow_windows_app::overlay::Overlay;

/// A window that is one text field, with a thread of its own, as in another app.
struct Pad {
    window: isize,
    thread: u32,
}

impl Pad {
    fn open(style: i32) -> Pad {
        let (ready, is_ready) = mpsc::channel();
        thread::spawn(move || unsafe {
            let style = WS_POPUP | WS_VISIBLE | WINDOW_STYLE(style as u32);
            let window =
                CreateWindowExW(WS_EX_TOPMOST, w!("EDIT"), w!(""), style, 100, 100, 600, 200, None, None, None, None)
                    .unwrap();
            ready.send((window.0 as isize, windows::Win32::System::Threading::GetCurrentThreadId())).unwrap();
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        });
        let (window, thread) = is_ready.recv().unwrap();
        let pad = Pad { window, thread };
        pad.click();
        pad
    }

    fn handle(&self) -> HWND {
        HWND(self.window as *mut _)
    }

    /// As a user brings a window to the front.
    fn click(&self) {
        let until = Instant::now() + Duration::from_secs(5);
        while unsafe { GetForegroundWindow() } != self.handle() {
            assert!(Instant::now() < until, "the test window did not come to the front");
            unsafe {
                let _ = SetForegroundWindow(self.handle());
                let _ = SetCursorPos(300, 200);
                let button = |flags| INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: flags, ..Default::default() } },
                };
                SendInput(&[button(MOUSEEVENTF_LEFTDOWN), button(MOUSEEVENTF_LEFTUP)], size_of::<INPUT>() as i32);
            }
            thread::sleep(Duration::from_millis(100));
        }
        thread::sleep(Duration::from_millis(100));
    }

    fn text(&self) -> String {
        unsafe {
            let length = SendMessageW(self.handle(), WM_GETTEXTLENGTH, None, None).0 as usize;
            let mut units = vec![0u16; length + 1];
            let target = LPARAM(units.as_mut_ptr() as isize);
            SendMessageW(self.handle(), WM_GETTEXT, Some(WPARAM(units.len())), Some(target));
            String::from_utf16_lossy(&units[..length])
        }
    }

    fn wait_for(&self, text: &str) {
        // Long, because a slow computer takes seconds to draw its first emoji.
        let until = Instant::now() + Duration::from_secs(15);
        while self.text() != text && Instant::now() < until {
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(self.text(), text);
    }
}

impl Drop for Pad {
    fn drop(&mut self) {
        let _ = unsafe { PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
        thread::sleep(Duration::from_millis(100));
    }
}

fn key(code: u16, is_down: bool) {
    let mut flags = if is_down { Default::default() } else { KEYEVENTF_KEYUP };
    if code == RIGHT_CTRL {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    let key = KEYBDINPUT { wVk: VIRTUAL_KEY(code), dwFlags: flags, ..Default::default() };
    let input = INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: key } };
    assert_eq!(unsafe { SendInput(&[input], size_of::<INPUT>() as i32) }, 1);
}

type Notes = Arc<Mutex<Vec<(Details, InsertionResult)>>>;

fn inserter() -> (WindowsInserter, Arc<Hands>, Notes) {
    let (hands, notes) = (Arc::new(Hands::default()), Notes::default());
    let book = notes.clone();
    let note = move |details, result| book.lock().unwrap().push((details, result));
    (WindowsInserter::new(hands.clone(), Eyes::open(), Clipboard::open(), note), hands, notes)
}

fn with_clipboard<T>(work: impl FnOnce() -> T) -> T {
    let until = Instant::now() + Duration::from_secs(2);
    while unsafe { OpenClipboard(None) }.is_err() {
        assert!(Instant::now() < until, "the clipboard stays busy");
        thread::sleep(Duration::from_millis(10));
    }
    let result = work();
    unsafe { CloseClipboard() }.unwrap();
    result
}

fn put(items: &[(u32, Vec<u8>)]) {
    with_clipboard(|| unsafe {
        EmptyClipboard().unwrap();
        for (format, bytes) in items {
            let block = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).unwrap();
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), GlobalLock(block).cast(), bytes.len());
            let _ = GlobalUnlock(block);
            SetClipboardData(*format, Some(HANDLE(block.0))).unwrap();
        }
    });
}

fn get(format: u32) -> Option<Vec<u8>> {
    with_clipboard(|| unsafe {
        IsClipboardFormatAvailable(format).ok()?;
        let block = HGLOBAL(GetClipboardData(format).ok()?.0);
        let bytes = std::slice::from_raw_parts(GlobalLock(block).cast::<u8>(), GlobalSize(block)).to_vec();
        let _ = GlobalUnlock(block);
        Some(bytes)
    })
}

const CF_UNICODETEXT: u32 = 13;
const CF_DIB: u32 = 8;

fn as_bytes(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// 2 by 2 pixels.
fn picture() -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend([40u32, 2, 2].into_iter().flat_map(u32::to_le_bytes));
    bytes.extend([1u16, 32].into_iter().flat_map(u16::to_le_bytes));
    bytes.extend([0u32, 16, 0, 0, 0, 0].into_iter().flat_map(u32::to_le_bytes));
    bytes.extend((0..16u8).map(|i| i * 13));
    bytes
}

const PERSIAN: &str = "سلام، این یک متن فارسی است و می‌خواهم آن را ببینم.";

#[test]
#[ignore = "needs a desktop"]
fn pastes_text_and_gives_the_clipboard_back() {
    let pad = Pad::open(ES_MULTILINE);
    let (mut inserter, _, notes) = inserter();
    let own = unsafe { RegisterClipboardFormatW(w!("WordFlowTest")) };
    put(&[(CF_UNICODETEXT, as_bytes("copied before")), (own, vec![1, 2, 3, 4])]);

    let result = inserter.insert("Hello from Word Flow.", "en", InsertionMethod::Automatic);
    pad.wait_for("Hello from Word Flow.");
    println!("{:?}", notes.lock().unwrap());
    assert_eq!(result, InsertionResult::Inserted);
    assert_eq!(get(CF_UNICODETEXT).map(|bytes| bytes[..28].to_vec()), Some(as_bytes("copied before")));
    assert_eq!(get(own).map(|bytes| bytes[..4].to_vec()), Some(vec![1, 2, 3, 4]));

    // The same app and nothing typed since: a space first. Persian with its invisible joiner.
    assert_eq!(inserter.insert(PERSIAN, "fa", InsertionMethod::Automatic), InsertionResult::Inserted);
    pad.wait_for(&format!("Hello from Word Flow. {PERSIAN}"));
}

#[test]
#[ignore = "needs a desktop"]
fn a_picture_on_the_clipboard_survives() {
    let pad = Pad::open(ES_MULTILINE);
    let (mut inserter, _, notes) = inserter();
    put(&[(CF_DIB, picture())]);
    assert_eq!(inserter.insert("Text.", "en", InsertionMethod::Paste), InsertionResult::Inserted);
    pad.wait_for("Text.");
    println!("{:?}", notes.lock().unwrap());
    assert_eq!(get(CF_DIB).map(|bytes| bytes[..56].to_vec()), Some(picture()));
    assert!(get(CF_UNICODETEXT).is_none());
}

#[test]
#[ignore = "needs a desktop"]
fn an_empty_clipboard_is_empty_again() {
    let pad = Pad::open(ES_MULTILINE);
    let (mut inserter, _, _) = inserter();
    put(&[]);
    assert_eq!(inserter.insert("Text.", "en", InsertionMethod::Paste), InsertionResult::Inserted);
    pad.wait_for("Text.");
    assert_eq!(unsafe { CountClipboardFormats() }, 0);
}

#[test]
#[ignore = "needs a desktop"]
fn types_every_character_and_leaves_the_clipboard_alone() {
    let pad = Pad::open(ES_MULTILINE);
    let (mut inserter, _, _) = inserter();
    put(&[(CF_UNICODETEXT, as_bytes("mine"))]);
    let text = format!("Grüße, 😀 👩‍💻 {PERSIAN} And quite a bit more text, so that it takes several pieces.");
    // A line break would send a message or run a command.
    let result = inserter.insert(&format!("{text}\nend"), "en", InsertionMethod::Type);
    assert_eq!(result, InsertionResult::Unconfirmed);
    pad.wait_for(&format!("{text} end"));
    assert_eq!(get(CF_UNICODETEXT).map(|bytes| bytes[..10].to_vec()), Some(as_bytes("mine")));
}

#[test]
#[ignore = "needs a desktop"]
fn never_writes_into_a_password_field() {
    let pad = Pad::open(ES_PASSWORD | ES_AUTOHSCROLL);
    let (mut inserter, _, _) = inserter();
    for method in [InsertionMethod::Automatic, InsertionMethod::Type] {
        assert_eq!(inserter.insert("secret", "en", method), InsertionResult::Secure);
    }
    assert!(Eyes::open().is_secure(focus::front().as_ref()));
    thread::sleep(Duration::from_millis(300));
    assert_eq!(pad.text(), "");
}

#[test]
#[ignore = "needs a desktop"]
fn sees_an_ordinary_field_and_what_is_before_the_cursor() {
    let pad = Pad::open(ES_MULTILINE);
    let (mut inserter, _, _) = inserter();
    inserter.insert("One", "en", InsertionMethod::Type);
    pad.wait_for("One");
    let eyes = Eyes::open();
    assert!(!eyes.is_secure(focus::front().as_ref()));
    println!("password: {:?}, before: {:?}", eyes.is_password(), eyes.before_cursor());
    assert_eq!(eyes.is_password(), Some(false));
}

#[test]
#[ignore = "needs a desktop"]
fn waits_for_the_hold_key_before_it_inserts() {
    let pad = Pad::open(ES_MULTILINE);
    let (mut inserter, hands, _) = inserter();
    hands.set_held(true);
    let work = thread::spawn(move || inserter.insert("Later.", "en", InsertionMethod::Automatic));
    thread::sleep(Duration::from_millis(500));
    assert_eq!(pad.text(), "");
    hands.set_held(false);
    assert_eq!(work.join().unwrap(), InsertionResult::Inserted);
    pad.wait_for("Later.");
}

fn watch(code: u16) -> (Keys, Receiver<News>) {
    let (tell, news) = mpsc::channel();
    let keys = Keys::watch(code, move |it| {
        let _ = tell.send(it);
    });
    assert_eq!(news.recv_timeout(Duration::from_secs(5)), Ok(News::Working(true)));
    (keys, news)
}

/// The actions that come within half a second.
fn actions(news: &Receiver<News>) -> Vec<Action> {
    let mut all = Vec::new();
    while let Ok(news) = news.recv_timeout(Duration::from_millis(500)) {
        if let News::Action(action) = news {
            all.push(action);
        }
    }
    all
}

#[test]
#[ignore = "needs a desktop"]
fn holding_the_key_starts_and_releasing_it_finishes() {
    let _pad = Pad::open(ES_MULTILINE);
    let (_keys, news) = watch(RIGHT_CTRL);
    key(RIGHT_CTRL, true);
    thread::sleep(Duration::from_millis(700));
    key(RIGHT_CTRL, false);
    assert_eq!(actions(&news), [Action::Start, Action::Finish]);

    // A tap, and a shortcut.
    key(RIGHT_CTRL, true);
    thread::sleep(Duration::from_millis(50));
    key(RIGHT_CTRL, false);
    assert_eq!(actions(&news), [Action::Start, Action::Cancel]);
    key(RIGHT_CTRL, true);
    thread::sleep(Duration::from_millis(300));
    key(0x43, true);
    key(0x43, false);
    key(RIGHT_CTRL, false);
    assert_eq!(actions(&news), [Action::Start, Action::Cancel]);
}

#[test]
#[ignore = "needs a desktop"]
fn a_hold_key_that_is_no_modifier_is_kept_from_the_app_and_so_is_escape() {
    let pad = Pad::open(ES_MULTILINE);
    let (keys, news) = watch(F13);
    key(F13, true);
    thread::sleep(Duration::from_millis(400));
    assert!(keys.hands.is_held());
    key(0x1B, true);
    key(0x1B, false);
    key(F13, false);
    assert_eq!(actions(&news), [Action::Start, Action::Cancel]);
    assert!(!keys.hands.is_held());
    // Ordinary keys still arrive, and only that something was typed is remembered.
    assert!(!keys.hands.has_typed());
    key(0x41, true);
    key(0x41, false);
    pad.wait_for("a");
    assert!(keys.hands.has_typed());
}

#[test]
#[ignore = "needs a desktop"]
fn records_a_key_for_other() {
    let _pad = Pad::open(ES_MULTILINE);
    let (keys, news) = watch(RIGHT_CTRL);
    let recorded = |code| {
        keys.record();
        thread::sleep(Duration::from_millis(200));
        key(code, true);
        key(code, false);
        loop {
            if let News::Recorded(answer) = news.recv_timeout(Duration::from_secs(2)).unwrap() {
                return answer;
            }
        }
    };
    assert_eq!(recorded(0x78), Some(0x78)); // F9
    assert_eq!(recorded(0x41), None); // a letter
}

/// Nobody can judge this one automatically, so CI takes a picture of it.
#[test]
#[ignore = "needs a desktop"]
fn the_capsule_appears_and_takes_no_focus() {
    let pad = Pad::open(ES_MULTILINE);
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.unwrap();
    let begin = Instant::now();
    let overlay = Overlay::new(move || (begin.elapsed().as_secs_f32() * 3.0).sin().abs()).unwrap();
    let pump = |time: u64| {
        let until = Instant::now() + Duration::from_millis(time);
        let mut message = MSG::default();
        while Instant::now() < until {
            unsafe {
                use windows::Win32::UI::WindowsAndMessaging::{PM_REMOVE, PeekMessageW};
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&message);
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
    };
    // With WORD_FLOW_SLOW set there is time for pictures.
    let time = if std::env::var_os("WORD_FLOW_SLOW").is_some() { 4000 } else { 400 };
    overlay.set_phase(Phase::Recording, "EN");
    pump(time);
    assert_eq!(unsafe { GetForegroundWindow() }, pad.handle());
    overlay.set_phase(Phase::Processing, "FA");
    pump(time);
    overlay.set_phase(Phase::Idle, "");
    overlay.show_message("Not inserted. Copy it from the Word Flow menu");
    pump(time.min(2300));
    assert_eq!(unsafe { GetForegroundWindow() }, pad.handle());
}
