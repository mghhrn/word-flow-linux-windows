//! Only one copy runs at a time. Others talk to it and end.

use crate::APP_ID;
use crate::win::{Handle, wide};
use std::time::Duration;
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, INVALID_HANDLE_VALUE, LPARAM, WPARAM};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, OpenFileMappingW,
    PAGE_READWRITE, UnmapViewOfFile,
};
use windows::Win32::System::Threading::{
    CreateMutexW, OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, GetWindowThreadProcessId, PostMessageW, RegisterWindowMessageW,
    SMTO_ABORTIFHUNG, SendMessageTimeoutW,
};
use windows::core::{PCWSTR, Result};

/// The hidden window of the running copy.
pub const CLASS: &str = "WordFlowMain";
/// More than the longest report.
const ROOM: usize = 256 << 10;

/// What one copy asks of another.
#[derive(Clone, Copy, Debug)]
pub struct Requests {
    pub show: u32,
    pub quit: u32,
    pub report: u32,
}

pub fn requests() -> Requests {
    let register = |name: &str| {
        let name = wide(&format!("{APP_ID}.{name}"));
        // SAFETY: the name outlives the call.
        unsafe { RegisterWindowMessageW(PCWSTR(name.as_ptr())) }
    };
    Requests { show: register("show"), quit: register("quit"), report: register("report") }
}

/// Exists as long as this copy is the one.
pub struct Only(#[allow(dead_code)] Handle);

impl Only {
    pub fn claim() -> Option<Only> {
        let name = wide(&format!(r"Local\{APP_ID}"));
        // SAFETY: the name outlives the call. The error is read right after it.
        unsafe {
            let mutex = Handle(CreateMutexW(None, false, PCWSTR(name.as_ptr())).ok()?);
            (GetLastError() != ERROR_ALREADY_EXISTS).then_some(Only(mutex))
        }
    }
}

fn running() -> Option<(HWND, u32)> {
    let class = wide(CLASS);
    // SAFETY: the name outlives the call.
    unsafe {
        let window = FindWindowW(PCWSTR(class.as_ptr()), None).ok()?;
        let mut process = 0;
        GetWindowThreadProcessId(window, Some(&mut process));
        Some((window, process))
    }
}

/// Opens the settings of the running copy.
pub fn show_running() {
    // The other copy may still be starting.
    for _ in 0..20 {
        if let Some((window, process)) = running() {
            // SAFETY: only sends a number. The right to come to the front is ours to give, because the user just started us.
            unsafe {
                let _ = AllowSetForegroundWindow(process);
                let _ = PostMessageW(Some(window), requests().show, WPARAM(0), LPARAM(0));
            }
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Ends the running copy, so that its files can be replaced or removed. Returns when it is gone.
pub fn quit_running() {
    let Some((window, process)) = running() else { return };
    // SAFETY: the process is the one of our own window.
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, process).map(Handle);
        let _ = PostMessageW(Some(window), requests().quit, WPARAM(0), LPARAM(0));
        if let Ok(handle) = handle
            && WaitForSingleObject(handle.0, 10_000).0 != 0
        {
            let _ = TerminateProcess(handle.0, 0);
            WaitForSingleObject(handle.0, 2000);
        }
    }
}

/// Memory that two copies share for a moment. It has no file.
struct Shared {
    _mapping: Handle,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

impl Shared {
    fn new(mapping: Result<windows::Win32::Foundation::HANDLE>) -> Option<Shared> {
        let mapping = Handle(mapping.ok()?);
        // SAFETY: the mapping has this size, and is unmapped in `drop`.
        let view = unsafe { MapViewOfFile(mapping.0, FILE_MAP_ALL_ACCESS, 0, 0, ROOM) };
        (!view.Value.is_null()).then_some(Shared { _mapping: mapping, view })
    }

    fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: as above. The two copies take turns.
        unsafe { std::slice::from_raw_parts_mut(self.view.Value.cast(), ROOM) }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: mapped in `new`.
        let _ = unsafe { UnmapViewOfFile(self.view) };
    }
}

fn place(process: u32) -> Vec<u16> {
    wide(&format!(r"Local\{APP_ID}.report.{process}"))
}

/// What the running copy knows, for `--report`. `None` if none runs.
pub fn ask_running() -> Option<String> {
    let (window, _) = running()?;
    let process = std::process::id();
    let name = place(process);
    // SAFETY: the name outlives the call.
    let mut shared = Shared::new(unsafe {
        CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, ROOM as u32, PCWSTR(name.as_ptr()))
    })?;
    let mut size = 0usize;
    // SAFETY: only sends a number and waits for another.
    unsafe {
        let asks = (requests().report, WPARAM(process as usize));
        SendMessageTimeoutW(window, asks.0, asks.1, LPARAM(0), SMTO_ABORTIFHUNG, 3000, Some(&mut size));
    }
    (1..=ROOM).contains(&size).then(|| String::from_utf8_lossy(&shared.bytes()[..size]).into_owned())
}

/// The other side of `ask_running`. Returns the size.
pub fn answer(process: u32, text: &str) -> usize {
    let name = place(process);
    // SAFETY: the name outlives the call.
    let mapping = unsafe { OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, PCWSTR(name.as_ptr())) };
    let Some(mut shared) = Shared::new(mapping) else { return 0 };
    let size = text.len().min(ROOM);
    shared.bytes()[..size].copy_from_slice(&text.as_bytes()[..size]);
    size
}
