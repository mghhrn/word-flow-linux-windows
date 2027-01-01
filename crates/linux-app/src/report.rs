//! The report that can be copied and sent. It never holds dictated text, window titles, the name of the user or the
//! name of the computer, and it is never sent by itself.

use crate::inserter::Details;
use crate::probe::{Attempt, Log, Probe};
use crate::shell::{self, Shell};
use crate::{APP_ID, microphone};
use gtk::gio;
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::fs;
use std::process::Command;
use std::time::Duration;
use wordflow_core::dictation::Timing;
use wordflow_core::insertion::{InsertionMethod, InsertionResult};
use wordflow_keywatch::keys;

pub fn write(probe: Option<&Probe>, shell: &Shell) -> String {
    let mut text = String::new();
    computer(&mut text);
    parts(&mut text, shell);
    keyboards(&mut text);
    if let Some(probe) = probe {
        let log = probe.log.lock().unwrap();
        holds(&mut text, &log);
        insertion(&mut text, &log);
        microphones(&mut text, probe, &log);
        speed(&mut text, &log);
    }
    without_names(&text)
}

/// Adds a line. Writing to a string cannot fail.
macro_rules! line {
    ($text:expr, $($part:tt)*) => { let _ = writeln!($text, $($part)*); };
}

fn read(file: &str) -> String {
    fs::read_to_string(file).unwrap_or_default().trim().to_string()
}

fn computer(text: &mut String) {
    let system = read("/etc/os-release");
    let system = system.lines().find_map(|line| line.strip_prefix("PRETTY_NAME=")).unwrap_or("unknown");
    line!(text, "WORD FLOW TEST REPORT {}", env!("CARGO_PKG_VERSION"));
    line!(text, "System: {}, Linux {}, {}", system.trim_matches('"'), read("/proc/sys/kernel/osrelease"), ARCH);
    line!(text, "Computer: {} {}", read("/sys/class/dmi/id/sys_vendor"), read("/sys/class/dmi/id/product_name"));
    let processor = read("/proc/cpuinfo");
    let model = processor.lines().find(|line| line.starts_with("model name")).and_then(|line| line.split(": ").nth(1));
    let count = std::thread::available_parallelism().map_or(0, |count| count.get());
    let cores: BTreeSet<String> = (0..count)
        .map(|cpu| read(&format!("/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list")))
        .collect();
    line!(text, "Processor: {}, {} cores, {count} threads", model.unwrap_or("unknown"), cores.len());
    let mode = read("/sys/firmware/acpi/platform_profile");
    let governor = read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor");
    line!(text, "Power: profile {}, governor {}", or_unknown(&mode), or_unknown(&governor));
    let memory = read("/proc/meminfo");
    let memory = memory.split_whitespace().nth(1).and_then(|kb| kb.parse::<f64>().ok()).unwrap_or_default();
    line!(text, "Memory: {:.0} GB", memory / 1e6);
    if let Some(display) = gdk::Display::default() {
        let monitors = display.monitors();
        for monitor in monitors.iter::<gdk::Monitor>().flatten() {
            let size = monitor.geometry();
            line!(text, "Monitor: {}x{}, scale {}", size.width(), size.height(), monitor.scale());
        }
    }
}

const ARCH: &str = std::env::consts::ARCH;

fn or_unknown(text: &str) -> &str {
    if text.is_empty() { "unknown" } else { text }
}

fn parts(text: &mut String, shell: &Shell) {
    line!(text, "\nPARTS");
    let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    line!(text, "Session: {}, {}", or_unknown(&desktop), or_unknown(&session));
    let service = Command::new("systemctl").args(["is-active", "word-flow-keywatch.service"]).output();
    let service = service.map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string()).unwrap_or_default();
    line!(text, "Keyboard service: {}", or_unknown(&service));
    match shell.version() {
        Ok((extension, gnome)) => {
            line!(text, "Desktop extension: {extension}, GNOME Shell {gnome}");
        }
        Err(_) => {
            line!(text, "Desktop extension: {}", extension_state(shell).words());
        }
    }
    let settings = gio::Settings::new("org.gnome.desktop.input-sources");
    line!(text, "Keyboard layouts: {}", settings.value("sources").print(false));
    let layout = shell.focus().map(|focus| focus.layout).unwrap_or_default();
    line!(text, "Layout in use: {}", or_unknown(&layout));
}

/// What GNOME says about the extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtensionState {
    On,
    Off,
    /// Installed, but GNOME looks for extensions only when it starts.
    NeedsLogin,
    /// The system setting that turns all extensions off.
    AllOff,
    Broken,
}

impl ExtensionState {
    pub fn words(self) -> &'static str {
        match self {
            ExtensionState::On => "on",
            ExtensionState::Off => "off",
            ExtensionState::NeedsLogin => "not found yet: log out and back in once",
            ExtensionState::AllOff => "all extensions are turned off in this system",
            ExtensionState::Broken => "could not start",
        }
    }
}

const EXTENSIONS: (&str, &str) = ("org.gnome.Shell.Extensions", "/org/gnome/Shell/Extensions");

