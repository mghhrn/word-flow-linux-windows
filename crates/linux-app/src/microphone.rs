//! Records through PipeWire, and knows which microphones there are. A stream exists only while recording, so GNOME's
//! microphone indicator tells the truth.

use pipewire as pw;
use pw::spa;
use pw::types::ObjectType;
use spa::param::ParamType;
use spa::pod::deserialize::PodDeserializer;
use spa::pod::serialize::PodSerializer;
use spa::pod::{Object, Pod, Value};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::error::Error;
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use wordflow_core::audio::{AudioRecording, Hearing, Microphone, RecorderError, Resampler, meter, mix_down};

/// A microphone as PipeWire describes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Source {
    /// Stays the same when it is plugged in again.
    pub name: String,
    pub description: String,
    /// "pci", "usb", "bluetooth" and so on.
    pub bus: String,
    pub form_factor: String,
    pub port: Option<Port>,
}

/// The socket or built-in part that a sound card is listening to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Port {
    pub name: String,
    pub description: String,
    pub kind: String,
    /// "yes" and "no" for sockets that notice a plug, "unknown" for everything else.
    pub available: String,
}

impl Source {
    /// Judged by properties, never by the name of the product. A headset socket and the built-in microphone can be two
    /// ports of one sound card, so the port decides.
    pub fn is_built_in(&self) -> bool {
        if ["usb", "bluetooth", "firewire"].contains(&self.bus.as_str()) {
            return false;
        }
        let Some(port) = &self.port else { return false };
        let name = port.name.to_lowercase();
        let text = format!("{name} {}", port.description.to_lowercase());
        let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
        if has(&["headset", "headphone", "dock", "line"])
            || ["headset", "headphones", "line", "aux"].contains(&&*port.kind)
        {
            return false;
        }
        if has(&["internal", "int-mic", "digital", "dmic", "built-in"]) {
            return true;
        }
        // Newer laptops name their ports only "Mic1" and "Mic2". The one that cannot be unplugged is built in.
        name.starts_with("[in]") && port.available == "unknown"
    }
}

enum Command {
    Start { target: Option<String>, capture: Arc<Capture>, opened: mpsc::Sender<bool> },
    Stop(mpsc::Sender<()>),
}

/// What arrives from the microphone during one recording.
struct Capture {
    begin: Instant,
    incoming: Mutex<Incoming>,
    /// What was already turned into 16 kHz.
    done: Mutex<Done>,
}

#[derive(Default)]
struct Incoming {
    /// Mono at the rate of the microphone. The rate can change when another microphone takes over.
    pieces: Vec<(u32, Vec<f32>)>,
    hearing: Hearing,
    level: f32,
}

#[derive(Default)]
struct Done {
    resampler: Option<(u32, Resampler)>,
    samples: Vec<f32>,
}

impl Capture {
    fn new() -> Capture {
        Capture { begin: Instant::now(), incoming: Mutex::default(), done: Mutex::default() }
    }

    /// Called for every few milliseconds of sound. Only copies.
    fn arrived(&self, interleaved: &[f32], channels: usize, rate: u32) {
        let mut incoming = self.incoming.lock().unwrap();
        if incoming.pieces.last().is_none_or(|(last, _)| *last != rate) {
            incoming.pieces.push((rate, Vec::new()));
        }
        let rms = mix_down(interleaved, channels, &mut incoming.pieces.last_mut().expect("just added").1);
        incoming.hearing.arrived(rms, self.begin.elapsed());
        incoming.level = meter(rms);
    }

    fn resampled(&self) -> std::sync::MutexGuard<'_, Done> {
        let mut done = self.done.lock().unwrap();
        let pieces = std::mem::take(&mut self.incoming.lock().unwrap().pieces);
        let Done { resampler, samples } = &mut *done;
        for (rate, piece) in pieces {
            if resampler.as_ref().is_none_or(|(before, _)| *before != rate)
                && let Some((_, old)) = resampler.replace((rate, Resampler::new(rate)))
            {
                old.finish(samples);
            }
            resampler.as_mut().expect("just set").1.push(&piece, samples);
        }
        done
    }
}

#[derive(Default)]
struct Known {
    /// By node number.
    sources: BTreeMap<u32, KnownSource>,
    devices: BTreeMap<u32, KnownDevice>,
    default_source: String,
}

