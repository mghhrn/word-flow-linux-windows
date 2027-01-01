//! The only network code in Word Flow. It runs when the user clicks Download, and talks to Hugging Face and the
//! servers it redirects to.
#![forbid(unsafe_code)]

mod download;
mod install;

pub use download::HttpDownloader;
pub use install::PackFolder;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

/// A name in `folder` that nothing else uses.
fn unique(folder: PathBuf, extension: &str) -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let number = COUNTER.fetch_add(1, Ordering::Relaxed);
    folder.join(format!("{}-{number}.{extension}", std::process::id()))
}
