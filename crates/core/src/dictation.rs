//! Runs dictations from key press to inserted text. A new one can start while earlier ones are being processed; texts
//! are always inserted in the order they were spoken.

use crate::audio::{AudioRecording, Microphone, RecorderError};
use crate::hold_key::Action;
use crate::insertion::{InsertionMethod, InsertionResult, TextInserter};
use crate::speech::{Draft, EngineError, SpeechEngine, SpeechModel};
use crate::splitter::SAMPLE_RATE;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// What one dictation needs to know, fixed at the moment the key goes down.
#[derive(Clone, Debug)]
pub struct DictationPlan {
    pub microphone: Microphone,
    pub language: String,
    pub model: SpeechModel,
    pub words: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Recording,
    Processing,
}

/// A short message for the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    Secure,
    NoMicrophone,
    MicrophoneFailed,
    /// The system's privacy settings keep apps from using microphones.
    MicrophoneBlocked,
    NothingHeard,
    Failed,
    NotInserted,
    AppDamaged,
    LanguageDamaged(String),
    LanguageMissing(String),
    LanguageRemoved(String),
}

impl Notice {
    pub fn text(&self) -> String {
        match self {
            Notice::Secure => "Can't dictate in a secure field".into(),
            Notice::NoMicrophone => "No microphone found".into(),
            Notice::MicrophoneFailed => "The microphone didn't start. Try again".into(),
            Notice::MicrophoneBlocked => "Allow the microphone from the Word Flow menu".into(),
            Notice::NothingHeard => "Nothing heard".into(),
            Notice::Failed => "That didn't work. Try again".into(),
            Notice::NotInserted => "Not inserted. Copy it from the Word Flow menu".into(),
            Notice::AppDamaged => "Word Flow is damaged. Install it again".into(),
            Notice::LanguageDamaged(name) => format!("{name} is damaged. Switched to English"),
            Notice::LanguageMissing(name) => format!("{name} is missing. Switched to English"),
            Notice::LanguageRemoved(name) => format!("{name} was removed. Switched to English"),
        }
    }

    /// For the self-test report.
    pub fn kind(&self) -> &'static str {
        match self {
            Notice::Secure => "secure field",
            Notice::NoMicrophone => "no microphone",
            Notice::MicrophoneFailed => "microphone did not start",
            Notice::MicrophoneBlocked => "microphone not allowed",
            Notice::NothingHeard => "nothing heard",
            Notice::Failed => "recognition failed",
            Notice::NotInserted => "not inserted",
            Notice::AppDamaged | Notice::LanguageDamaged(_) => "damaged",
            Notice::LanguageMissing(_) => "language missing",
            Notice::LanguageRemoved(_) => "language removed",
        }
    }
}

/// How long things took, for the log and the self-test report. Never what was said.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Timing {
    /// Since the key press.
    MicrophoneOn(Duration),
    /// Since the key press.
    SoundArriving(Duration),
    /// Since the release. `ahead` steps were done while recording and `at_end` after it.
    TextReady { speech: Duration, after: Duration, ahead: usize, at_end: usize },
    /// Since the release.
    Inserted { after: Duration, result: InsertionResult },
}

/// What the controller asks of the rest of the app. Called from several threads.
pub trait Surroundings: Send + Sync {
    /// The plan for a new dictation, a message saying why there cannot be one, or `None` to stay silent.
    fn plan(&self) -> Option<Result<DictationPlan, Notice>>;
    fn is_secure(&self) -> bool;
    /// How to insert into the app in front right now.
    fn method(&self) -> InsertionMethod;
    fn model_failed(&self, model: &SpeechModel);
    fn notice(&self, notice: Notice);
    fn phase_changed(&self, _phase: Phase) {}
    fn timing(&self, _timing: Timing) {}
}

type EngineWork = Box<dyn FnOnce(&mut dyn SpeechEngine) + Send>;

/// Recognized text on its way to the app, or `None` when there is nothing to insert.
struct Delivery {
    text: Option<String>,
    language: String,
    released: Instant,
}

pub struct DictationController {
    shared: Arc<Shared>,
    engine: Sender<EngineWork>,
    deliveries: Sender<Delivery>,
    /// Actions are handled one at a time and in order.
    turn: Mutex<()>,
}

struct Shared {
    recorder: Arc<dyn AudioRecording>,
    surroundings: Arc<dyn Surroundings>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    current: Option<Current>,
    /// True once the microphone really hears something, so that nobody starts to speak too early.
    is_recording: bool,
    unfinished: usize,
    last_transcript: Option<String>,
    model_to_load: Option<SpeechModel>,
}

