//! The app's side of the key service. Turns what it says into dictation actions.

use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use wordflow_core::hold_key::{Action, CHECK_EVERY, Event, HoldKeyMachine};
use wordflow_keywatch::SOCKET;
use wordflow_keywatch::watch::{Ask, Say};

/// What the service said, and the decision that followed from it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum News {
    Connected(bool),
    Action(Action),
    /// A hold ended after this time, whatever it was used for.
    Released(Duration),
    /// A hold began as part of a shortcut.
    Shortcut,
    /// The service answered a request to record a key: its code, or `None` if it was refused or nothing was pressed.
    Recorded(Option<u16>),
    /// The regular check found the key up although no release had arrived.
    MissedRelease,
}

/// Whether the hold key is down, and whether the user typed since the last insertion.
#[derive(Default)]
pub struct Hands {
    state: Mutex<(bool, bool)>,
    changed: Condvar,
}

impl Hands {
    fn set_held(&self, held: bool) {
        self.state.lock().unwrap().0 = held;
        self.changed.notify_all();
    }

    pub fn wait_until_released(&self) {
        drop(self.changed.wait_while(self.state.lock().unwrap(), |(held, _)| *held).unwrap());
    }

    pub fn is_held(&self) -> bool {
        self.state.lock().unwrap().0
    }

    pub fn has_typed(&self) -> bool {
        self.state.lock().unwrap().1
    }

    fn set_typed(&self, typed: bool) {
        self.state.lock().unwrap().1 = typed;
    }
}

#[derive(Clone)]
pub struct Keys {
    line: Arc<Line>,
    pub hands: Arc<Hands>,
}

/// Shared by the thread that listens and those that ask.
struct Line {
    hold_key: AtomicU16,
    machine: Mutex<HoldKeyMachine>,
    /// For writing. `None` while there is no connection.
    service: Mutex<Option<UnixStream>>,
    begin: Instant,
    tell: Box<dyn Fn(News) + Send + Sync>,
}

impl Keys {
    /// Connects, and keeps trying if the service is not there. `tell` is called from other threads and must return
    /// quickly: the release of the key waits behind it.
    pub fn watch(hold_key: u16, tell: impl Fn(News) + Send + Sync + 'static) -> Keys {
        let line = Arc::new(Line {
            hold_key: AtomicU16::new(hold_key),
            machine: Mutex::default(),
            service: Mutex::default(),
            begin: Instant::now(),
            tell: Box::new(tell),
        });
        let hands = Arc::new(Hands::default());
        let keys = Keys { line: line.clone(), hands: hands.clone() };
        thread::Builder::new()
            .name("keys".into())
            .spawn(move || {
                loop {
                    let _ = line.listen(&hands);
                    // Nobody would ever say that the key was released.
                    *line.service.lock().unwrap() = None;
                    hands.set_held(false);
                    line.happened(Event::Interrupted);
                    (line.tell)(News::Connected(false));
                    thread::sleep(Duration::from_secs(2));
                }
            })
            .expect("a thread for the keys");
        keys
    }

    pub fn set_hold_key(&self, code: u16) {
        self.interrupt();
        self.line.hold_key.store(code, Ordering::SeqCst);
        self.line.ask(Ask::Watch(code));
    }

    /// Asks for the next key pressed, for choosing another hold key.
    pub fn record(&self) {
        self.line.ask(Ask::Record);
    }

    /// From now on, notice once if the user types.
    pub fn forget_typing(&self) {
        self.hands.set_typed(false);
        self.line.ask(Ask::WhenTyped);
    }

    /// The computer goes to sleep or gets locked.
    pub fn interrupt(&self) {
        self.line.happened(Event::Interrupted);
    }
}

impl Line {
    fn ask(&self, ask: Ask) {
        if let Some(service) = self.service.lock().unwrap().as_mut() {
            let _ = service.write_all(format!("{ask}\n").as_bytes()); // a lost connection is noticed while listening
        }
    }

    fn happened(&self, event: Event) {
        let action = self.machine.lock().unwrap().handle(event, self.begin.elapsed());
        if let Some(action) = action {
            (self.tell)(News::Action(action));
        }
    }

    /// Returns when the connection is lost.
    fn listen(&self, hands: &Hands) -> io::Result<()> {
        let mut stream = UnixStream::connect(SOCKET)?;
        *self.service.lock().unwrap() = Some(stream.try_clone()?);
        self.ask(Ask::Watch(self.hold_key.load(Ordering::SeqCst)));
        let mut unread = Vec::new();
        let mut pressed = Instant::now();
        loop {
            // Nothing runs while no key is held. During a hold, check now and then that it is really still down.
            stream.set_read_timeout(hands.is_held().then_some(CHECK_EVERY))?;
            let mut buffer = [0; 256];
            match stream.read(&mut buffer) {
                Ok(0) => return Ok(()),
                Ok(count) => unread.extend_from_slice(&buffer[..count]),
                Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    self.ask(Ask::IsDown);
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
            while let Some(end) = unread.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = unread.drain(..=end).collect();
                let said = std::str::from_utf8(&line[..end]).ok().and_then(Say::parse);
                match said.ok_or(ErrorKind::InvalidData)? {
                    Say::Down { other_modifiers } => {
                        pressed = Instant::now();
                        hands.set_held(true);
                        if other_modifiers {
                            (self.tell)(News::Shortcut);
                        }
                        self.happened(Event::Down { other_modifiers });
                    }
                    Say::Up => {
                        hands.set_held(false);
                        (self.tell)(News::Released(pressed.elapsed()));
                        self.happened(Event::Up);
                    }
                    Say::OtherKey => self.happened(Event::OtherKey),
                    Say::Escape => self.happened(Event::Escape),
                    Say::Held => self.happened(Event::Tick { still_down: true }),
                    Say::Released => {
                        if hands.is_held() {
                            hands.set_held(false);
                            (self.tell)(News::MissedRelease);
                        }
                        self.happened(Event::Tick { still_down: false });
                    }
                    Say::Typed => hands.set_typed(true),
                    Say::Watching => (self.tell)(News::Connected(true)),
                    Say::Recorded(code) => (self.tell)(News::Recorded(Some(code))),
                    Say::Refused | Say::RecordingEnded => (self.tell)(News::Recorded(None)),
                }
            }
        }
    }
}
