//! Which app is in front, and what its focused field is.

use crate::apps;
use crate::win::{Handle, text};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE, HWND, LPARAM};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
    TokenIntegrityLevel,
};
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, GetUserObjectInformationW, OpenInputDesktop, UOI_NAME,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationElement, IUIAutomationTextPattern, TextPatternRangeEndpoint_End,
    TextPatternRangeEndpoint_Start, TextUnit_Character, UIA_TextPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GUITHREADINFO, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowLongW,
    GetWindowThreadProcessId,
};
use windows::core::{BOOL, Interface, PWSTR, Result};

/// The app in front.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Front {
    pub window: isize,
    thread: u32,
    /// The processes that may read the clipboard for it.
    pub processes: Vec<u32>,
    /// Where the program is, to recognise password prompts of the system.
    pub path: String,
    /// The path, or the ID of an app from the Store.
    pub app: String,
    /// Runs with more rights than Word Flow, which then cannot send it anything.
    pub is_above_us: bool,
}

pub fn front() -> Option<Front> {
    // SAFETY: only asks which window is in front. It may close at any moment, and then the questions about it fail.
    unsafe {
        let window = GetForegroundWindow();
        if window.is_invalid() { None } else { about(window) }
    }
}

/// The app of a window.
pub fn about(window: HWND) -> Option<Front> {
    // SAFETY: as above.
    unsafe {
        let mut process = 0;
        let thread = GetWindowThreadProcessId(window, Some(&mut process));
        let mut processes = vec![process];
        let mut path = path_of(process);
        if apps::file_name(&path).eq_ignore_ascii_case("ApplicationFrameHost.exe") {
            // Older Store apps show their window inside one of Windows.
            let mut inner = process;
            let _ = EnumChildWindows(Some(window), Some(find_inner), LPARAM(&raw mut inner as isize));
            if inner != process {
                processes.push(inner);
                path = path_of(inner);
            }
        }
        let process = *processes.last()?;
        let app = store_id(process).unwrap_or_else(|| apps::identity(&path));
        Some(Front { window: window.0 as isize, thread, processes, path, app, is_above_us: is_above_us(process) })
    }
}

/// Finds the first window of another process.
unsafe extern "system" fn find_inner(window: HWND, found: LPARAM) -> BOOL {
    // SAFETY: `found` points to a number of `front`, which waits for this function.
    unsafe {
        let found = found.0 as *mut u32;
        let mut process = 0;
        GetWindowThreadProcessId(window, Some(&mut process));
        let is_other = process != 0 && process != *found;
        if is_other {
            *found = process;
        }
        BOOL::from(!is_other)
    }
}

fn open(process: u32) -> Option<Handle> {
    // SAFETY: asks only for the right to read the name and the rights of a process.
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) }.ok().map(Handle)
}

fn path_of(process: u32) -> String {
    let Some(process) = open(process) else { return String::new() };
    let mut name = vec![0u16; 1024];
    let mut size = name.len() as u32;
    // SAFETY: the size is that of the buffer.
    let result =
        unsafe { QueryFullProcessImageNameW(process.0, PROCESS_NAME_FORMAT(0), PWSTR(name.as_mut_ptr()), &mut size) };
    if result.is_ok() { text(&name) } else { String::new() }
}

fn store_id(process: u32) -> Option<String> {
    let process = open(process)?;
    let mut name = vec![0u16; 256];
    let mut size = name.len() as u32;
    // SAFETY: the size is that of the buffer.
    let result = unsafe { GetApplicationUserModelId(process.0, &mut size, Some(PWSTR(name.as_mut_ptr()))) };
    (result == ERROR_SUCCESS).then(|| text(&name)).filter(|name| !name.is_empty())
}

/// How much a process may do, as a number that Windows compares.
fn level(process: HANDLE) -> Option<u32> {
    let mut token = HANDLE::default();
    let mut buffer = [0u64; 16]; // room for the label and its identifier, aligned for both
    let mut size = 0;
    // SAFETY: the buffer is large enough for what is asked, and Windows checks its size.
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let token = Handle(token);
        let place = Some(buffer.as_mut_ptr().cast());
        GetTokenInformation(token.0, TokenIntegrityLevel, place, size_of_val(&buffer) as u32, &mut size).ok()?;
        let label = &*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
        let count = *GetSidSubAuthorityCount(label.Label.Sid);
        Some(*GetSidSubAuthority(label.Label.Sid, u32::from(count).checked_sub(1)?))
    }
}

fn is_above_us(process: u32) -> bool {
    // SAFETY: the handle of this process needs no closing.
    let ours = level(unsafe { GetCurrentProcess() });
    // Processes that may not even be asked have more rights.
    let theirs = open(process).and_then(|process| level(process.0));
    match (theirs, ours) {
        (Some(theirs), Some(ours)) => theirs > ours,
        (None, _) => true,
        _ => false,
    }
}

