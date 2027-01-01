//! Word Flow's key service. It can read every keyboard, so what it may say is kept to a few words:
//!
//! - the hold key went down, and whether another modifier was down; the hold key went up
//! - during a hold, once: another key was pressed (never which one), or Escape was
//! - the user typed something: once, and only after the app asked
//! - while Settings records a new hold key: one key, and only if it is not used for typing
//!
//! `watch` decides what is said and makes no system calls. `service` connects it to the keyboards and to the app.
#![deny(unsafe_code)]

pub mod keys;
pub mod watch;

#[cfg(target_os = "linux")]
mod device;
#[cfg(target_os = "linux")]
pub mod service;
#[cfg(target_os = "linux")]
pub mod sessions;

/// Where the app finds the service.
pub const SOCKET: &str = "/run/word-flow/keywatch.sock";