#[derive(Default)]
struct KnownSource {
    source: Source,
    device: Option<u32>,
    profile_device: Option<i32>,
}

#[derive(Default)]
struct KnownDevice {
    bus: String,
    form_factor: String,
    /// The ports in use for input, with the part of the card each belongs to.
    ports: Vec<(i32, Port)>,
}

struct Connection {
    commands: pw::channel::Sender<Command>,
    thread: thread::JoinHandle<()>,
}

pub struct PipeWireRecorder {
    known: Arc<Mutex<Known>>,
    connection: Mutex<Option<Connection>>,
    capture: Mutex<Option<Arc<Capture>>>,
    /// The microphone of the last recording, for the report.
    used: Mutex<Option<String>>,
}

impl Default for PipeWireRecorder {
    fn default() -> Self {
        PipeWireRecorder::new()
    }
}

impl PipeWireRecorder {
    pub fn new() -> PipeWireRecorder {
        let recorder = PipeWireRecorder {
            known: Arc::default(),
            connection: Mutex::default(),
            capture: Mutex::default(),
            used: Mutex::default(),
        };
        // The list of microphones takes a moment to arrive. This does not open any of them.
        recorder.connect();
        recorder
    }

    pub fn sources(&self) -> Vec<Source> {
        let known = self.known.lock().unwrap();
        known
            .sources
            .values()
            .map(|entry| {
                let device = entry.device.and_then(|id| known.devices.get(&id));
                let port = device.and_then(|device| {
                    let is_ours = |(part, _): &&(i32, Port)| entry.profile_device == Some(*part);
                    device.ports.iter().find(is_ours).map(|(_, port)| port.clone())
                });
                Source {
                    bus: device.map(|device| device.bus.clone()).unwrap_or_default(),
                    form_factor: device.map(|device| device.form_factor.clone()).unwrap_or_default(),
                    port,
                    ..entry.source.clone()
                }
            })
            .collect()
    }

    /// The name of the microphone that the system uses.
    pub fn default_source(&self) -> String {
        self.known.lock().unwrap().default_source.clone()
    }

    pub fn last_used(&self) -> Option<String> {
        self.used.lock().unwrap().clone()
    }

    /// The source to record from, or `None` to leave the choice to the system.
    pub fn choose(&self, microphone: &Microphone) -> Option<Source> {
        let sources = self.sources();
        match microphone {
            Microphone::System => None,
            Microphone::BuiltIn => sources.into_iter().find(Source::is_built_in),
            Microphone::Device(name) => sources.into_iter().find(|source| source.name == *name),
        }
    }

    fn connect(&self) -> pw::channel::Sender<Command> {
        let mut connection = self.connection.lock().unwrap();
        if let Some(live) = connection.as_ref().filter(|connection| !connection.thread.is_finished()) {
            return live.commands.clone();
        }
        *self.known.lock().unwrap() = Known::default();
        let (commands, receiver) = pw::channel::channel();
        let known = self.known.clone();
        let thread = thread::Builder::new()
            .name("microphone".into())
            .spawn(move || {
                if let Err(error) = serve(receiver, known) {
                    eprintln!("PipeWire: {error}");
                }
            })
            .expect("a thread for the microphone");
        *connection = Some(Connection { commands: commands.clone(), thread });
        commands
    }

    fn close(&self) -> Option<Arc<Capture>> {
        let capture = self.capture.lock().unwrap().take()?;
        let (closed, is_closed) = mpsc::channel();
        if self.connect().send(Command::Stop(closed)).is_ok() {
            let _ = is_closed.recv_timeout(Duration::from_secs(1));
        }
        Some(capture)
    }
}

impl AudioRecording for PipeWireRecorder {
    fn start(&self, microphone: &Microphone) -> Result<(), RecorderError> {
        let commands = self.connect();
        if self.known.lock().unwrap().sources.is_empty() {
            // Right after connecting the list may still be on its way.
            thread::sleep(Duration::from_millis(200));
            if self.known.lock().unwrap().sources.is_empty() {
                return Err(RecorderError::NoMicrophone);
            }
        }
        let target = self.choose(microphone).map(|source| source.name);
        *self.used.lock().unwrap() = Some(target.clone().unwrap_or_else(|| self.default_source()));
        let capture = Arc::new(Capture::new());
        let (opened, is_open) = mpsc::channel();
        *self.capture.lock().unwrap() = Some(capture.clone());
        let sent = commands.send(Command::Start { target, capture, opened }).is_ok();
        if sent && is_open.recv_timeout(Duration::from_secs(3)) == Ok(true) {
            return Ok(());
        }
        self.close();
        Err(RecorderError::CannotStart)
    }

