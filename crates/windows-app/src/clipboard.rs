//! Lends the clipboard to a dictated text and gives back everything that was on it before.
//!
//! The text is only promised. Windows asks for it when somebody reads it, and that is the receipt that it was pasted.

use crate::formats::{self, Care, care, is_marker};
use crate::win::{Messages, create_window, text, wide};
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{CopyEnhMetaFileW, DeleteEnhMetaFile, HENHMETAFILE};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW, GetClipboardOwner,
    GetOpenClipboardWindow, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, GetWindowThreadProcessId, HWND_MESSAGE, IsHungAppWindow, MSG,
    MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, PostMessageW, QS_ALLINPUT, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_APP, WM_DESTROYCLIPBOARD, WM_RENDERALLFORMATS, WM_RENDERFORMAT,
};
use windows::core::PCWSTR;
use wordflow_core::insertion::{LARGEST_CLIPBOARD, LONGEST_LOAN, is_loan_over};

/// Programs that watch the clipboard look at new contents at once. Pasting waits until they are done.
const SETTLE: Duration = Duration::from_millis(50);
const LONGEST_SETTLE: Duration = Duration::from_millis(300);
/// How long another program may keep the clipboard open.
const PATIENCE: Duration = Duration::from_millis(600);

/// Who read the dictated text after the paste shortcut.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Reader {
    #[default]
    Nobody,
    /// The app in front, or one that does not say who it is.
    App,
    /// Only another program. The app in front may have read it after that, which Windows does not tell.
    Another,
}

/// What happened, for the report. Names of formats and sizes, never contents.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Receipt {
    pub reader: Reader,
    /// What was on the clipboard before, and is there again.
    pub kept: Vec<(String, usize)>,
    /// Somebody copied something else in the meantime. That was left alone.
    pub replaced: bool,
    /// The old contents could not be put back.
    pub lost: bool,
    pub saving: Duration,
    /// From the shortcut until the text was first read.
    pub until_read: Option<Duration>,
}

#[derive(Debug, PartialEq)]
pub enum Lent {
    /// The shortcut was pressed.
    Pasted(Receipt),
    /// The clipboard holds something that cannot be put back, so nothing was touched. Says what, for the report.
    Refused(String),
    /// `press` decided against it. Everything is as before.
    NotPressed,
}

type Press = Box<dyn FnOnce() -> bool + Send>;

enum Work {
    Lend { text: String, processes: Vec<u32>, press: Press, answer: Sender<Lent> },
    Copy { text: String, is_private: bool },
}

const WORK: u32 = WM_APP + 1;

#[derive(Clone)]
pub struct Clipboard {
    work: Sender<Work>,
    window: isize,
}

impl Clipboard {
    pub fn open() -> Clipboard {
        let (work, waiting) = mpsc::channel();
        let (ready, is_ready) = mpsc::channel();
        thread::Builder::new()
            .name("clipboard".into())
            .spawn(move || {
                let style = WINDOW_STYLE(0);
                let parent = Some(HWND_MESSAGE);
                let keeper = Box::new(Keeper::default());
                // The thread always answers messages, or programs that use the clipboard would have to wait.
                let keeper_of_window: *const Keeper = &raw const *keeper;
                let Ok(window) = create_window("WordFlowClipboard", "", style, WINDOW_EX_STYLE(0), parent, keeper)
                else {
                    return;
                };
                let _ = ready.send(window.0 as isize);
                // SAFETY: the window owns the keeper until it is destroyed, which happens only when the program ends.
                let keeper = unsafe { &*keeper_of_window };
                keeper.window.set(window);
                keeper.run(waiting);
            })
            .expect("a thread for the clipboard");
        Clipboard { work, window: is_ready.recv().unwrap_or_default() }
    }

    fn wake(&self) {
        // SAFETY: only sends a number to the window.
        let _ = unsafe { PostMessageW(Some(HWND(self.window as *mut c_void)), WORK, WPARAM(0), LPARAM(0)) };
    }

    /// Puts the text on the clipboard, calls `press` to paste it, waits until it was read, and restores the clipboard.
    /// `processes` are those of the app in front.
    pub fn lend(&self, text: &str, processes: Vec<u32>, press: impl FnOnce() -> bool + Send + 'static) -> Lent {
        let (answer, answered) = mpsc::channel();
        let work = Work::Lend { text: text.into(), processes, press: Box::new(press), answer };
        if self.work.send(work).is_err() {
            return Lent::Refused("no clipboard window".into());
        }
        self.wake();
        answered.recv().unwrap_or(Lent::NotPressed)
    }