pub fn extension_state(shell: &Shell) -> ExtensionState {
    let question = (shell::UUID,).to_variant();
    let Ok(answer) = shell.ask(EXTENSIONS, "GetExtensionInfo", &question) else { return ExtensionState::Broken };
    let about = glib::VariantDict::new(Some(&answer.child_value(0)));
    let Some(state) = about.lookup::<f64>("state").ok().flatten() else { return ExtensionState::NeedsLogin };
    if gio::Settings::new("org.gnome.shell").boolean("disable-user-extensions") {
        return ExtensionState::AllOff;
    }
    match state as i32 {
        1 => ExtensionState::On,
        3 | 4 => ExtensionState::Broken,
        _ => ExtensionState::Off,
    }
}

/// Only after the user clicked "Turn On".
pub fn turn_on_extension(shell: &Shell) {
    let _ = shell.ask(EXTENSIONS, "EnableExtension", &(shell::UUID,).to_variant());
}

/// Which of the keys that could be held each keyboard says it has.
fn keyboards(text: &mut String) {
    line!(text, "\nKEYBOARDS");
    for device in read("/proc/bus/input/devices").split("\n\n") {
        let field = |start: &str| device.lines().find_map(|line| line.strip_prefix(start)).unwrap_or_default();
        let bits = key_bits(field("B: KEY="));
        if !bits.contains(&keys::A) {
            continue;
        }
        let found: Vec<&str> =
            keys::OFFERED.iter().filter(|(code, _)| bits.contains(code)).map(|(_, name)| *name).collect();
        let bus = field("I: ").split_whitespace().next().unwrap_or_default();
        line!(text, "{} ({bus}): {}", field("N: Name="), found.join(", "));
    }
}

/// The kernel writes one number for every 64 keys, the last one first.
fn key_bits(numbers: &str) -> BTreeSet<u16> {
    let words: Vec<u64> =
        numbers.split_whitespace().rev().filter_map(|word| u64::from_str_radix(word, 16).ok()).collect();
    (0..words.len() as u16 * 64).filter(|code| words[usize::from(code / 64)] >> (code % 64) & 1 == 1).collect()
}

pub fn key_name(code: u16) -> String {
    let named = keys::OFFERED.iter().find(|(offered, _)| *offered == code);
    named.map_or_else(|| format!("key {code}"), |(_, name)| name.to_string())
}

fn seconds(time: Duration) -> String {
    format!("{:.2} s", time.as_secs_f64())
}

fn holds(text: &mut String, log: &Log) {
    line!(text, "\nHOLDING THE KEY");
    let mut by_key = BTreeMap::<u16, Vec<Duration>>::new();
    log.holds.iter().for_each(|(key, time)| by_key.entry(*key).or_default().push(*time));
    for (key, times) in by_key {
        let (shortest, longest) = (times.iter().min().copied(), times.iter().max().copied());
        let too_short = times.iter().filter(|time| **time < Duration::from_millis(50)).count();
        line!(
            text,
            "{}: {} holds, {} to {}, {too_short} released within 50 ms",
            key_name(key),
            times.len(),
            seconds(shortest.unwrap_or_default()),
            seconds(longest.unwrap_or_default())
        );
    }
    line!(
        text,
        "Cancelled by a tap, another key or Escape: {}, began with another modifier held: {}, release missed: {}",
        log.cancelled,
        log.shortcuts,
        log.missed_releases
    );
    let pressed: Vec<String> = log
        .keys
        .iter()
        .map(|key| key.map_or("refused or nothing".into(), |key| format!("{} ({key})", key_name(key))))
        .collect();
    line!(text, "Keys tried: {}", if pressed.is_empty() { "none".into() } else { pressed.join(", ") });
}

pub fn method_name(method: Option<InsertionMethod>) -> &'static str {
    match method {
        Some(InsertionMethod::Direct) => "direct",
        Some(InsertionMethod::Paste) => "paste",
        Some(InsertionMethod::PasteInTerminal) => "paste in terminal",
        _ => "none",
    }
}

pub fn result_name(result: InsertionResult) -> &'static str {
    match result {
        InsertionResult::Inserted => "confirmed",
        InsertionResult::Unconfirmed => "sent, no receipt",
        InsertionResult::Secure => "refused, secure field",
        InsertionResult::Ignored => "not taken",
    }
}