struct Current {
    plan: DictationPlan,
    /// Work done on the recording while it goes on, so that less is left at the end. Nothing of it is shown.
    draft: Arc<Draft>,
    ended: Arc<Ended>,
}

/// Wakes the threads of a recording when it ends.
#[derive(Default)]
struct Ended {
    flag: Mutex<bool>,
    changed: Condvar,
}

impl Ended {
    fn set(&self) {
        *self.flag.lock().unwrap() = true;
        self.changed.notify_all();
    }

    fn is_set(&self) -> bool {
        *self.flag.lock().unwrap()
    }

    /// Waits that long, or returns true as soon as the recording ends.
    fn wait(&self, time: Duration) -> bool {
        *self.changed.wait_timeout_while(self.flag.lock().unwrap(), time, |ended| !*ended).unwrap().0
    }
}

const LISTEN_EVERY: Duration = Duration::from_millis(10);
const WORK_AHEAD_EVERY: Duration = Duration::from_millis(400);

impl DictationController {
    pub fn new(
        recorder: Arc<dyn AudioRecording>,
        mut engine: Box<dyn SpeechEngine>,
        mut inserter: Box<dyn TextInserter>,
        surroundings: Arc<dyn Surroundings>,
    ) -> DictationController {
        let shared = Arc::new(Shared { recorder, surroundings, state: Mutex::default() });

        // All engine work runs on this thread, strictly one after another.
        let (engine_work, work) = mpsc::channel::<EngineWork>();
        thread::Builder::new()
            .name("engine".into())
            .spawn(move || work.into_iter().for_each(|work| work(engine.as_mut())))
            .expect("a thread for the engine");

        // Texts arrive here in the order spoken, because the engine works in that order.
        let (deliveries, arriving) = mpsc::channel::<Delivery>();
        let inserting = shared.clone();
        thread::Builder::new()
            .name("insertion".into())
            .spawn(move || {
                for delivery in arriving {
                    inserting.deliver(delivery, inserter.as_mut());
                    inserting.change(|state| state.unfinished -= 1);
                }
            })
            .expect("a thread for insertion");

        DictationController { shared, engine: engine_work, deliveries, turn: Mutex::new(()) }
    }

    pub fn phase(&self) -> Phase {
        self.shared.state.lock().unwrap().phase()
    }

    /// In memory only.
    pub fn last_transcript(&self) -> Option<String> {
        self.shared.state.lock().unwrap().last_transcript.clone()
    }

    pub fn level(&self) -> f32 {
        self.shared.recorder.level()
    }

    pub fn handle(&self, action: Action) {
        let _turn = self.turn.lock().unwrap();
        match action {
            Action::Start => self.start(),
            Action::Finish => self.finish(),
            Action::Cancel => self.cancel(),
        }
    }

    /// Loads a model ahead of time. Never disturbs a dictation that has already begun.
    pub fn prepare(&self, model: SpeechModel) {
        let mut state = self.shared.state.lock().unwrap();
        if state.current.is_some() {
            state.model_to_load = Some(model);
            return;
        }
        drop(state);
        self.load(model);
    }

    fn load(&self, model: SpeechModel) {
        let shared = self.shared.clone();
        self.enqueue(move |engine| {
            if attempt(|| engine.load(&model)).is_err() {
                shared.surroundings.model_failed(&model);
            }
        });
    }

    fn start(&self) {
        if self.shared.state.lock().unwrap().current.is_some() {
            return;
        }
        let surroundings = &self.shared.surroundings;
        let pressed = Instant::now();
        let plan = match surroundings.plan() {
            None => return,
            Some(Err(notice)) => return surroundings.notice(notice),
            Some(Ok(plan)) => plan,
        };
        if surroundings.is_secure() {
            return surroundings.notice(Notice::Secure);
        }
        let draft = Arc::new(Draft::default());
        let ended = Arc::new(Ended::default());
        let current = Current { plan: plan.clone(), draft: draft.clone(), ended: ended.clone() };
        self.shared.state.lock().unwrap().current = Some(current);

        match self.shared.recorder.start(&plan.microphone) {
            Ok(()) => {
                surroundings.timing(Timing::MicrophoneOn(pressed.elapsed()));
                self.listen(pressed, ended.clone());
                self.work_ahead(plan, draft, ended);
            }
            Err(error) => {
                self.end_recording();
                surroundings.notice(match error {
                    RecorderError::NoMicrophone => Notice::NoMicrophone,
                    RecorderError::CannotStart => Notice::MicrophoneFailed,
                });
            }
        }
    }

