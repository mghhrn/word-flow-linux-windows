//! Which languages are on this computer, and the downloads in progress.

use crate::catalogue::{Catalogue, FALLBACK_LANGUAGE, Language, Pack};
use crate::speech::SpeechModel;
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallError {
    Offline,
    NoSpace,
    BadHash,
    Server,
    Damaged,
}

impl InstallError {
    /// Says what to do next.
    pub fn message(self) -> &'static str {
        match self {
            InstallError::Offline => "No internet connection. Connect and try again.",
            InstallError::NoSpace => "Not enough disk space. Free some up and try again.",
            InstallError::BadHash => "The download was damaged. Try again.",
            InstallError::Server => "The download didn't finish. Try again.",
            InstallError::Damaged => "This language is damaged. Download it again.",
        }
    }
}

/// Why a pack did not arrive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interruption {
    Cancelled,
    Failed(InstallError),
}

impl From<InstallError> for Interruption {
    fn from(error: InstallError) -> Self {
        Interruption::Failed(error)
    }
}

/// Watched by a download, which stops soon after it is set.
#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);

impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn check(&self) -> Result<(), Interruption> {
        if self.0.load(Ordering::Relaxed) { Err(Interruption::Cancelled) } else { Ok(()) }
    }
}

/// Downloads to a temporary file, which the storage consumes.
pub trait PackDownloader: Send + Sync {
    /// `progress` is told how much is done, from 0 to 1.
    fn download(&self, url: &str, progress: &dyn Fn(f64), cancellation: &Cancellation)
    -> Result<PathBuf, Interruption>;
}

/// Where unpacked languages are kept.
pub trait PackStorage: Send + Sync {
    fn file(&self, pack: &Pack) -> PathBuf;
    fn is_installed(&self, pack: &Pack) -> bool;
    /// Clears whatever an interrupted download left behind.
    fn remove_leftovers(&self);
    fn check_space(&self, pack: &Pack) -> Result<(), InstallError>;
    /// Checks and unpacks a download. The finished file appears in one step or not at all.
    fn install(&self, download: PathBuf, pack: &Pack, cancellation: &Cancellation) -> Result<(), Interruption>;
    fn remove(&self, pack: &Pack);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PackState {
    Available,
    Downloading(f64),
    Installed,
    Failed(InstallError),
}

pub struct LanguageStore {
    shared: Arc<Shared>,
    /// The folder of models inside the app.
    bundled: PathBuf,
}

struct Shared {
    catalogue: Catalogue,
    downloader: Box<dyn PackDownloader>,
    storage: Box<dyn PackStorage>,
    state: Mutex<State>,
    changed: Box<dyn Fn() + Send + Sync>,
}

struct State {
    packs: HashMap<String, PackState>,
    added: BTreeSet<String>,
    downloads: HashMap<String, (Cancellation, Option<JoinHandle<()>>)>,
}

impl LanguageStore {
    /// `changed` is called from any thread whenever something in the list changes.
    pub fn new(
        catalogue: Catalogue,
        bundled: PathBuf,
        added: BTreeSet<String>,
        storage: Box<dyn PackStorage>,
        downloader: Box<dyn PackDownloader>,
        changed: Box<dyn Fn() + Send + Sync>,
    ) -> LanguageStore {
        storage.remove_leftovers();
        let packs = catalogue
            .packs
            .iter()
            .map(|pack| {
                let installed = pack.is_bundled() || storage.is_installed(pack);
                (pack.id.clone(), if installed { PackState::Installed } else { PackState::Available })
            })
            .collect();
        let state = Mutex::new(State { packs, added, downloads: HashMap::new() });
        LanguageStore { shared: Arc::new(Shared { catalogue, downloader, storage, state, changed }), bundled }
    }

    pub fn catalogue(&self) -> &Catalogue {
        &self.shared.catalogue
    }

    pub fn pack_state(&self, pack: &Pack) -> PackState {
        self.shared.pack_state(pack)
    }

    /// The optional languages (see `is_optional`) the user has added.
    pub fn added(&self) -> BTreeSet<String> {
        self.shared.state.lock().unwrap().added.clone()
    }

    /// Every language whose file is installed with the app, except English, which is always there. The user adds and
    /// removes these at once, without a download: the file stays.
    pub fn is_optional(&self, language: &Language) -> bool {
        language.code != FALLBACK_LANGUAGE
            && self.catalogue().pack_containing(&language.code).is_some_and(Pack::is_bundled)
    }

