//! Records through WASAPI, and knows which microphones there are. A device is open only while recording, so the
//! microphone sign of Windows tells the truth.

use crate::built_in::{Connection, Source};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use windows::Win32::Devices::FunctionDiscovery::{PKEY_Device_EnumeratorName, PKEY_Device_FriendlyName};
use windows::Win32::Foundation::{ERROR_NOT_FOUND, PROPERTYKEY, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AudioSessionStateExpired,
    DEVICE_STATE_ACTIVE, IAudioCaptureClient, IAudioClient, IConnector, IDeviceTopology, IMMDevice,
    IMMDeviceEnumerator, IPart, MMDeviceEnumerator, PKEY_AudioEndpoint_FormFactor, PKEY_AudioEndpoint_JackSubType,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eCapture, eConsole,
};
use windows::Win32::Media::KernelStreaming::{
    IKsJackDescription, KSJACK_DESCRIPTION, ePortConnBothIntegratedAndJack, ePortConnIntegratedDevice, ePortConnJack,
};
use windows::Win32::System::Com::StructuredStorage::{PropVariantToStringAlloc, PropVariantToUInt32};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, STGM_READ,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::core::{Error, GUID, HRESULT, Interface, Result};
use wordflow_core::audio::{AudioRecording, Capture, Microphone, RecorderError};

use crate::win::{Handle, registry_text};

/// KSNODETYPE_MICROPHONE_ARRAY.
const ARRAY: GUID = GUID::from_u128(0xdff21be5_f70f_11d0_b917_00a0c9223196);
/// The kinds of numbers in which sound arrives: whole ones and fractions.
const WHOLE: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
const FRACTIONS: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

/// An open microphone must deliver within this time, or it has gone away without a word.
const QUIET_TOO_LONG: u32 = 1000;

struct Running {
    capture: Arc<Capture>,
    stop: Arc<Handle>,
    closed: mpsc::Receiver<()>,
}

#[derive(Default)]
pub struct WasapiRecorder {
    running: Mutex<Option<Running>>,
    /// The microphone of the last recording, for the report.
    used: Arc<Mutex<Option<String>>>,
}

impl WasapiRecorder {
    pub fn last_used(&self) -> Option<String> {
        self.used.lock().unwrap().clone()
    }

    /// Whether the microphone is open now, or opening.
    pub fn is_open(&self) -> bool {
        self.running.lock().unwrap().is_some()
    }

    fn close(&self) -> Option<Arc<Capture>> {
        let running = self.running.lock().unwrap().take()?;
        // SAFETY: the event exists as long as this value.
        let _ = unsafe { SetEvent(running.stop.0) };
        let _ = running.closed.recv_timeout(Duration::from_secs(1));
        Some(running.capture)
    }

    fn current(&self) -> Option<Arc<Capture>> {
        self.running.lock().unwrap().as_ref().map(|running| running.capture.clone())
    }
}

impl AudioRecording for WasapiRecorder {
    fn start(&self, microphone: &Microphone) -> std::result::Result<(), RecorderError> {
        self.close();
        // SAFETY: an event without a name that is set once.
        let stop = unsafe { CreateEventW(None, true, false, None) }.map_err(|_| RecorderError::CannotStart)?;
        let stop = Arc::new(Handle(stop));
        let capture = Arc::new(Capture::default());
        let (opened, is_open) = mpsc::channel();
        let (closing, closed) = mpsc::channel();
        let job = (microphone.clone(), capture.clone(), stop.clone(), self.used.clone());
        thread::Builder::new()
            .name("microphone".into())
            .spawn(move || {
                let (microphone, capture, stop, used) = job;
                record(&microphone, &capture, &stop, &used, &opened);
                let _ = closing.send(());
            })
            .map_err(|_| RecorderError::CannotStart)?;
        *self.running.lock().unwrap() = Some(Running { capture, stop, closed });
        let result = is_open.recv_timeout(Duration::from_secs(3)).unwrap_or(Err(RecorderError::CannotStart));
        if result.is_err() {
            self.close();
        }
        result
    }

    fn so_far(&self) -> Vec<f32> {
        self.current().map(|capture| capture.so_far()).unwrap_or_default()
    }

    fn stop(&self) -> Vec<f32> {
        self.close().map(|capture| capture.finish()).unwrap_or_default()
    }

    fn cancel(&self) {
        self.close();
    }

    fn level(&self) -> f32 {
        self.current().map_or(0.0, |capture| capture.level())
    }

