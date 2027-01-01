//! Puts the parts together. The windows, the tray icon and the capsule live on one thread; everything that happens
//! elsewhere arrives here as mail.

use crate::built_in::Source;
use crate::candidates::{self, Candidate};
use crate::clipboard::Clipboard;
use crate::focus::{self, Eyes};
use crate::hook::{Keys, News};
use crate::inserter::{Details, WindowsInserter};
use crate::instance::{self, CLASS, Only, Requests};
use crate::microphone::{self, WasapiRecorder};
use crate::overlay::Overlay;
use crate::reading::Reading;
use crate::settings::{SettingsWindow, hold_key_name};
use crate::setup::Setup;
use crate::shape::Icon;
use crate::tray::{Choice, Menu, TRAY, Tray};
use crate::win::{self, Messages, create_window, program_folder};
use crate::{apps, guard, hook, keycodes, report, ui};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt::Write;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, LazyLock, Mutex};
use std::thread;
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, KillTimer, MSG, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
    PostMessageW, PostQuitMessage, RegisterWindowMessageW, SetTimer, TranslateMessage, WM_APP, WM_CONTEXTMENU,
    WM_DEVICECHANGE, WM_HOTKEY, WM_POWERBROADCAST, WM_TIMER, WM_USER, WM_WTSSESSION_CHANGE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PCWSTR, w};
use wordflow_core::audio::{AudioRecording, Microphone};
use wordflow_core::catalogue::{Catalogue, Language};
use wordflow_core::choices::Choices;
use wordflow_core::dictation::{DictationController, DictationPlan, Notice, Phase, Surroundings, Timing};
use wordflow_core::hold_key::Action;
use wordflow_core::insertion::{InsertionMethod, InsertionResult};
use wordflow_core::languages::LanguageStore;
use wordflow_core::report::{Diary, result_name, seconds};
use wordflow_core::settings::HoldKey;
use wordflow_core::settings_file::SettingsFile;
use wordflow_core::shortcut::Shortcut;
use wordflow_core::sounds::Sound;
use wordflow_core::speech::SpeechModel;
use wordflow_engine::{TinyAsrEngine, default_threads};
use wordflow_packs::{HttpDownloader, PackFolder};

const MAIL: u32 = WM_APP + 21;
/// The number of the language shortcut.
const SWITCH: i32 = 1;
const DEVICES_TIMER: usize = 1;
const QUIT_TIMER: usize = 2;
/// How often to look for a password field during a recording. Some apps tell only after they were asked before.
const LOOK_EVERY: Duration = Duration::from_millis(400);

/// What other threads have to say.
pub enum Mail {
    Phase(Phase),
    Notice(Notice),
    ModelFailed(Option<Notice>),
    Languages,
    Keys(News),
    Microphones(Microphones),
    Apps(Vec<Candidate>),
    Report(String),
}

#[derive(Clone, Default)]
pub struct Mailbox {
    waiting: Arc<Mutex<VecDeque<Mail>>>,
    window: Arc<AtomicIsize>,
}

impl Mailbox {
    pub fn post(&self, mail: Mail) {
        let mut waiting = self.waiting.lock().unwrap();
        // A download reports its progress often, and one look at the list is enough.
        if !(matches!(mail, Mail::Languages) && matches!(waiting.back(), Some(Mail::Languages))) {
            waiting.push_back(mail);
        }
        drop(waiting);
        self.wake();
    }

    fn wake(&self) {
        let window = HWND(self.window.load(Ordering::Acquire) as *mut _);
        if !window.is_invalid() {
            // SAFETY: only sends a number.
            let _ = unsafe { PostMessageW(Some(window), MAIL, WPARAM(0), LPARAM(0)) };
        }
    }

    fn next(&self) -> Option<Mail> {
        self.waiting.lock().unwrap().pop_front()
    }
}

/// The microphones at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Microphones {
    pub sources: Vec<Source>,
    /// The one that Windows uses.
    pub system: Option<Source>,
    pub is_blocked: bool,
}

impl Microphones {
    fn now() -> Microphones {
        Microphones {
            sources: microphone::sources(),
            system: microphone::system_source(),
            is_blocked: microphone::is_blocked(),
        }
    }

    /// The one a dictation would use.
    pub fn used(&self, chosen: &Microphone) -> Option<Source> {
        microphone::choose(&self.sources, chosen).or_else(|| self.system.clone())
    }
}

