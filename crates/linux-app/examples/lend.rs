//! Developer tool: lends the clipboard once without pressing anything, and says what was noticed.
//! lend [seconds to go on offering what was restored]

#[cfg(target_os = "linux")]
fn main() {
    let clipboard = wordflow_linux_app::clipboard::Clipboard::connect().expect("XWayland");
    let receipt = clipboard.lend("a test, سلام", || true);
    println!("{receipt:#?}");
    let seconds = std::env::args().nth(1).and_then(|text| text.parse().ok()).unwrap_or(0);
    std::thread::sleep(std::time::Duration::from_secs(seconds));
}

#[cfg(not(target_os = "linux"))]
fn main() {}
