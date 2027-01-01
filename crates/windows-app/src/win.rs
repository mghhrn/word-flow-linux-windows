//! Small helpers around the calls of Windows.

use std::ffi::c_void;
use std::path::PathBuf;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, SetLastError, WIN32_ERROR, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    HKEY, REG_DWORD, REG_SZ, REG_VALUE_TYPE, RRF_RT_ANY, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, GWLP_USERDATA, GetWindowLongPtrW, IDC_ARROW, LoadCursorW,
    RegisterClassExW, SPI_GETHIGHCONTRAST, SW_SHOWNORMAL, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetWindowLongPtrW,
    SystemParametersInfoW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_NCCREATE, WM_NCDESTROY, WNDCLASSEXW,
};
use windows::core::{PCWSTR, Result, w};

/// Text as Windows wants it, with a zero at the end.
pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Up to the first zero.
pub fn text(wide: &[u16]) -> String {
    let end = wide.iter().position(|unit| *unit == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end])
}

pub fn instance() -> HINSTANCE {
    // SAFETY: asks for the handle of this program, which is always there.
    unsafe { GetModuleHandleW(None) }.map(HINSTANCE::from).unwrap_or_default()
}

/// The folder of the installed program, which also holds the models.
pub fn program_folder() -> PathBuf {
    std::env::current_exe().ok().and_then(|file| file.parent().map(PathBuf::from)).unwrap_or_default()
}

/// Closes a handle when it is no longer needed.
pub struct Handle(pub HANDLE);

// SAFETY: events, files and processes may be used from any thread.
unsafe impl Send for Handle {}
// SAFETY: as above.
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: this value owns the handle.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// What a window does with its messages. `None` leaves one to Windows. Takes `&self`, because a message can arrive
/// while another is being handled.
pub trait Messages {
    fn message(&self, window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT>;
}

/// Creates a window that hands its messages to `handler`, and keeps the handler until the window is gone.
pub fn create_window(
    class: &str,
    title: &str,
    style: WINDOW_STYLE,
    ex_style: WINDOW_EX_STYLE,
    parent: Option<HWND>,
    handler: Box<dyn Messages>,
) -> Result<HWND> {
    let (class, title) = (wide(class), wide(title));
    let about = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(dispatch),
        hInstance: instance(),
        // SAFETY: a cursor that comes with Windows.
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
        lpszClassName: PCWSTR(class.as_ptr()),
        ..Default::default()
    };
    // One pointer that fits into a window's own memory.
    let handler: *mut Box<dyn Messages> = Box::into_raw(Box::new(handler));
    // SAFETY: the strings outlive the calls. A class that exists already is an error that changes nothing. `dispatch`
    // takes the handler over in WM_NCCREATE and frees it in WM_NCDESTROY.
    unsafe {
        RegisterClassExW(&about);
        CreateWindowExW(
            ex_style,
            PCWSTR(class.as_ptr()),
            PCWSTR(title.as_ptr()),
            style,
            0,
            0,
            0,
            0,
            parent,
            None,
            Some(instance()),
            Some(handler.cast::<c_void>()),
        )
    }
}

extern "system" fn dispatch(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: the pointer comes from `create_window` and stays valid from WM_NCCREATE until WM_NCDESTROY, which is the
    // last message. All of them arrive on the thread of the window.
    unsafe {
        if message == WM_NCCREATE {
            let create = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(window, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        let handler = GetWindowLongPtrW(window, GWLP_USERDATA) as *mut Box<dyn Messages>;
        if handler.is_null() {
            return DefWindowProcW(window, message, wparam, lparam);
        }
        let result = (*handler).message(window, message, wparam, lparam);
        let result = result.unwrap_or_else(|| DefWindowProcW(window, message, wparam, lparam));
        if message == WM_NCDESTROY {
            SetWindowLongPtrW(window, GWLP_USERDATA, 0);
            drop(Box::from_raw(handler));
        }
        result
    }
}

/// Opens a page of the Windows settings, such as `ms-settings:privacy-microphone`.
pub fn open_settings(page: &str) {
    let page = wide(page);
    // SAFETY: the text outlives the call.
    unsafe { ShellExecuteW(None, w!("open"), PCWSTR(page.as_ptr()), None, None, SW_SHOWNORMAL) };
}

/// Whether the user asked Windows for colours with a strong contrast.
pub fn has_high_contrast() -> bool {
    let mut contrast = HIGHCONTRASTW { cbSize: size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    let (size, no_change) = (contrast.cbSize, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
    // SAFETY: the size is in the structure.
    let asked =
        unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, size, Some((&raw mut contrast).cast()), no_change) };
    asked.is_ok() && contrast.dwFlags.contains(HCF_HIGHCONTRASTON)
}

/// Runs a call whose zero can be a result or an error.
pub fn checked<T: PartialEq + Default>(call: impl FnOnce() -> T) -> std::result::Result<T, WIN32_ERROR> {
    // SAFETY: only remembers and reads a number that belongs to this thread.
    unsafe { SetLastError(WIN32_ERROR(0)) };
    let result = call();
    let error = unsafe { GetLastError() };
    if result == T::default() && error.0 != 0 { Err(error) } else { Ok(result) }
}

fn registry(root: HKEY, key: &str, name: &str) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
    let (key, name) = (wide(key), wide(name));
    let (mut kind, mut size) = (REG_VALUE_TYPE::default(), 0u32);
    // SAFETY: first asks for the size, then hands over a buffer of that size.
    unsafe {
        let (key, name) = (PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()));
        RegGetValueW(root, key, name, RRF_RT_ANY, None, None, Some(&mut size)).ok().ok()?;
        let mut data = vec![0u8; size as usize];
        let buffer = Some(data.as_mut_ptr().cast::<c_void>());
        RegGetValueW(root, key, name, RRF_RT_ANY, Some(&mut kind), buffer, Some(&mut size)).ok().ok()?;
        data.truncate(size as usize);
        Some((kind, data))
    }
}

pub fn registry_text(root: HKEY, key: &str, name: &str) -> Option<String> {
    let (kind, data) = registry(root, key, name)?;
    let units: Vec<u16> = data.as_chunks::<2>().0.iter().map(|two| u16::from_le_bytes(*two)).collect();
    (kind == REG_SZ).then(|| text(&units))
}

pub fn registry_number(root: HKEY, key: &str, name: &str) -> Option<u32> {
    let (kind, data) = registry(root, key, name)?;
    (kind == REG_DWORD).then(|| data.try_into().ok().map(u32::from_le_bytes))?
}

pub fn registry_bytes(root: HKEY, key: &str, name: &str) -> Option<Vec<u8>> {
    registry(root, key, name).map(|(_, data)| data)
}

pub fn set_registry_text(root: HKEY, key: &str, name: &str, value: &str) -> bool {
    let (key, name, value) = (wide(key), wide(name), wide(value));
    // SAFETY: the size is that of the text, with its zero.
    unsafe {
        let data = Some(value.as_ptr().cast::<c_void>());
        let size = value.len() as u32 * 2;
        RegSetKeyValueW(root, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr()), REG_SZ.0, data, size).is_ok()
    }
}

pub fn delete_registry_value(root: HKEY, key: &str, name: &str) {
    let (key, name) = (wide(key), wide(name));
    // SAFETY: the texts outlive the call. A value that is not there is fine.
    let _ = unsafe { RegDeleteKeyValueW(root, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr())) };
}
