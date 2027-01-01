#[cfg(target_os = "linux")]
fn main() -> gtk::glib::ExitCode {
    wordflow_linux_app::window::run()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("This is the Linux app.");
}
