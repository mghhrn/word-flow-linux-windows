//! The test app: holding the key inserts a test sentence, directly and by paste in turn, and every outcome is noted.
//! Everything around it is what the finished app will use.

use crate::inserter::{Details, LinuxInserter};
use crate::keys::{Keys, News};
use crate::microphone::PipeWireRecorder;
use crate::shell::Shell;
use crate::{DATA, report};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use wordflow_core::audio::{AudioRecording, Microphone, Resampler};
use wordflow_core::catalogue::{Catalogue, FALLBACK_LANGUAGE};
use wordflow_core::dictation::{DictationController, DictationPlan, Notice, Phase, Surroundings, Timing};
use wordflow_core::hold_key::Action;
use wordflow_core::insertion::{InsertionMethod, InsertionResult, TextInserter};
use wordflow_core::speech::{Draft, EngineError, SpeechEngine, SpeechModel};
use wordflow_engine::{TinyAsrEngine, default_threads};
use wordflow_keywatch::keys as codes;

/// One insertion. Holds no text.
#[derive(Clone, Debug)]
pub struct Attempt {
    pub number: usize,
    pub details: Details,
    pub result: InsertionResult,
    pub took: Duration,
    /// What the person at the computer saw.
    pub seen: Option<bool>,
}

#[derive(Clone, Debug)]
pub struct Speed {
    pub threads: usize,
    pub load: Duration,
    pub median: Duration,
    pub worst: Duration,
}

/// Everything noted so far. In memory only.
#[derive(Default)]
pub struct Log {
    pub is_service_connected: bool,
    pub holds: Vec<(u16, Duration)>,
    pub cancelled: usize,
    pub shortcuts: usize,
    pub missed_releases: usize,
    /// Keys pressed for "Press a Key", `None` if the key was refused.
    pub keys: Vec<Option<u16>>,
    pub attempts: Vec<Attempt>,
    /// App, whether it is a password field for sure, and when dictation was refused.
    pub refused: Vec<String>,
    pub timings: Vec<Timing>,
    /// The loudest level of each recording, 0 to 1.
    pub loudest: Vec<f32>,
    pub notices: Vec<&'static str>,
    pub speed: Vec<Speed>,
    pub is_measuring: bool,
    pub problems: Vec<String>,
}

/// What is inserted: the test sentence, or what was said in a built-in language.
#[derive(Clone, Default)]
pub struct Writing(Arc<Mutex<(Option<&'static str>, BTreeSet<&'static str>)>>);

impl Writing {
    pub fn choose(&self, language: Option<&'static str>) {
        let mut writing = self.0.lock().unwrap();
        writing.0 = language;
        writing.1.extend(language);
    }

    fn is_speech(&self) -> bool {
        self.0.lock().unwrap().0.is_some()
    }

    fn language(&self) -> &'static str {
        self.0.lock().unwrap().0.unwrap_or(FALLBACK_LANGUAGE)
    }

    /// For the capsule: names the language once two have been used.
    fn label(&self) -> String {
        let writing = self.0.lock().unwrap();
        writing.0.filter(|_| writing.1.len() > 1).map(str::to_uppercase).unwrap_or_default()
    }
}

pub struct Probe {
    pub shell: Shell,
    pub recorder: Arc<PipeWireRecorder>,
    pub log: Arc<Mutex<Log>>,
    pub writing: Writing,
    pub hold_key: Arc<AtomicU16>,
    keys: OnceLock<Keys>,
    changed: Arc<dyn Fn() + Send + Sync>,
}

impl Probe {
    /// `changed` is called from any thread whenever there is something new to show.
    pub fn start(shell: Shell, changed: impl Fn() + Send + Sync + 'static) -> Arc<Probe> {
        let changed: Arc<dyn Fn() + Send + Sync> = Arc::new(changed);
        let probe = Arc::new(Probe {
            shell: shell.clone(),
            recorder: Arc::new(PipeWireRecorder::new()),
            log: Arc::default(),
            writing: Writing::default(),
            hold_key: Arc::new(AtomicU16::new(codes::RIGHT_CTRL)),
            keys: OnceLock::new(),
            changed: changed.clone(),
        });

        // Opening the microphone takes time, and a release must never wait behind it.
        let (actions, waiting) = mpsc::channel::<Action>();
        let (log, hold_key) = (probe.log.clone(), probe.hold_key.clone());
        let keys = Keys::watch(codes::RIGHT_CTRL, move |news| {
            let mut log = log.lock().unwrap();
            match news {
                News::Connected(is_connected) => log.is_service_connected = is_connected,
                News::Action(action) => {
                    log.cancelled += usize::from(action == Action::Cancel);
                    let _ = actions.send(action);
                }
                News::Released(after) => log.holds.push((hold_key.load(Ordering::SeqCst), after)),
                News::Shortcut => log.shortcuts += 1,
                News::MissedRelease => log.missed_releases += 1,
                News::Recorded(key) => log.keys.push(key),
            }
            drop(log);
            changed();
        });
        let _ = probe.keys.set(keys.clone());

        let engine = ProbeEngine {
            real: TinyAsrEngine::new(Path::new(DATA).join("models/silero_vad.onnx"), default_threads()),
            writing: probe.writing.clone(),
            model: english(),
        };
        let inserter = ProbeInserter {
            inserter: LinuxInserter::new(shell.clone(), keys),
            turns: HashMap::new(),
            writing: probe.writing.clone(),
            log: probe.log.clone(),
            changed: probe.changed.clone(),
        };
        let desk = Arc::new(Desk { probe: probe.clone(), levels: Mutex::default() });
        let recorder: Arc<dyn AudioRecording> = probe.recorder.clone();
        let controller = DictationController::new(recorder, Box::new(engine), Box::new(inserter), desk);
        let hold_key = probe.hold_key.clone();
        thread::Builder::new()
            .name("dictation".into())
            .spawn(move || {
                for action in waiting {
                    if action == Action::Start {
                        shell.set_recording(true, own_modifiers(hold_key.load(Ordering::SeqCst)));
                    } else {
                        shell.set_recording(false, "");
                    }
                    controller.handle(action);
                }
            })
            .expect("a thread for dictation");
        probe
    }

