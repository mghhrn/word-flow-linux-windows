//! The window of the test app.

use crate::probe::{Attempt, Probe};
use crate::report::{self, ExtensionState, key_name, method_name};
use crate::shell::{self, Shell};
use crate::{APP_ID, report as reports};
use adw::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use wordflow_core::insertion::InsertionResult;
use wordflow_core::report::result_name;
use wordflow_keywatch::keys::OFFERED;

thread_local! {
    /// Lives on the main thread. `None` until the window is there.
    static WINDOW: RefCell<Option<Rc<Window>>> = const { RefCell::new(None) };
}

pub fn run() -> glib::ExitCode {
    // No crash dump may hold sound or text: with 0 no memory is written into one.
    let _ = std::fs::write("/proc/self/coredump_filter", "0");
    let app =
        adw::Application::builder().application_id(APP_ID).flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE).build();
    app.connect_command_line(|app, line| {
        let wants_report = line.arguments().iter().any(|argument| argument == "--report");
        if wants_report {
            // Answered by the running app if there is one, so that it includes the tests done so far.
            let probe = WINDOW.with_borrow(|window| window.as_ref().map(|window| window.probe.clone()));
            let text = match (probe, Shell::new()) {
                (Some(probe), _) => probe.report(),
                (None, Ok(shell)) => report::write(None, &shell),
                (None, Err(error)) => error.to_string(),
            };
            line.print_literal(&text);
        } else {
            app.activate();
        }
        glib::ExitCode::SUCCESS
    });
    app.connect_activate(|app| {
        if let Some(window) = app.active_window() {
            return window.present();
        }
        match Shell::new() {
            Ok(shell) => open(app, shell),
            Err(error) => eprintln!("{error}"),
        }
    });
    app.run()
}

const WRITING: [(Option<&str>, &str); 3] =
    [(None, "A test sentence"), (Some("en"), "What I say, in English"), (Some("fa"), "What I say, in Persian")];

struct Window {
    probe: Arc<Probe>,
    service: adw::ActionRow,
    extension: adw::ActionRow,
    turn_on: gtk::Button,
    hold: adw::ActionRow,
    key: adw::ActionRow,
    attempts: adw::PreferencesGroup,
    shown_attempts: Cell<usize>,
    microphones: adw::PreferencesGroup,
    microphone_rows: RefCell<Vec<(String, adw::ActionRow)>>,
    speed: adw::ActionRow,
    measure: gtk::Button,
}

