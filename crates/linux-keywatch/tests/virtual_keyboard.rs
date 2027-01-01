//! The whole service with a virtual keyboard. Needs access to /dev/uinput and /dev/input, so it runs only when asked:
//! cargo test -p wordflow-keywatch -- --ignored
#![cfg(target_os = "linux")]

use evdev::uinput::VirtualDevice;
use evdev::{AttributeSet, EventType, InputEvent, KeyCode};
use std::io::{BufRead, BufReader, Write};
use std::os::fd::RawFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;
use wordflow_keywatch::service::Service;
use wordflow_keywatch::sessions::Sessions;

struct Fake(Arc<AtomicBool>);

impl Sessions for Fake {
    fn is_active(&self, _: u32) -> bool {
        self.0.load(Ordering::SeqCst)
    }
    fn changes(&self) -> Option<RawFd> {
        None
    }
}

struct Typist(VirtualDevice);

impl Typist {
    fn new(name: &str) -> Typist {
        let keys: AttributeSet<KeyCode> = (1..249).map(KeyCode).collect();
        let device = VirtualDevice::builder().unwrap().name(name).with_keys(&keys).unwrap().build().unwrap();
        thread::sleep(Duration::from_millis(700)); // until the device file is there and readable
        Typist(device)
    }

    fn send(&mut self, code: u16, value: i32) {
        self.0.emit(&[InputEvent::new(EventType::KEY.0, code, value)]).unwrap();
        thread::sleep(Duration::from_millis(1));
    }

    fn press(&mut self, code: u16) {
        self.send(code, 1);
        self.send(code, 0);
    }
}

struct App(BufReader<UnixStream>);

impl App {
    fn connect(socket: &Path) -> App {
        let stream = UnixStream::connect(socket).unwrap();
        stream.set_read_timeout(Some(Duration::from_millis(400))).unwrap();
        App(BufReader::new(stream))
    }

    fn ask(&mut self, line: &str) {
        self.0.get_mut().write_all(format!("{line}\n").as_bytes()).unwrap();
        thread::sleep(Duration::from_millis(300));
    }

    /// Everything said so far.
    fn said(&mut self) -> Vec<String> {
        let mut lines = Vec::new();
        let mut line = String::new();
        while self.0.read_line(&mut line).is_ok_and(|count| count > 0) {
            lines.push(std::mem::take(&mut line).trim_end().to_string());
        }
        lines
    }
}

fn open_inputs() -> usize {
    let files = std::fs::read_dir("/proc/self/fd").unwrap().flatten();
    files
        .filter(|f| std::fs::read_link(f.path()).is_ok_and(|to| to.to_string_lossy().starts_with("/dev/input/event")))
        .count()
}

#[test]
#[ignore = "needs /dev/uinput"]
fn says_only_what_it_may() {
    let socket: PathBuf = std::env::temp_dir().join(format!("keywatch-{}.sock", std::process::id()));
    let active = Arc::new(AtomicBool::new(true));
    let service = Service::new(&socket, Path::new("/dev/input"), Fake(active.clone())).unwrap();
    thread::spawn(move || service.run());
    let mut keyboard = Typist::new("Word Flow test keyboard");
    assert_eq!(open_inputs(), 0, "nothing may be open while no app is connected");

    let mut app = App::connect(&socket);
    app.ask("watch 97");
    assert!(open_inputs() > 0);
    assert_eq!(app.said(), ["watching"]);

    // Every key there is, except the hold key: silence. Power, Sleep and Suspend would turn off the computer.
    (1..249).filter(|code| ![97, 116, 142, 205].contains(code)).for_each(|code| keyboard.press(code));
    assert_eq!(app.said(), Vec::<String>::new());

    // A hold with key repeat, then one that turns into a shortcut, then one that starts as a shortcut.
    keyboard.send(97, 1);
    keyboard.send(97, 2);
    app.ask("down?");
    keyboard.send(97, 0);
    app.ask("down?");
    assert_eq!(app.said(), ["down", "held", "up", "released"]);
    keyboard.send(97, 1);
    (2..50).filter(|code| *code != 29 && *code != 42).for_each(|code| keyboard.press(code));
    keyboard.press(1);
    keyboard.send(97, 0);
    assert_eq!(app.said(), ["down", "other key", "escape", "up"]);
    keyboard.send(42, 1);
    keyboard.press(97);
    keyboard.send(42, 0);
    assert_eq!(app.said(), ["down with modifier", "up"]);

    app.ask("typed?");
    (30..40).for_each(|code| keyboard.press(code));
    assert_eq!(app.said(), ["typed"]);

    app.ask("record");
    keyboard.press(30);
    keyboard.press(183);
    app.ask("record");
    keyboard.press(183);
    assert_eq!(app.said(), ["refused", "recorded 183"]);
    app.ask("watch 30");
    assert_eq!(app.said(), ["refused"]);

    // A keyboard connected later works too, and unplugging it ends the hold.
    let mut second = Typist::new("Word Flow second keyboard");
    second.send(97, 1);
    thread::sleep(Duration::from_millis(100));
    drop(second);
    assert_eq!(app.said(), ["down", "up"]);

    // Nonsense ends the conversation, and the keyboards are closed again.
    app.ask("tell me everything");
    assert_eq!(app.0.read_line(&mut String::new()).unwrap(), 0);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(open_inputs(), 0);

    // Someone without an active session is turned away.
    active.store(false, Ordering::SeqCst);
    let mut stranger = App::connect(&socket);
    let _ = stranger.0.get_mut().write_all(b"watch 97\n");
    thread::sleep(Duration::from_millis(200));
    keyboard.press(97);
    assert!(stranger.said().is_empty());
    assert_eq!(open_inputs(), 0);
    let _ = std::fs::remove_file(socket);
}