    fn is_hearing(&self) -> bool {
        self.current().is_some_and(|capture| capture.is_hearing())
    }
}

type Opened = Sender<std::result::Result<(), RecorderError>>;

/// Records until `stop` is set. If the microphone goes away or changes, continues with the one that is there now.
fn record(microphone: &Microphone, capture: &Capture, stop: &Handle, used: &Mutex<Option<String>>, opened: &Opened) {
    // SAFETY: COM stays ready for the life of this thread.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let mut is_first = true;
    let mut attempts = 0;
    loop {
        let heard = open(microphone, used).and_then(|stream| {
            if std::mem::take(&mut is_first) {
                let _ = opened.send(Ok(()));
            }
            attempts = 0;
            stream.listen(capture, stop)
        });
        match heard {
            Ok(()) => return,
            Err(error) if is_first => {
                let is_missing = error.code() == HRESULT::from_win32(ERROR_NOT_FOUND.0);
                let _ =
                    opened.send(Err(if is_missing { RecorderError::NoMicrophone } else { RecorderError::CannotStart }));
                return;
            }
            // Windows needs a moment to settle on another device.
            Err(_) => attempts += 1,
        }
        // SAFETY: the event exists until this function ends.
        if unsafe { WaitForMultipleObjects(&[stop.0], false, (100 * attempts).min(1000)) } == WAIT_OBJECT_0 {
            return;
        }
    }
}

struct Stream {
    client: IAudioClient,
    sound: IAudioCaptureClient,
    arrived: Handle,
    format: Format,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Format {
    channels: usize,
    rate: u32,
    /// Of one number in one channel.
    bytes: usize,
    is_fraction: bool,
}

fn open(microphone: &Microphone, used: &Mutex<Option<String>>) -> Result<Stream> {
    // SAFETY: COM is ready on this thread. What Windows allocates for the format is freed after its last use.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let chosen = match microphone {
            Microphone::System => None,
            _ => choose(&list(&devices)?, microphone).map(|source| source.id),
        };
        let device = match chosen {
            Some(id) => devices.GetDevice(&windows::core::HSTRING::from(id))?,
            None => devices.GetDefaultAudioEndpoint(eCapture, eConsole)?,
        };
        *used.lock().unwrap() = Some(describe(&device).name);
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let wanted = client.GetMixFormat()?;
        let format = read_format(wanted);
        // 0.1 s of room. Windows calls every 10 ms.
        let started =
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, 1_000_000, 0, wanted, None);
        CoTaskMemFree(Some(wanted.cast_const().cast()));
        started?;
        let arrived = Handle(CreateEventW(None, false, false, None)?);
        client.SetEventHandle(arrived.0)?;
        let sound = client.GetService()?;
        client.Start()?;
        Ok(Stream { client, sound, arrived, format })
    }
}

/// # Safety
/// `format` must come from Windows.
unsafe fn read_format(format: *const WAVEFORMATEX) -> Format {
    // SAFETY: the longer structure is there when the tag says so. Both may lie at odd addresses, so they are copied.
    unsafe {
        let basic = format.read_unaligned();
        let kind = match basic.wFormatTag {
            0xFFFE => format.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned().SubFormat,
            3 => FRACTIONS,
            _ => WHOLE,
        };
        Format {
            channels: basic.nChannels.into(),
            rate: basic.nSamplesPerSec,
            bytes: usize::from(basic.wBitsPerSample) / 8,
            is_fraction: kind == FRACTIONS,
        }
    }
}

/// Turns what arrived into numbers from -1 to 1.
fn to_samples(bytes: &[u8], format: Format, samples: &mut Vec<f32>) {
    samples.clear();
    match (format.bytes, format.is_fraction) {
        (4, true) => samples.extend(bytes.as_chunks::<4>().0.iter().map(|four| f32::from_le_bytes(*four))),
        // Whole numbers of two to four bytes, moved to the top of a 32-bit one.
        (size @ 2..=4, false) => samples.extend(bytes.chunks_exact(size).map(|number| {
            let mut four = [0u8; 4];
            four[4 - size..].copy_from_slice(number);
            i32::from_le_bytes(four) as f32 / 2_147_483_648.0
        })),
        _ => {}
    }
}