fn insertion(text: &mut String, log: &Log) {
    line!(text, "\nINSERTING TEXT");
    for Attempt { number, details, result, took, seen } in &log.attempts {
        let Details { focus, method, added_space, receipt, problem } = details;
        let seen = match seen {
            Some(true) => "CORRECT",
            Some(false) => "WRONG",
            None => "not judged",
        };
        line!(
            text,
            "{number}. {}{}: {}, {} in {}, seen: {seen}",
            or_unknown(&focus.app),
            if focus.is_x11 { " (X11)" } else { "" },
            method_name(*method),
            result_name(*result),
            seconds(*took)
        );
        line!(
            text,
            "   text field {}, password {}, purpose {}, hints {}, shares text {}, space added {added_space}",
            focus.has_field,
            focus.password,
            focus.purpose,
            focus.hints,
            focus.before.is_some()
        );
        if let Some(receipt) = receipt {
            let kept: Vec<String> = receipt.kept.iter().map(|(name, size)| format!("{name} {size}")).collect();
            line!(
                text,
                "   clipboard: saved in {}, read after {}, replaced {}, restored [{}], could not save [{}]",
                seconds(receipt.saving),
                receipt.until_read.map_or("never".into(), seconds),
                receipt.replaced,
                kept.join(", "),
                receipt.refused.join(", ")
            );
        }
        if let Some(problem) = problem {
            line!(text, "   problem: {problem}");
        }
    }
    line!(text, "Refused in a secure field: {}", list(&log.refused));
    line!(text, "Messages shown: {}", log.notices.join(", "));
    line!(text, "Problems: {}", log.problems.join(", "));
}

fn list(apps: &[String]) -> String {
    let mut counts = BTreeMap::<&str, usize>::new();
    apps.iter().for_each(|app| *counts.entry(or_unknown(app)).or_default() += 1);
    counts.iter().map(|(app, count)| format!("{app} {count}x")).collect::<Vec<_>>().join(", ")
}

fn microphones(text: &mut String, probe: &Probe, log: &Log) {
    line!(text, "\nMICROPHONES");
    for source in probe.recorder.sources() {
        let microphone::Port { name, description, kind, available } = source.port.clone().unwrap_or_default();
        line!(text, "{} [{}]{}", source.description, source.name, if source.is_built_in() { ": BUILT IN" } else { "" });
        line!(
            text,
            "   bus {}, form {}, port {name} \"{description}\", kind {}, plugged in {}",
            or_unknown(&source.bus),
            or_unknown(&source.form_factor),
            or_unknown(&kind),
            or_unknown(&available)
        );
    }
    line!(text, "The system uses: {}", or_unknown(&probe.recorder.default_source()));
    line!(text, "Last recorded from: {}", probe.recorder.last_used().unwrap_or("nothing".into()));
    for timing in &log.timings {
        match timing {
            Timing::MicrophoneOn(after) => {
                line!(text, "Microphone on after {} ms", after.as_millis());
            }
            Timing::SoundArriving(after) => {
                line!(text, "  sound after {} ms", after.as_millis());
            }
            Timing::TextReady { speech, after, ahead, at_end } => {
                line!(
                    text,
                    "  {} of speech: text {} ms after release ({ahead} steps before, {at_end} after)",
                    seconds(*speech),
                    after.as_millis()
                );
            }
            Timing::Inserted { after, result } => {
                line!(text, "  {} {} ms after release", result_name(*result), after.as_millis());
            }
        }
    }
    let loudest: Vec<String> = log.loudest.iter().map(|level| format!("{level:.2}")).collect();
    line!(text, "Loudest moment of each recording, 0 to 1: {}", loudest.join(", "));
}

fn speed(text: &mut String, log: &Log) {
    line!(text, "\nSPEED, 11 s of speech");
    for speed in &log.speed {
        line!(
            text,
            "{} threads: {} ms, at worst {} ms, model loaded in {} ms",
            speed.threads,
            speed.median.as_millis(),
            speed.worst.as_millis(),
            speed.load.as_millis()
        );
    }
}

/// Device names can hold the name of a person ("Anna's headphones").
fn without_names(text: &str) -> String {
    let user = glib::user_name().to_string_lossy().into_owned();
    let person = glib::real_name().to_string_lossy().into_owned();
    let mut names: Vec<String> = person.split_whitespace().map(String::from).collect();
    names.extend([user, glib::host_name().to_string()]);
    remove_names(text, &names)
}

fn remove_names(text: &str, names: &[String]) -> String {
    let mut text = text.to_string();
    for name in names.iter().filter(|name| name.chars().count() > 2 && *name != "Unknown" && !APP_ID.contains(*name)) {
        let (lower, name) = (text.to_lowercase(), name.to_lowercase());
        if lower.len() != text.len() {
            text = text.replace(&name, "…"); // rare letters change their length in lower case
            continue;
        }
        let places: Vec<usize> = lower.match_indices(&name).map(|(at, _)| at).collect();
        for at in places.into_iter().rev() {
            if text.is_char_boundary(at) && text.is_char_boundary(at + name.len()) {
                text.replace_range(at..at + name.len(), "…");
            }
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_keys_of_a_keyboard() {
        // A usual laptop keyboard: everything up to code 255 in four numbers.
        let bits = key_bits("3 2000000000 0 0 1000302040000000 1f27f207ffe7ff df ffefffffdffffe");
        assert!(key_bits("10000000000 0 0 2").contains(&1));
        assert!(!bits.is_empty());
        assert_eq!(key_bits("200000000 40000000"), [30, 97].into());
    }

    #[test]
    fn names_are_removed_whatever_their_case() {
        let names = ["anna".to_string(), "Smith".into(), "al".into()];
        assert_eq!(remove_names("Anna's headphones, ANNA SMITH, metal", &names), "…'s headphones, … …, metal");
    }
}
