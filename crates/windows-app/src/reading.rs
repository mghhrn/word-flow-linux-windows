//! A window with text to read: the licences or the report.

use crate::ui::{self, Contents, EVERY_PAGE, Form, Kind};
use std::rc::Rc;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_ESCAPE, VK_SHIFT, VK_TAB};
use windows::Win32::UI::WindowsAndMessaging::{GetNextDlgTabItem, MSG, PostMessageW, WM_CLOSE, WM_KEYDOWN};
use windows::core::Result;

const TEXT: u16 = 10;
const COPY: u16 = 11;
const CLOSE: u16 = 12;
const ABOUT: u16 = 13;

pub struct Reading {
    form: Form,
    copy: Box<dyn Fn(&str)>,
}

impl Reading {
    /// `copy` puts the text on the clipboard.
    pub fn open(title: &str, about: &str, text: &str, copy: impl Fn(&str) + 'static) -> Result<Rc<Reading>> {
        let reading = Rc::new(Reading { form: Form::new(640, 520), copy: Box::new(copy) });
        ui::open(title, reading.clone())?;
        let form = &reading.form;
        form.add(Kind::Note, ABOUT, about, [16, 12, 608, 34], EVERY_PAGE);
        form.add(Kind::Reading, TEXT, "", [16, 50, 608, 416], EVERY_PAGE);
        form.name(TEXT, title);
        form.add(Kind::Button, COPY, "Copy", [432, 480, 92, 28], EVERY_PAGE);
        form.add(Kind::Button, CLOSE, "Close", [532, 480, 92, 28], EVERY_PAGE);
        reading.set(text);
        form.present();
        form.focus(CLOSE);
        Ok(reading)
    }

    pub fn set(&self, text: &str) {
        self.form.set_text(TEXT, &text.replace("\r\n", "\n").replace('\n', "\r\n"));
    }

    pub fn set_about(&self, about: &str) {
        self.form.set_text(ABOUT, about);
    }

    pub fn enable_copy(&self, is_ready: bool) {
        self.form.enable(COPY, is_ready);
    }
}

impl Contents for Reading {
    fn form(&self) -> &Form {
        &self.form
    }

    fn command(&self, id: u16, _: u32) {
        match id {
            COPY => {
                (self.copy)(&self.form.text(TEXT));
                self.set_about("Copied. Paste it into your message.");
            }
            CLOSE => self.form.close(),
            _ => {}
        }
    }

    fn key(&self, message: &MSG) -> bool {
        leave_area(&self.form, message, TEXT)
    }

    fn closed(&self) {}
}

/// A field with several lines keeps Tab and Escape for itself. This gives them back their usual meaning.
pub fn leave_area(form: &Form, message: &MSG, id: u16) -> bool {
    if message.message != WM_KEYDOWN || form.focused() != id {
        return false;
    }
    let (window, key) = (form.window(), message.wParam.0 as u16);
    // SAFETY: our own window.
    unsafe {
        if key == VK_TAB.0 {
            let is_back = GetKeyState(VK_SHIFT.0.into()) < 0;
            let _ = SetFocus(GetNextDlgTabItem(window, Some(message.hwnd), is_back).ok());
        } else if key == VK_ESCAPE.0 {
            let _ = PostMessageW(Some(window), WM_CLOSE, Default::default(), Default::default());
        } else {
            return false;
        }
    }
    true
}
