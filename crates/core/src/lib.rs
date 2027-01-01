//! Word Flow's logic that is the same on every system: no windows, no devices, no files, no network.
//! Everything a system has to provide sits behind a trait.
#![forbid(unsafe_code)]

pub mod audio;
pub mod catalogue;
pub mod dictation;
pub mod hold_key;
pub mod insertion;
pub mod joiner;
pub mod languages;
pub mod settings;
pub mod speech;
pub mod splitter;
