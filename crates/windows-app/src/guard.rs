//! Keeps what was said out of crash reports. Windows would copy parts of the memory into them, and send them.

use crate::win::{delete_registry_value, wide};
use std::thread;
use windows::Win32::System::Diagnostics::Debug::{
    EXCEPTION_POINTERS, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SEM_NOOPENFILEERRORBOX, SetErrorMode,
    SetUnhandledExceptionFilter,
};
use windows::Win32::System::ErrorReporting::{WER_FAULT_REPORTING_FLAG_NOHEAP, WerAddExcludedApplication, WerSetFlags};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::System::Threading::{
    GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetProcessInformation, TerminateProcess,
};
use windows::core::PCWSTR;

const PROGRAM: &str = "word-flow.exe";

/// Call this before anything else.
pub fn no_crash_reports() {
    let program = wide(PROGRAM);
    // SAFETY: settings of this process, and one for the user that names only this program.
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX);
        SetUnhandledExceptionFilter(Some(end));
        let _ = WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP);
        let _ = WerAddExcludedApplication(PCWSTR(program.as_ptr()), false);
    }
    // A mistake in one of these threads cannot be survived, and ends the app without a report. The engine's are caught.
    std::panic::set_hook(Box::new(|_| {
        let name = thread::current().name().unwrap_or_default().to_string();
        if ["main", "keys", "clipboard", "accessibility", "dictation", "insertion"].contains(&name.as_str()) {
            terminate();
        }
    }));
}

/// For the uninstaller.
pub fn forget() {
    const KEY: &str = r"Software\Microsoft\Windows\Windows Error Reporting\ExcludedApplications";
    delete_registry_value(HKEY_CURRENT_USER, KEY, PROGRAM);
}

fn terminate() -> ! {
    // SAFETY: ends this process at once.
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), 101) };
    std::process::abort()
}

unsafe extern "system" fn end(_: *const EXCEPTION_POINTERS) -> i32 {
    terminate()
}

/// Windows slows down programs without a visible window, and then the text would come late.
pub fn full_speed() {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    let size = size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32;
    // SAFETY: the size is that of the structure.
    let _ =
        unsafe { SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, (&raw const state).cast(), size) };
}