/// What the dictations ask of the rest of the app. Used from several threads.
struct Link {
    choices: Arc<Choices>,
    eyes: Eyes,
    mailbox: Mailbox,
    diary: Arc<Mutex<Diary>>,
}

impl Surroundings for Link {
    fn plan(&self) -> Option<Result<DictationPlan, Notice>> {
        if self.method() == InsertionMethod::Off {
            return None;
        }
        Some(if microphone::is_blocked() { Err(Notice::MicrophoneBlocked) } else { Ok(self.choices.plan()) })
    }

    fn is_secure(&self) -> bool {
        self.eyes.is_secure(focus::front().as_ref())
    }

    fn method(&self) -> InsertionMethod {
        self.choices.settings().method(focus::front().map(|front| front.app).as_deref())
    }

    fn model_failed(&self, model: &SpeechModel) {
        self.mailbox.post(Mail::ModelFailed(self.choices.model_failed(model)));
    }

    fn notice(&self, notice: Notice) {
        self.diary.lock().unwrap().notice(&notice);
        self.mailbox.post(Mail::Notice(notice));
    }

    fn phase_changed(&self, phase: Phase) {
        self.mailbox.post(Mail::Phase(phase));
    }

    fn timing(&self, timing: Timing) {
        self.diary.lock().unwrap().timing(timing);
    }
}

/// Opening a microphone and asking about password fields take a moment, so neither the hook nor the windows wait here.
fn dictate(actions: Receiver<Action>, controller: &DictationController, recorder: &WasapiRecorder, link: &Link) {
    loop {
        let action = if recorder.is_open() {
            match actions.recv_timeout(LOOK_EVERY) {
                Ok(action) => action,
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    if link.is_secure() {
                        controller.handle(Action::Cancel);
                        link.notice(Notice::Secure);
                    }
                    continue;
                }
            }
        } else {
            match actions.recv() {
                Ok(action) => action,
                Err(_) => return,
            }
        };
        controller.handle(action);
    }
}