impl Stream {
    /// Ends well only when `stop` is set.
    fn listen(&self, capture: &Capture, stop: &Handle) -> Result<()> {
        let mut samples = Vec::new();
        // SAFETY: the events exist as long as this value and `stop`.
        let wait = || unsafe { WaitForMultipleObjects(&[stop.0, self.arrived.0], false, QUIET_TOO_LONG) };
        loop {
            let woken = wait();
            self.take(capture, &mut samples)?;
            if woken == WAIT_OBJECT_0 {
                return Ok(());
            }
            if woken.0 != WAIT_OBJECT_0.0 + 1 {
                return Err(Error::from_hresult(HRESULT(AudioSessionStateExpired.0)));
            }
        }
    }

    /// Everything that has arrived. Only copies.
    fn take(&self, capture: &Capture, samples: &mut Vec<f32>) -> Result<()> {
        let Format { channels, rate, bytes, .. } = self.format;
        // SAFETY: the buffer belongs to us between GetBuffer and ReleaseBuffer, and has the announced size.
        unsafe {
            while self.sound.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
                self.sound.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
                let size = frames as usize * channels * bytes;
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                    samples.clear();
                    samples.resize(frames as usize * channels, 0.0);
                } else {
                    to_samples(std::slice::from_raw_parts(data, size), self.format, samples);
                }
                self.sound.ReleaseBuffer(frames)?;
                if !samples.is_empty() {
                    capture.arrived(samples, channels, rate);
                }
            }
        }
        Ok(())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: the microphone closes here, and for good when the client goes.
        let _ = unsafe { self.client.Stop() };
    }
}

/// The microphones that are connected now. Opens none of them.
pub fn sources() -> Vec<Source> {
    on_com_thread(|| {
        // SAFETY: COM is ready on this thread.
        unsafe { list(&CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?) }
    })
}

/// The microphone that Windows uses.
pub fn system_source() -> Option<Source> {
    on_com_thread(|| {
        // SAFETY: as above.
        unsafe {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            Ok(Some(describe(&devices.GetDefaultAudioEndpoint(eCapture, eConsole)?)))
        }
    })
}

/// A microphone that may not be connected now. Windows still knows its name.
pub fn name_of(id: &str) -> Option<String> {
    on_com_thread(|| {
        // SAFETY: as above.
        unsafe {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            Ok(Some(describe(&devices.GetDevice(&windows::core::HSTRING::from(id))?).name))
        }
    })
    .filter(|name| !name.is_empty())
}

/// The thread of the windows uses another kind of COM, which these calls should not depend on.
fn on_com_thread<T: Default + Send>(work: impl FnOnce() -> Result<T> + Send) -> T {
    thread::scope(|scope| {
        let thread = scope.spawn(|| {
            // SAFETY: COM stays ready for the life of this thread.
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            work().unwrap_or_default()
        });
        thread.join().unwrap_or_default()
    })
}

/// The one to record from, or `None` to leave it to Windows.
pub fn choose(sources: &[Source], microphone: &Microphone) -> Option<Source> {
    match microphone {
        Microphone::System => None,
        // Several microphones in one are the usual way to build them in, so those win over a single one.
        Microphone::BuiltIn => {
            sources.iter().filter(|source| source.is_built_in()).max_by_key(|source| source.is_array).cloned()
        }
        Microphone::Device(id) => sources.iter().find(|source| source.id == *id).cloned(),
    }
}

/// # Safety
/// COM must be ready on this thread.
unsafe fn list(devices: &IMMDeviceEnumerator) -> Result<Vec<Source>> {
    // SAFETY: as above.
    unsafe {
        let all = devices.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        let all = (0..all.GetCount()?).filter_map(|index| all.Item(index).ok());
        Ok(all.map(|device| describe(&device)).filter(|source| !source.is_loopback()).collect())
    }
}

/// # Safety
/// COM must be ready on this thread.
unsafe fn describe(device: &IMMDevice) -> Source {
    // SAFETY: as above. What Windows allocates for texts is freed after it was copied.
    unsafe {
        let id = device.GetId().map(|id| {
            let text = id.to_string().unwrap_or_default();
            CoTaskMemFree(Some(id.0.cast()));
            text
        });
        let store = device.OpenPropertyStore(STGM_READ).ok();
        let text = |key| store.as_ref().and_then(|store| property_text(store, key)).unwrap_or_default();
        let number = |key| {
            let value = store.as_ref()?.GetValue(key).ok()?;
            (!value.is_empty()).then(|| PropVariantToUInt32(&value).ok())?
        };
        Source {
            id: id.unwrap_or_default(),
            name: text(&PKEY_Device_FriendlyName),
            bus: text(&PKEY_Device_EnumeratorName),
            form_factor: number(&PKEY_AudioEndpoint_FormFactor),
            connection: connection(device).unwrap_or_default(),
            is_array: text(&PKEY_AudioEndpoint_JackSubType).eq_ignore_ascii_case(&format!("{{{ARRAY:?}}}")),
        }
    }
}

