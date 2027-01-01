//! Lends the clipboard to a dictated text and gives back everything that was on it before.
//!
//! GNOME lets only the app in front use the Wayland clipboard, and its JavaScript cannot offer several formats at once.
//! Through XWayland an app in the background can do both, and it is asked for the text each time someone reads it. That
//! is the receipt that the text was pasted.

use std::collections::HashMap;
use std::error::Error;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, Property,
    SELECTION_NOTIFY_EVENT, SelectionNotifyEvent, SelectionRequestEvent, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{COPY_DEPTH_FROM_PARENT, COPY_FROM_PARENT, NONE};

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        CLIPBOARD,
        TARGETS,
        TIMESTAMP,
        MULTIPLE,
        SAVE_TARGETS,
        DELETE,
        INSERT_SELECTION,
        INSERT_PROPERTY,
        INCR,
        UTF8_STRING,
        PLAIN: b"text/plain;charset=utf-8",
        PLAIN_ANY: b"text/plain",
        // Clipboard managers do not keep what carries this.
        PASSWORD_HINT: b"x-kde-passwordManagerHint",
        WORD_FLOW_DATA,
        WORD_FLOW_TIME,
        WORD_FLOW_WAKE,
    }
}

/// More than this is not copied back and forth. The paste is skipped instead.
const LARGEST: usize = 64 << 20;
/// How long an app may take to hand over what is on the clipboard.
const PATIENCE: Duration = Duration::from_secs(2);
/// GNOME's own clipboard keeper reads new contents at once. That is not the app in front pasting.
const SETTLE: Duration = Duration::from_millis(60);
const LONGEST_SETTLE: Duration = Duration::from_millis(300);
const LEAST: Duration = Duration::from_millis(400);
const QUIET: Duration = Duration::from_millis(150);
const MOST: Duration = Duration::from_millis(1500);

type Outcome<T> = Result<T, Box<dyn Error + Send + Sync>>;

/// One format: its name, and the bytes with their X11 type and width.
#[derive(Clone)]
struct Item {
    target: Atom,
    kind: Atom,
    format: u8,
    data: Arc<Vec<u8>>,
}

/// What happened, for the report. Names of formats and sizes, never contents.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Receipt {
    /// Somebody read the text after the paste shortcut.
    pub taken: bool,
    /// What was on the clipboard before, and is there again.
    pub kept: Vec<(String, usize)>,
    /// Formats that were announced, but that their app would not hand over.
    pub refused: Vec<String>,
    /// Somebody copied something else in the meantime. That was left alone.
    pub replaced: bool,
    pub saving: Duration,
    /// From the shortcut until the text was first read.
    pub until_read: Option<Duration>,
}

type Press = Box<dyn FnOnce() -> bool + Send>;

struct Loan {
    text: String,
    press: Press,
    answer: Sender<Outcome<Receipt>>,
}

pub struct Clipboard {
    loans: Sender<Loan>,
    connection: Arc<RustConnection>,
    window: Window,
    wake: Atom,
}