fn open(app: &adw::Application, shell: Shell) {
    let probe = Probe::start(shell.clone(), || {
        glib::MainContext::default().invoke(refresh);
    });

    let group = |title: &str, about: &str| adw::PreferencesGroup::builder().title(title).description(about).build();
    let row = |title: &str| adw::ActionRow::builder().title(title).use_markup(false).build();
    let button = |label: &str| gtk::Button::builder().label(label).valign(gtk::Align::Center).build();

    let parts = group("Parts", "Both must be on before you start.");
    let (service, extension) = (row("Keyboard service"), row("Desktop extension"));
    let turn_on = button("Turn On");
    extension.add_suffix(&turn_on);
    parts.add(&service);
    parts.add(&extension);

    let keys = group("Key", "Hold it about a second in any app, then release. A test sentence appears there.");
    let names: Vec<&str> = OFFERED.iter().map(|(_, name)| *name).collect();
    let choice = adw::ComboRow::builder().title("Hold key").model(&gtk::StringList::new(&names)).build();
    let hold = row("Last hold");
    let key = row("Other keys");
    let press = button("Press a Key");
    key.set_subtitle("Click, then press one key. Shows whether Word Flow could use it.");
    key.add_suffix(&press);
    keys.add(&choice);
    keys.add(&hold);
    keys.add(&key);

    let fields = group("Try it here", "");
    let field = adw::EntryRow::builder().title("Text field").build();
    let password = adw::PasswordEntryRow::builder().title("Password field: dictation must be refused").build();
    let speech = adw::ComboRow::builder()
        .title("What is inserted")
        .model(&gtk::StringList::new(&WRITING.map(|(_, name)| name)))
        .build();
    fields.add(&field);
    fields.add(&password);
    fields.add(&speech);

    let attempts = group("Results", "Newest first. Was exactly this text inserted, once?");
    let microphones = group("Microphones", "Opened only while you hold the key.");

    let engine = group("Speed", "");
    let speed = row("Recognizing 11 s of speech");
    let measure = button("Measure");
    speed.add_suffix(&measure);
    engine.add(&speed);

    let page = adw::PreferencesPage::new();
    for group in [&parts, &keys, &fields, &attempts, &microphones, &engine] {
        page.add(group);
    }
    let header = adw::HeaderBar::new();
    let show_report = gtk::Button::builder().label("Show Report…").css_classes(["suggested-action"]).build();
    header.pack_end(&show_report);
    let view = adw::ToolbarView::builder().content(&page).build();
    view.add_top_bar(&header);
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Word Flow Test")
        .content(&view)
        .default_width(620)
        .default_height(700)
        .build();

    {
        let shell = shell.clone();
        turn_on.connect_clicked(move |_| {
            reports::turn_on_extension(&shell);
            glib::timeout_add_local_once(std::time::Duration::from_millis(500), refresh);
        });
    }
    let it = probe.clone();
    choice.connect_selected_notify(move |choice| it.set_hold_key(OFFERED[choice.selected() as usize].0));
    let it = probe.clone();
    press.connect_clicked(move |_| it.record_key());
    let it = probe.clone();
    speech.connect_selected_notify(move |choice| it.writing.choose(WRITING[choice.selected() as usize].0));
    let it = probe.clone();
    measure.connect_clicked(move |_| {
        it.measure();
        refresh();
    });
    let it = probe.clone();
    show_report.connect_clicked(move |button| show(&it.report(), button));

    watch_system(&probe);
    WINDOW.set(Some(Rc::new(Window {
        probe,
        service,
        extension,
        turn_on,
        hold,
        key,
        attempts,
        shown_attempts: Cell::new(0),
        microphones,
        microphone_rows: RefCell::default(),
        speed,
        measure,
    })));
    refresh();
    // The list of microphones arrives a moment later.
    glib::timeout_add_local_once(std::time::Duration::from_millis(600), refresh);
    window.connect_close_request(|_| {
        std::process::exit(0); // also closes the microphone
    });
    window.present();
}

/// Ends a dictation when the computer sleeps, and when the extension goes away, which also happens on the lock screen.
fn watch_system(probe: &Arc<Probe>) {
    let it = probe.clone();
    let gone = probe.clone();
    gio::bus_watch_name(
        gio::BusType::Session,
        shell::NAME,
        gio::BusNameWatcherFlags::NONE,
        |_, _, _| refresh(),
        move |_, _| {
            gone.interrupt();
            refresh();
        },
    );
    if let Ok(bus) = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE) {
        let subscription = bus.subscribe_to_signal(
            Some("org.freedesktop.login1"),
            Some("org.freedesktop.login1.Manager"),
            Some("PrepareForSleep"),
            None,
            None,
            gio::DBusSignalFlags::NONE,
            move |_| it.interrupt(),
        );
        std::mem::forget(subscription); // for as long as the app runs
    }
}

fn refresh() {
    let window = WINDOW.with_borrow(Clone::clone);
    if let Some(window) = window {
        window.refresh();
    }
}

