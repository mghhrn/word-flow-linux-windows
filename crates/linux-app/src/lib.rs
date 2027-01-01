//! Word Flow for Linux.
#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

pub mod accessibility;
pub mod clipboard;
pub mod inserter;
pub mod keys;
pub mod microphone;
pub mod probe;
pub mod report;
pub mod shell;
pub mod window;

pub const APP_ID: &str = "io.github.mghhrn.wordflow";
/// Models and the public test recording, installed with the app.
pub const DATA: &str = "/usr/share/word-flow";
