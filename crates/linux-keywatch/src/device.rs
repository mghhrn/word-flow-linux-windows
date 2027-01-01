//! One keyboard, opened for reading only. It is never grabbed, so a fault here cannot block typing.

use crate::keys;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

const KEY_BYTES: usize = 96; // KEY_CNT / 8
const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const SYN_DROPPED: u16 = 3;

pub struct Keyboard {
    pub path: PathBuf,
    file: File,
}

pub enum Input {
    Key {
        code: u16,
        is_down: bool,
    },
    /// The system skipped events because nobody read them in time.
    Lost,
}

impl Keyboard {
    /// `None` for devices that are not keyboards, such as mice.
    pub fn open(path: &Path) -> io::Result<Option<Keyboard>> {
        let file = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC).open(path)?;
        let keyboard = Keyboard { path: path.into(), file };
        // EVIOCGBIT(EV_KEY): the keys this device has.
        let keys = keyboard.bits(0x20 + u32::from(EV_KEY))?;
        let is_keyboard = has(&keys, keys::A) || (0..768).any(|code| keys::may_be_held(code) && has(&keys, code));
        Ok(is_keyboard.then_some(keyboard))
    }

    pub fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    /// Whether a key is down right now, from the keyboard itself.
    pub fn is_down(&self, code: u16) -> bool {
        // EVIOCGKEY
        self.bits(0x18).is_ok_and(|keys| has(&keys, code))
    }

    /// Everything that happened since the last time. An error means that the keyboard is gone.
    pub fn read(&self) -> io::Result<Vec<Input>> {
        const SIZE: usize = size_of::<libc::input_event>();
        let mut buffer = [0u8; 64 * SIZE];
        let mut inputs = Vec::new();
        loop {
            let count = match (&self.file).read(&mut buffer) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(inputs),
                Err(error) => return Err(error),
            };
            for event in buffer[..count].chunks_exact(SIZE) {
                // The time comes first. Then kind, code and value: 2, 2 and 4 bytes.
                let end = &event[SIZE - 8..];
                let kind = u16::from_ne_bytes([end[0], end[1]]);
                let code = u16::from_ne_bytes([end[2], end[3]]);
                let value = i32::from_ne_bytes([end[4], end[5], end[6], end[7]]);
                match (kind, value) {
                    (EV_KEY, 0 | 1) => inputs.push(Input::Key { code, is_down: value == 1 }), // 2 is key repeat
                    (EV_SYN, _) if code == SYN_DROPPED => inputs.push(Input::Lost),
                    _ => {}
                }
            }
        }
    }

    /// Asks the keyboard for one bit per key. `number` selects the question.
    #[allow(unsafe_code)]
    fn bits(&self, number: u32) -> io::Result<[u8; KEY_BYTES]> {
        let mut bits = [0u8; KEY_BYTES];
        let request = libc::_IOR::<[u8; KEY_BYTES]>(u32::from(b'E'), number);
        // SAFETY: the request names the size of `bits`, and the kernel writes at most that much.
        let result = unsafe { libc::ioctl(self.fd(), request, bits.as_mut_ptr()) };
        if result < 0 { Err(io::Error::last_os_error()) } else { Ok(bits) }
    }
}

fn has(bits: &[u8; KEY_BYTES], code: u16) -> bool {
    bits.get(usize::from(code / 8)).is_some_and(|byte| byte & (1 << (code % 8)) != 0)
}