    pub fn state(&self, language: &Language) -> PackState {
        if self.is_optional(language) && !self.added().contains(&language.code) {
            return PackState::Available;
        }
        self.catalogue().pack_containing(&language.code).map_or(PackState::Available, |pack| self.pack_state(pack))
    }

    /// Instant, because the file is already here.
    pub fn add(&self, language: &Language) {
        if self.is_optional(language) {
            self.shared.state.lock().unwrap().added.insert(language.code.clone());
            (self.shared.changed)();
        }
    }

    pub fn remove_added(&self, language: &Language) {
        self.shared.state.lock().unwrap().added.remove(&language.code);
        (self.shared.changed)();
    }

    /// Sorted by name, the way they are listed everywhere.
    pub fn installed_languages(&self) -> Vec<Language> {
        let mut installed: Vec<Language> =
            self.catalogue().languages().filter(|l| self.state(l) == PackState::Installed).cloned().collect();
        installed.sort_by(|a, b| a.name.cmp(&b.name));
        installed
    }

    pub fn model(&self, pack: &Pack) -> SpeechModel {
        let file = if pack.is_bundled() { self.bundled.join(pack.file_name()) } else { self.shared.storage.file(pack) };
        SpeechModel { id: pack.id.clone(), file, codes: pack.languages.iter().map(|l| l.code.clone()).collect() }
    }

    pub fn download(&self, pack: &Pack) {
        let cancellation = Cancellation::default();
        {
            let mut state = self.shared.state.lock().unwrap();
            if matches!(state.packs[&pack.id], PackState::Installed | PackState::Downloading(_)) {
                return;
            }
            state.packs.insert(pack.id.clone(), PackState::Downloading(0.0));
            state.downloads.insert(pack.id.clone(), (cancellation.clone(), None));
        }
        (self.shared.changed)();
        let (shared, wanted) = (self.shared.clone(), pack.clone());
        let thread = thread::spawn(move || {
            let result = match shared.fetch(&wanted, &cancellation) {
                Ok(()) => PackState::Installed,
                Err(Interruption::Cancelled) => PackState::Available,
                Err(Interruption::Failed(error)) => PackState::Failed(error),
            };
            let mut state = shared.state.lock().unwrap();
            state.downloads.remove(&wanted.id);
            state.packs.insert(wanted.id.clone(), result);
            drop(state);
            (shared.changed)();
        });
        if let Some(download) = self.shared.state.lock().unwrap().downloads.get_mut(&pack.id) {
            download.1 = Some(thread);
        }
    }

    pub fn cancel_download(&self, pack: &Pack) {
        if let Some((cancellation, _)) = self.shared.state.lock().unwrap().downloads.get(&pack.id) {
            cancellation.cancel();
        }
    }

    /// Waits for a download to end.
    pub fn finish_download(&self, pack: &Pack) {
        let thread = self.shared.state.lock().unwrap().downloads.get_mut(&pack.id).and_then(|d| d.1.take());
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }

    pub fn remove(&self, pack: &Pack) {
        if pack.is_bundled() || self.shared.state.lock().unwrap().downloads.contains_key(&pack.id) {
            return;
        }
        self.shared.storage.remove(pack);
        let left = self.shared.storage.is_installed(pack);
        self.shared.set(pack, if left { PackState::Installed } else { PackState::Available });
    }

    /// The engine could not use this pack: take it away and offer it again.
    pub fn mark_damaged(&self, pack: &Pack) {
        if !pack.is_bundled() {
            self.shared.storage.remove(pack);
            self.shared.set(pack, PackState::Failed(InstallError::Damaged));
        }
    }
}

impl Shared {
    fn pack_state(&self, pack: &Pack) -> PackState {
        self.state.lock().unwrap().packs.get(&pack.id).copied().unwrap_or(PackState::Available)
    }

    fn set(&self, pack: &Pack, new: PackState) {
        self.state.lock().unwrap().packs.insert(pack.id.clone(), new);
        (self.changed)();
    }

    fn fetch(&self, pack: &Pack, cancellation: &Cancellation) -> Result<(), Interruption> {
        self.storage.check_space(pack)?;
        let progress = |fraction: f64| {
            if matches!(self.pack_state(pack), PackState::Downloading(shown) if fraction > shown) {
                self.set(pack, PackState::Downloading(fraction));
            }
        };
        let file = self.downloader.download(&self.catalogue.download_url(pack), &progress, cancellation)?;
        self.storage.install(file, pack, cancellation)
    }
}