pub struct App {
    window: HWND,
    pub choices: Arc<Choices>,
    pub keys: Keys,
    controller: Arc<DictationController>,
    recorder: Arc<WasapiRecorder>,
    clipboard: Clipboard,
    overlay: Overlay,
    tray: Tray,
    mailbox: Mailbox,
    diary: Arc<Mutex<Diary>>,
    requests: Requests,
    /// Explorer started again.
    taskbar_created: u32,
    phase: Cell<Phase>,
    hook_works: Cell<bool>,
    has_shortcut: Cell<bool>,
    is_menu_open: Cell<bool>,
    is_quitting: Cell<bool>,
    is_looking: Cell<bool>,
    microphones: RefCell<Microphones>,
    settings_window: RefCell<Option<Rc<SettingsWindow>>>,
    setup: RefCell<Option<Rc<Setup>>>,
    report: RefCell<Option<Rc<Reading>>>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

fn folder(variable: &str) -> PathBuf {
    std::env::var_os(variable).map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Word Flow")
}

pub fn run(is_background: bool) {
    let Some(_only) = Only::claim() else {
        if !is_background {
            instance::show_running();
        }
        return;
    };
    guard::full_speed();
    // SAFETY: COM stays ready for the life of this thread.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let Some(app) = App::start() else { return };
    APP.set(Some(app.clone()));
    app.begin();
    if !is_background {
        app.open();
    }
    let mut message = MSG::default();
    // SAFETY: an ordinary message loop.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            if !ui::translate(&message) {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
    app.tray.remove();
    // The other threads hold nothing that has to be put away.
    std::process::exit(0);
}

/// Hands the messages of the hidden window to the app.
struct Doorman;

impl Messages for Doorman {
    fn message(&self, _: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        let app = APP.with_borrow(Clone::clone)?;
        app.message(message, wparam, lparam)
    }
}

impl App {
    fn start() -> Option<Rc<App>> {
        let mailbox = Mailbox::default();
        let file = SettingsFile::new(folder("APPDATA").join("settings.json"));
        let settings = file.load();
        let packs = PackFolder::new(folder("LOCALAPPDATA"));
        let downloader = HttpDownloader::new(packs.work_folder());
        let changed = mailbox.clone();
        let models = program_folder().join("models");
        let languages = LanguageStore::new(
            Catalogue::shared().clone(),
            models.clone(),
            settings.added_languages.clone(),
            Box::new(packs),
            Box::new(downloader),
            Box::new(move || changed.post(Mail::Languages)),
        );
        let hold_key = keycodes::code(settings.hold_key);
        let choices = Arc::new(Choices::new(settings, languages, move |settings| {
            let _ = file.save(settings);
        }));

        let diary = Arc::new(Mutex::new(Diary::default()));
        let (actions, arriving) = mpsc::channel();
        let (post, book) = (mailbox.clone(), diary.clone());
        let keys = Keys::watch(hold_key, move |news| match news {
            News::Action(action) => drop(actions.send(action)),
            News::Released(time) => book.lock().unwrap().line(format!("Held for {}", seconds(time))),
            News::Shortcut => book.lock().unwrap().line("Held with another modifier: a shortcut".into()),
            News::MissedRelease => book.lock().unwrap().line("  release missed".into()),
            _ => post.post(Mail::Keys(news)),
        });

        let (eyes, clipboard) = (Eyes::open(), Clipboard::open());
        let book = diary.clone();
        let inserter =
            WindowsInserter::new(keys.hands.clone(), eyes.clone(), clipboard.clone(), move |details, result| {
                book.lock().unwrap().line(insertion_line(&details, result));
            });
        let recorder = Arc::new(WasapiRecorder::default());
        let link = Arc::new(Link { choices: choices.clone(), eyes, mailbox: mailbox.clone(), diary: diary.clone() });
        let engine = TinyAsrEngine::new(models.join("silero_vad.onnx"), default_threads());
        let controller =
            Arc::new(DictationController::new(recorder.clone(), Box::new(engine), Box::new(inserter), link.clone()));
        let (its_controller, its_recorder) = (controller.clone(), recorder.clone());
        thread::Builder::new()
            .name("dictation".into())
            .spawn(move || dictate(arriving, &its_controller, &its_recorder, &link))
            .ok()?;

        let window = create_window(CLASS, "Word Flow", WS_POPUP, WS_EX_TOOLWINDOW, None, Box::new(Doorman)).ok()?;
        mailbox.window.store(window.0 as isize, Ordering::Release);
        let meter = recorder.clone();
        Some(Rc::new(App {
            window,
            choices,
            keys,
            controller,
            recorder,
            clipboard,
            overlay: Overlay::new(move || meter.level()).ok()?,
            tray: Tray::new(window),
            mailbox,
            diary,
            requests: instance::requests(),
            // SAFETY: registers a name.
            taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
            phase: Cell::new(Phase::Idle),
            hook_works: Cell::new(true),
            has_shortcut: Cell::default(),
            is_menu_open: Cell::default(),
            is_quitting: Cell::default(),
            is_looking: Cell::default(),
            microphones: RefCell::default(),
            settings_window: RefCell::default(),
            setup: RefCell::default(),
            report: RefCell::default(),
        }))
    }

    fn begin(self: &Rc<Self>) {
        // SAFETY: our own window.
        let _ = unsafe { WTSRegisterSessionNotification(self.window, NOTIFY_FOR_THIS_SESSION) };
        self.resume_shortcut();
        self.language_changed(self.choices.check_language());
        self.refresh_microphones();
        // Mail may have arrived before the window was there.
        self.mailbox.wake();
    }

    fn message(self: &Rc<Self>, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match message {
            MAIL => {
                while let Some(mail) = self.mailbox.next() {
                    self.mail(mail);
                }
            }
            // With this version of the icon, the event is in the lower half, and the place in the other number.
            TRAY => match lparam.0 as u32 & 0xFFFF {
                // Chosen with the mouse or the keyboard, or the right button.
                event if event == WM_USER || event == WM_USER + 1 || event == WM_CONTEXTMENU => {
                    let place = POINT { x: wparam.0 as i16 as i32, y: (wparam.0 >> 16) as i16 as i32 };
                    self.open_menu(place);
                }
                _ => {}
            },
            WM_HOTKEY if wparam.0 as i32 == SWITCH => {
                let language = self.choices.select_next();
                self.overlay.show_message(&language.name);
                self.language_changed(None);
            }
            WM_POWERBROADCAST => {
                match wparam.0 as u32 {
                    PBT_APMSUSPEND => self.keys.interrupt(),
                    PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => self.woke(),
                    _ => {}
                }
                return Some(LRESULT(1));
            }
            WM_WTSSESSION_CHANGE => match wparam.0 {
                // Another user's screen, a lost remote connection, or the lock screen.
                2 | 4 | 7 => self.keys.interrupt(),
                1 | 3 | 8 => self.woke(),
                _ => {}
            },
            WM_DEVICECHANGE => {
                // Many of these come at once. SAFETY: a timer of our own window.
                unsafe { SetTimer(Some(self.window), DEVICES_TIMER, 500, None) };
                return Some(LRESULT(1));
            }
            WM_TIMER => {
                // SAFETY: as above.
                let _ = unsafe { KillTimer(Some(self.window), wparam.0) };
                match wparam.0 {
                    DEVICES_TIMER => self.refresh_microphones(),
                    QUIT_TIMER => self.end(),
                    _ => {}
                }
            }
            _ if message == self.requests.show => self.open(),
            _ if message == self.requests.quit => self.quit(),
            _ if message == self.requests.report => {
                return Some(LRESULT(instance::answer(wparam.0 as u32, &self.live()) as isize));
            }
            _ if message == self.taskbar_created => self.tray.add(),
            _ => return None,
        }
        Some(LRESULT(0))
    }