/// Whether the screen belongs to the lock screen or a prompt for an administrator.
fn is_secure_desktop() -> bool {
    // SAFETY: opens the desktop only to read its name.
    unsafe {
        let Ok(desktop) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) else { return true };
        let mut name = [0u16; 64];
        let size = size_of_val(&name) as u32;
        let asked = GetUserObjectInformationW(HANDLE(desktop.0), UOI_NAME, Some(name.as_mut_ptr().cast()), size, None);
        let _ = CloseDesktop(desktop);
        asked.is_err() || !text(&name).eq_ignore_ascii_case("Default")
    }
}

/// Classic password fields say so themselves, without any delay.
fn is_classic_password(thread: u32) -> bool {
    const HIDES_TEXT: i32 = 0x20; // ES_PASSWORD
    let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    let mut class = [0u16; 128];
    // SAFETY: only reads about a window that may be gone, and then it fails.
    unsafe {
        if GetGUIThreadInfo(thread, &mut info).is_err() || info.hwndFocus.is_invalid() {
            return false;
        }
        GetClassNameW(info.hwndFocus, &mut class);
        text(&class).to_lowercase().contains("edit") && GetWindowLongW(info.hwndFocus, GWL_STYLE) & HIDES_TEXT != 0
    }
}

const LIMIT: Duration = Duration::from_millis(100);

enum Question {
    IsPassword(Sender<bool>),
    Before(Sender<String>),
}

/// Asks the accessibility system of Windows about the focused field. An app that does not answer in time holds up
/// nobody: then the answer is that nothing is known.
#[derive(Clone)]
pub struct Eyes(Sender<(Instant, Question)>);

impl Eyes {
    pub fn open() -> Eyes {
        let (questions, asked) = mpsc::channel();
        thread::Builder::new()
            .name("accessibility".into())
            .spawn(move || {
                if let Err(error) = answer(asked) {
                    eprintln!("UI Automation: {error}");
                }
            })
            .expect("a thread for the accessibility system");
        let eyes = Eyes(questions);
        // The first question takes long, because Windows has to load much. So it is asked before it matters.
        let (reply, _) = mpsc::channel();
        let _ = eyes.0.send((Instant::now() + Duration::from_secs(60), Question::IsPassword(reply)));
        eyes
    }

    fn ask<T>(&self, question: impl FnOnce(Sender<T>) -> Question) -> Option<T> {
        let (reply, answer) = mpsc::channel();
        self.0.send((Instant::now() + LIMIT, question(reply))).ok()?;
        answer.recv_timeout(LIMIT).ok()
    }

    /// `None` when unknown.
    pub fn is_password(&self) -> Option<bool> {
        self.ask(Question::IsPassword)
    }

    /// The character left of the cursor, empty at the start of a field, `None` when unknown.
    pub fn before_cursor(&self) -> Option<String> {
        self.ask(Question::Before)
    }

    /// Whether nothing may be recorded or inserted here.
    pub fn is_secure(&self, front: Option<&Front>) -> bool {
        is_secure_desktop()
            || front.is_some_and(|front| apps::is_system_prompt(&front.path) || is_classic_password(front.thread))
            || self.is_password() == Some(true)
    }
}

fn answer(asked: Receiver<(Instant, Question)>) -> Result<()> {
    // SAFETY: the objects stay on this thread.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let automation: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        // An app that hangs must not keep later questions waiting for long.
        let _ = automation.SetConnectionTimeout(500);
        let _ = automation.SetTransactionTimeout(500);
        for (until, question) in asked {
            if Instant::now() > until {
                continue; // nobody waits for it any more
            }
            let Ok(element) = automation.GetFocusedElement() else { continue };
            match question {
                Question::IsPassword(reply) => {
                    if let Ok(is_password) = element.CurrentIsPassword() {
                        let _ = reply.send(is_password.as_bool());
                    }
                }
                Question::Before(reply) => {
                    if let Some(before) = before_cursor(&element) {
                        let _ = reply.send(before);
                    }
                }
            }
        }
    }
    Ok(())
}

/// # Safety
/// Must run on the thread that the element belongs to.
unsafe fn before_cursor(element: &IUIAutomationElement) -> Option<String> {
    // SAFETY: as above.
    unsafe {
        let pattern: IUIAutomationTextPattern = element.GetCurrentPattern(UIA_TextPatternId).ok()?.cast().ok()?;
        let selections = pattern.GetSelection().ok()?;
        let range = (selections.Length().ok()? > 0).then(|| selections.GetElement(0))?.ok()?;
        // What is selected will be replaced, so look left of it.
        range.MoveEndpointByRange(TextPatternRangeEndpoint_End, &range, TextPatternRangeEndpoint_Start).ok()?;
        let moved = range.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -1).ok()?;
        if moved == 0 {
            // Browsers also say this about pages that draw their text themselves, such as Google Docs.
            let framework = element.CurrentFrameworkId().ok()?.to_string();
            return (framework != "Chrome" && framework != "Gecko").then(String::new);
        }
        Some(range.GetText(4).ok()?.to_string())
    }
}
