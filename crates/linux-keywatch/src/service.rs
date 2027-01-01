//! Connects the keyboards to the app: one thread that waits for whichever has something to say.
//!
//! Nothing here writes a key code to the log, at any level.

use crate::device::{Input, Keyboard};
use crate::keys::MODIFIERS;
use crate::sessions::Sessions;
use crate::watch::{Ask, Modifiers, Say, Watch};
use std::fs::{self, File, Permissions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// More than one only while switching users.
const MOST_CLIENTS: usize = 8;
const LONGEST_LINE: usize = 64;

struct Client {
    stream: UnixStream,
    uid: u32,
    watch: Watch,
    unread: Vec<u8>,
    is_gone: bool,
}

impl Client {
    fn say(&mut self, say: Option<Say>) {
        if let Some(say) = say {
            // An app that does not read is not waited for.
            self.is_gone |= self.stream.write_all(format!("{say}\n").as_bytes()).is_err();
        }
    }
}

pub struct Service<S: Sessions> {
    sessions: S,
    listener: UnixListener,
    input_folder: PathBuf,
    /// Tells when a keyboard is connected.
    folder_changes: File,
    clients: Vec<Client>,
    /// Open only while an app is connected.
    keyboards: Vec<Keyboard>,
    modifiers: Modifiers,
}

impl<S: Sessions> Service<S> {
    pub fn new(socket: &Path, input_folder: &Path, sessions: S) -> io::Result<Service<S>> {
        let _ = fs::remove_file(socket); // left over from a crash
        let listener = UnixListener::bind(socket)?;
        listener.set_nonblocking(true)?;
        // Anyone may knock. Who is let in is decided in `accept`.
        fs::set_permissions(socket, Permissions::from_mode(0o666))?;
        Ok(Service {
            sessions,
            listener,
            input_folder: input_folder.into(),
            folder_changes: watch_folder(input_folder)?,
            clients: Vec::new(),
            keyboards: Vec::new(),
            modifiers: Modifiers::default(),
        })
    }

    pub fn run(mut self) -> io::Result<()> {
        loop {
            self.step()?;
        }
    }

    fn step(&mut self) -> io::Result<()> {
        let listener = self.listener.as_raw_fd();
        let folder = self.folder_changes.as_raw_fd();
        let sessions = self.sessions.changes();
        let mut waiting = vec![listener, folder];
        waiting.extend(sessions);
        waiting.extend(self.clients.iter().map(|client| client.stream.as_raw_fd()));
        waiting.extend(self.keyboards.iter().map(Keyboard::fd));
        let ready = wait(&waiting, self.clients.iter().filter_map(|client| client.watch.deadline()).min())?;

        if sessions.is_some_and(|fd| ready.contains(&fd)) {
            self.sessions.seen();
            for client in &mut self.clients {
                client.is_gone |= !self.sessions.is_active(client.uid);
            }
        }
        // Keyboards before questions, so that an answer is never older than what was said before it.
        self.read_keyboards(&ready);
        for client in &mut self.clients {
            if ready.contains(&client.stream.as_raw_fd()) {
                listen(client, &self.keyboards);
            }
            let say = client.watch.time(Instant::now());
            client.say(say);
        }
        if ready.contains(&listener) {
            self.accept();
        }
        self.clients.retain(|client| !client.is_gone);
        if ready.contains(&folder) {
            let mut buffer = [0; 4096];
            while (&self.folder_changes).read(&mut buffer).is_ok_and(|count| count > 0) {}
            if !self.keyboards.is_empty() {
                self.open_keyboards();
            }
        }
        if self.clients.is_empty() {
            self.keyboards.clear();
            self.modifiers = Modifiers::default();
        } else if self.keyboards.is_empty() {
            self.open_keyboards();
        }
        Ok(())
    }

    fn accept(&mut self) {
        let Ok((stream, _)) = self.listener.accept() else { return };
        let Ok(uid) = caller(&stream) else { return };
        if self.clients.len() < MOST_CLIENTS && self.sessions.is_active(uid) && stream.set_nonblocking(true).is_ok() {
            self.clients.push(Client { stream, uid, watch: Watch::default(), unread: Vec::new(), is_gone: false });
        }
    }

    fn open_keyboards(&mut self) {
        let Ok(folder) = fs::read_dir(&self.input_folder) else { return };
        for path in folder.flatten().map(|entry| entry.path()) {
            let is_event = path.file_name().is_some_and(|name| name.as_encoded_bytes().starts_with(b"event"));
            if !is_event || self.keyboards.iter().any(|keyboard| keyboard.path == path) {
                continue;
            }
            // A new device cannot be opened until udev has set its permissions. That is another change of the folder.
            if let Ok(Some(keyboard)) = Keyboard::open(&path) {
                look_at_modifiers(&keyboard, &mut self.modifiers);
                self.keyboards.push(keyboard);
            }
        }
    }

    fn read_keyboards(&mut self, ready: &[RawFd]) {
        let mut gone = Vec::new();
        for keyboard in self.keyboards.iter().filter(|keyboard| ready.contains(&keyboard.fd())) {
            let Ok(inputs) = keyboard.read() else {
                gone.push(keyboard.fd());
                continue;
            };
            for input in inputs {
                match input {
                    Input::Key { code, is_down } => {
                        self.modifiers.key(keyboard.fd(), code, is_down);
                        for client in &mut self.clients {
                            let say = client.watch.key(code, is_down, &self.modifiers);
                            client.say(say);
                        }
                    }
                    Input::Lost => look_at_modifiers(keyboard, &mut self.modifiers),
                }
            }
        }
        if !gone.is_empty() {
            gone.iter().for_each(|fd| self.modifiers.forget(*fd));
            self.keyboards.retain(|keyboard| !gone.contains(&keyboard.fd()));
            for client in &mut self.clients {
                let say = client.watch.keyboard_gone(|code| is_down(&self.keyboards, code));
                client.say(say);
            }
        }
    }
}

fn is_down(keyboards: &[Keyboard], code: u16) -> bool {
    keyboards.iter().any(|keyboard| keyboard.is_down(code))
}

fn look_at_modifiers(keyboard: &Keyboard, modifiers: &mut Modifiers) {
    for code in MODIFIERS {
        modifiers.key(keyboard.fd(), code, keyboard.is_down(code));
    }
}

/// Reads and answers questions. Anything that is not one ends the conversation.
fn listen(client: &mut Client, keyboards: &[Keyboard]) {
    let mut buffer = [0; 256];
    match client.stream.read(&mut buffer) {
        Ok(count) if count > 0 => client.unread.extend_from_slice(&buffer[..count]),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => return,
        _ => return client.is_gone = true,
    }
    while let Some(end) = client.unread.iter().position(|byte| *byte == b'\n') {
        let line: Vec<u8> = client.unread.drain(..=end).collect();
        let Some(ask) = std::str::from_utf8(&line[..end]).ok().and_then(Ask::parse) else {
            return client.is_gone = true;
        };
        let say = client.watch.ask(ask, Instant::now(), |code| is_down(keyboards, code));
        client.say(say);
    }
    client.is_gone |= client.unread.len() > LONGEST_LINE;
}

/// The user at the other end, from the kernel.
#[allow(unsafe_code)]
fn caller(stream: &UnixStream) -> io::Result<u32> {
    let mut who = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut size = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `who` is as large as `size` says.
    let result = unsafe {
        libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&raw mut who).cast(), &raw mut size)
    };
    if result < 0 { Err(io::Error::last_os_error()) } else { Ok(who.uid) }
}

