//! Word Flow for Windows. The modules without `cfg` decide things and run anywhere, so their tests do too.

pub mod apps;
pub mod built_in;
pub mod formats;
pub mod keycodes;
pub mod shape;
pub mod watch;

#[cfg(windows)]
pub mod app;
#[cfg(windows)]
pub mod candidates;
#[cfg(windows)]
pub mod clipboard;
#[cfg(windows)]
pub mod console;
#[cfg(windows)]
pub mod focus;
#[cfg(windows)]
pub mod guard;
#[cfg(windows)]
pub mod hook;
#[cfg(windows)]
pub mod inserter;
#[cfg(windows)]
pub mod instance;
#[cfg(windows)]
pub mod login;
#[cfg(windows)]
pub mod microphone;
#[cfg(windows)]
pub mod overlay;
#[cfg(windows)]
pub mod picker;
#[cfg(windows)]
pub mod reading;
#[cfg(windows)]
pub mod report;
#[cfg(windows)]
pub mod settings;
#[cfg(windows)]
pub mod setup;
#[cfg(windows)]
pub mod tray;
#[cfg(windows)]
pub mod ui;
#[cfg(windows)]
pub mod win;

pub const APP_ID: &str = "io.github.mghhrn.wordflow";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
