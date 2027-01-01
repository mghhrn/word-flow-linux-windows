//! The first window: which microphone will be used, and a field to try it.

use crate::app::App;
use crate::reading::leave_area;
use crate::ui::{self, Contents, EVERY_PAGE, Form, Kind};
use crate::win;
use std::rc::Rc;
use windows::Win32::UI::WindowsAndMessaging::{MSG, SetTimer};
use windows::core::Result;

const TITLE: u16 = 10;
const MICROPHONE: u16 = 11;
const ALLOW: u16 = 12;
const KEY: u16 = 13;
const RENEW: u16 = 14;
const TRY_LABEL: u16 = 15;
const TRY: u16 = 16;
const TRAY: u16 = 17;
const PRIVACY: u16 = 18;
const DONE: u16 = 19;

pub struct Setup {
    form: Form,
    app: Rc<App>,
}

impl Setup {
    pub fn open(app: Rc<App>) -> Result<Rc<Setup>> {
        let setup = Rc::new(Setup { form: Form::new(480, 390), app });
        let window = ui::open("Word Flow", setup.clone())?;
        let form = &setup.form;
        form.add(Kind::Heading, TITLE, "", [24, 22, 432, 60], EVERY_PAGE);
        form.add(Kind::Label, MICROPHONE, "", [24, 92, 330, 34], EVERY_PAGE);
        form.add(Kind::Button, ALLOW, "Allow…", [364, 88, 92, 28], EVERY_PAGE);
        form.add(Kind::Label, KEY, "Word Flow can't notice the key.", [24, 130, 330, 18], EVERY_PAGE);
        form.add(Kind::Button, RENEW, "Try Again", [364, 124, 92, 28], EVERY_PAGE);
        form.add(Kind::Label, TRY_LABEL, "Try it here", [24, 160, 432, 18], EVERY_PAGE);
        form.add(Kind::Area, TRY, "", [24, 180, 432, 84], EVERY_PAGE);
        let tray =
            "Word Flow stays at the right end of the taskbar. If you don't see its icon there, click the small arrow.";
        form.add(Kind::Note, TRAY, tray, [24, 276, 432, 34], EVERY_PAGE);
        form.add(Kind::Note, PRIVACY, "Your voice and text stay on this computer.", [24, 346, 320, 18], EVERY_PAGE);
        form.add(Kind::Button, DONE, "Done", [364, 340, 92, 28], EVERY_PAGE);
        setup.refresh();
        form.present();
        form.focus(TRY);
        // Looks for new microphones while the window is open. SAFETY: a timer of our own window, which ends with it.
        unsafe { SetTimer(Some(window), 1, 2000, None) };
        Ok(setup)
    }

    pub fn refresh(&self) {
        let form = &self.form;
        form.set_text(TITLE, &format!("Hold {}, speak, then release.", self.app.hold_key_name()));
        let microphones = self.app.microphones();
        let text = if microphones.is_blocked {
            "Windows keeps apps from using the microphone.".into()
        } else {
            match microphones.used(&self.app.choices.settings().microphone) {
                Some(source) => format!("✓  Microphone: {}", source.name),
                None => "No microphone found. Connect one.".into(),
            }
        };
        form.set_text(MICROPHONE, &text);
        form.show(ALLOW, microphones.is_blocked);
        let is_key_lost = !self.app.hook_works();
        form.show(KEY, is_key_lost);
        form.show(RENEW, is_key_lost);
    }

    pub fn present(&self) {
        self.form.present();
    }
}

impl Contents for Setup {
    fn form(&self) -> &Form {
        &self.form
    }

    fn command(&self, id: u16, _: u32) {
        match id {
            ALLOW => win::open_settings("ms-settings:privacy-microphone"),
            RENEW => self.app.keys.renew(),
            DONE => {
                self.app.choices.change(|settings| settings.has_finished_setup = true);
                self.form.close();
            }
            _ => {}
        }
    }

    fn key(&self, message: &MSG) -> bool {
        leave_area(&self.form, message, TRY)
    }

    fn activated(&self) {
        self.app.refresh_microphones();
    }

    fn time(&self) {
        if self.form.is_visible() {
            self.app.refresh_microphones();
        }
    }

    fn closed(&self) {
        self.app.setup_closed();
    }
}
