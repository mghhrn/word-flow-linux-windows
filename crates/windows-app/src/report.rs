//! The report that can be copied and sent. It never holds dictated text, word hints, window titles, the name of the user
//! or the name of the computer, and it is never sent by itself.

use crate::built_in::Source;
use crate::win::{program_folder, registry_number, registry_text};
use crate::{APP_ID, VERSION, hook, microphone};
use std::fmt::Write;
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Globalization::{LCIDToLocaleName, LOCALE_ALLOW_NEUTRAL_NAMES};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
use windows::Win32::Security::Authentication::Identity::{GetUserNameExW, NameDisplay};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, GetKeyboardLayoutList, HKL};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
use windows::core::{BOOL, PWSTR};
use wordflow_core::catalogue::{Catalogue, FALLBACK_LANGUAGE};
use wordflow_core::report::remove_names;
use wordflow_core::speech::SpeechModel;
use wordflow_engine::speed;

/// Adds a line. Writing to a string cannot fail.
macro_rules! line {
    ($text:expr, $($part:tt)*) => { let _ = writeln!($text, $($part)*); };
}

/// `live` is what the running app knows. Measures the speed, which takes some seconds.
pub fn write(live: Option<&str>) -> String {
    let mut text = String::new();
    computer(&mut text);
    keyboards(&mut text);
    microphones(&mut text);
    line!(text, "\nWORD FLOW NOW");
    text.push_str(live.unwrap_or("Not running.\n"));
    speed(&mut text);
    without_names(&text)
}

fn or_unknown(text: Option<String>) -> String {
    text.map(|text| text.trim().to_string()).filter(|text| !text.is_empty()).unwrap_or("unknown".into())
}

