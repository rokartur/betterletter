//! The few HTTPS requests the app makes: server lookups, OAuth tokens, list unsubscribes and the pictures of messages.

use std::io::{Read as _, Write as _};
use std::sync::OnceLock;
use std::time::Duration;

use ureq::tls::{RootCerts, TlsConfig};
use ureq::{Agent, ResponseExt as _};

use crate::error::{Error, Reason, Result};

/// The agent all requests share. It checks certificates with the system's trust store, as the mail connections do.
pub fn agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        let tls = TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).unversioned_rustls_crypto_provider(crate::net::crypto()).build();
        // A generic name: a mail provider has no use for the version of this app.
        Agent::config_builder()
            .tls_config(tls)
            .user_agent("BetterLetter")
            .timeout_global(Some(Duration::from_secs(20)))
            .timeout_connect(Some(Duration::from_secs(8)))
            .http_status_as_error(false)
            .build()
            .new_agent()
    })
}

/// The body of `url`, up to 1 MB; an answer other than 200 is a refusal.
pub fn get(url: &str) -> Result<String> {
    let mut response = agent().get(url).config().timeout_global(Some(Duration::from_secs(8))).build().call().map_err(|error| offline(url, error))?;
    if response.status() != 200 {
        return Err(Error::Refused(Reason::Status(response.status().as_u16()).into()));
    }
    response.body_mut().with_config().limit(1 << 20).lossy_utf8(true).read_to_string().map_err(|error| offline(url, error))
}

/// The beginning of what is at `url`, as much of it as is `enough`, and no more than `most` bytes: with the address it was
/// found at in the end, and its type.
pub fn beginning(url: &str, most: usize, enough: impl Fn(&str, &[u8]) -> bool) -> Result<(String, String, Vec<u8>)> {
    let request = agent().get(url).config().timeout_global(Some(Duration::from_secs(8))).build();
    let mut response = request.header("Accept", "text/html,application/xhtml+xml,image/*;q=0.8,*/*;q=0.1").call().map_err(|error| offline(url, error))?;
    if response.status() != 200 {
        return Err(Error::Refused(Reason::Status(response.status().as_u16()).into()));
    }
    let found = response.get_uri().to_string();
    let kind = response.headers().get("content-type").and_then(|kind| kind.to_str().ok()).unwrap_or_default().to_string();
    let mut bytes = Vec::new();
    let mut reader = response.body_mut().as_reader();
    let mut piece = vec![0; 16 << 10];
    while bytes.len() < most && !enough(&kind, &bytes) {
        match reader.read(&mut piece) {
            Ok(0) => break,
            Ok(length) => bytes.extend_from_slice(&piece[..length]),
            // Half a page often says enough.
            Err(_) if !bytes.is_empty() => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok((found, kind, bytes))
}

/// The picture at `url`, up to 12 MB. Anything else the address gives is a refusal.
pub fn picture(url: &str, patience: Duration) -> Result<Vec<u8>> {
    let mut response = agent().get(url).config().timeout_global(Some(patience)).build().header("Accept", "image/*").call().map_err(|error| offline(url, error))?;
    let image = response.headers().get("content-type").and_then(|kind| kind.to_str().ok()).is_some_and(|kind| kind.starts_with("image/") || kind.contains("octet-stream"));
    if response.status() != 200 || !image {
        return Err(Error::Refused(Reason::Status(response.status().as_u16()).into()));
    }
    response.body_mut().with_config().limit(12 << 20).read_to_vec().map_err(|error| offline(url, error))
}

/// Saves what is at `url` as `path`, up to 300 MB. `went` hears how many bytes there are and of how many, 0 when the server
/// does not say.
pub fn file(url: &str, path: &std::path::Path, mut went: impl FnMut(u64, u64)) -> Result<()> {
    let mut response = agent().get(url).config().timeout_global(Some(Duration::from_secs(900))).build().call().map_err(|error| offline(url, error))?;
    if response.status() != 200 {
        return Err(Error::Refused(Reason::Status(response.status().as_u16()).into()));
    }
    let mut file = std::fs::File::create(path).map_err(|error| Error::file(path, error))?;
    let total = response.body().content_length().unwrap_or_default();
    let mut reader = response.body_mut().with_config().limit(300 << 20).reader();
    let (mut piece, mut done) = (vec![0; 64 << 10], 0);
    loop {
        let length = reader.read(&mut piece)?;
        if length == 0 {
            return Ok(());
        }
        file.write_all(&piece[..length]).map_err(|error| Error::file(path, error))?;
        done += length as u64;
        went(done, total);
    }
}

/// Posts a form; the status and the body come back whatever they are, since OAuth explains its refusals in the body.
pub fn post_form(url: &str, form: &[(&str, &str)]) -> Result<(u16, String)> {
    let mut response = agent().post(url).send_form(form.iter().copied()).map_err(|error| offline(url, error))?;
    let body = response.body_mut().with_config().limit(1 << 20).lossy_utf8(true).read_to_string().map_err(|error| offline(url, error))?;
    Ok((response.status().as_u16(), body))
}

/// Posts `body` with a bearer token, for a message on its way out.
pub fn post(url: &str, token: &str, content_type: &str, body: &[u8]) -> Result<(u16, String)> {
    let request = agent().post(url).config().timeout_global(Some(Duration::from_secs(300))).build();
    let mut response = request.header("Authorization", format!("Bearer {token}")).header("Content-Type", content_type).send(body).map_err(|error| offline(url, error))?;
    let answer = response.body_mut().with_config().limit(1 << 20).lossy_utf8(true).read_to_string().map_err(|error| offline(url, error))?;
    Ok((response.status().as_u16(), answer))
}

fn offline(url: &str, error: ureq::Error) -> Error {
    match error {
        ureq::Error::Timeout(_) => Error::Offline(Reason::Slow.into()),
        ureq::Error::HostNotFound => Error::Offline(Reason::NoHost(host(url)).into()),
        ureq::Error::Io(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => Error::Offline(Reason::NoAnswer(host(url)).into()),
        ureq::Error::Io(error) => error.into(),
        error => Error::Offline(error.to_string().into()),
    }
}

fn host(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|url| url.host_str().map(str::to_string)).unwrap_or_else(|| url.to_string())
}

#[cfg(test)]
mod tests {
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    use super::file;

    #[test]
    fn a_file_says_how_much_of_it_is_here_and_one_cut_short_is_no_file() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for sent in [200_000, 100_000] {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.read(&mut [0; 4096]);
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 200000\r\nConnection: close\r\n\r\n");
                let _ = stream.write_all(&vec![7; sent]);
            }
        });
        let path = std::env::temp_dir().join(format!("betterletter-http-file-{}", std::process::id()));
        let mut steps = Vec::new();
        file(&url, &path, |done, total| steps.push((done, total))).unwrap();
        assert_eq!(steps.last(), Some(&(200_000, 200_000)));
        assert!(steps.is_sorted());
        assert_eq!(std::fs::read(&path).unwrap(), vec![7; 200_000]);
        assert!(file(&url, &path, |_, _| {}).is_err());
        std::fs::remove_file(path).unwrap();
    }
}