impl Clipboard {
    pub fn connect() -> Outcome<Clipboard> {
        let (connection, screen) = RustConnection::connect(None)?;
        let connection = Arc::new(connection);
        let root = &connection.setup().roots[screen];
        let window = connection.generate_id()?;
        connection.create_window(
            COPY_DEPTH_FROM_PARENT,
            window,
            root.root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            COPY_FROM_PARENT,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?;
        let atoms = Atoms::new(connection.as_ref())?.reply()?;
        connection.flush()?;
        let (loans, asked) = mpsc::channel();
        let keeper = Keeper {
            connection: connection.clone(),
            window,
            atoms,
            offered: Vec::new(),
            is_owner: false,
            since: 0,
            transfers: HashMap::new(),
            last_read: None,
        };
        thread::Builder::new().name("clipboard".into()).spawn(move || keeper.run(asked))?;
        Ok(Clipboard { loans, connection, window, wake: atoms.WORD_FLOW_WAKE })
    }

    /// Puts the text on the clipboard, calls `press` to paste it, waits until it was read and restores the clipboard.
    /// If the old contents cannot be saved completely, nothing is touched and nothing is pasted.
    pub fn lend(&self, text: &str, press: impl FnOnce() -> bool + Send + 'static) -> Outcome<Receipt> {
        let (answer, answered) = mpsc::channel();
        let loan = Loan { text: text.into(), press: Box::new(press), answer };
        self.loans.send(loan).map_err(|_| "The connection for the clipboard ended")?;
        // Any change of this property wakes the keeper.
        self.connection.change_property8(PropMode::REPLACE, self.window, self.wake, AtomEnum::STRING, b"!")?;
        self.connection.flush()?;
        answered.recv()?
    }
}

struct Transfer {
    data: Arc<Vec<u8>>,
    sent: usize,
    kind: Atom,
    format: u8,
}

/// Owns the connection. Goes on offering what it restored until somebody copies something new.
struct Keeper {
    connection: Arc<RustConnection>,
    window: Window,
    atoms: Atoms,
    offered: Vec<Item>,
    is_owner: bool,
    /// When the clipboard became ours, in the time of the X server.
    since: u32,
    /// Large contents on their way, in pieces.
    transfers: HashMap<(Window, Atom), Transfer>,
    last_read: Option<Instant>,
}

impl Keeper {
    fn run(mut self, asked: Receiver<Loan>) {
        // Ends with the connection or with the app.
        while let Ok(event) = self.connection.wait_for_event() {
            let _ = self.handle(event);
            match asked.try_recv() {
                Ok(loan) => {
                    let result = self.lend(loan.text, loan.press);
                    let _ = loan.answer.send(result);
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        }
    }

    fn lend(&mut self, text: String, press: Press) -> Outcome<Receipt> {
        let begin = Instant::now();
        let mut refused = Vec::new();
        let saved = if self.is_owner { self.offered.clone() } else { self.save(&mut refused)? };
        let mut receipt = Receipt {
            kept: saved.iter().map(|item| Ok((self.name(item.target)?, item.data.len()))).collect::<Outcome<_>>()?,
            refused,
            saving: begin.elapsed(),
            ..Receipt::default()
        };

        let item =
            |target, kind, data: &str| Item { target, kind, format: 8, data: Arc::new(data.as_bytes().to_vec()) };
        let atoms = self.atoms;
        self.offer(vec![
            item(atoms.UTF8_STRING, atoms.UTF8_STRING, &text),
            item(atoms.PLAIN, atoms.PLAIN, &text),
            item(atoms.PLAIN_ANY, atoms.PLAIN_ANY, &text),
            item(atoms.PASSWORD_HINT, atoms.PASSWORD_HINT, "secret"),
        ])?;
        let offered = Instant::now();
        while self.last_read.unwrap_or(offered).elapsed() < SETTLE && offered.elapsed() < LONGEST_SETTLE {
            self.handle_waiting()?;
        }
        self.last_read = None;
        if self.is_owner && press() {
            let pressed = Instant::now();
            loop {
                self.handle_waiting()?;
                if let Some(read) = self.last_read {
                    receipt.until_read.get_or_insert(read - pressed);
                }
                let is_quiet = self.last_read.is_some_and(|read| read.elapsed() >= QUIET);
                let waited = pressed.elapsed();
                if waited >= MOST || (waited >= LEAST && is_quiet && self.transfers.is_empty()) || !self.is_owner {
                    break;
                }
            }
            receipt.taken = self.last_read.is_some();
        }
        receipt.replaced = !self.is_owner;
        if self.is_owner {
            self.offer(saved)?;
        }
        Ok(receipt)
    }

    /// Reads every format of what is on the clipboard now.
    fn save(&mut self, refused: &mut Vec<String>) -> Outcome<Vec<Item>> {
        let atoms = self.atoms;
        let owner = self.connection.get_selection_owner(atoms.CLIPBOARD)?.reply()?.owner;
        if owner == NONE {
            return Ok(Vec::new());
        }
        let until = Instant::now() + PATIENCE;
        let Some(targets) = self.read(atoms.TARGETS, until)? else { return Ok(Vec::new()) };
        let targets: Vec<Atom> =
            targets.data.chunks_exact(4).map(|four| u32::from_ne_bytes(four.try_into().expect("four bytes"))).collect();
        // These are questions and commands, not contents.
        let not_contents = [
            atoms.TARGETS,
            atoms.TIMESTAMP,
            atoms.MULTIPLE,
            atoms.SAVE_TARGETS,
            atoms.DELETE,
            atoms.INSERT_SELECTION,
            atoms.INSERT_PROPERTY,
        ];
        let mut items: Vec<Item> = Vec::new();
        for target in targets.into_iter().filter(|target| !not_contents.contains(target)) {
            if items.iter().any(|item| item.target == target) {
                continue;
            }
            match self.read(target, until)? {
                Some(item) => items.push(item),
                None => refused.push(self.name(target)?),
            }
            if items.iter().map(|item| item.data.len()).sum::<usize>() > LARGEST {
                return Err("The clipboard holds too much to be restored".into());
            }
        }
        if items.is_empty() && !refused.is_empty() {
            return Err("The clipboard could not be read".into());
        }
        Ok(items)
    }

    /// One format, or `None` if its app does not hand it over. An error if it takes too long.
    fn read(&mut self, target: Atom, until: Instant) -> Outcome<Option<Item>> {
        let place = self.atoms.WORD_FLOW_DATA;
        self.connection.delete_property(self.window, place)?;
        let now = self.server_time(until)?;
        self.connection.convert_selection(self.window, self.atoms.CLIPBOARD, target, place, now)?;
        self.connection.flush()?;
        loop {
            match self.next(until)? {
                Event::SelectionNotify(event) if event.requestor == self.window && event.target == target => {
                    if event.property == NONE {
                        return Ok(None);
                    }
                    break;
                }
                other => self.handle(other)?,
            }
        }
        let first = self.take_property()?;
        if first.kind != self.atoms.INCR {
            return Ok(Some(Item { target, ..first }));
        }
        // Large contents arrive in pieces. Each is asked for by deleting the one before.
        let mut all = Item { target, kind: NONE, format: 8, data: Arc::default() };
        let mut data = Vec::new();
        loop {
            match self.next(until)? {
                Event::PropertyNotify(event)
                    if event.window == self.window && event.atom == place && event.state == Property::NEW_VALUE =>
                {
                    let piece = self.take_property()?;
                    if piece.data.is_empty() {
                        all.data = Arc::new(data);
                        return Ok(Some(all));
                    }
                    (all.kind, all.format) = (piece.kind, piece.format);
                    data.extend_from_slice(&piece.data);
                    if data.len() > LARGEST {
                        return Err("The clipboard holds too much to be restored".into());
                    }
                }
                other => self.handle(other)?,
            }
        }
    }

    fn take_property(&self) -> Outcome<Item> {
        let place = self.atoms.WORD_FLOW_DATA;
        let reply = self.connection.get_property(true, self.window, place, AtomEnum::ANY, 0, u32::MAX / 4)?.reply()?;
        self.connection.flush()?;
        Ok(Item { target: NONE, kind: reply.type_, format: reply.format, data: Arc::new(reply.value) })
    }

    /// Takes the clipboard, or empties it if there is nothing to offer.
    fn offer(&mut self, items: Vec<Item>) -> Outcome<()> {
        let now = self.server_time(Instant::now() + PATIENCE)?;
        let is_empty = items.is_empty();
        self.offered = items;
        self.since = now;
        self.last_read = None;
        let owner = if is_empty { NONE } else { self.window };
        self.connection.set_selection_owner(owner, self.atoms.CLIPBOARD, now)?;
        self.is_owner = !is_empty;
        self.connection.flush()?;
        Ok(())
    }

    /// Changing a property makes the server say what time it is.
    fn server_time(&mut self, until: Instant) -> Outcome<u32> {
        let clock = self.atoms.WORD_FLOW_TIME;
        self.connection.change_property8(PropMode::REPLACE, self.window, clock, AtomEnum::STRING, b"")?;
        self.connection.flush()?;
        loop {
            match self.next(until)? {
                Event::PropertyNotify(event) if event.window == self.window && event.atom == clock => {
                    return Ok(event.time);
                }
                other => self.handle(other)?,
            }
        }
    }

    fn next(&self, until: Instant) -> Outcome<Event> {
        loop {
            if let Some(event) = self.connection.poll_for_event()? {
                return Ok(event);
            }
            if Instant::now() >= until {
                return Err("The clipboard did not answer in time".into());
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    fn handle_waiting(&mut self) -> Outcome<()> {
        while let Some(event) = self.connection.poll_for_event()? {
            self.handle(event)?;
        }
        thread::sleep(Duration::from_millis(2));
        Ok(())
    }

    fn handle(&mut self, event: Event) -> Outcome<()> {
        match event {
            Event::SelectionClear(event) if event.selection == self.atoms.CLIPBOARD && event.time >= self.since => {
                self.is_owner = false;
                self.offered.clear();
            }
            Event::SelectionRequest(request) => {
                let property = self.answer(&request).unwrap_or(NONE);
                let notice = SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: request.time,
                    requestor: request.requestor,
                    selection: request.selection,
                    target: request.target,
                    property,
                };
                self.connection.send_event(false, request.requestor, EventMask::NO_EVENT, notice)?;
                self.connection.flush()?;
            }
            Event::PropertyNotify(event) if event.state == Property::DELETE => {
                self.send_piece(event.window, event.atom)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Hands over one format and returns where it was put.
    fn answer(&mut self, request: &SelectionRequestEvent) -> Outcome<Atom> {
        let atoms = self.atoms;
        let place = if request.property == NONE { request.target } else { request.property };
        if !self.is_owner || request.selection != atoms.CLIPBOARD {
            return Ok(NONE);
        }
        if request.target == atoms.TARGETS {
            let mut targets = vec![atoms.TARGETS, atoms.TIMESTAMP];
            targets.extend(self.offered.iter().map(|item| item.target));
            self.connection.change_property32(PropMode::REPLACE, request.requestor, place, AtomEnum::ATOM, &targets)?;
            return Ok(place);
        }
        if request.target == atoms.TIMESTAMP {
            let since = [self.since];
            self.connection.change_property32(
                PropMode::REPLACE,
                request.requestor,
                place,
                AtomEnum::INTEGER,
                &since,
            )?;
            return Ok(place);
        }
        let Some(item) = self.offered.iter().find(|item| item.target == request.target).cloned() else {
            return Ok(NONE);
        };
        if request.target != atoms.PASSWORD_HINT {
            self.last_read = Some(Instant::now());
        }
        if item.data.len() <= self.piece_size() {
            self.write(request.requestor, place, item.kind, item.format, &item.data)?;
            return Ok(place);
        }
        // Too large for one message: announce it, and send a piece each time the last one was taken.
        let wanted = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        self.connection.change_window_attributes(request.requestor, &wanted)?;
        let size = [item.data.len() as u32];
        self.connection.change_property32(PropMode::REPLACE, request.requestor, place, atoms.INCR, &size)?;
        let transfer = Transfer { data: item.data, sent: 0, kind: item.kind, format: item.format };
        self.transfers.insert((request.requestor, place), transfer);
        Ok(place)
    }

    fn send_piece(&mut self, window: Window, place: Atom) -> Outcome<()> {
        let size = self.piece_size();
        let Some(transfer) = self.transfers.get_mut(&(window, place)) else { return Ok(()) };
        let end = (transfer.sent + size).min(transfer.data.len());
        let (data, from) = (transfer.data.clone(), transfer.sent);
        let (kind, format) = (transfer.kind, transfer.format);
        transfer.sent = end;
        self.last_read = Some(Instant::now());
        if from == end {
            self.transfers.remove(&(window, place)); // an empty piece says that this was all
        }
        self.write(window, place, kind, format, &data[from..end])?;
        self.connection.flush()?;
        Ok(())
    }

    fn piece_size(&self) -> usize {
        // A multiple of four, so that no value is cut in two.
        self.connection.maximum_request_bytes().min(1 << 18) / 4 * 4 - 64
    }

    fn write(&self, window: Window, place: Atom, kind: Atom, format: u8, data: &[u8]) -> Outcome<()> {
        let count = data.len() as u32 / u32::from(format.max(8) / 8);
        self.connection.change_property(PropMode::REPLACE, window, place, kind, format.max(8), count, data)?;
        Ok(())
    }

    fn name(&self, atom: Atom) -> Outcome<String> {
        Ok(String::from_utf8_lossy(&self.connection.get_atom_name(atom)?.reply()?.name).into_owned())
    }
}