    /// In the background, because the key may be released before the microphone is ready.
    fn listen(&self, pressed: Instant, ended: Arc<Ended>) {
        let shared = self.shared.clone();
        thread::spawn(move || {
            while !shared.recorder.is_hearing() {
                if ended.wait(LISTEN_EVERY) {
                    return;
                }
            }
            let mut heard = false;
            shared.change(|state| {
                // Checked under the lock, so a release at this very moment wins.
                heard = !ended.is_set();
                state.is_recording |= heard;
            });
            if heard {
                shared.surroundings.timing(Timing::SoundArriving(pressed.elapsed()));
            }
        });
    }

    fn work_ahead(&self, plan: DictationPlan, draft: Arc<Draft>, ended: Arc<Ended>) {
        let recorder = self.shared.recorder.clone();
        let engine = self.engine.clone();
        thread::spawn(move || {
            while !ended.wait(WORK_AHEAD_EVERY) {
                let samples = recorder.so_far();
                let (plan, draft, ended) = (plan.clone(), draft.clone(), ended.clone());
                let (done, is_done) = mpsc::channel::<()>();
                // Errors will show again when the dictation is finished.
                let step = move |engine: &mut dyn SpeechEngine| {
                    let _done = done;
                    while !ended.is_set()
                        && attempt(|| {
                            engine.load(&plan.model)?;
                            engine.work_ahead(&samples, &plan.language, &plan.words, &draft)
                        }) == Ok(true)
                    {}
                };
                if engine.send(Box::new(step)).is_err() {
                    return;
                }
                let _ = is_done.recv(); // ends with an error when the step is over
            }
        });
    }

    fn cancel(&self) {
        if self.shared.state.lock().unwrap().current.is_none() {
            return;
        }
        self.shared.recorder.cancel();
        self.end_recording();
    }

    fn finish(&self) {
        let released = Instant::now();
        let mut recording = None;
        self.shared.change(|state| {
            let Some(current) = &state.current else { return };
            current.ended.set();
            recording = Some((current.plan.clone(), current.draft.clone()));
            state.unfinished += 1;
            state.is_recording = false;
        });
        let Some((plan, draft)) = recording else { return };
        let samples = self.shared.recorder.stop();

        let shared = self.shared.clone();
        let deliveries = self.deliveries.clone();
        self.enqueue(move |engine| {
            let ahead = draft.recognized();
            let mut text = None;
            if attempt(|| engine.load(&plan.model)).is_err() {
                shared.surroundings.model_failed(&plan.model);
            } else {
                match attempt(|| engine.transcribe(&samples, &plan.language, &plan.words, &draft)) {
                    Ok(result) => text = Some(result),
                    Err(_) => shared.surroundings.notice(Notice::Failed),
                }
            }
            if text.is_some() {
                shared.surroundings.timing(Timing::TextReady {
                    speech: Duration::from_secs_f64(samples.len() as f64 / SAMPLE_RATE as f64),
                    after: released.elapsed(),
                    ahead,
                    at_end: draft.recognized() - ahead,
                });
            }
            let _ = deliveries.send(Delivery { text, language: plan.language, released });
        });
        self.end_recording();
    }

    fn end_recording(&self) {
        let mut model = None;
        self.shared.change(|state| {
            if let Some(current) = state.current.take() {
                current.ended.set();
            }
            state.is_recording = false;
            model = state.model_to_load.take();
        });
        if let Some(model) = model {
            self.load(model);
        }
    }

    fn enqueue(&self, work: impl FnOnce(&mut dyn SpeechEngine) + Send + 'static) {
        // Fails only when the engine's thread is gone, and then nothing can be recognized any more.
        let _ = self.engine.send(Box::new(work));
    }
}

/// A panic inside the engine ends one dictation, not the app.
fn attempt<T>(work: impl FnOnce() -> Result<T, EngineError>) -> Result<T, EngineError> {
    catch_unwind(AssertUnwindSafe(work)).unwrap_or_else(|_| Err(EngineError::Recognition("The engine stopped".into())))
}

impl State {
    fn phase(&self) -> Phase {
        match (self.is_recording, self.unfinished) {
            (true, _) => Phase::Recording,
            (false, 0) => Phase::Idle,
            (false, _) => Phase::Processing,
        }
    }
}

