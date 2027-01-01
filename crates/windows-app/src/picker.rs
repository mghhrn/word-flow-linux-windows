//! Chooses an app from the running and the installed ones.

use crate::candidates::Candidate;
use crate::ui::{self, Contents, EVERY_PAGE, Form, Kind, Line, Table};
use std::cell::RefCell;
use std::rc::Rc;
use windows::Win32::UI::Controls::NM_DBLCLK;
use windows::core::Result;

const SEARCH_LABEL: u16 = 10;
const SEARCH: u16 = 11;
const LIST: u16 = 12;
const ADD: u16 = 13;
const CANCEL: u16 = 14;
const LOOKING: u16 = 15;
/// What Enter sends.
const IDOK: u16 = 1;
const EN_CHANGE: u32 = 0x300;

pub struct Picker {
    form: Form,
    table: RefCell<Option<Table>>,
    apps: RefCell<Vec<Candidate>>,
    chosen: Box<dyn Fn(&str)>,
}

impl Picker {
    /// `chosen` gets the identity of the app.
    pub fn open(chosen: impl Fn(&str) + 'static) -> Result<Rc<Picker>> {
        let picker = Rc::new(Picker {
            form: Form::new(420, 440),
            table: RefCell::default(),
            apps: RefCell::default(),
            chosen: Box::new(chosen),
        });
        ui::open("Add App", picker.clone())?;
        let form = &picker.form;
        form.add(Kind::Label, SEARCH_LABEL, "Search", [16, 19, 56, 18], EVERY_PAGE);
        form.add(Kind::Field, SEARCH, "", [76, 16, 328, 23], EVERY_PAGE);
        let table = form.add_table(LIST, [16, 50, 388, 336], EVERY_PAGE, &[360], &["Open now", "Installed"]);
        form.name(LIST, "Apps");
        *picker.table.borrow_mut() = Some(table);
        form.add(Kind::Note, LOOKING, "Looking for apps…", [16, 404, 180, 18], EVERY_PAGE);
        form.add(Kind::Button, ADD, "Add", [212, 398, 92, 28], EVERY_PAGE);
        form.add(Kind::Button, CANCEL, "Cancel", [312, 398, 92, 28], EVERY_PAGE);
        form.present();
        form.focus(SEARCH);
        picker.fill();
        Ok(picker)
    }

    pub fn set(&self, apps: Vec<Candidate>) {
        *self.apps.borrow_mut() = apps;
        self.form.show(LOOKING, false);
        self.fill();
    }

    fn fill(&self) {
        let query = self.form.text(SEARCH).to_lowercase();
        let lines: Vec<Line> = self
            .apps
            .borrow()
            .iter()
            .filter(|app| app.name.to_lowercase().contains(query.trim()))
            .map(|app| Line {
                key: app.identity.clone(),
                group: i32::from(!app.is_running),
                cells: vec![app.name.clone()],
            })
            .collect();
        self.form.enable(ADD, !lines.is_empty());
        if let Some(table) = &*self.table.borrow() {
            table.set(lines);
        }
    }

    fn add(&self) {
        let selected = self.table.borrow().as_ref().and_then(Table::selected);
        if let Some(identity) = selected {
            (self.chosen)(&identity);
            self.form.close();
        }
    }

    pub fn present(&self) {
        self.form.present();
    }
}

impl Contents for Picker {
    fn form(&self) -> &Form {
        &self.form
    }

    fn command(&self, id: u16, code: u32) {
        match id {
            SEARCH if code == EN_CHANGE => self.fill(),
            ADD | IDOK => self.add(),
            CANCEL => self.form.close(),
            _ => {}
        }
    }

    fn notified(&self, id: u16, code: u32) {
        if id == LIST && code == NM_DBLCLK {
            self.add();
        }
    }

    fn closed(&self) {}
}