#[allow(unsafe_code)]
fn watch_folder(folder: &Path) -> io::Result<File> {
    let path = std::ffi::CString::new(folder.as_os_str().as_encoded_bytes())?;
    // SAFETY: the new descriptor belongs to the returned file alone, and `path` ends with a zero.
    unsafe {
        let fd = libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC);
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let file = File::from_raw_fd(fd);
        if libc::inotify_add_watch(fd, path.as_ptr(), libc::IN_CREATE | libc::IN_ATTRIB) < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(file)
    }
}

/// Sleeps until one of them can be read or has ended, or until the deadline.
#[allow(unsafe_code)]
fn wait(descriptors: &[RawFd], deadline: Option<Instant>) -> io::Result<Vec<RawFd>> {
    let mut list: Vec<libc::pollfd> =
        descriptors.iter().map(|&fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 }).collect();
    let timeout = deadline.map_or(-1, |at| at.saturating_duration_since(Instant::now()).as_millis() as i32 + 1);
    // SAFETY: the pointer and the length belong to `list`.
    let result = unsafe { libc::poll(list.as_mut_ptr(), list.len() as libc::nfds_t, timeout) };
    if result < 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::Interrupted { Ok(Vec::new()) } else { Err(error) };
    }
    Ok(list.iter().filter(|entry| entry.revents != 0).map(|entry| entry.fd).collect())
}
