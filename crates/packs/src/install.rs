use crate::unique;
use flate2::bufread::GzDecoder;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use wordflow_core::catalogue::Pack;
use wordflow_core::languages::{Cancellation, InstallError, Interruption, PackStorage};

/// The folder that holds the downloaded languages. Work in progress lives in `.partial` inside it, on the same disk, so
/// the last step is a rename.
pub struct PackFolder {
    folder: PathBuf,
}

impl PackFolder {
    pub fn new(folder: PathBuf) -> PackFolder {
        PackFolder { folder }
    }

    pub fn work_folder(&self) -> PathBuf {
        self.folder.join(".partial")
    }

    fn unpack(&self, download: &Path, pack: &Pack, cancellation: &Cancellation) -> Result<(), Interruption> {
        if sha256(download).map_err(|_| InstallError::Server)? != pack.sha256 {
            return Err(InstallError::BadHash.into());
        }
        fs::create_dir_all(self.work_folder()).map_err(|error| problem(&error))?;
        let unpacked = unique(self.work_folder(), "tzf");
        let result = gunzip(download, &unpacked)
            .and_then(|()| cancellation.check())
            .and_then(|()| fs::rename(&unpacked, self.file(pack)).map_err(|error| problem(&error).into()));
        if result.is_err() {
            let _ = fs::remove_file(&unpacked);
        }
        result
    }
}

impl PackStorage for PackFolder {
    fn file(&self, pack: &Pack) -> PathBuf {
        self.folder.join(pack.file_name())
    }

    fn is_installed(&self, pack: &Pack) -> bool {
        self.file(pack).is_file()
    }

    fn remove_leftovers(&self) {
        let _ = fs::remove_dir_all(self.work_folder());
    }

    /// The download, the unpacked file (about a fifth larger) and some room to breathe.
    fn check_space(&self, pack: &Pack) -> Result<(), InstallError> {
        let existing = self.folder.ancestors().find(|folder| folder.exists()).unwrap_or(&self.folder);
        match fs4::available_space(existing) {
            Ok(free) if free < pack.size * 5 / 2 + 50_000_000 => Err(InstallError::NoSpace),
            _ => Ok(()),
        }
    }

    /// `download` is consumed. Nothing is unpacked unless its hash is right.
    fn install(&self, download: PathBuf, pack: &Pack, cancellation: &Cancellation) -> Result<(), Interruption> {
        let result = cancellation.check().and_then(|()| self.unpack(&download, pack, cancellation));
        let _ = fs::remove_file(download);
        result
    }

    fn remove(&self, pack: &Pack) {
        let _ = fs::remove_file(self.file(pack));
    }
}

pub(crate) fn is_full(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded)
}

fn problem(error: &io::Error) -> InstallError {
    if is_full(error) { InstallError::NoSpace } else { InstallError::Server }
}

fn sha256(file: &Path) -> io::Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut File::open(file)?, &mut hash)?;
    Ok(hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

fn gunzip(source: &Path, target: &Path) -> Result<(), Interruption> {
    let source = File::open(source).map_err(|error| problem(&error))?;
    let mut input = GzDecoder::new(BufReader::new(source));
    let mut output = File::create(target).map_err(|error| problem(&error))?;
    let mut buffer = vec![0; 1 << 20];
    loop {
        // A file cut short fails here, because its checksum at the end is missing.
        let count = input.read(&mut buffer).map_err(|_| InstallError::Damaged)?;
        if count == 0 {
            break;
        }
        output.write_all(&buffer[..count]).map_err(|error| problem(&error))?;
    }
    output.sync_all().map_err(|error| problem(&error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_disk_is_recognized() {
        assert_eq!(problem(&io::Error::from(io::ErrorKind::StorageFull)), InstallError::NoSpace);
        assert_eq!(problem(&io::Error::from(io::ErrorKind::PermissionDenied)), InstallError::Server);
    }
}