    /// Windows may have dropped the hook, and the microphones may be others.
    fn woke(self: &Rc<Self>) {
        self.keys.renew();
        self.refresh_microphones();
    }

    fn mail(self: &Rc<Self>, mail: Mail) {
        match mail {
            Mail::Phase(phase) => self.phase_changed(phase),
            Mail::Notice(notice) => {
                self.overlay.show_message(&notice.text());
                if notice == Notice::MicrophoneBlocked {
                    self.refresh_microphones();
                }
            }
            Mail::ModelFailed(notice) => match notice {
                // Trying the same file again would only fail again.
                Some(Notice::AppDamaged) => self.overlay.show_message(&Notice::AppDamaged.text()),
                Some(notice) => self.language_changed(Some(notice)),
                None => self.refresh_windows(),
            },
            Mail::Languages => self.refresh_windows(),
            Mail::Keys(news) => {
                match news {
                    News::Working(works) => {
                        self.hook_works.set(works);
                        self.refresh_tray();
                        self.refresh_windows();
                    }
                    News::CannotBeHeld => {
                        self.diary.lock().unwrap().line("  this key cannot be held".into());
                        self.overlay.show_message("This key can't be held on your keyboard. Choose another");
                    }
                    _ => {}
                }
                if let Some(window) = self.settings_window() {
                    window.heard(news);
                }
            }
            Mail::Microphones(now) => {
                self.is_looking.set(false);
                if *self.microphones.borrow() != now {
                    *self.microphones.borrow_mut() = now;
                    self.refresh_tray();
                    self.refresh_windows();
                }
            }
            Mail::Apps(apps) => {
                if let Some(window) = self.settings_window() {
                    window.apps_found(apps);
                }
            }
            Mail::Report(text) => {
                if let Some(window) = &*self.report.borrow() {
                    window.set(&text);
                    window.set_about("Nothing you said is in here, and nothing is sent. Copy it and send it yourself.");
                    window.enable_copy(true);
                }
            }
        }
    }

    fn phase_changed(&self, phase: Phase) {
        let before = self.phase.replace(phase);
        self.overlay.set_phase(phase, &self.choices.label());
        self.refresh_tray();
        if self.choices.settings().plays_sounds {
            match (before, phase) {
                (Phase::Recording, Phase::Recording) => {}
                (_, Phase::Recording) => play(Sound::Start),
                (Phase::Recording, _) => play(Sound::End),
                _ => {}
            }
        }
        if phase == Phase::Idle && self.is_quitting.get() {
            self.end();
        }
    }

    /// Setup until it is finished, and then the settings. This is also the way back when the tray icon is hidden.
    pub fn open(self: &Rc<Self>) {
        if self.choices.settings().has_finished_setup { self.show_settings() } else { self.show_setup() }
    }

    fn show_setup(self: &Rc<Self>) {
        let open = self.setup.borrow().clone();
        match open {
            Some(setup) => setup.present(),
            None => {
                let setup = Setup::open(self.clone()).ok();
                *self.setup.borrow_mut() = setup;
            }
        }
    }

    pub fn show_settings(self: &Rc<Self>) {
        match self.settings_window() {
            Some(window) => window.present(),
            None => {
                let window = SettingsWindow::open(self.clone()).ok();
                *self.settings_window.borrow_mut() = window;
            }
        }
    }

    pub fn settings_window(&self) -> Option<Rc<SettingsWindow>> {
        self.settings_window.borrow().clone()
    }

    pub fn settings_closed(&self) {
        drop(self.settings_window.borrow_mut().take());
    }

    pub fn setup_closed(&self) {
        drop(self.setup.borrow_mut().take());
    }