/// # Safety
/// COM must be ready on this thread.
unsafe fn property_text(store: &IPropertyStore, key: *const PROPERTYKEY) -> Option<String> {
    // SAFETY: as above.
    unsafe {
        let value = store.GetValue(key).ok()?;
        let allocated = PropVariantToStringAlloc(&value).ok()?;
        let text = allocated.to_string().ok();
        CoTaskMemFree(Some(allocated.0.cast()));
        text
    }
}

/// Asks the sound card whether this is a socket or a part of the computer. This does not open the microphone.
///
/// # Safety
/// COM must be ready on this thread.
unsafe fn connection(device: &IMMDevice) -> Result<Connection> {
    // SAFETY: as above.
    unsafe {
        let topology: IDeviceTopology = device.Activate(CLSCTX_ALL, None)?;
        let other_side: IConnector = topology.GetConnector(0)?.GetConnectedTo()?;
        let mut jack: Option<IKsJackDescription> = None;
        other_side.cast::<IPart>()?.Activate(CLSCTX_ALL.0, &IKsJackDescription::IID, Some((&raw mut jack).cast()))?;
        let jack = jack.ok_or_else(Error::empty)?;
        if jack.GetJackCount()? == 0 {
            return Ok(Connection::Unknown);
        }
        let mut about = KSJACK_DESCRIPTION::default();
        jack.GetJackDescription(0, &mut about)?;
        Ok(match about.PortConnection {
            kind if kind == ePortConnJack => Connection::Socket,
            kind if kind == ePortConnIntegratedDevice || kind == ePortConnBothIntegratedAndJack => {
                Connection::Integrated
            }
            _ => Connection::Unknown,
        })
    }
}

/// Whether the privacy settings of Windows keep apps like this one from using microphones.
pub fn is_blocked() -> bool {
    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";
    let denies = |root, key: &str| registry_text(root, key, "Value").is_some_and(|value| value == "Deny");
    let desktop_apps = format!(r"{KEY}\NonPackaged");
    denies(HKEY_LOCAL_MACHINE, KEY) || denies(HKEY_CURRENT_USER, KEY) || denies(HKEY_CURRENT_USER, &desktop_apps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_number_becomes_the_same_sound() {
        let mut samples = Vec::new();
        let format = |bytes, is_fraction| Format { channels: 1, rate: 48_000, bytes, is_fraction };
        to_samples(&[0.5f32, -1.0].map(f32::to_le_bytes).concat(), format(4, true), &mut samples);
        assert_eq!(samples, [0.5, -1.0]);
        to_samples(&[0x4000i16, i16::MIN].map(i16::to_le_bytes).concat(), format(2, false), &mut samples);
        assert_eq!(samples, [0.5, -1.0]);
        to_samples(&[0, 0, 0x40, 0, 0, 0x80], format(3, false), &mut samples);
        assert_eq!(samples, [0.5, -1.0]);
        to_samples(&[0x4000_0000i32, i32::MIN].map(i32::to_le_bytes).concat(), format(4, false), &mut samples);
        assert_eq!(samples, [0.5, -1.0]);
    }

    #[test]
    fn the_chosen_microphone_or_the_one_of_windows() {
        let source = |id: &str, bus: &str, is_array| Source {
            id: id.into(),
            bus: bus.into(),
            form_factor: Some(4),
            is_array,
            ..Source::default()
        };
        let all = [source("usb", "USB", false), source("one", "HDAUDIO", false), source("array", "HDAUDIO", true)];
        let chosen = |microphone| choose(&all, &microphone).map(|source| source.id);
        assert_eq!(chosen(Microphone::BuiltIn).as_deref(), Some("array"));
        assert_eq!(chosen(Microphone::System), None);
        assert_eq!(chosen(Microphone::Device("usb".into())).as_deref(), Some("usb"));
        assert_eq!(chosen(Microphone::Device("gone".into())), None);
        assert_eq!(choose(&all[..1], &Microphone::BuiltIn), None);
    }

    /// Whatever microphones the computer has, asking about them must work and open none.
    #[test]
    fn lists_microphones() {
        for source in sources() {
            assert!(!source.id.is_empty() && !source.name.is_empty());
        }
        let _ = (system_source(), is_blocked());
    }
}
