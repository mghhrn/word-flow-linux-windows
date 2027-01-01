//! The language store together with the real installer, and a downloader that only pretends.

use flate2::{Compression, write::GzEncoder};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use wordflow_core::catalogue::{Catalogue, Language, Pack};
use wordflow_core::languages::{Cancellation, InstallError, Interruption, LanguageStore, PackDownloader, PackState};
use wordflow_core::settings::Settings;
use wordflow_packs::PackFolder;

#[derive(Clone)]
enum Behaviour {
    Data(Vec<u8>),
    Fail(InstallError),
    Hang,
}

/// Serves prepared bytes, an error, or waits until cancelled.
#[derive(Clone)]
struct FakeDownloader {
    behaviour: Arc<Mutex<Behaviour>>,
    started: Arc<AtomicUsize>,
    folder: PathBuf,
}

impl PackDownloader for FakeDownloader {
    fn download(&self, _: &str, progress: &dyn Fn(f64), cancel: &Cancellation) -> Result<PathBuf, Interruption> {
        let number = self.started.fetch_add(1, Ordering::SeqCst);
        progress(0.5);
        let behaviour = self.behaviour.lock().unwrap().clone();
        match behaviour {
            Behaviour::Fail(error) => Err(error.into()),
            Behaviour::Hang => loop {
                cancel.check()?;
                thread::sleep(Duration::from_millis(5));
            },
            Behaviour::Data(data) => {
                let file = self.folder.join(format!("download-{number}"));
                fs::write(&file, data).unwrap();
                Ok(file)
            }
        }
    }
}

/// A folder of its own for each test, removed at the end.
struct Test {
    folder: PathBuf,
}

impl Drop for Test {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

fn language(code: &str, name: &str) -> Language {
    Language { code: code.into(), name: name.into(), native_name: name.into() }
}

impl Test {
    fn new() -> Test {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let name = format!("wordflow-test-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::SeqCst));
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).unwrap();
        Test { folder }
    }

    fn models(&self) -> PathBuf {
        self.folder.join("models")
    }

    fn downloader(&self, behaviour: Behaviour) -> FakeDownloader {
        let behaviour = Arc::new(Mutex::new(behaviour));
        FakeDownloader { behaviour, started: Arc::default(), folder: self.folder.clone() }
    }

    fn store(&self, downloader: &FakeDownloader, sha256: &str, size: u64) -> (LanguageStore, Pack) {
        let english = vec![language("en", "English")];
        let bundled = Pack { id: "en-ru-uk".into(), size: 1, sha256: String::new(), languages: english };
        let languages = vec![language("fr", "French"), language("de", "German")];
        let pack = Pack { id: "fr-de".into(), size, sha256: sha256.into(), languages };
        let catalogue = Catalogue { revision: "test".into(), packs: vec![bundled, pack.clone()] };
        (self.store_of(catalogue, downloader, BTreeSet::new()), pack)
    }

    fn store_of(&self, catalogue: Catalogue, downloader: &FakeDownloader, added: BTreeSet<String>) -> LanguageStore {
        let storage = Box::new(PackFolder::new(self.models()));
        LanguageStore::new(catalogue, "/none".into(), added, storage, Box::new(downloader.clone()), Box::new(|| {}))
    }