    pub fn set_hold_key(&self, code: u16) {
        self.hold_key.store(code, Ordering::SeqCst);
        if let Some(keys) = self.keys.get() {
            keys.set_hold_key(code);
        }
    }

    pub fn record_key(&self) {
        if let Some(keys) = self.keys.get() {
            keys.record();
        }
    }

    /// Sleep, lock, or the extension going away.
    pub fn interrupt(&self) {
        if let Some(keys) = self.keys.get() {
            keys.interrupt();
        }
    }

    /// Measures the engine on the public test recording that is installed with the app.
    pub fn measure(self: &Arc<Self>) {
        let mut log = self.log.lock().unwrap();
        if std::mem::replace(&mut log.is_measuring, true) {
            return;
        }
        log.speed.clear();
        drop(log);
        let probe = self.clone();
        thread::spawn(move || {
            for threads in [1, 2, 4, 6] {
                match measure(threads) {
                    Ok(speed) => probe.log.lock().unwrap().speed.push(speed),
                    Err(problem) => probe.log.lock().unwrap().problems.push(problem),
                }
                (probe.changed)();
            }
            probe.log.lock().unwrap().is_measuring = false;
            (probe.changed)();
        });
    }

    pub fn report(&self) -> String {
        report::write(Some(self), &self.shell)
    }
}

/// The modifiers that the system sees while this key is held.
fn own_modifiers(hold_key: u16) -> &'static str {
    match hold_key {
        codes::RIGHT_CTRL => "<Control>",
        codes::RIGHT_ALT => "<Alt>",
        codes::RIGHT_SHIFT => "<Shift>",
        codes::RIGHT_META => "<Super>",
        codes::F23 => "<Shift><Super>",
        _ => "",
    }
}

fn english() -> SpeechModel {
    bundled_model(FALLBACK_LANGUAGE)
}

/// The model of a language that is installed with the app.
fn bundled_model(language: &str) -> SpeechModel {
    let pack = Catalogue::shared().pack_containing(language).expect("a known language");
    SpeechModel {
        id: pack.id.clone(),
        file: Path::new(DATA).join("models").join(pack.file_name()),
        codes: pack.languages.iter().map(|language| language.code.clone()).collect(),
    }
}

/// 11 s of speech, three times as 16 kHz mono. Returns the time per recognition.
fn measure(threads: usize) -> Result<Speed, String> {
    let samples = test_recording(&Path::new(DATA).join("test/jfk.wav")).ok_or("The test recording is missing")?;
    let mut engine = TinyAsrEngine::new(Path::new(DATA).join("models/silero_vad.onnx"), threads);
    let start = Instant::now();
    engine.load(&english()).map_err(|error| error.to_string())?;
    let load = start.elapsed();
    let mut times = Vec::new();
    for _ in 0..7 {
        // A pause between runs, as between real dictations: the cores slow down when idle.
        thread::sleep(Duration::from_millis(150));
        let start = Instant::now();
        engine.transcribe(&samples, "en", &[], &Draft::default()).map_err(|error| error.to_string())?;
        times.push(start.elapsed());
    }
    times.sort();
    Ok(Speed { threads, load, median: times[times.len() / 2], worst: times[times.len() - 1] })
}

/// Reads the one WAV file that is installed: 16 bit, mono.
fn test_recording(file: &PathBuf) -> Option<Vec<f32>> {
    let bytes = std::fs::read(file).ok()?;
    let rate = u32::from_le_bytes(bytes.get(24..28)?.try_into().ok()?);
    let start = bytes.windows(4).position(|four| four == b"data")? + 8;
    let value = |two: &[u8]| f32::from(i16::from_le_bytes([two[0], two[1]])) / 32_768.0;
    let samples: Vec<f32> = bytes[start..].chunks_exact(2).map(value).collect();
    let mut output = Vec::new();
    let mut resampler = Resampler::new(rate);
    resampler.push(&samples, &mut output);
    resampler.finish(&mut output);
    Some(output)
}