impl Shared {
    /// Changes the state and tells the app if that changed the phase.
    fn change(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state.lock().unwrap();
        let before = state.phase();
        change(&mut state);
        let after = state.phase();
        drop(state);
        if before != after {
            self.surroundings.phase_changed(after);
        }
    }

    fn deliver(&self, delivery: Delivery, inserter: &mut dyn TextInserter) {
        let Some(text) = delivery.text else { return };
        if text.is_empty() {
            return self.surroundings.notice(Notice::NothingHeard);
        }
        self.state.lock().unwrap().last_transcript = Some(text.clone());
        let method = self.surroundings.method();
        if method == InsertionMethod::Off {
            return self.surroundings.notice(Notice::NotInserted);
        }
        let result = inserter.insert(&text, &delivery.language, method);
        self.surroundings.timing(Timing::Inserted { after: delivery.released.elapsed(), result });
        match result {
            InsertionResult::Inserted | InsertionResult::Unconfirmed => {}
            InsertionResult::Secure => self.surroundings.notice(Notice::Secure),
            InsertionResult::Ignored => self.surroundings.notice(Notice::NotInserted),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashSet, VecDeque};

    const fn ms(milliseconds: u64) -> Duration {
        Duration::from_millis(milliseconds)
    }

    struct FakeRecorder {
        log: Mutex<Vec<&'static str>>,
        failure: Option<RecorderError>,
        hearing: Mutex<bool>,
    }

    impl FakeRecorder {
        fn new(failure: Option<RecorderError>, hearing: bool) -> Arc<FakeRecorder> {
            Arc::new(FakeRecorder { log: Mutex::default(), failure, hearing: Mutex::new(hearing) })
        }

        fn log(&self) -> Vec<&'static str> {
            self.log.lock().unwrap().clone()
        }
    }

    impl AudioRecording for FakeRecorder {
        fn start(&self, _: &Microphone) -> Result<(), RecorderError> {
            self.log.lock().unwrap().push("start");
            self.failure.map_or(Ok(()), Err)
        }
        fn so_far(&self) -> Vec<f32> {
            Vec::new()
        }
        fn stop(&self) -> Vec<f32> {
            self.log.lock().unwrap().push("stop");
            vec![0.0]
        }
        fn cancel(&self) {
            self.log.lock().unwrap().push("cancel");
        }
        fn level(&self) -> f32 {
            0.0
        }
        fn is_hearing(&self) -> bool {
            *self.hearing.lock().unwrap()
        }
    }

    #[derive(Default)]
    struct EngineLog {
        answers: VecDeque<(&'static str, Duration)>,
        loads: Vec<String>,
        steps: usize,
        broken: HashSet<&'static str>,
        panics: bool,
    }

    /// Answers with the text and delay queued for each call.
    struct FakeEngine(Arc<Mutex<EngineLog>>);

    impl SpeechEngine for FakeEngine {
        fn load(&mut self, model: &SpeechModel) -> Result<(), EngineError> {
            let mut log = self.0.lock().unwrap();
            if log.broken.contains(model.id.as_str()) {
                return Err(EngineError::BadModel("test".into()));
            }
            if log.loads.last() != Some(&model.id) {
                log.loads.push(model.id.clone());
            }
            Ok(())
        }
        fn work_ahead(&mut self, _: &[f32], _: &str, _: &[String], _: &Draft) -> Result<bool, EngineError> {
            let mut log = self.0.lock().unwrap();
            log.steps += 1;
            Ok(!log.steps.is_multiple_of(3))
        }
        fn transcribe(&mut self, _: &[f32], language: &str, _: &[String], _: &Draft) -> Result<String, EngineError> {
            if std::mem::take(&mut self.0.lock().unwrap().panics) {
                // Without the usual message on the terminal.
                std::panic::resume_unwind(Box::new("test"));
            }
            let (text, delay) = self.0.lock().unwrap().answers.pop_front().expect("an answer");
            thread::sleep(delay);
            Ok(format!("{text}/{language}/{}", self.0.lock().unwrap().loads.last().unwrap()))
        }
    }

    struct World {
        language: &'static str,
        pack: &'static str,
        secure: bool,
        result: InsertionResult,
        method: InsertionMethod,
        notices: Vec<Notice>,
        failed: Vec<String>,
        inserted: Vec<String>,
    }

    #[derive(Clone)]
    struct Fakes(Arc<Mutex<World>>);

    fn model(id: &str) -> SpeechModel {
        SpeechModel { id: id.into(), file: "/none".into(), codes: vec![] }
    }