impl Window {
    fn refresh(&self) {
        let extension = reports::extension_state(&self.probe.shell);
        self.extension.set_subtitle(extension.words());
        self.turn_on.set_visible(extension == ExtensionState::Off);

        let log = self.probe.log.lock().unwrap();
        self.service.set_subtitle(if log.is_service_connected { "on" } else { "not running" });
        if let Some((key, time)) = log.holds.last() {
            let count = log.holds.len();
            self.hold.set_subtitle(&format!("{}: {:.2} s ({count} so far)", key_name(*key), time.as_secs_f64()));
        }
        if let Some(key) = log.keys.last() {
            self.key
                .set_subtitle(&key.map_or("That key cannot be used".into(), |key| format!("{} works", key_name(key))));
        }
        for attempt in log.attempts.iter().skip(self.shown_attempts.get()) {
            self.add_attempt(attempt);
        }
        self.shown_attempts.set(log.attempts.len());
        self.measure.set_sensitive(!log.is_measuring);
        if !log.speed.is_empty() {
            let times = log.speed.iter().map(|speed| format!("{} ms with {}", speed.median.as_millis(), speed.threads));
            self.speed.set_subtitle(&format!("{} threads", times.collect::<Vec<_>>().join(", ")));
        }
        drop(log);
        self.show_microphones();
    }

    fn add_attempt(&self, attempt: &Attempt) {
        let Attempt { number, details, result, .. } = attempt;
        let row = adw::ActionRow::builder()
            .title(format!(
                "Test {number}: {}",
                if details.focus.app.is_empty() { "unknown app" } else { &details.focus.app }
            ))
            .subtitle(format!("{}, {}", method_name(details.method), result_name(*result)))
            .use_markup(false)
            .build();
        let buttons = gtk::Box::builder().css_classes(["linked"]).valign(gtk::Align::Center).build();
        let correct = gtk::ToggleButton::builder().label("Correct").build();
        let wrong = gtk::ToggleButton::builder().label("Wrong").group(&correct).build();
        for (button, answer) in [(&correct, true), (&wrong, false)] {
            let (log, index) = (self.probe.log.clone(), number - 1);
            button.connect_toggled(move |button| {
                if button.is_active() {
                    log.lock().unwrap().attempts[index].seen = Some(answer);
                }
            });
            buttons.append(button);
        }
        row.add_suffix(&buttons);
        if *result == InsertionResult::Secure {
            buttons.set_visible(false);
        }
        // `add` puts a row at the end. The list inside takes it at the beginning.
        self.attempts.add(&row);
        if let Some(list) = row.parent().and_downcast::<gtk::ListBox>() {
            list.remove(&row);
            list.prepend(&row);
        }
    }

    fn show_microphones(&self) {
        let sources = self.probe.recorder.sources();
        let mut rows = self.microphone_rows.borrow_mut();
        let now: Vec<String> = sources.iter().map(|source| format!("{source:?}")).collect();
        if now.iter().eq(rows.iter().map(|(text, _)| text)) {
            return;
        }
        rows.drain(..).for_each(|(_, row)| self.microphones.remove(&row));
        for (source, text) in sources.iter().zip(now) {
            let port = source.port.as_ref().map(|port| port.description.clone()).unwrap_or_default();
            let kind = if source.is_built_in() { "Built in" } else { "Not built in" };
            let row = adw::ActionRow::builder()
                .title(&source.description)
                .subtitle(if port.is_empty() { kind.to_string() } else { format!("{kind}, {port}") })
                .use_markup(false)
                .build();
            self.microphones.add(&row);
            rows.push((text, row));
        }
    }
}

/// Shows the report before anything can be copied.
fn show(report: &str, parent: &gtk::Button) {
    let text = gtk::TextView::builder()
        .editable(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .left_margin(12)
        .right_margin(12)
        .top_margin(12)
        .bottom_margin(12)
        .build();
    text.buffer().set_text(report);
    let scroller = gtk::ScrolledWindow::builder().child(&text).vexpand(true).build();
    let copy = gtk::Button::builder().label("Copy").css_classes(["suggested-action"]).build();
    let header = adw::HeaderBar::new();
    header.pack_start(&copy);
    let view = adw::ToolbarView::builder().content(&scroller).build();
    view.add_top_bar(&header);
    let dialog = adw::Dialog::builder().title("Report").child(&view).content_width(680).content_height(620).build();
    let report = report.to_string();
    copy.connect_clicked(move |button| {
        button.clipboard().set_text(&report);
        button.set_label("Copied");
    });
    dialog.present(Some(parent));
}
