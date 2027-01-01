//! Text for the console from which the app was started. An app with windows gets none by itself.

use std::io::Write;
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_DISK, FILE_TYPE_PIPE,
    GetFileType, OPEN_EXISTING,
};
use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE, WriteConsoleW,
};
use windows::core::w;

use crate::win::Handle;

pub fn print(text: &str) {
    // SAFETY: asks where the output goes.
    let kind = unsafe { GetStdHandle(STD_OUTPUT_HANDLE).map(|output| GetFileType(output)) };
    if kind.is_ok_and(|kind| kind == FILE_TYPE_DISK || kind == FILE_TYPE_PIPE) {
        let _ = std::io::stdout().write_all(text.as_bytes());
        return;
    }
    // SAFETY: writes to the console of the program that started this one, if it has one.
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        let access = GENERIC_READ.0 | GENERIC_WRITE.0;
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
        let console =
            CreateFileW(w!("CONOUT$"), access, share, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None);
        let Ok(console) = console.map(Handle) else { return };
        let units: Vec<u16> = format!("\r\n{}", text.replace('\n', "\r\n")).encode_utf16().collect();
        // Older consoles take only so much at once.
        for part in units.chunks(8000) {
            let _ = WriteConsoleW(console.0, part, None, None);
        }
    }
}