fn computer(text: &mut String) {
    const WINDOWS: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let about = |key: &str, name: &str| or_unknown(registry_text(HKEY_LOCAL_MACHINE, key, name));
    let build = about(WINDOWS, "CurrentBuildNumber");
    // Windows 11 still calls itself 10 here.
    let system = if build.parse::<u32>().is_ok_and(|build| build >= 22_000) { "Windows 11" } else { "Windows 10" };
    line!(text, "WORD FLOW TEST REPORT {VERSION}");
    line!(
        text,
        "System: {system} {} {}, build {build}.{}",
        about(WINDOWS, "EditionID"),
        about(WINDOWS, "DisplayVersion"),
        registry_number(HKEY_LOCAL_MACHINE, WINDOWS, "UBR").unwrap_or_default()
    );
    let maker = r"HARDWARE\DESCRIPTION\System\BIOS";
    line!(text, "Computer: {} {}", about(maker, "SystemManufacturer"), about(maker, "SystemProductName"));
    let processor = about(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0", "ProcessorNameString");
    let count = std::thread::available_parallelism().map_or(0, |count| count.get());
    line!(text, "Processor: {processor}, {count} threads");

    let mut memory = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let mut power = SYSTEM_POWER_STATUS::default();
    // SAFETY: both structures are complete.
    let is_remote = unsafe {
        let _ = GlobalMemoryStatusEx(&mut memory);
        let _ = GetSystemPowerStatus(&mut power);
        GetSystemMetrics(SM_REMOTESESSION) != 0
    };
    line!(text, "Memory: {:.0} GB", memory.ullTotalPhys as f64 / 1e9);
    let plugged = match power.ACLineStatus {
        0 => "battery",
        1 => "plugged in",
        _ => "unknown",
    };
    line!(text, "Power: {plugged}{}", if power.SystemStatusFlag == 1 { ", energy saver on" } else { "" });
    for (width, height, scale) in monitors() {
        line!(text, "Monitor: {width}x{height}, scale {scale} %");
    }
    if is_remote {
        line!(text, "Used from another computer");
    }
}

fn monitors() -> Vec<(i32, i32, u32)> {
    unsafe extern "system" fn add(monitor: HMONITOR, _: HDC, area: *mut RECT, found: LPARAM) -> BOOL {
        // SAFETY: Windows hands over a valid area, and `found` points to the list below.
        unsafe {
            let (mut dpi, mut same) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
            let size = ((*area).right - (*area).left, (*area).bottom - (*area).top, dpi * 100 / 96);
            (*(found.0 as *mut Vec<(i32, i32, u32)>)).push(size);
        }
        true.into()
    }
    let mut found = Vec::new();
    // SAFETY: the list outlives the call.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut found as isize)) };
    found
}

fn keyboards(text: &mut String) {
    line!(text, "\nKEYBOARD");
    let mut layouts = vec![HKL::default(); 32];
    // SAFETY: the size is that of the list.
    let (count, current) = unsafe { (GetKeyboardLayoutList(Some(&mut layouts)), GetKeyboardLayout(0)) };
    layouts.truncate(count.max(0) as usize);
    for layout in layouts {
        let number = layout.0 as usize as u32;
        let mut name = [0u16; 85];
        // SAFETY: only looks up a name.
        unsafe { LCIDToLocaleName(number & 0xFFFF, Some(&mut name), LOCALE_ALLOW_NEUTRAL_NAMES) };
        line!(
            text,
            "{} ({number:08X}){}{}",
            crate::win::text(&name),
            if hook::uses_alt_gr(layout) { ", uses AltGr" } else { "" },
            if layout == current { ", active" } else { "" }
        );
    }
}

fn microphones(text: &mut String) {
    line!(text, "\nMICROPHONES");
    let system = microphone::system_source().map(|source| source.id);
    for source in microphone::sources() {
        let is_built_in = if source.is_built_in() { ": BUILT IN" } else { "" };
        let is_system = if Some(&source.id) == system.as_ref() { ", used by Windows" } else { "" };
        line!(text, "{}{is_built_in}{is_system}", source.name);
        let Source { bus, connection, is_array, .. } = &source;
        line!(text, "   bus {bus}, form {}, connection {connection:?}, array {is_array}", source.kind());
    }
    line!(text, "Blocked by the privacy settings: {}", microphone::is_blocked());
}

fn speed(text: &mut String) {
    line!(text, "\nSPEED, 11 s of speech");
    let folder = program_folder();
    let Some(samples) = speed::recording(&folder.join(r"test\jfk.wav")) else {
        line!(text, "The test recording is missing.");
        return;
    };
    let pack = Catalogue::shared().pack_containing(FALLBACK_LANGUAGE).expect("English is there");
    let codes = pack.languages.iter().map(|language| language.code.clone()).collect();
    let model = SpeechModel { id: pack.id.clone(), file: folder.join("models").join(pack.file_name()), codes };
    let available = std::thread::available_parallelism().map_or(1, |count| count.get());
    for threads in [1, 2, 4, 6].into_iter().filter(|threads| *threads <= available) {
        match speed::measure(&model, &folder.join(r"models\silero_vad.onnx"), &samples, threads) {
            Ok(speed) => {
                line!(
                    text,
                    "{threads} threads: {} ms, at worst {} ms, model loaded in {} ms",
                    speed.median.as_millis(),
                    speed.worst.as_millis(),
                    speed.load.as_millis()
                );
            }
            Err(error) => {
                line!(text, "{threads} threads: {error}");
            }
        }
    }
}

/// Device names can hold the name of a person ("Anna's headphones").
fn without_names(text: &str) -> String {
    let mut person = vec![0u16; 256];
    let mut size = person.len() as u32;
    // SAFETY: the size is that of the buffer.
    unsafe { GetUserNameExW(NameDisplay, Some(PWSTR(person.as_mut_ptr())), &mut size) };
    let person = crate::win::text(&person);
    let mut names: Vec<String> = person.split_whitespace().map(String::from).collect();
    names.extend(["USERNAME", "COMPUTERNAME", "USERDOMAIN"].iter().filter_map(|name| std::env::var(name).ok()));
    remove_names(text, &names, APP_ID)
}
