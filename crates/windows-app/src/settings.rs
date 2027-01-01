//! The settings window. Every change counts at once.

use crate::app::App;
use crate::hook::{self, News};
use crate::login::{self, Login};
use crate::picker::Picker;
use crate::ui::{self, Contents, Form, Kind, Line, Table, ask};
use crate::win::{self, program_folder};
use crate::{VERSION, apps, candidates, keycodes, microphone};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use windows::Win32::UI::Controls::{LVN_ITEMCHANGED, NM_DBLCLK, TCN_SELCHANGE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_BACK, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{MSG, SetTimer, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP};
use windows::core::Result;
use wordflow_core::audio::Microphone;
use wordflow_core::insertion::InsertionMethod;
use wordflow_core::listing::{self, Row, RowAction};
use wordflow_core::settings::HoldKey;
use wordflow_core::shortcut::Shortcut;

const TABS: u16 = 10;
const HOLD_LABEL: u16 = 20;
const HOLD: u16 = 21;
const HOLD_NOTE: u16 = 22;
const MICROPHONE_LABEL: u16 = 23;
const MICROPHONE: u16 = 24;
const MICROPHONE_NOTE: u16 = 25;
const ALLOW: u16 = 26;
const SHORTCUT_LABEL: u16 = 27;
const SHORTCUT: u16 = 28;
const SHORTCUT_NOTE: u16 = 29;
const LOGIN: u16 = 30;
const LOGIN_NOTE: u16 = 31;
const LOGIN_FIX: u16 = 32;
const SOUNDS: u16 = 33;

const SEARCH_LABEL: u16 = 40;
const SEARCH: u16 = 41;
const LANGUAGES: u16 = 42;
const LANGUAGE_ACTION: u16 = 43;
const LANGUAGE_REMOVE: u16 = 44;

const WORD_LABEL: u16 = 50;
const WORD: u16 = 51;
const WORD_ADD: u16 = 52;
const WORDS: u16 = 53;
const WORD_REMOVE: u16 = 54;
const WORDS_NOTE: u16 = 55;

const APPS_NOTE: u16 = 60;
const APPS: u16 = 61;
const METHOD_LABEL: u16 = 62;
const METHOD: u16 = 63;
const APP_REMOVE: u16 = 64;
const APP_ADD: u16 = 65;

const ABOUT_NAME: u16 = 70;
const ABOUT_VERSION: u16 = 71;
const ABOUT_PRIVACY: u16 = 72;
const ABOUT_LICENCE: u16 = 73;
const LICENCES: u16 = 74;
const REPORT: u16 = 75;

/// What Enter sends.
const IDOK: u16 = 1;
const BN_CLICKED: u32 = 0;
const CBN_SELCHANGE: u32 = 1;
const EN_CHANGE: u32 = 0x300;

pub const PAGES: [&str; 5] = ["General", "Languages", "Words", "Apps", "About"];
const METHODS: [(InsertionMethod, &str); 3] =
    [(InsertionMethod::Type, "Type"), (InsertionMethod::Paste, "Paste"), (InsertionMethod::Off, "Off")];
const PRIVACY: &str = "Your voice and text never leave this computer. The microphone is on only while you hold the key, \
    and nothing you say is saved. Word Flow goes online only to download a language you choose.";

struct Tables {
    languages: Table,
    words: Table,
    apps: Table,
}

pub struct SettingsWindow {
    form: Form,
    app: Rc<App>,
    tables: RefCell<Option<Tables>>,
    is_capturing: Cell<bool>,
    is_recording_key: Cell<bool>,
    picker: RefCell<Option<Rc<Picker>>>,
}

impl SettingsWindow {
    pub fn open(app: Rc<App>) -> Result<Rc<SettingsWindow>> {
        let settings = Rc::new(SettingsWindow {
            form: Form::new(560, 480),
            app,
            tables: RefCell::default(),
            is_capturing: Cell::default(),
            is_recording_key: Cell::default(),
            picker: RefCell::default(),
        });
        let window = ui::open("Word Flow Settings", settings.clone())?;
        settings.build();
        settings.refresh();
        settings.form.present();
        settings.form.focus(HOLD);
        // Looks for new microphones while the window is open. SAFETY: a timer of our own window, which ends with it.
        unsafe { SetTimer(Some(window), 1, 2000, None) };
        Ok(settings)
    }

    fn build(&self) {
        let form = &self.form;
        form.add_tabs(TABS, [12, 10, 536, 25], &PAGES);

        form.add(Kind::Label, HOLD_LABEL, "Hold to dictate", [24, 59, 140, 18], 0);
        form.add(Kind::Choice, HOLD, "", [172, 56, 220, 24], 0);
        form.add(Kind::Note, HOLD_NOTE, "", [172, 84, 360, 34], 0);
        form.add(Kind::Label, MICROPHONE_LABEL, "Microphone", [24, 131, 140, 18], 0);
        form.add(Kind::Choice, MICROPHONE, "", [172, 128, 360, 24], 0);
        form.add(Kind::Note, MICROPHONE_NOTE, "", [172, 156, 244, 34], 0);
        form.add(Kind::Button, ALLOW, "Allow…", [424, 156, 108, 28], 0);
        form.add(Kind::Label, SHORTCUT_LABEL, "Switch language", [24, 207, 140, 18], 0);
        form.add(Kind::Button, SHORTCUT, "", [172, 201, 220, 28], 0);
        form.add(Kind::Note, SHORTCUT_NOTE, "", [172, 233, 360, 34], 0);
        form.add(Kind::Check, LOGIN, "Start at login", [172, 278, 360, 20], 0);
        form.add(Kind::Note, LOGIN_NOTE, "Turned off in the startup apps of Windows.", [190, 302, 226, 34], 0);
        form.add(Kind::Button, LOGIN_FIX, "Startup Apps…", [424, 300, 108, 28], 0);
        form.add(Kind::Check, SOUNDS, "Play sounds", [172, 344, 360, 20], 0);

        form.add(Kind::Label, SEARCH_LABEL, "Search", [24, 53, 56, 18], 1);
        form.add(Kind::Field, SEARCH, "", [84, 50, 448, 23], 1);
        let groups = ["Installed", "Available"];
        let languages = form.add_table(LANGUAGES, [24, 84, 508, 340], 1, &[150, 260, 72], &groups);
        form.name(LANGUAGES, "Languages");
        form.add(Kind::Button, LANGUAGE_ACTION, "Select", [336, 436, 94, 28], 1);
        form.add(Kind::Button, LANGUAGE_REMOVE, "Remove", [438, 436, 94, 28], 1);

        form.add(Kind::Label, WORD_LABEL, "Name or term", [24, 53, 84, 18], 2);
        form.add(Kind::Field, WORD, "", [112, 50, 318, 23], 2);
        form.add(Kind::Button, WORD_ADD, "Add", [438, 47, 94, 28], 2);
        let words = form.add_table(WORDS, [24, 84, 508, 300], 2, &[480], &[]);
        form.name(WORDS, "Words");
        let note =
            "Hints, not guarantees. They help more in some languages than in others. Only about 30 are used at once.";
        form.add(Kind::Note, WORDS_NOTE, note, [24, 396, 400, 34], 2);
        form.add(Kind::Button, WORD_REMOVE, "Remove", [438, 394, 94, 28], 2);

        let note = "Word Flow pastes the text. If that doesn't work well in an app, add it here and have the text typed, \
            or turn dictation off there.";
        form.add(Kind::Note, APPS_NOTE, note, [24, 50, 508, 34], 3);
        let apps = form.add_table(APPS, [24, 92, 508, 332], 3, &[200, 210, 72], &[]);
        form.name(APPS, "Apps");
        form.add(Kind::Label, METHOD_LABEL, "Method", [24, 442, 52, 18], 3);
        form.add(Kind::Choice, METHOD, "", [80, 438, 110, 24], 3);
        form.add(Kind::Button, APP_REMOVE, "Remove", [336, 436, 94, 28], 3);
        form.add(Kind::Button, APP_ADD, "Add App…", [438, 436, 94, 28], 3);

        form.add(Kind::Heading, ABOUT_NAME, "Word Flow", [24, 56, 508, 30], 4);
        form.add(Kind::Label, ABOUT_VERSION, &format!("Version {VERSION}"), [24, 92, 508, 18], 4);
        form.add(Kind::Label, ABOUT_PRIVACY, PRIVACY, [24, 126, 508, 54], 4);
        let licence = "Free and open source, under the Apache License 2.0.";
        form.add(Kind::Label, ABOUT_LICENCE, licence, [24, 192, 508, 18], 4);
        form.add(Kind::Button, LICENCES, "Show Licences…", [24, 224, 130, 28], 4);
        form.add(Kind::Button, REPORT, "Show Report…", [162, 224, 130, 28], 4);

        *self.tables.borrow_mut() = Some(Tables { languages, words, apps });
        form.show_page(0);
    }

    pub fn present(&self) {
        self.form.present();
    }

    pub fn show_page(&self, page: usize) {
        self.form.set_tab(TABS, page);
        self.refresh();
    }

    /// Brings everything in line with the settings.
    pub fn refresh(&self) {
        self.refresh_general();
        self.refresh_languages();
        self.refresh_words();
        self.refresh_apps();
    }

    fn refresh_general(&self) {
        let (form, settings) = (&self.form, self.app.choices.settings());
        if !self.is_recording_key.get() {
            let keys = hold_keys(settings.hold_key);
            let mut lines: Vec<String> = keys.iter().map(|key| hold_key_name(*key)).collect();
            lines.push("Other…".into());
            form.set_choices(HOLD, &lines, keys.iter().position(|key| *key == settings.hold_key));
        }
        let (choices, note) = self.microphone_choices(&settings.microphone);
        let lines: Vec<String> = choices.iter().map(|(_, name)| name.clone()).collect();
        let selected = choices.iter().position(|(microphone, _)| *microphone == settings.microphone);
        form.set_choices(MICROPHONE, &lines, selected);
        form.set_text(MICROPHONE_NOTE, &note);
        form.show(ALLOW, self.app.microphones().is_blocked);
        if !self.is_capturing.get() {
            form.set_text(SHORTCUT, &shortcut_label(settings.language_shortcut.as_deref()));
            let is_taken = settings.language_shortcut.is_some() && !self.app.has_shortcut();
            form.set_text(SHORTCUT_NOTE, if is_taken { "In use, try another" } else { "" });
        }
        let login = login::state();
        form.check(LOGIN, login != Login::Off);
        form.show(LOGIN_NOTE, login == Login::Blocked);
        form.show(LOGIN_FIX, login == Login::Blocked);
        form.check(SOUNDS, settings.plays_sounds);
    }

    /// Every choice with its name, and what to say below.
    fn microphone_choices(&self, chosen: &Microphone) -> (Vec<(Microphone, String)>, String) {
        let microphones = self.app.microphones();
        let built_in = microphone::choose(&microphones.sources, &Microphone::BuiltIn);
        let with_name = |label: &str, name: Option<&str>| match name {
            Some(name) => format!("{label} ({name})"),
            None => label.to_string(),
        };
        let system = microphones.system.as_ref().map(|source| source.name.as_str());
        let mut choices = vec![
            (Microphone::System, with_name("Follow the system", system)),
            (
                Microphone::BuiltIn,
                with_name("Built-in microphone", built_in.as_ref().map(|source| source.name.as_str())),
            ),
        ];
        let others = microphones.sources.iter().filter(|source| Some(&source.id) != built_in.as_ref().map(|it| &it.id));
        choices.extend(others.map(|source| (Microphone::Device(source.id.clone()), source.name.clone())));
        if let Microphone::Device(id) = chosen
            && !choices.iter().any(|(microphone, _)| microphone == chosen)
        {
            let name = microphone::name_of(id).unwrap_or("Chosen microphone".into());
            choices.push((chosen.clone(), format!("{name} (Not connected)")));
        }
        let is_missing = *chosen != Microphone::System && microphone::choose(&microphones.sources, chosen).is_none();
        let note = match system {
            _ if microphones.is_blocked => "Windows keeps apps from using the microphone.".into(),
            None => "No microphone found".into(),
            Some(system) if is_missing => format!("Not connected. Using {system}."),
            _ => String::new(),
        };
        (choices, note)
    }

    fn rows(&self) -> Vec<Row> {
        listing::rows(&self.app.choices, &self.form.text(SEARCH))
    }

    fn refresh_languages(&self) {
        let lines = self
            .rows()
            .into_iter()
            .map(|row| {
                let status = if row.is_installed() && row.action.is_none() { "✓ In use" } else { "" };
                Line {
                    key: row.language.code.clone(),
                    group: i32::from(!row.is_installed()),
                    cells: vec![row.language.name.clone(), row.detail, status.into()],
                }
            })
            .collect();
        if let Some(tables) = &*self.tables.borrow() {
            tables.languages.set(lines);
        }
        self.refresh_language_buttons();
    }

    fn selected_row(&self) -> Option<Row> {
        let code = self.tables.borrow().as_ref()?.languages.selected()?;
        self.rows().into_iter().find(|row| row.language.code == code)
    }

    fn refresh_language_buttons(&self) {
        let row = self.selected_row();
        let action = row.as_ref().and_then(|row| row.action);
        self.form.set_text(LANGUAGE_ACTION, action.unwrap_or(RowAction::Select).label());
        self.form.enable(LANGUAGE_ACTION, action.is_some());
        self.form.enable(LANGUAGE_REMOVE, row.is_some_and(|row| row.can_remove));
    }

    fn act_on_language(&self) {
        let Some(row) = self.selected_row() else { return };
        let languages = &self.app.choices.languages;
        let pack = languages.catalogue().pack_containing(&row.language.code).expect("every language has a pack");
        match row.action {
            Some(RowAction::Select) => self.app.select_language(&row.language),
            Some(RowAction::Add) => self.app.choices.add(&row.language),
            Some(RowAction::Download | RowAction::TryAgain) => languages.download(pack),
            Some(RowAction::Cancel) => languages.cancel_download(pack),
            None => {}
        }
        self.refresh_languages();
    }

    fn remove_language(&self) {
        let Some(row) = self.selected_row().filter(|row| row.can_remove) else { return };
        let choices = &self.app.choices;
        let pack =
            choices.languages.catalogue().pack_containing(&row.language.code).expect("every language has a pack");
        let notice = if choices.languages.is_optional(&row.language) {
            choices.remove(&row.language)
        } else {
            let (question, about) = listing::removal_question(pack);
            if !ask(self.form.window(), &question, about) {
                return;
            }
            choices.remove_pack(pack)
        };
        self.app.language_changed(notice);
    }

    fn refresh_words(&self) {
        let words = self.app.choices.settings().words;
        self.form.enable(WORD_REMOVE, !words.is_empty());
        let lines = words.into_iter().map(|word| Line { key: word.clone(), group: 0, cells: vec![word] }).collect();
        if let Some(tables) = &*self.tables.borrow() {
            tables.words.set(lines);
        }
    }

    fn add_word(&self) {
        let word = self.form.text(WORD);
        self.app.choices.change(|settings| {
            settings.add_word(&word);
        });
        self.form.set_text(WORD, "");
        self.refresh_words();
        self.form.focus(WORD);
    }

    fn remove_word(&self) {
        let word = self.tables.borrow().as_ref().and_then(|tables| tables.words.selected());
        if let Some(word) = word {
            self.app.choices.change(|settings| settings.remove_word(&word));
            self.refresh_words();
        }
    }

    fn refresh_apps(&self) {
        let methods = self.app.choices.settings().app_methods;
        let name = |method| METHODS.iter().find(|(offered, _)| *offered == method).map_or("Paste", |(_, name)| name);
        let lines: Vec<Line> = methods
            .iter()
            .map(|(identity, method)| Line {
                key: identity.clone(),
                group: 0,
                cells: vec![apps::title(identity), apps::short(identity).into(), name(*method).into()],
            })
            .collect();
        if let Some(tables) = &*self.tables.borrow() {
            tables.apps.set(lines);
        }
        self.refresh_method();
    }

    fn selected_app(&self) -> Option<String> {
        self.tables.borrow().as_ref()?.apps.selected()
    }

    fn refresh_method(&self) {
        let selected = self.selected_app();
        let method = selected.as_ref().map(|app| self.app.choices.settings().method(Some(app)));
        let lines: Vec<String> = METHODS.iter().map(|(_, name)| name.to_string()).collect();
        let chosen = method.map(|method| METHODS.iter().position(|(offered, _)| *offered == method).unwrap_or(1));
        self.form.set_choices(METHOD, &lines, chosen);
        self.form.enable(METHOD, selected.is_some());
        self.form.enable(APP_REMOVE, selected.is_some());
    }

    fn set_method(&self, method: InsertionMethod) {
        if let Some(app) = self.selected_app() {
            self.app.choices.change(|settings| {
                settings.app_methods.insert(app, method);
            });
            self.refresh_apps();
        }
    }

    fn remove_app(&self) {
        if let Some(app) = self.selected_app() {
            self.app.choices.change(|settings| {
                settings.app_methods.remove(&app);
            });
            self.refresh_apps();
        }
    }

    fn pick_app(self: &Rc<Self>) {
        let this = Rc::downgrade(self);
        let picker = Picker::open(move |identity| {
            let Some(this) = this.upgrade() else { return };
            this.app.choices.change(|settings| {
                settings.app_methods.entry(identity.into()).or_insert(InsertionMethod::Type);
            });
            this.refresh_apps();
            if let Some(tables) = &*this.tables.borrow() {
                tables.apps.select(identity);
            }
            this.refresh_method();
        });
        if let Ok(picker) = picker {
            *self.picker.borrow_mut() = Some(picker);
            self.app.find_apps();
        }
    }

    pub fn apps_found(&self, apps: Vec<candidates::Candidate>) {
        if let Some(picker) = &*self.picker.borrow() {
            picker.set(apps);
        }
    }

    fn choose_hold_key(&self) {
        let keys = hold_keys(self.app.choices.settings().hold_key);
        match self.form.chosen(HOLD).and_then(|index| keys.get(index)) {
            Some(key) => self.set_hold_key(*key),
            None => {
                self.is_recording_key.set(true);
                self.form.set_text(HOLD_NOTE, "Press the key you want to hold.");
                self.app.keys.record();
            }
        }
    }

    fn set_hold_key(&self, key: HoldKey) {
        self.stop_recording_key();
        self.app.set_hold_key(key);
        let note = match key {
            HoldKey::RightAlt if hook::has_alt_gr() => {
                "Your keyboard layout types some characters with this key. Choose another if you need them."
            }
            HoldKey::Pause => "Some keyboards release this key at once. Try it in any app.",
            _ => "",
        };
        self.refresh_general();
        self.form.set_text(HOLD_NOTE, note);
    }

    /// What the keyboard says while a key is recorded for "Other…".
    pub fn heard(&self, news: News) {
        match news {
            News::Recorded(Some(code)) if self.is_recording_key.get() => self.set_hold_key(keycodes::hold_key(code)),
            News::Recorded(None) | News::NothingRecorded if self.is_recording_key.get() => {
                self.stop_recording_key();
                let is_refused = news == News::Recorded(None);
                self.form
                    .set_text(HOLD_NOTE, if is_refused { "That key is needed for typing. Try another" } else { "" });
                self.refresh_general();
            }
            News::CannotBeHeld => {
                self.form.set_text(HOLD_NOTE, "This key can't be held on your keyboard. Choose another");
            }
            _ => {}
        }
    }

    fn stop_recording_key(&self) {
        if self.is_recording_key.replace(false) {
            self.app.keys.stop_recording();
            self.form.set_text(HOLD_NOTE, "");
        }
    }

    fn start_capture(&self) {
        self.is_capturing.set(true);
        // Otherwise the old shortcut would do its work instead of arriving here.
        self.app.pause_shortcut();
        self.form.set_text(SHORTCUT, "Press the new shortcut");
        self.form.set_text(SHORTCUT_NOTE, "Backspace turns it off. Escape keeps the old one.");
    }

    fn stop_capture(&self) {
        if self.is_capturing.replace(false) {
            self.app.resume_shortcut();
            self.refresh_general();
        }
    }

    /// Returns whether the key was for the new shortcut.
    fn capture(&self, message: &MSG) -> bool {
        match message.message {
            WM_KEYDOWN | WM_SYSKEYDOWN => {}
            WM_KEYUP | WM_SYSKEYUP => return true,
            _ => return false,
        }
        // SAFETY: only reads the state of keys.
        let is_down = |key: u16| unsafe { GetKeyState(key.into()) } < 0;
        let code = message.wParam.0 as u16;
        let (control, alt) = (is_down(VK_CONTROL.0), is_down(VK_MENU.0));
        let logo = is_down(VK_LWIN.0) || is_down(VK_RWIN.0);
        let is_plain = !control && !alt && !logo;
        if code == VK_ESCAPE.0 {
            self.stop_capture();
        } else if code == VK_BACK.0 && is_plain {
            self.app.set_shortcut(None);
            self.stop_capture();
        } else if code == VK_TAB.0 && is_plain {
            self.stop_capture();
            return false;
        } else if let Some(key) = keycodes::shortcut_key(code) {
            let shortcut = Shortcut { control, alt, shift: is_down(VK_SHIFT.0), logo, key };
            if !shortcut.is_allowed() {
                self.form.set_text(SHORTCUT_NOTE, "Hold Ctrl, Alt or the Windows key with it.");
            } else if self.app.set_shortcut(Some(shortcut)) {
                self.stop_capture();
            } else {
                self.form.set_text(SHORTCUT_NOTE, "In use, try another");
            }
        }
        true
    }

    fn turn_page(&self, step: usize) {
        self.form.set_tab(TABS, (self.form.tab(TABS) + step) % PAGES.len());
        self.page_turned();
    }

    fn page_turned(&self) {
        self.stop_capture();
        self.stop_recording_key();
        self.refresh();
    }

    fn enter(self: &Rc<Self>) {
        match self.form.focused() {
            WORD => self.add_word(),
            LANGUAGES => self.act_on_language(),
            _ => {}
        }
    }
}

/// The offered keys, and the one the user recorded.
fn hold_keys(current: HoldKey) -> Vec<HoldKey> {
    let mut keys = HoldKey::OFFERED.to_vec();
    if !keys.contains(&current) {
        keys.push(current);
    }
    keys
}

pub fn hold_key_name(key: HoldKey) -> String {
    key.name().map_or_else(|| hook::key_name(keycodes::code(key)), String::from)
}

fn shortcut_label(shortcut: Option<&str>) -> String {
    shortcut.and_then(Shortcut::parse).map_or("Off".into(), |shortcut| shortcut.label("Win").replace('_', " "))
}

impl Contents for SettingsWindow {
    fn form(&self) -> &Form {
        &self.form
    }

    fn command(&self, id: u16, code: u32) {
        let Some(this) = self.app.settings_window() else { return };
        match (id, code) {
            (HOLD, CBN_SELCHANGE) => self.choose_hold_key(),
            (MICROPHONE, CBN_SELCHANGE) => {
                let (choices, _) = self.microphone_choices(&self.app.choices.settings().microphone);
                if let Some((chosen, _)) = self.form.chosen(MICROPHONE).and_then(|index| choices.get(index)) {
                    self.app.choices.change(|settings| settings.microphone = chosen.clone());
                }
                self.refresh_general();
            }
            (ALLOW, BN_CLICKED) => win::open_settings("ms-settings:privacy-microphone"),
            (SHORTCUT, BN_CLICKED) if self.is_capturing.get() => self.stop_capture(),
            (SHORTCUT, BN_CLICKED) => self.start_capture(),
            (LOGIN, BN_CLICKED) => {
                login::set(self.form.is_checked(LOGIN));
                self.refresh_general();
            }
            (LOGIN_FIX, BN_CLICKED) => win::open_settings("ms-settings:startupapps"),
            (SOUNDS, BN_CLICKED) => {
                let plays_sounds = self.form.is_checked(SOUNDS);
                self.app.choices.change(|settings| settings.plays_sounds = plays_sounds);
            }
            (SEARCH, EN_CHANGE) => self.refresh_languages(),
            (LANGUAGE_ACTION, BN_CLICKED) => self.act_on_language(),
            (LANGUAGE_REMOVE, BN_CLICKED) => self.remove_language(),
            (WORD_ADD, BN_CLICKED) => self.add_word(),
            (WORD_REMOVE, BN_CLICKED) => self.remove_word(),
            (METHOD, CBN_SELCHANGE) => {
                if let Some((method, _)) = self.form.chosen(METHOD).and_then(|index| METHODS.get(index)) {
                    self.set_method(*method);
                }
            }
            (APP_REMOVE, BN_CLICKED) => self.remove_app(),
            (APP_ADD, BN_CLICKED) => this.pick_app(),
            (LICENCES, BN_CLICKED) => {
                let text = std::fs::read(program_folder().join("licences.txt")).unwrap_or_default();
                self.app.show_text("Licences", "", &String::from_utf8_lossy(&text));
            }
            (REPORT, BN_CLICKED) => self.app.show_report(),
            (IDOK, _) => this.enter(),
            _ => {}
        }
    }

    fn notified(&self, id: u16, code: u32) {
        let is_filling = self.tables.try_borrow().is_ok_and(|tables| {
            tables.as_ref().is_none_or(|it| it.languages.is_filling() || it.words.is_filling() || it.apps.is_filling())
        });
        match (id, code) {
            (TABS, TCN_SELCHANGE) => {
                self.form.show_page(self.form.tab(TABS));
                self.page_turned();
            }
            (LANGUAGES, LVN_ITEMCHANGED) if !is_filling => self.refresh_language_buttons(),
            (LANGUAGES, NM_DBLCLK) => self.act_on_language(),
            (APPS, LVN_ITEMCHANGED) if !is_filling => self.refresh_method(),
            _ => {}
        }
    }

    fn key(&self, message: &MSG) -> bool {
        if self.is_capturing.get() && self.form.focused() == SHORTCUT {
            return self.capture(message);
        }
        // SAFETY: only reads the state of keys.
        let is_down = |key: u16| unsafe { GetKeyState(key.into()) } < 0;
        if message.message == WM_KEYDOWN && message.wParam.0 as u16 == VK_TAB.0 && is_down(VK_CONTROL.0) {
            self.turn_page(if is_down(VK_SHIFT.0) { PAGES.len() - 1 } else { 1 });
            return true;
        }
        false
    }

    fn activated(&self) {
        self.app.refresh_microphones();
        // The user may come back from the settings of Windows.
        self.refresh_general();
    }

    fn deactivated(&self) {
        self.stop_capture();
        self.stop_recording_key();
    }

    fn time(&self) {
        if self.form.is_visible() && self.form.page() == 0 {
            self.app.refresh_microphones();
        }
    }

    fn closed(&self) {
        self.stop_capture();
        self.stop_recording_key();
        self.app.settings_closed();
    }
}
