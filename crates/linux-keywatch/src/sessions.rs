//! Asks logind who is sitting at the computer.

use std::ffi::{c_char, c_int, c_void};
use std::io;
use std::os::fd::RawFd;
use std::ptr;

/// Who may use the service.
pub trait Sessions {
    /// Whether this user has a session at this computer that is active now: not remote, and not switched away.
    fn is_active(&self, uid: u32) -> bool;
    /// Becomes readable when a session changes.
    fn changes(&self) -> Option<RawFd>;
    /// Called after that.
    fn seen(&self) {}
}

#[allow(unsafe_code)]
#[link(name = "systemd")]
unsafe extern "C" {
    fn sd_uid_get_sessions(uid: libc::uid_t, require_active: c_int, sessions: *mut *mut *mut c_char) -> c_int;
    fn sd_session_is_remote(session: *const c_char) -> c_int;
    fn sd_session_get_seat(session: *const c_char, seat: *mut *mut c_char) -> c_int;
    fn sd_login_monitor_new(category: *const c_char, monitor: *mut *mut c_void) -> c_int;
    fn sd_login_monitor_get_fd(monitor: *mut c_void) -> c_int;
    fn sd_login_monitor_flush(monitor: *mut c_void) -> c_int;
}

/// Lives as long as the service, so nothing is ever freed.
pub struct Logind {
    monitor: *mut c_void,
}

impl Logind {
    #[allow(unsafe_code)]
    pub fn new() -> io::Result<Logind> {
        let mut monitor = ptr::null_mut();
        // SAFETY: a constant string, and a place for the result.
        let result = unsafe { sd_login_monitor_new(c"session".as_ptr(), &mut monitor) };
        if result < 0 { Err(io::Error::from_raw_os_error(-result)) } else { Ok(Logind { monitor }) }
    }
}

impl Sessions for Logind {
    #[allow(unsafe_code)]
    fn is_active(&self, uid: u32) -> bool {
        let mut list: *mut *mut c_char = ptr::null_mut();
        let mut found = false;
        // SAFETY: logind fills in a list of that many strings. The list, each string and each seat are ours to free.
        unsafe {
            let count = sd_uid_get_sessions(uid, 1, &mut list);
            for i in 0..count.max(0) as usize {
                let session = *list.add(i);
                let has_seat = sd_session_get_seat(session, ptr::null_mut()) >= 0;
                found |= has_seat && sd_session_is_remote(session) == 0;
                libc::free(session.cast());
            }
            libc::free(list.cast());
        }
        found
    }

    #[allow(unsafe_code)]
    fn changes(&self) -> Option<RawFd> {
        // SAFETY: the monitor was made by `new` and lives as long as `self`.
        let fd = unsafe { sd_login_monitor_get_fd(self.monitor) };
        (fd >= 0).then_some(fd)
    }

    #[allow(unsafe_code)]
    fn seen(&self) {
        // SAFETY: as above.
        unsafe { sd_login_monitor_flush(self.monitor) };
    }
}