    pub fn refresh_windows(&self) {
        if let Some(window) = self.settings_window() {
            window.refresh();
        }
        let setup = self.setup.borrow().clone();
        if let Some(setup) = setup {
            setup.refresh();
        }
    }

    fn warning(&self) -> Option<&'static str> {
        if !self.hook_works.get() {
            return Some("The Hold Key Isn't Working. Try Again");
        }
        self.microphones.borrow().is_blocked.then_some("Allow the Microphone…")
    }

    fn refresh_tray(&self) {
        self.tray.show(match self.phase.get() {
            Phase::Recording => Icon::Recording,
            _ if self.warning().is_some() => Icon::NeedsAttention,
            _ => Icon::Normal,
        });
    }

    fn open_menu(self: &Rc<Self>, place: POINT) {
        // Enter on the icon arrives twice, the second time while the menu is open.
        if self.is_menu_open.replace(true) {
            return;
        }
        let installed = self.choices.languages.installed_languages();
        let menu = Menu {
            warning: self.warning().map(String::from),
            language: self.choices.language().name,
            languages: installed.iter().map(|language| language.name.clone()).collect(),
            can_copy: self.controller.last_transcript().is_some(),
        };
        let chosen = menu.open(self.window, place);
        self.is_menu_open.set(false);
        match chosen {
            Some(Choice::Fix) if self.hook_works.get() => win::open_settings("ms-settings:privacy-microphone"),
            Some(Choice::Fix) => self.keys.renew(),
            Some(Choice::Language(index)) => {
                if let Some(language) = installed.get(index) {
                    self.select_language(language);
                }
            }
            Some(Choice::Copy) => {
                if let Some(text) = self.controller.last_transcript() {
                    self.clipboard.copy(&text, true);
                }
            }
            Some(Choice::Settings) => self.show_settings(),
            Some(Choice::Quit) => self.quit(),
            None => {}
        }
    }

    pub fn select_language(&self, language: &Language) {
        self.choices.select(language);
        self.language_changed(None);
    }

    /// Loads the model of the language in use, and says what happened if the user did not ask for the change.
    pub fn language_changed(&self, notice: Option<Notice>) {
        if let Some(notice) = notice {
            self.diary.lock().unwrap().notice(&notice);
            self.overlay.show_message(&notice.text());
        }
        self.controller.prepare(self.choices.model());
        self.refresh_windows();
    }

    pub fn hold_key_name(&self) -> String {
        hold_key_name(self.choices.settings().hold_key)
    }

    pub fn set_hold_key(&self, key: HoldKey) {
        self.choices.change(|settings| settings.hold_key = key);
        self.keys.set_hold_key(keycodes::code(key));
        self.refresh_windows();
    }

    pub fn hook_works(&self) -> bool {
        self.hook_works.get()
    }

    pub fn microphones(&self) -> Microphones {
        self.microphones.borrow().clone()
    }

    /// In the background, because asking the sound system can take a moment.
    pub fn refresh_microphones(&self) {
        if !self.is_looking.replace(true) {
            let mailbox = self.mailbox.clone();
            thread::spawn(move || mailbox.post(Mail::Microphones(Microphones::now())));
        }
    }

    pub fn find_apps(&self) {
        let mailbox = self.mailbox.clone();
        thread::spawn(move || mailbox.post(Mail::Apps(candidates::find())));
    }

    pub fn has_shortcut(&self) -> bool {
        self.has_shortcut.get()
    }

    pub fn pause_shortcut(&self) {
        if self.has_shortcut.replace(false) {
            // SAFETY: registered for our own window.
            let _ = unsafe { UnregisterHotKey(Some(self.window), SWITCH) };
        }
    }

    /// Registers the shortcut from the settings.
    pub fn resume_shortcut(&self) {
        self.pause_shortcut();
        let shortcut = self.choices.settings().language_shortcut.as_deref().and_then(Shortcut::parse);
        self.has_shortcut.set(shortcut.is_some_and(|shortcut| self.register(&shortcut)));
    }

    fn register(&self, shortcut: &Shortcut) -> bool {
        let Some(code) = keycodes::shortcut_code(&shortcut.key) else { return false };
        let held = [
            (shortcut.control, MOD_CONTROL),
            (shortcut.alt, MOD_ALT),
            (shortcut.shift, MOD_SHIFT),
            (shortcut.logo, MOD_WIN),
        ];
        let modifiers = held.into_iter().filter(|(held, _)| *held).fold(MOD_NOREPEAT, |all, (_, one)| all | one);
        // SAFETY: registers numbers for our own window.
        unsafe { RegisterHotKey(Some(self.window), SWITCH, HOT_KEY_MODIFIERS(modifiers.0), code.into()) }.is_ok()
    }

