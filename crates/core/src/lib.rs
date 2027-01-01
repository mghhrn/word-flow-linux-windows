//! Word Flow's logic that is the same on every system: no windows, no devices, no network, and no files except in
//! `settings_file`. Everything a system has to provide sits behind a trait.
#![forbid(unsafe_code)]

pub mod audio;
pub mod capsule;
pub mod catalogue;
pub mod choices;
pub mod dictation;
pub mod hold_key;
pub mod insertion;
pub mod joiner;
pub mod languages;
pub mod listing;
pub mod report;
pub mod settings;
pub mod settings_file;
pub mod shortcut;
pub mod sounds;
pub mod speech;
pub mod splitter;
