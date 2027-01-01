//! The icon in the notification area and its menu.

use crate::shape::{self, Icon};
use crate::win::wide;
use std::cell::Cell;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFYICON_VERSION_4,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CheckMenuRadioItem, CreateIconIndirect, CreatePopupMenu, DestroyMenu, GetSystemMetrics, HICON,
    ICONINFO, MENU_ITEM_FLAGS, MF_BYCOMMAND, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, PostMessageW, SM_CXSMICON,
    SetForegroundWindow, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, WM_APP, WM_NULL,
};
use windows::core::PCWSTR;

/// What Windows sends to the window when the icon is used.
pub const TRAY: u32 = WM_APP + 20;
const NUMBER: u32 = 1;

pub struct Tray {
    window: HWND,
    icons: [(Icon, HICON); 3],
    shown: Cell<Icon>,
}

impl Tray {
    pub fn new(window: HWND) -> Tray {
        // SAFETY: asks for a size.
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64) as usize;
        let icons = [Icon::Normal, Icon::Recording, Icon::NeedsAttention].map(|kind| (kind, make(kind, size)));
        let tray = Tray { window, icons, shown: Cell::new(Icon::Normal) };
        tray.add();
        tray
    }

    fn about(&self) -> NOTIFYICONDATAW {
        let mut about = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: NUMBER,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: TRAY,
            hIcon: self
                .icons
                .iter()
                .find(|(kind, _)| *kind == self.shown.get())
                .map(|(_, icon)| *icon)
                .unwrap_or_default(),
            ..Default::default()
        };
        let tip = match self.shown.get() {
            Icon::Normal => "Word Flow",
            Icon::Recording => "Word Flow: recording",
            Icon::NeedsAttention => "Word Flow needs your attention",
        };
        for (place, unit) in about.szTip.iter_mut().zip(wide(tip)) {
            *place = unit;
        }
        about
    }

    /// Also needed when Explorer starts again, which forgets every icon.
    pub fn add(&self) {
        let mut about = self.about();
        about.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: a complete structure.
        unsafe {
            if Shell_NotifyIconW(NIM_ADD, &about).as_bool() {
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &about);
            }
        }
    }

    pub fn show(&self, kind: Icon) {
        if self.shown.replace(kind) != kind {
            // SAFETY: as above.
            let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.about()) };
        }
    }

    pub fn remove(&self) {
        // SAFETY: as above.
        let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.about()) };
    }
}

fn make(kind: Icon, size: usize) -> HICON {
    let canvas = shape::icon(kind, size);
    let about = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size as i32,
            biHeight: -(size as i32), // from top to bottom
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bytes = std::ptr::null_mut();
    // SAFETY: the picture has room for these bytes. The icon copies both pictures, which are freed after.
    unsafe {
        let Ok(color) = CreateDIBSection(None, &about, DIB_RGB_COLORS, &mut bytes, None, 0) else {
            return HICON::default();
        };
        let pixels = canvas.icon_bgra();
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bytes.cast(), pixels.len());
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, None);
        let parts = ICONINFO { fIcon: true.into(), hbmMask: mask, hbmColor: color, ..Default::default() };
        let icon = CreateIconIndirect(&parts).unwrap_or_default();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

/// What the menu shows. The order is the same on every system.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Menu {
    /// A problem with its fix.
    pub warning: Option<String>,
    pub language: String,
    pub languages: Vec<String>,
    pub can_copy: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Fix,
    Language(usize),
    Copy,
    Settings,
    Quit,
}

const FIX: usize = 1;
const COPY: usize = 2;
const SETTINGS: usize = 3;
const QUIT: usize = 4;
const LANGUAGES: usize = 100;

impl Menu {
    /// Returns when the user chose something or closed the menu.
    pub fn open(&self, window: HWND, place: POINT) -> Option<Choice> {
        // SAFETY: the menus are destroyed at the end, the inner one with the outer. The texts outlive the calls.
        let chosen = unsafe {
            let (menu, languages) = (CreatePopupMenu().ok()?, CreatePopupMenu().ok()?);
            // "&" would underline the next letter.
            let add = |menu, flags: MENU_ITEM_FLAGS, id: usize, text: &str| {
                let text = wide(&text.replace('&', "&&"));
                let _ = AppendMenuW(menu, flags, id, PCWSTR(text.as_ptr()));
            };
            if let Some(warning) = &self.warning {
                add(menu, MF_STRING, FIX, warning);
                add(menu, MF_SEPARATOR, 0, "");
            }
            for (index, name) in self.languages.iter().enumerate() {
                add(languages, MF_STRING, LANGUAGES + index, name);
            }
            if let Some(active) = self.languages.iter().position(|name| *name == self.language) {
                let last = LANGUAGES + self.languages.len() - 1;
                let (first, last, active) = (LANGUAGES as u32, last as u32, (LANGUAGES + active) as u32);
                let _ = CheckMenuRadioItem(languages, first, last, active, MF_BYCOMMAND.0);
            }
            add(menu, MF_POPUP, languages.0 as usize, &self.language);
            add(menu, if self.can_copy { MF_STRING } else { MF_GRAYED }, COPY, "Copy Last Transcript");
            add(menu, MF_SEPARATOR, 0, "");
            add(menu, MF_STRING, SETTINGS, "Settings…");
            add(menu, MF_STRING, QUIT, "Quit Word Flow");
            // Without these two, the menu would stay open when the user clicks elsewhere.
            let _ = SetForegroundWindow(window);
            let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
            let chosen = TrackPopupMenuEx(menu, flags.0, place.x, place.y, window, None);
            let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            chosen.0 as usize
        };
        match chosen {
            FIX => Some(Choice::Fix),
            COPY => Some(Choice::Copy),
            SETTINGS => Some(Choice::Settings),
            QUIT => Some(Choice::Quit),
            index if index >= LANGUAGES => Some(Choice::Language(index - LANGUAGES)),
            _ => None,
        }
    }
}
