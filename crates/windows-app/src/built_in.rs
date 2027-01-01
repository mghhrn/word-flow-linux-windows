//! Which microphone is part of the computer. Judged by properties, never by the name of the product.

/// How Windows says a microphone is connected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Connection {
    Socket,
    /// Cannot be unplugged.
    Integrated,
    #[default]
    Unknown,
}

/// A microphone as Windows describes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Source {
    /// Stays the same when it is plugged in again.
    pub id: String,
    pub name: String,
    /// "HDAUDIO", "INTELAUDIO", "ACP", "USB", "BTHHFENUM" and so on.
    pub bus: String,
    /// EndpointFormFactor in mmdeviceapi.h.
    pub form_factor: Option<u32>,
    pub connection: Connection,
    /// Several microphones in one, as in most laptops.
    pub is_array: bool,
}

const LINE_LEVEL: u32 = 2;
const MICROPHONE: u32 = 4;
const UNKNOWN: u32 = 10;

impl Source {
    /// Form factor and bus decide. On many laptops the headset socket sits on the same sound card, so the kind of
    /// connection decides between the two.
    pub fn is_built_in(&self) -> bool {
        let bus = self.bus.to_uppercase();
        // Bluetooth, USB, network and virtual devices are never part of the computer.
        // "ACP" is AMD's audio coprocessor, and also covers "ACPI".
        let is_internal_bus = ["HDAUDIO", "INTELAUDIO", "PCI", "ACP", "SOUNDWIRE", "SDCA", "AMDAUDIO", "QCAUDIO"]
            .iter()
            .any(|name| bus.starts_with(name));
        // Recent sound cards number their own buses, such as {6994AD04-…}.
        let is_sound_card = is_internal_bus || bus.starts_with("{6994AD04");
        let may_be = self.form_factor == Some(MICROPHONE) || (self.form_factor == Some(UNKNOWN) && self.is_array);
        is_sound_card && may_be && (self.is_array || self.connection != Connection::Socket)
    }

    /// What the speakers play, offered as if it were a microphone. Windows names these only by name.
    pub fn is_loopback(&self) -> bool {
        let name = self.name.to_lowercase();
        self.form_factor != Some(MICROPHONE)
            && ["stereo mix", "stereomix", "what u hear", "wave out mix", "loopback"].iter().any(|it| name.contains(it))
    }

    pub fn kind(&self) -> &'static str {
        match self.form_factor {
            Some(LINE_LEVEL) => "line",
            Some(3) => "headphones",
            Some(MICROPHONE) => "microphone",
            Some(5) => "headset",
            Some(0) => "network",
            _ => "other",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(bus: &str, form_factor: u32, connection: Connection, is_array: bool) -> Source {
        Source { bus: bus.into(), form_factor: Some(form_factor), connection, is_array, ..Source::default() }
    }

    #[test]
    fn recognises_the_built_in_microphone() {
        use Connection::{Integrated, Socket, Unknown};
        let yes = [
            source("HDAUDIO", 4, Integrated, false),
            source("HDAUDIO", 4, Unknown, true),
            source("INTELAUDIO", 4, Unknown, true),
            source("{6994AD04-93EF-11D0-A3CC-00A0C9223196}", 4, Integrated, true),
            source("SOUNDWIRE", 10, Unknown, true),
            source("ACP", 4, Integrated, true), // an HP Victus 15 with an AMD Ryzen 5 8645HS
        ];
        let no = [
            source("HDAUDIO", 4, Socket, false), // the microphone socket of a desktop computer
            source("HDAUDIO", 5, Socket, false), // a headset in the same sound card
            source("HDAUDIO", 2, Socket, false),
            source("USB", 4, Integrated, false),
            source("USB", 4, Unknown, true), // a webcam
            source("BTHHFENUM", 5, Unknown, false),
            source("SWD", 4, Unknown, false),
            Source::default(),
        ];
        assert!(yes.iter().all(Source::is_built_in));
        assert!(!no.iter().any(Source::is_built_in));
    }

    #[test]
    fn sound_of_the_speakers_is_no_microphone() {
        let named =
            |name: &str, form_factor| Source { name: name.into(), form_factor: Some(form_factor), ..Source::default() };
        assert!(named("Stereo Mix (Realtek Audio)", 10).is_loopback());
        assert!(!named("Microphone Array (Realtek Audio)", 4).is_loopback());
        assert!(!named("Loopback microphone", 4).is_loopback());
    }
}