    /// Returns false if another app has it. Then the old one stays.
    pub fn set_shortcut(&self, shortcut: Option<Shortcut>) -> bool {
        self.pause_shortcut();
        if shortcut.as_ref().is_some_and(|shortcut| !self.register(shortcut)) {
            return false;
        }
        self.has_shortcut.set(shortcut.is_some());
        self.choices.change(|settings| settings.language_shortcut = shortcut.map(|shortcut| shortcut.to_string()));
        true
    }

    pub fn show_text(&self, title: &str, about: &str, text: &str) {
        let clipboard = self.clipboard.clone();
        let _ = Reading::open(title, about, text, move |text| clipboard.copy(text, false));
    }

    pub fn show_report(&self) {
        let clipboard = self.clipboard.clone();
        let window = Reading::open("Report", "Measuring the speed. This takes a few seconds.", "", move |text| {
            clipboard.copy(text, false);
        });
        if let Ok(window) = window {
            window.enable_copy(false);
            *self.report.borrow_mut() = Some(window);
            let (live, mailbox) = (self.live(), self.mailbox.clone());
            thread::spawn(move || mailbox.post(Mail::Report(report::write(Some(&live)))));
        }
    }

    /// What only the running app knows, for the report.
    fn live(&self) -> String {
        let settings = self.choices.settings();
        let mut text = String::new();
        let installed = self.choices.languages.installed_languages().len();
        let key = self.hold_key_name();
        let _ = writeln!(text, "Hold key: {key}, hook working: {}", self.hook_works.get());
        let _ = writeln!(text, "Layouts use right Alt: {}", hook::has_alt_gr());
        let _ = writeln!(text, "Language: {}, {installed} installed", self.choices.language().code);
        let _ = writeln!(
            text,
            "Language shortcut: {}, registered: {}",
            settings.language_shortcut.as_deref().unwrap_or("off"),
            self.has_shortcut.get()
        );
        let chosen = match settings.microphone {
            Microphone::BuiltIn => "built-in",
            Microphone::System => "follow the system",
            Microphone::Device(_) => "one by name",
        };
        let _ =
            writeln!(text, "Microphone: {chosen}, last used: {}", self.recorder.last_used().unwrap_or("none".into()));
        let _ = writeln!(
            text,
            "Start at login: {:?}, sounds: {}, words: {}, apps with a method: {}",
            crate::login::state(),
            settings.plays_sounds,
            settings.words.len(),
            settings.app_methods.len()
        );
        let _ = writeln!(text, "\nLAST DICTATIONS");
        text.push_str(&self.diary.lock().unwrap().write());
        text
    }

    /// Lets a dictation that is being inserted come to its end, so that the clipboard gets its old contents back.
    fn quit(&self) {
        self.keys.interrupt();
        self.is_quitting.set(true);
        if self.controller.phase() == Phase::Idle {
            return self.end();
        }
        // SAFETY: a timer of our own window.
        unsafe { SetTimer(Some(self.window), QUIT_TIMER, 4000, None) };
    }

    fn end(&self) {
        self.recorder.cancel();
        // SAFETY: ends the message loop of this thread.
        unsafe { PostQuitMessage(0) };
    }
}

/// For the report: the app and what happened, never the text.
fn insertion_line(details: &Details, result: InsertionResult) -> String {
    let method = if details.method == InsertionMethod::Type { "type" } else { "paste" };
    let app = if details.app.is_empty() { "unknown" } else { apps::short(&details.app) };
    let mut line = format!("  into {app}, {method}: {}", result_name(result));
    if let Some(receipt) = &details.receipt {
        let _ = write!(line, ", {receipt:?}");
    }
    if let Some(problem) = &details.problem {
        let _ = write!(line, ", {problem}");
    }
    line
}

fn play(sound: Sound) {
    static START: LazyLock<Vec<u8>> = LazyLock::new(|| Sound::Start.wav());
    static END: LazyLock<Vec<u8>> = LazyLock::new(|| Sound::End.wav());
    let wav = if sound == Sound::Start { &*START } else { &*END };
    // SAFETY: the sound stays in memory while Windows plays it.
    let _ = unsafe { PlaySoundW(PCWSTR(wav.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
}