    /// Copies for the user. Private text stays out of the clipboard history and off other devices.
    pub fn copy(&self, text: &str, is_private: bool) {
        let _ = self.work.send(Work::Copy { text: text.into(), is_private });
        self.wake();
    }
}

/// One format with a copy of its contents.
enum Item {
    Bytes(u32, Vec<u8>),
    Metafile(u32, HENHMETAFILE),
}

impl Item {
    fn format(&self) -> u32 {
        match self {
            Item::Bytes(format, _) | Item::Metafile(format, _) => *format,
        }
    }

    fn size(&self) -> usize {
        match self {
            Item::Bytes(_, bytes) => bytes.len(),
            Item::Metafile(..) => 0,
        }
    }
}

impl Drop for Item {
    fn drop(&mut self) {
        if let Item::Metafile(_, file) = self {
            // SAFETY: a copy made by `save` that was not given away.
            let _ = unsafe { DeleteEnhMetaFile(Some(*file)) };
        }
    }
}

/// Lives on the clipboard thread and answers the messages of its window.
#[derive(Default)]
struct Keeper {
    window: Cell<HWND>,
    /// The text that was promised.
    offered: RefCell<Option<Vec<u16>>>,
    /// The process that had the clipboard open when the text was handed over, or 0 if it did not say, and when.
    reads: RefCell<Vec<(u32, Instant)>>,
    is_owner: Cell<bool>,
    is_changing: Cell<bool>,
}

