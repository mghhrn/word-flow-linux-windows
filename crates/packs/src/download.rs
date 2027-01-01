use crate::unique;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::ToSocketAddrs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use ureq::http::Uri;
use ureq::tls::TlsConfig;
use ureq::{Agent, Error};
use wordflow_core::languages::{Cancellation, InstallError, Interruption, PackDownloader};

/// Downloads over HTTPS only, also after a redirect. Sends no cookies and nothing about the system.
pub struct HttpDownloader {
    agent: Agent,
    /// Downloads in progress. The installer clears it at startup.
    work_folder: PathBuf,
}

/// Without an answer or any more data for this long, the download has failed.
const TIMEOUT: Duration = Duration::from_secs(30);

impl HttpDownloader {
    // The usual alternative needs a C and assembly build of its own on every system. The files are public, and their
    // hashes are in the app, so protection against future quantum computers adds nothing.
    #[allow(deprecated)]
    pub fn new(work_folder: PathBuf) -> HttpDownloader {
        let crypto = Arc::new(rustls::crypto::ring::default_provider());
        let agent = Agent::config_builder()
            .tls_config(TlsConfig::builder().unversioned_rustls_crypto_provider(crypto).build())
            .https_only(true)
            .user_agent("WordFlow")
            .timeout_resolve(Some(TIMEOUT))
            .timeout_connect(Some(TIMEOUT))
            .timeout_recv_response(Some(TIMEOUT))
            .build()
            .new_agent();
        HttpDownloader { agent, work_folder }
    }

    fn fetch(
        &self,
        url: &str,
        file: &Path,
        progress: &dyn Fn(f64),
        cancellation: &Cancellation,
    ) -> Result<(), Interruption> {
        let response = self.agent.get(url).call().map_err(|error| reason(&error, url))?;
        if response.status() != 200 {
            return Err(InstallError::Server.into());
        }
        let (_, body) = response.into_parts();
        let expected = body.content_length();
        let mut body = body.into_reader();
        let mut output = File::create(file).map_err(|error| disk(&error))?;
        let mut buffer = vec![0; 1 << 16];
        let mut received = 0u64;
        loop {
            cancellation.check()?;
            let count = body.read(&mut buffer).map_err(|_| InstallError::Server)?;
            if count == 0 {
                break;
            }
            output.write_all(&buffer[..count]).map_err(|error| disk(&error))?;
            received += count as u64;
            if let Some(expected) = expected.filter(|size| *size > 0) {
                progress((received as f64 / expected as f64).min(1.0));
            }
        }
        if expected.is_some_and(|size| size != received) {
            return Err(InstallError::Server.into());
        }
        Ok(())
    }
}

impl PackDownloader for HttpDownloader {
    fn download(
        &self,
        url: &str,
        progress: &dyn Fn(f64),
        cancellation: &Cancellation,
    ) -> Result<PathBuf, Interruption> {
        fs::create_dir_all(&self.work_folder).map_err(|error| disk(&error))?;
        let file = unique(self.work_folder.clone(), "gz");
        let result = self.fetch(url, &file, progress, cancellation);
        if result.is_err() {
            let _ = fs::remove_file(&file);
        }
        result.map(|()| file)
    }
}

fn disk(error: &io::Error) -> InstallError {
    if crate::install::is_full(error) { InstallError::NoSpace } else { InstallError::Server }
}

fn reason(error: &Error, url: &str) -> InstallError {
    use io::ErrorKind::{HostUnreachable, NetworkDown, NetworkUnreachable, NotConnected};
    let offline = match error {
        Error::HostNotFound => true,
        // The system has no error kind of its own for a name that cannot be looked up, so look again.
        Error::Io(error) => {
            matches!(error.kind(), NetworkUnreachable | NetworkDown | HostUnreachable | NotConnected)
                || !can_look_up(url)
        }
        _ => false,
    };
    if offline { InstallError::Offline } else { InstallError::Server }
}

fn can_look_up(url: &str) -> bool {
    let host = url.parse::<Uri>().ok().and_then(|uri| uri.host().map(String::from));
    host.is_some_and(|host| (host.as_str(), 443).to_socket_addrs().is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    fn downloader() -> HttpDownloader {
        HttpDownloader::new(std::env::temp_dir().join(format!("wordflow-http-{}", std::process::id())))
    }

    #[test]
    fn refuses_unencrypted_addresses() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let url = format!("http://{}/pack.gz", server.local_addr().unwrap());
        let result = downloader().download(&url, &|_| {}, &Cancellation::default());
        assert_eq!(result, Err(Interruption::Failed(InstallError::Server)));
        assert!(server.accept().is_err(), "nothing may even connect");
    }

    #[test]
    fn a_server_that_hangs_up_is_an_error() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://{}/pack.gz", server.local_addr().unwrap());
        let hang_up = thread::spawn(move || drop(server.accept()));
        let result = downloader().download(&url, &|_| {}, &Cancellation::default());
        assert!(matches!(result, Err(Interruption::Failed(_))));
        hang_up.join().unwrap();
    }

    #[test]
    fn an_unknown_host_means_offline() {
        let result = downloader().download("https://wordflow.invalid/pack.gz", &|_| {}, &Cancellation::default());
        assert_eq!(result, Err(Interruption::Failed(InstallError::Offline)));
    }
}