    fn so_far(&self) -> Vec<f32> {
        let capture = self.capture.lock().unwrap().clone();
        capture.map(|capture| capture.resampled().samples.clone()).unwrap_or_default()
    }

    fn stop(&self) -> Vec<f32> {
        let Some(capture) = self.close() else { return Vec::new() };
        let mut done = capture.resampled();
        let mut samples = std::mem::take(&mut done.samples);
        if let Some((_, resampler)) = done.resampler.take() {
            resampler.finish(&mut samples);
        }
        samples
    }

    fn cancel(&self) {
        self.close();
    }

    fn level(&self) -> f32 {
        let capture = self.capture.lock().unwrap().clone();
        capture.map_or(0.0, |capture| capture.incoming.lock().unwrap().level)
    }

    fn is_hearing(&self) -> bool {
        let capture = self.capture.lock().unwrap().clone();
        capture.is_some_and(|capture| capture.incoming.lock().unwrap().hearing.is_hearing(capture.begin.elapsed()))
    }
}

type Outcome<T> = Result<T, Box<dyn Error>>;

/// Runs until the connection to PipeWire ends.
fn serve(commands: pw::channel::Receiver<Command>, known: Arc<Mutex<Known>>) -> Outcome<()> {
    pw::init();
    let main_loop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&main_loop, None)?;
    let core = context.connect_rc(None)?;
    let registry = core.get_registry_rc()?;

    let quit = main_loop.clone();
    let _core_listener = core
        .add_listener_local()
        .error(move |id, _, _, message| {
            if id == pw::core::PW_ID_CORE {
                eprintln!("PipeWire: {message}");
                quit.quit();
            }
        })
        .register();

    // Everything bound has to be kept, or it would say nothing more.
    let bound: Rc<RefCell<BTreeMap<u32, Box<dyn std::any::Any>>>> = Rc::default();
    let binding = registry.clone();
    let (seen, kept, gone, released) = (known.clone(), bound.clone(), known, bound);
    let _registry_listener = registry
        .add_listener_local()
        .global(move |global| {
            let Some(props) = global.props else { return };
            match global.type_ {
                ObjectType::Node if props.get("media.class").is_some_and(|class| class.starts_with("Audio/Source")) => {
                    let Ok(node) = binding.bind::<pw::node::Node, _>(global) else { return };
                    let (id, known) = (global.id, seen.clone());
                    let listener = node
                        .add_listener_local()
                        .info(move |info| {
                            // News about anything else, such as the microphone falling asleep, comes without them.
                            let Some(props) = info.props().filter(|props| props.get("node.name").is_some()) else {
                                return;
                            };
                            let text = |key| props.get(key).unwrap_or_default().to_string();
                            let source = Source {
                                name: text("node.name"),
                                description: text("node.description"),
                                ..Source::default()
                            };
                            let entry = KnownSource {
                                source,
                                device: text("device.id").parse().ok(),
                                profile_device: text("card.profile.device").parse().ok(),
                            };
                            known.lock().unwrap().sources.insert(id, entry);
                        })
                        .register();
                    kept.borrow_mut().insert(id, Box::new((listener, node)));
                }
                ObjectType::Device if props.get("media.class") == Some("Audio/Device") => {
                    let Ok(device) = binding.bind::<pw::device::Device, _>(global) else { return };
                    let (id, known, ports) = (global.id, seen.clone(), seen.clone());
                    let listener = device
                        .add_listener_local()
                        .info(move |info| {
                            let Some(props) = info.props().filter(|props| props.get("device.name").is_some()) else {
                                return;
                            };
                            let text = |key| props.get(key).unwrap_or_default().to_string();
                            let mut known = known.lock().unwrap();
                            let device = known.devices.entry(id).or_default();
                            device.form_factor = text("device.form-factor");
                            device.bus = match text("device.bus") {
                                bus if bus.is_empty() && text("device.api").starts_with("bluez") => "bluetooth".into(),
                                bus => bus,
                            };
                        })
                        .param(move |_, kind, index, _, param| {
                            if kind != ParamType::Route {
                                return;
                            }
                            let mut known = ports.lock().unwrap();
                            let device = known.devices.entry(id).or_default();
                            if index == 0 {
                                device.ports.clear(); // a new list begins
                            }
                            device.ports.extend(param.and_then(input_port));
                        })
                        .register();
                    device.subscribe_params(&[ParamType::Route]);
                    kept.borrow_mut().insert(id, Box::new((listener, device)));
                }
                ObjectType::Metadata if props.get("metadata.name") == Some("default") => {
                    let Ok(metadata) = binding.bind::<pw::metadata::Metadata, _>(global) else { return };
                    let known = seen.clone();
                    let listener = metadata
                        .add_listener_local()
                        .property(move |_, key, _, value| {
                            if key == Some("default.audio.source") {
                                // {"name":"alsa_input.…"}
                                let name = value.and_then(|value| value.split('"').nth(3)).unwrap_or_default();
                                known.lock().unwrap().default_source = name.into();
                            }
                            0
                        })
                        .register();
                    kept.borrow_mut().insert(global.id, Box::new((listener, metadata)));
                }
                _ => {}
            }
        })
        .global_remove(move |id| {
            released.borrow_mut().remove(&id);
            let mut known = gone.lock().unwrap();
            known.sources.remove(&id);
            known.devices.remove(&id);
        })
        .register();

    let recording = RefCell::new(None);
    let streams = core.clone();
    let _commands = commands.attach(main_loop.loop_(), move |command| match command {
        Command::Start { target, capture, opened } => {
            drop(recording.take()); // closes the microphone
            match open(&streams, target, capture, opened.clone()) {
                Ok(stream) => drop(recording.replace(Some(stream))),
                Err(error) => {
                    eprintln!("PipeWire: {error}");
                    let _ = opened.send(false);
                }
            }
        }
        Command::Stop(closed) => {
            drop(recording.take()); // closes the microphone
            let _ = closed.send(());
        }
    });
    main_loop.run();
    Ok(())
}