impl Messages for Keeper {
    fn message(&self, window: HWND, message: u32, wparam: WPARAM, _: LPARAM) -> Option<LRESULT> {
        match message {
            WM_RENDERFORMAT => {
                self.hand_over(wparam.0 as u32);
                let mut process = 0;
                // SAFETY: only asks who reads.
                unsafe {
                    if let Ok(reader) = GetOpenClipboardWindow() {
                        GetWindowThreadProcessId(reader, Some(&mut process));
                    }
                }
                self.reads.borrow_mut().push((process, Instant::now()));
                Some(LRESULT(0))
            }
            WM_RENDERALLFORMATS => {
                if let Some(_open) = Open::wait(window)
                    && self.owns()
                {
                    self.hand_over(formats::TEXT);
                }
                Some(LRESULT(0))
            }
            WM_DESTROYCLIPBOARD => {
                if !self.is_changing.get() {
                    self.is_owner.set(false);
                }
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}

/// The clipboard, open for this program until dropped.
struct Open;

impl Open {
    fn wait(window: HWND) -> Option<Open> {
        let until = Instant::now() + PATIENCE;
        loop {
            // SAFETY: closed again when the value is dropped.
            if unsafe { OpenClipboard(Some(window)) }.is_ok() {
                return Some(Open);
            }
            if Instant::now() > until {
                return None;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: it was opened by this thread.
        let _ = unsafe { CloseClipboard() };
    }
}

fn register(name: &str) -> u32 {
    let name = wide(name);
    // SAFETY: the name ends with a zero.
    unsafe { RegisterClipboardFormatW(PCWSTR(name.as_ptr())) }
}

fn name_of(format: u32) -> String {
    let mut name = [0u16; 128];
    // SAFETY: the size is that of the buffer.
    let size = unsafe { GetClipboardFormatNameW(format, &mut name) };
    match (size, format) {
        (1.., _) => text(&name),
        (_, 1 | 7 | 13) => "text".into(),
        (_, 8 | 17) => "picture".into(),
        (_, 15) => "files".into(),
        (_, 16) => "locale".into(),
        _ => format!("format {format}"),
    }
}

/// Gives bytes to the clipboard, which must be open and ours.
fn put(format: u32, bytes: &[u8]) -> bool {
    // SAFETY: the block is as large as the bytes. The clipboard owns it after a success.
    unsafe {
        let Ok(block) = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) else { return false };
        let place = GlobalLock(block).cast::<u8>();
        if place.is_null() {
            return false;
        }
        place.write(0);
        place.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
        let _ = GlobalUnlock(block);
        SetClipboardData(format, Some(HANDLE(block.0))).is_ok()
    }
}

fn utf16_bytes(text: &[u16]) -> Vec<u8> {
    text.iter().flat_map(|unit| unit.to_le_bytes()).collect()
}

/// Keeps text out of the clipboard history and off other devices.
fn put_privacy_marks() {
    put(register("ExcludeClipboardContentFromMonitorProcessing"), &[0; 4]);
    put_history_marks();
}

fn put_history_marks() {
    put(register("CanIncludeInClipboardHistory"), &0u32.to_le_bytes());
    put(register("CanUploadToCloudClipboard"), &0u32.to_le_bytes());
}

impl Keeper {
    fn run(&self, waiting: Receiver<Work>) {
        let mut message = MSG::default();
        // SAFETY: an ordinary message loop.
        while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
            unsafe { DispatchMessageW(&message) };
            while let Ok(work) = waiting.try_recv() {
                match work {
                    Work::Lend { text, processes, press, answer } => {
                        let _ = answer.send(self.lend(&text, &processes, press));
                    }
                    Work::Copy { text, is_private } => self.copy(&text, is_private),
                }
            }
        }
    }

    /// Answers messages for this long, or until something happened.
    fn wait(&self, time: Duration) {
        let mut message = MSG::default();
        // SAFETY: waits for messages of this thread, then handles them.
        unsafe {
            MsgWaitForMultipleObjects(None, false, time.as_millis() as u32, QS_ALLINPUT);
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
    }

    fn owns(&self) -> bool {
        // SAFETY: only asks.
        self.is_owner.get() && unsafe { GetClipboardOwner() }.is_ok_and(|owner| owner == self.window.get())
    }

    fn hand_over(&self, format: u32) {
        if format == formats::TEXT
            && let Some(text) = &*self.offered.borrow()
        {
            put(formats::TEXT, &utf16_bytes(text));
        }
    }

    /// Empties the clipboard and lets `fill` put something on it. Returns false if it stays as it was.
    fn replace(&self, fill: impl FnOnce()) -> bool {
        let Some(_open) = Open::wait(self.window.get()) else { return false };
        self.is_changing.set(true);
        // SAFETY: the clipboard is open.
        let is_empty = unsafe { EmptyClipboard() }.is_ok();
        self.is_changing.set(false);
        if is_empty {
            self.is_owner.set(true);
            fill();
        }
        is_empty
    }

    fn offer(&self) -> bool {
        self.reads.borrow_mut().clear();
        self.replace(|| {
            // Without contents this is a promise. SAFETY: the clipboard is open and ours. The result is empty even if
            // it worked.
            let _ = unsafe { SetClipboardData(formats::TEXT, None) };
            put_privacy_marks();
        })
    }

    fn copy(&self, text: &str, is_private: bool) {
        self.replace(|| {
            put(formats::TEXT, &utf16_bytes(&wide(text)));
            if is_private {
                put_privacy_marks();
            }
        });
    }

    fn lend(&self, text: &str, processes: &[u32], press: Press) -> Lent {
        let begin = Instant::now();
        let saved = match self.save() {
            Ok(saved) => saved,
            Err(reason) => return Lent::Refused(reason),
        };
        let mut receipt = Receipt {
            kept: saved.iter().map(|item| (name_of(item.format()), item.size())).collect(),
            saving: begin.elapsed(),
            ..Receipt::default()
        };
        *self.offered.borrow_mut() = Some(wide(text));
        if !self.offer() {
            return Lent::Refused("another program keeps the clipboard open".into());
        }
        let mut offered = Instant::now();
        let first_offer = offered;
        let mut was_renewed = false;
        while offered.elapsed() < SETTLE && first_offer.elapsed() < LONGEST_SETTLE && self.owns() {
            self.wait(Duration::from_millis(10));
            // Somebody else was faster. Windows tells of one reader only, so promise the text once more.
            if !self.reads.borrow().is_empty() && !was_renewed {
                was_renewed = true;
                self.offer();
                offered = Instant::now();
            }
        }
        let read_before = self.reads.borrow().len();
        let is_pressed = self.owns() && press();
        if is_pressed {
            let pressed = Instant::now();
            while self.owns() {
                let app_read = self.reads.borrow()[read_before..]
                    .iter()
                    .filter(|(process, _)| *process == 0 || processes.contains(process))
                    .map(|(_, at)| *at)
                    .next_back();
                if let Some(at) = app_read {
                    receipt.reader = Reader::App;
                    receipt.until_read.get_or_insert(at.saturating_duration_since(pressed));
                }
                if is_loan_over(pressed.elapsed(), app_read.map(|at| at.elapsed())) {
                    break;
                }
                self.wait(Duration::from_millis(10).min(LONGEST_LOAN));
            }
            if receipt.reader == Reader::Nobody && !self.reads.borrow().is_empty() {
                receipt.reader = Reader::Another;
            }
        }
        receipt.replaced = !self.owns();
        if !receipt.replaced {
            receipt.lost = !self.replace(|| restore(saved));
        }
        *self.offered.borrow_mut() = None;
        if is_pressed { Lent::Pasted(receipt) } else { Lent::NotPressed }
    }

    /// Copies everything on the clipboard, or says what cannot be copied.
    fn save(&self) -> Result<Vec<Item>, String> {
        // SAFETY: asks who would have to hand over the contents.
        if unsafe { GetClipboardOwner().is_ok_and(|owner| IsHungAppWindow(owner).as_bool()) } {
            return Err("its program does not answer".into());
        }
        let _open = Open::wait(self.window.get()).ok_or("another program keeps the clipboard open")?;
        let mut all = Vec::new();
        let mut format = 0;
        loop {
            // SAFETY: the clipboard is open.
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                break;
            }
            all.push(format);
        }
        let mut items = Vec::new();
        let mut size = 0;
        for format in &all {
            let item = match care(*format, &all) {
                Care::Skip => continue,
                Care::Impossible => None,
                // SAFETY: the clipboard is open, and the contents belong to it, so they are copied.
                Care::Bytes => unsafe { read(*format) }.map(|bytes| Item::Bytes(*format, bytes)),
                Care::EnhancedMetafile => unsafe { read_metafile(*format) }.map(|file| Item::Metafile(*format, file)),
            };
            match item {
                Some(item) => {
                    size += item.size();
                    items.push(item);
                }
                None if is_marker(&name_of(*format)) => items.push(Item::Bytes(*format, Vec::new())),
                None => return Err(format!("cannot copy {}", name_of(*format))),
            }
            if size > LARGEST_CLIPBOARD {
                return Err("too much to put back".into());
            }
        }
        Ok(items)
    }
}

/// # Safety
/// The clipboard must be open, and `format` one that is a block of memory.
unsafe fn read(format: u32) -> Option<Vec<u8>> {
    // SAFETY: as above. The block is as large as Windows says.
    unsafe {
        let block = HGLOBAL(GetClipboardData(format).ok()?.0);
        let size = GlobalSize(block);
        let place = GlobalLock(block).cast::<u8>();
        if place.is_null() {
            return (size == 0).then(Vec::new);
        }
        let bytes = std::slice::from_raw_parts(place, size).to_vec();
        let _ = GlobalUnlock(block);
        Some(bytes)
    }
}

/// # Safety
/// The clipboard must be open.
unsafe fn read_metafile(format: u32) -> Option<HENHMETAFILE> {
    // SAFETY: as above.
    unsafe {
        let file = HENHMETAFILE(GetClipboardData(format).ok()?.0);
        Some(CopyEnhMetaFileW(file, PCWSTR::null())).filter(|copy| !copy.is_invalid())
    }
}

fn restore(items: Vec<Item>) {
    if items.is_empty() {
        return;
    }
    let history = ["CanIncludeInClipboardHistory", "CanUploadToCloudClipboard"].map(register);
    let has_marks = items.iter().any(|item| history.contains(&item.format()));
    for item in items {
        match &item {
            Item::Bytes(format, bytes) => drop(put(*format, bytes)),
            Item::Metafile(format, file) => {
                // SAFETY: the clipboard takes the copy over, so it must not be deleted here.
                if unsafe { SetClipboardData(*format, Some(HANDLE(file.0))) }.is_ok() {
                    std::mem::forget(item);
                }
            }
        }
    }
    // It is in the history already, if the user wants one. Putting it back must not add it again or send it anywhere.
    if !has_marks {
        put_history_marks();
    }
}