    /// Everything under the models folder, except the empty work folder.
    fn files(&self) -> Vec<String> {
        let names = |folder: PathBuf| -> Vec<String> {
            fs::read_dir(folder).into_iter().flatten().map(|e| e.unwrap().file_name().into_string().unwrap()).collect()
        };
        let mut files = names(self.models());
        files.retain(|name| name != ".partial");
        files.extend(names(self.models().join(".partial")));
        files
    }
}

fn content() -> Vec<u8> {
    (0..3_000_000u32).map(|i| (i.wrapping_mul(31) >> 3) as u8).collect()
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

fn hash(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn codes(store: &LanguageStore) -> Vec<String> {
    store.installed_languages().into_iter().map(|l| l.code).collect()
}

fn fetch(store: &LanguageStore, pack: &Pack) -> PackState {
    store.download(pack);
    store.finish_download(pack);
    store.pack_state(pack)
}

#[test]
fn installs_and_removes() {
    let test = Test::new();
    let gzipped = gzip(&content());
    let (store, pack) = test.store(&test.downloader(Behaviour::Data(gzipped.clone())), &hash(&gzipped), 1000);
    assert_eq!(codes(&store), ["en"]);
    store.download(&pack);
    assert!(!matches!(store.pack_state(&pack), PackState::Available));
    store.finish_download(&pack);
    assert_eq!(store.pack_state(&pack), PackState::Installed);
    assert_eq!(codes(&store), ["en", "fr", "de"]);
    assert!(fs::read(store.model(&pack).file).unwrap() == content());
    assert_eq!(test.files(), ["fr-de.tzf"]);

    // A new launch finds it again.
    let (relaunched, _) = test.store(&test.downloader(Behaviour::Hang), "", 1000);
    assert_eq!(relaunched.pack_state(&pack), PackState::Installed);

    store.remove(&pack);
    assert_eq!(store.pack_state(&pack), PackState::Available);
    assert!(test.files().is_empty());
}

#[test]
fn wrong_hash_installs_nothing_and_can_be_retried() {
    let test = Test::new();
    let gzipped = gzip(&content());
    let downloader = test.downloader(Behaviour::Data([gzipped.as_slice(), &[0]].concat()));
    let (store, pack) = test.store(&downloader, &hash(&gzipped), 1000);
    assert_eq!(fetch(&store, &pack), PackState::Failed(InstallError::BadHash));
    assert!(test.files().is_empty());

    *downloader.behaviour.lock().unwrap() = Behaviour::Data(gzipped);
    assert_eq!(fetch(&store, &pack), PackState::Installed);
}

#[test]
fn cut_short_archive_installs_nothing() {
    let test = Test::new();
    let cut = gzip(&content())[..2000].to_vec();
    let (store, pack) = test.store(&test.downloader(Behaviour::Data(cut.clone())), &hash(&cut), 1000);
    assert_eq!(fetch(&store, &pack), PackState::Failed(InstallError::Damaged));
    assert!(test.files().is_empty());
}

#[test]
fn cancel_leaves_nothing_behind() {
    let test = Test::new();
    let downloader = test.downloader(Behaviour::Hang);
    let (store, pack) = test.store(&downloader, "", 1000);
    store.download(&pack);
    while downloader.started.load(Ordering::SeqCst) == 0 {
        thread::yield_now();
    }
    store.cancel_download(&pack);
    store.finish_download(&pack);
    assert_eq!(store.pack_state(&pack), PackState::Available);
    assert!(test.files().is_empty());
}

#[test]
fn leftovers_of_a_crash_are_cleared() {
    let test = Test::new();
    fs::create_dir_all(test.models().join(".partial")).unwrap();
    fs::write(test.models().join(".partial/half.tzf"), content()).unwrap();
    let (store, pack) = test.store(&test.downloader(Behaviour::Hang), "", 1000);
    assert_eq!(store.pack_state(&pack), PackState::Available);
    assert!(test.files().is_empty());
}

#[test]
fn no_network_is_reported() {
    let test = Test::new();
    let (store, pack) = test.store(&test.downloader(Behaviour::Fail(InstallError::Offline)), "", 1000);
    assert_eq!(fetch(&store, &pack), PackState::Failed(InstallError::Offline));
}

#[test]
fn full_disk_stops_before_downloading() {
    let test = Test::new();
    let downloader = test.downloader(Behaviour::Hang);
    let (store, pack) = test.store(&downloader, "", 1 << 50);
    assert_eq!(fetch(&store, &pack), PackState::Failed(InstallError::NoSpace));
    assert_eq!(downloader.started.load(Ordering::SeqCst), 0);
}

#[test]
fn bundled_pack_cannot_be_removed() {
    let test = Test::new();
    let (store, _) = test.store(&test.downloader(Behaviour::Hang), "", 1000);
    let bundled = store.catalogue().packs[0].clone();
    store.remove(&bundled);
    store.mark_damaged(&bundled);
    assert_eq!(store.pack_state(&bundled), PackState::Installed);
}

#[test]
fn persian_is_installed_until_the_user_removes_it() {
    let test = Test::new();
    let downloader = test.downloader(Behaviour::Hang);
    let store = |added| test.store_of(Catalogue::shared().clone(), &downloader, added);
    let fresh = store(Settings::default().added_languages);
    assert_eq!(codes(&fresh), ["en", "fa"]);
    let pack = fresh.catalogue().pack_containing("fa").unwrap();
    assert_eq!(fresh.model(pack).file, PathBuf::from("/none/fa.tzf"));

    let persian = fresh.catalogue().language("fa").unwrap();
    fresh.remove_added(persian);
    assert_eq!(codes(&fresh), ["en"]);
    assert_eq!(fresh.state(persian), PackState::Available);
    // Also after a restart, until it is added again. Nothing is downloaded for that.
    let relaunched = store(fresh.added());
    assert_eq!(codes(&relaunched), ["en"]);
    relaunched.add(persian);
    assert_eq!(codes(&relaunched), ["en", "fa"]);
    assert_eq!(downloader.started.load(Ordering::SeqCst), 0);
}

#[test]
fn bundled_languages_are_added_and_removed_at_once() {
    let test = Test::new();
    let store = |added| test.store_of(Catalogue::shared().clone(), &test.downloader(Behaviour::Hang), added);
    let fresh = store(BTreeSet::new());
    assert_eq!(codes(&fresh), ["en"]);
    let optional: Vec<_> =
        fresh.catalogue().languages().filter(|l| fresh.is_optional(l)).map(|l| l.code.as_str()).collect();
    assert_eq!(optional, ["ru", "uk", "fa"]);
    let russian = fresh.catalogue().language("ru").unwrap();
    assert_eq!(fresh.state(russian), PackState::Available);

    fresh.add(russian);
    assert_eq!(codes(&fresh), ["en", "ru"]);
    assert_eq!(codes(&store(fresh.added())), ["en", "ru"]);

    fresh.remove_added(russian);
    assert_eq!(codes(&fresh), ["en"]);
}

#[test]
fn only_optional_languages_can_be_added() {
    let test = Test::new();
    let (store, pack) = test.store(&test.downloader(Behaviour::Hang), "", 1000);
    store.add(&pack.languages[0]);
    store.add(store.catalogue().language("en").unwrap());
    assert!(store.added().is_empty());
    assert_eq!(codes(&store), ["en"]);
}

#[test]
fn damaged_pack_is_offered_again() {
    let test = Test::new();
    let gzipped = gzip(&content());
    let (store, pack) = test.store(&test.downloader(Behaviour::Data(gzipped.clone())), &hash(&gzipped), 1000);
    fetch(&store, &pack);
    store.mark_damaged(&pack);
    assert_eq!(store.pack_state(&pack), PackState::Failed(InstallError::Damaged));
    assert!(test.files().is_empty());
}
