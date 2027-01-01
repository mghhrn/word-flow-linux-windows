#![deny(unsafe_code)]

#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    use std::path::Path;
    use wordflow_keywatch::{SOCKET, service::Service, sessions::Logind};
    Service::new(Path::new(SOCKET), Path::new("/dev/input"), Logind::new()?)?.run()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("This service is for Linux.");
}