struct Listening {
    capture: Arc<Capture>,
    opened: mpsc::Sender<bool>,
    format: spa::param::audio::AudioInfoRaw,
}

type Recording = (pw::stream::StreamListener<Listening>, pw::stream::StreamRc);

fn open(
    core: &pw::core::CoreRc,
    target: Option<String>,
    capture: Arc<Capture>,
    opened: mpsc::Sender<bool>,
) -> Outcome<Recording> {
    let mut props = pw::properties::properties! {
        "media.type" => "Audio",
        "media.category" => "Capture",
        "node.name" => "word-flow",
        "application.name" => "Word Flow",
        "application.id" => "io.github.mghhrn.wordflow",
        "node.latency" => "480/48000",
    };
    if let Some(target) = target {
        props.insert("target.object", target);
    }
    let stream = pw::stream::StreamRc::new(core.clone(), "Word Flow", props)?;
    let listener = stream
        .add_local_listener_with_user_data(Listening { capture, opened, format: Default::default() })
        .state_changed(|_, listening, _, new| match new {
            pw::stream::StreamState::Streaming => {
                let _ = listening.opened.send(true);
            }
            pw::stream::StreamState::Error(message) => {
                eprintln!("PipeWire: {message}");
                let _ = listening.opened.send(false);
            }
            _ => {}
        })
        .param_changed(|_, listening, id, param| {
            if let Some(param) = param.filter(|_| id == ParamType::Format.as_raw()) {
                let _ = listening.format.parse(param);
            }
        })
        .process(|stream, listening| {
            while let Some(mut buffer) = stream.dequeue_buffer() {
                let Some(data) = buffer.datas_mut().first_mut() else { continue };
                let (start, size) = (data.chunk().offset() as usize, data.chunk().size() as usize);
                let Some(bytes) = data.data().and_then(|bytes| bytes.get(start..start + size)) else { continue };
                let four = |bytes: &[u8]| f32::from_le_bytes(bytes.try_into().expect("four bytes"));
                let samples: Vec<f32> = bytes.chunks_exact(4).map(four).collect();
                let (channels, rate) = (listening.format.channels() as usize, listening.format.rate());
                if channels > 0 && rate > 0 && !samples.is_empty() {
                    listening.capture.arrived(&samples, channels, rate);
                }
            }
        })
        .register()?;

    // Only the kind of number is fixed. Rate and channels are left to the microphone.
    let mut format = spa::param::audio::AudioInfoRaw::new();
    format.set_format(spa::param::audio::AudioFormat::F32LE);
    let wish = Value::Object(Object {
        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: ParamType::EnumFormat.as_raw(),
        properties: format.into(),
    });
    let bytes = PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &wish)?.0.into_inner();
    let mut wishes = [Pod::from_bytes(&bytes).ok_or("not a valid format")?];
    // Without RT_PROCESS, so that `process` runs on this thread and may wait for a lock.
    let flags = pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS;
    stream.connect(spa::utils::Direction::Input, None, flags, &mut wishes)?;
    Ok((listener, stream))
}