    impl Surroundings for Fakes {
        fn plan(&self) -> Option<Result<DictationPlan, Notice>> {
            let world = self.0.lock().unwrap();
            Some(Ok(DictationPlan {
                microphone: Microphone::System,
                language: world.language.into(),
                model: model(world.pack),
                words: vec![],
            }))
        }
        fn is_secure(&self) -> bool {
            self.0.lock().unwrap().secure
        }
        fn method(&self) -> InsertionMethod {
            self.0.lock().unwrap().method
        }
        fn model_failed(&self, model: &SpeechModel) {
            self.0.lock().unwrap().failed.push(model.id.clone());
        }
        fn notice(&self, notice: Notice) {
            self.0.lock().unwrap().notices.push(notice);
        }
    }

    impl TextInserter for Fakes {
        fn insert(&mut self, text: &str, _: &str, _: InsertionMethod) -> InsertionResult {
            let mut world = self.0.lock().unwrap();
            world.inserted.push(text.into());
            world.result
        }
    }

    struct Setup {
        world: Fakes,
        recorder: Arc<FakeRecorder>,
        engine: Arc<Mutex<EngineLog>>,
        controller: DictationController,
    }

    impl Setup {
        fn new(answers: &[(&'static str, Duration)]) -> Setup {
            Setup::with(FakeRecorder::new(None, true), answers)
        }

        fn with(recorder: Arc<FakeRecorder>, answers: &[(&'static str, Duration)]) -> Setup {
            let world = Fakes(Arc::new(Mutex::new(World {
                language: "en",
                pack: "a",
                secure: false,
                result: InsertionResult::Inserted,
                method: InsertionMethod::Paste,
                notices: vec![],
                failed: vec![],
                inserted: vec![],
            })));
            let engine =
                Arc::new(Mutex::new(EngineLog { answers: answers.iter().copied().collect(), ..Default::default() }));
            let controller = DictationController::new(
                recorder.clone(),
                Box::new(FakeEngine(engine.clone())),
                Box::new(world.clone()),
                Arc::new(world.clone()),
            );
            Setup { world, recorder, engine, controller }
        }

        fn dictate(&self) {
            self.controller.handle(Action::Start);
            self.controller.handle(Action::Finish);
        }

        fn settle(&self) {
            wait_until(|| self.controller.phase() == Phase::Idle);
        }

        fn inserted(&self) -> Vec<String> {
            self.world.0.lock().unwrap().inserted.clone()
        }

        fn notices(&self) -> Vec<Notice> {
            self.world.0.lock().unwrap().notices.clone()
        }
    }

    fn wait_until(mut condition: impl FnMut() -> bool) {
        for _ in 0..1000 {
            if condition() {
                return;
            }
            thread::sleep(ms(5));
        }
        panic!("waited too long");
    }

    #[test]
    fn inserts_in_the_order_spoken() {
        let s = Setup::new(&[("one", ms(60)), ("two", ms(0)), ("three", ms(10))]);
        (0..3).for_each(|_| s.dictate());
        assert_eq!(s.controller.phase(), Phase::Processing);
        s.settle();
        assert_eq!(s.inserted(), ["one/en/a", "two/en/a", "three/en/a"]);
        assert_eq!(s.controller.last_transcript().as_deref(), Some("three/en/a"));
    }

    #[test]
    fn switching_language_leaves_the_current_dictation_alone() {
        let s = Setup::new(&[("one", ms(10)), ("two", ms(0))]);
        s.controller.handle(Action::Start);
        {
            let mut world = s.world.0.lock().unwrap();
            (world.language, world.pack) = ("fa", "b");
        }
        s.controller.prepare(model("b"));
        s.controller.handle(Action::Finish);
        s.dictate();
        s.settle();
        assert_eq!(s.inserted(), ["one/en/a", "two/fa/b"]);
        assert_eq!(s.engine.lock().unwrap().loads, ["a", "b"]);
    }

    #[test]
    fn works_ahead_only_while_recording() {
        let s = Setup::new(&[("one", ms(0))]);
        s.controller.handle(Action::Start);
        wait_until(|| s.engine.lock().unwrap().steps >= 3);
        s.controller.handle(Action::Finish);
        s.settle();
        let steps = s.engine.lock().unwrap().steps;
        thread::sleep(ms(600));
        assert_eq!(s.engine.lock().unwrap().steps, steps);
        assert_eq!(s.inserted(), ["one/en/a"]);
    }

    #[test]
    fn shows_recording_only_once_the_microphone_hears() {
        let s = Setup::with(FakeRecorder::new(None, false), &[("one", ms(0))]);
        s.controller.handle(Action::Start);
        thread::sleep(ms(60));
        assert_eq!(s.controller.phase(), Phase::Idle);
        *s.recorder.hearing.lock().unwrap() = true;
        wait_until(|| s.controller.phase() == Phase::Recording);
        s.controller.handle(Action::Finish);
        s.settle();
        assert_eq!(s.inserted(), ["one/en/a"]);
    }

    #[test]
    fn never_shows_recording_after_an_early_release() {
        for end in [Action::Finish, Action::Cancel] {
            let s = Setup::with(FakeRecorder::new(None, false), &[("one", ms(0))]);
            s.controller.handle(Action::Start);
            s.controller.handle(end);
            *s.recorder.hearing.lock().unwrap() = true;
            for _ in 0..20 {
                assert_ne!(s.controller.phase(), Phase::Recording);
                thread::sleep(ms(5));
            }
            assert_eq!(s.controller.phase(), Phase::Idle);
            assert_eq!(s.recorder.log(), ["start", if end == Action::Cancel { "cancel" } else { "stop" }]);
        }
    }

    #[test]
    fn cancel_inserts_nothing() {
        let s = Setup::new(&[]);
        s.controller.handle(Action::Start);
        s.controller.handle(Action::Cancel);
        assert_eq!(s.controller.phase(), Phase::Idle);
        assert_eq!(s.recorder.log(), ["start", "cancel"]);
        assert!(s.notices().is_empty());
    }

    #[test]
    fn never_records_in_secure_fields() {
        let s = Setup::new(&[]);
        s.world.0.lock().unwrap().secure = true;
        s.dictate();
        assert!(s.recorder.log().is_empty());
        assert_eq!(s.notices(), [Notice::Secure]);
    }

    #[test]
    fn keeps_the_text_when_insertion_fails_or_is_off() {
        for (result, method) in
            [(InsertionResult::Ignored, InsertionMethod::Paste), (InsertionResult::Inserted, InsertionMethod::Off)]
        {
            let s = Setup::new(&[("one", ms(0))]);
            {
                let mut world = s.world.0.lock().unwrap();
                (world.result, world.method) = (result, method);
            }
            s.dictate();
            s.settle();
            assert_eq!(s.controller.last_transcript().as_deref(), Some("one/en/a"));
            assert_eq!(s.notices(), [Notice::NotInserted]);
        }
    }

    #[test]
    fn missing_microphone_is_explained() {
        let s = Setup::with(FakeRecorder::new(Some(RecorderError::NoMicrophone), true), &[]);
        s.controller.handle(Action::Start);
        assert_eq!(s.controller.phase(), Phase::Idle);
        assert_eq!(s.notices(), [Notice::NoMicrophone]);
    }

    #[test]
    fn damaged_model_is_reported() {
        let s = Setup::new(&[]);
        s.engine.lock().unwrap().broken.insert("a");
        s.dictate();
        s.settle();
        assert_eq!(s.world.0.lock().unwrap().failed, ["a"]);
        assert!(s.inserted().is_empty());
    }

    #[test]
    fn a_crash_in_the_engine_ends_only_that_dictation() {
        let s = Setup::new(&[("two", ms(0))]);
        s.engine.lock().unwrap().panics = true;
        s.dictate();
        s.dictate();
        s.settle();
        assert_eq!(s.notices(), [Notice::Failed]);
        assert_eq!(s.inserted(), ["two/en/a"]);
    }

    #[test]
    fn silence_says_so() {
        struct Silent;
        impl SpeechEngine for Silent {
            fn load(&mut self, _: &SpeechModel) -> Result<(), EngineError> {
                Ok(())
            }
            fn work_ahead(&mut self, _: &[f32], _: &str, _: &[String], _: &Draft) -> Result<bool, EngineError> {
                Ok(false)
            }
            fn transcribe(&mut self, _: &[f32], _: &str, _: &[String], _: &Draft) -> Result<String, EngineError> {
                Ok(String::new())
            }
        }
        let s = Setup::new(&[]);
        let world = s.world.clone();
        let controller =
            DictationController::new(s.recorder.clone(), Box::new(Silent), Box::new(world.clone()), Arc::new(world));
        controller.handle(Action::Start);
        controller.handle(Action::Finish);
        wait_until(|| controller.phase() == Phase::Idle);
        assert_eq!(s.notices(), [Notice::NothingHeard]);
        assert_eq!(controller.last_transcript(), None);
    }
}
