// Without this, Windows would open a console beside the app.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    use wordflow_windows_app::{app, console, guard, instance, report};

    guard::no_crash_reports();
    match std::env::args().nth(1).as_deref() {
        Some("--report") => console::print(&report::write(instance::ask_running().as_deref())),
        Some("--version") => console::print(&format!("Word Flow {}\n", wordflow_windows_app::VERSION)),
        // For the installer, before it replaces files, and for the uninstaller.
        Some("--quit") => instance::quit_running(),
        Some("--forget") => {
            instance::quit_running();
            wordflow_windows_app::login::set(false);
            guard::forget();
        }
        Some("--background") => app::run(true),
        _ => app::run(false),
    }
}

#[cfg(not(windows))]
fn main() {
    println!("This is the Windows app.");
}