/// Gives the test sentence something to replace, or really writes what was said.
struct ProbeEngine {
    real: TinyAsrEngine,
    writing: Writing,
    model: SpeechModel,
}

impl SpeechEngine for ProbeEngine {
    fn load(&mut self, model: &SpeechModel) -> Result<(), EngineError> {
        self.model = model.clone();
        if self.writing.is_speech() { self.real.load(model) } else { Ok(()) }
    }

    fn work_ahead(
        &mut self,
        samples: &[f32],
        language: &str,
        words: &[String],
        draft: &Draft,
    ) -> Result<bool, EngineError> {
        if !self.writing.is_speech() {
            return Ok(false);
        }
        self.real.work_ahead(samples, language, words, draft)
    }

    fn transcribe(
        &mut self,
        samples: &[f32],
        language: &str,
        words: &[String],
        draft: &Draft,
    ) -> Result<String, EngineError> {
        if !self.writing.is_speech() {
            return Ok("Test".into());
        }
        // The choice may have changed since the key went down.
        self.real.load(&self.model)?;
        self.real.transcribe(samples, language, words, draft)
    }
}

/// Takes turns: direct insertion, then paste, for each app on its own.
struct ProbeInserter {
    inserter: LinuxInserter,
    turns: HashMap<String, usize>,
    writing: Writing,
    log: Arc<Mutex<Log>>,
    changed: Arc<dyn Fn() + Send + Sync>,
}

impl TextInserter for ProbeInserter {
    fn insert(&mut self, text: &str, language: &str, method: InsertionMethod) -> InsertionResult {
        let number = self.log.lock().unwrap().attempts.len() + 1;
        let begin = Instant::now();
        let result = if self.writing.is_speech() {
            self.inserter.insert(text, language, method)
        } else {
            let (app, paste) = self.inserter.app_in_front();
            let turn = self.turns.entry(app).or_default();
            *turn += 1;
            let (name, method) = match *turn % 2 {
                1 => ("direct", InsertionMethod::Direct),
                _ => ("paste", paste),
            };
            // Persian too, because it is on no English keyboard layout.
            self.inserter.insert(&format!("Test {number} {name}: hello, سلام دنیا."), language, method)
        };
        let took = begin.elapsed();
        let details = self.inserter.last.clone();
        self.log.lock().unwrap().attempts.push(Attempt { number, details, result, took, seen: None });
        (self.changed)();
        result
    }
}

/// Answers the questions of the dictation controller.
struct Desk {
    probe: Arc<Probe>,
    /// Ends the thread that shows the voice level.
    levels: Mutex<Option<Sender<()>>>,
}

impl Surroundings for Desk {
    fn plan(&self) -> Option<Result<DictationPlan, Notice>> {
        // Without the extension nothing could be inserted, so nothing is recorded.
        self.probe.shell.announced_focus().ok()?;
        let language = self.probe.writing.language();
        Some(Ok(DictationPlan {
            microphone: Microphone::BuiltIn,
            language: language.into(),
            model: bundled_model(language),
            words: Vec::new(),
        }))
    }

    fn is_secure(&self) -> bool {
        let focus = self.probe.shell.focus().unwrap_or_default();
        if focus.is_secure {
            self.probe.log.lock().unwrap().refused.push(focus.app);
        }
        focus.is_secure
    }

    fn method(&self) -> InsertionMethod {
        InsertionMethod::Automatic
    }

    fn model_failed(&self, _: &SpeechModel) {
        self.probe.log.lock().unwrap().problems.push("The speech model could not be loaded".into());
        self.notice(Notice::AppDamaged);
    }

    fn notice(&self, notice: Notice) {
        self.probe.shell.show_message(&notice.text());
        self.probe.log.lock().unwrap().notices.push(match notice {
            Notice::Secure => "secure field",
            Notice::NoMicrophone => "no microphone",
            Notice::MicrophoneFailed => "microphone did not start",
            Notice::NothingHeard => "nothing heard",
            Notice::Failed => "recognition failed",
            Notice::NotInserted => "not inserted",
            _ => "damaged",
        });
        (self.probe.changed)();
    }

    fn phase_changed(&self, phase: Phase) {
        self.probe.shell.show_phase(phase, &self.probe.writing.label());
        let mut levels = self.levels.lock().unwrap();
        *levels = None;
        if phase == Phase::Recording {
            let (running, stopped) = mpsc::channel::<()>();
            *levels = Some(running);
            let probe = self.probe.clone();
            thread::spawn(move || {
                let mut loudest = 0.0_f32;
                while stopped.recv_timeout(Duration::from_millis(40)) == Err(mpsc::RecvTimeoutError::Timeout) {
                    let level = probe.recorder.level();
                    loudest = loudest.max(level);
                    probe.shell.set_level(level);
                }
                probe.log.lock().unwrap().loudest.push(loudest);
            });
        }
    }

    fn timing(&self, timing: Timing) {
        eprintln!("{timing:?}"); // goes to the user's journal: durations only
        self.probe.log.lock().unwrap().timings.push(timing);
        (self.probe.changed)();
    }
}
