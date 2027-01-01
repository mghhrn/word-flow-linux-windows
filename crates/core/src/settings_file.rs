//! The settings on disk. The only part of the core that touches files.

use crate::settings::Settings;
use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct SettingsFile {
    file: PathBuf,
    /// One at a time, so that an older state never replaces a newer one halfway.
    writing: Mutex<()>,
}

impl SettingsFile {
    pub fn new(file: PathBuf) -> SettingsFile {
        SettingsFile { file, writing: Mutex::new(()) }
    }

    /// An unreadable file is set aside as `settings.json.unreadable`, and the defaults are used.
    pub fn load(&self) -> Settings {
        let text = match fs::read(&self.file) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Settings::default(),
            Err(_) => return Settings::default(),
            Ok(bytes) => String::from_utf8(bytes).ok(),
        };
        text.and_then(|text| Settings::from_json(&text)).unwrap_or_else(|| {
            let _ = fs::rename(&self.file, beside(&self.file, "unreadable"));
            Settings::default()
        })
    }

    /// Writes a temporary file first, so that a crash leaves the old settings or the new ones, never half of them.
    pub fn save(&self, settings: &Settings) -> io::Result<()> {
        let _turn = self.writing.lock().unwrap();
        if let Some(folder) = self.file.parent() {
            fs::create_dir_all(folder)?;
        }
        let partial = beside(&self.file, "partial");
        let mut output = fs::File::create(&partial)?;
        output.write_all(settings.to_json().as_bytes())?;
        output.sync_all()?;
        drop(output);
        fs::rename(partial, &self.file)
    }
}

fn beside(file: &Path, ending: &str) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".");
    name.push(ending);
    name.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("wordflow-settings-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    #[test]
    fn what_is_saved_is_loaded() {
        let folder = folder("saved");
        let file = SettingsFile::new(folder.join("deeper/settings.json"));
        assert_eq!(file.load(), Settings::default());
        for plays_sounds in [true, false, true] {
            let settings = Settings { plays_sounds, words: vec!["سلام".into()], ..Default::default() };
            file.save(&settings).unwrap();
            assert_eq!(file.load(), settings);
        }
        assert_eq!(fs::read_dir(folder.join("deeper")).unwrap().count(), 1, "no temporary file stays");
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn an_unreadable_file_is_set_aside() {
        let folder = folder("unreadable");
        fs::create_dir_all(&folder).unwrap();
        let file = SettingsFile::new(folder.join("settings.json"));
        for broken in [&b"{\"language\": "[..], &[0xff, 0xfe, 0]] {
            fs::write(folder.join("settings.json"), broken).unwrap();
            assert_eq!(file.load(), Settings::default());
            assert_eq!(fs::read(folder.join("settings.json.unreadable")).unwrap(), broken);
            assert!(!folder.join("settings.json").exists());
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