/// The numbers are from spa/param/route.h.
fn input_port(param: &Pod) -> Option<(i32, Port)> {
    let (_, value) = PodDeserializer::deserialize_any_from(param.as_bytes()).ok()?;
    let Value::Object(object) = value else { return None };
    let get = |key: u32| object.properties.iter().find(|property| property.key == key).map(|property| &property.value);
    let text = |key| if let Some(Value::String(text)) = get(key) { text.clone() } else { String::new() };
    let Some(Value::Id(spa::utils::Id(0))) = get(2) else { return None }; // 0 is input
    let Some(Value::Int(part)) = get(3) else { return None };
    let available = match get(7) {
        Some(Value::Id(spa::utils::Id(1))) => "no",
        Some(Value::Id(spa::utils::Id(2))) => "yes",
        _ => "unknown",
    };
    let mut kind = String::new();
    if let Some(Value::Struct(info)) = get(8) {
        let is_kind = |pair: &&[Value]| pair[0] == Value::String("port.type".into());
        if let Some([_, Value::String(found)]) = info.get(1..).unwrap_or_default().chunks_exact(2).find(is_kind) {
            kind = found.clone();
        }
    }
    Some((*part, Port { name: text(4), description: text(5), kind, available: available.into() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(bus: &str, port: [&str; 4]) -> Source {
        let [name, description, kind, available] = port.map(String::from);
        Source { bus: bus.into(), port: Some(Port { name, description, kind, available }), ..Source::default() }
    }

    #[test]
    fn recognises_the_built_in_microphone() {
        let yes = [
            source("pci", ["analog-input-internal-mic", "Internal Microphone", "mic", "unknown"]),
            source("pci", ["[In] Mic1", "Digital Microphone", "mic", "unknown"]),
            source("", ["[In] Mic", "Mic", "mic", "unknown"]),
        ];
        let no = [
            source("pci", ["analog-input-headset-mic", "Headset Microphone", "headset", "yes"]),
            source("pci", ["analog-input-mic", "Microphone", "mic", "unknown"]),
            source("pci", ["[In] Mic2", "Stereo Microphone", "mic", "yes"]),
            source("pci", ["analog-input-linein", "Line In", "line", "no"]),
            source("usb", ["analog-input-internal-mic", "Internal Microphone", "mic", "unknown"]),
            source("bluetooth", ["headset-input", "Headset", "headset", "unknown"]),
            Source::default(),
        ];
        assert!(yes.iter().all(Source::is_built_in));
        assert!(!no.iter().any(Source::is_built_in));
    }

    #[test]
    fn a_change_of_rate_loses_nothing() {
        let capture = Capture::new();
        capture.arrived(&vec![0.1; 9_600], 2, 48_000); // 0.1 s, stereo
        assert!(capture.resampled().samples.len() > 1_000);
        capture.arrived(&vec![0.1; 4_410], 1, 44_100); // 0.1 s, mono
        let mut done = capture.resampled();
        let Done { resampler, samples } = &mut *done;
        resampler.take().unwrap().1.finish(samples);
        assert!((3_195..=3_205).contains(&samples.len()), "{}", samples.len());
        assert!(capture.incoming.lock().unwrap().hearing.is_hearing(Duration::ZERO));
    }
}
