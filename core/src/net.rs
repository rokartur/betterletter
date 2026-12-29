//! Connections: TCP that tries every address of a host, TLS checked by the system's own trust store, and certificates
//! the user accepted by fingerprint.

use std::collections::BTreeSet;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned};
use sha2::{Digest as _, Sha256};

use crate::error::{Certificate, Distrust, Error, Reason, Result};
use crate::provider::{Security, Server};

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// A server that says nothing for this long inside a command is gone.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(60);

/// How long one address gets before the next one starts beside it, so a host with broken IPv6 does not stall.
const STAGGER: Duration = Duration::from_millis(300);

/// Fingerprints of the certificates the user accepted for an account.
pub type Accepted = Vec<String>;

pub enum Stream {
    Plain(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Stream {
    /// Connects to `server`; TLS is up when it returns unless the server is `StartTls` or `Plain`.
    pub fn connect(server: &Server, accepted: &Accepted) -> Result<Stream> {
        let stream = Stream::Plain(tcp(&server.host, server.port, CONNECT_TIMEOUT)?);
        if server.security == Security::Tls { stream.secure(&server.host, accepted) } else { Ok(stream) }
    }

    /// Turns a plain connection to TLS, after the server agreed to STARTTLS or right away.
    pub fn secure(self, host: &str, accepted: &Accepted) -> Result<Stream> {
        let Stream::Plain(tcp) = self else { return Ok(self) };
        let verifier = Arc::new(Verifier { accepted: accepted.clone(), rejected: Mutex::new(None) });
        let config = ClientConfig::builder_with_provider(crypto())
            .with_safe_default_protocol_versions()
            .map_err(|error| Error::Protocol(error.to_string().into()))?
            .dangerous()
            .with_custom_certificate_verifier(verifier.clone())
            .with_no_client_auth();
        let name = ServerName::try_from(host.to_string()).map_err(|_| Error::Offline(Reason::NoHost(host.to_string()).into()))?;
        let connection = ClientConnection::new(Arc::new(config), name).map_err(|error| Error::Protocol(error.to_string().into()))?;
        let mut stream = StreamOwned::new(connection, tcp);
        while stream.conn.is_handshaking() {
            if let Err(error) = stream.conn.complete_io(&mut stream.sock) {
                if let Some((reason, fingerprint)) = verifier.rejected.lock().unwrap().take() {
                    return Err(Error::Certificate(Certificate { host: host.to_string(), reason, fingerprint }));
                }
                // rustls hands its own errors through as InvalidData: a server that does not speak TLS here.
                return Err(if error.kind() == io::ErrorKind::InvalidData { Error::Protocol(Reason::Insecure(host.to_string(), error.to_string()).into()) } else { error.into() });
            }
        }
        Ok(Stream::Tls(Box::new(stream)))
    }

    pub fn is_secure(&self) -> bool {
        matches!(self, Stream::Tls(_))
    }

    fn tcp(&self) -> &TcpStream {
        match self {
            Stream::Plain(tcp) => tcp,
            Stream::Tls(tls) => &tls.sock,
        }
    }

    pub fn set_timeout(&self, timeout: Duration) -> Result<()> {
        self.tcp().set_read_timeout(Some(timeout))?;
        self.tcp().set_write_timeout(Some(timeout))?;
        Ok(())
    }

    /// Ends the connection from another thread, which wakes a read that waits on it.
    pub fn closer(&self) -> Result<Closer> {
        Ok(Closer(self.tcp().try_clone()?))
    }
}

pub struct Closer(TcpStream);

impl Closer {
    pub fn close(&self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(tcp) => tcp.read(buffer),
            Stream::Tls(tls) => tls.read(buffer),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match self {
            Stream::Plain(tcp) => tcp.write(buffer),
            Stream::Tls(tls) => tls.write(buffer),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Stream::Plain(tcp) => tcp.flush(),
            Stream::Tls(tls) => tls.flush(),
        }
    }
}

/// Connects to the first address of `host` that answers. Each address gets a head start of `STAGGER` over the next.
pub fn tcp(host: &str, port: u16, timeout: Duration) -> Result<TcpStream> {
    let deadline = Instant::now() + timeout;
    let resolved = (host, port).to_socket_addrs().map_err(|_| Error::Offline(Reason::NoHost(host.to_string()).into()))?;
    let mut addresses = interleaved(resolved.collect()).into_iter();
    let (sender, results) = mpsc::channel();
    let (mut running, mut failure) = (0, None);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Error::Offline(Reason::NoAnswer(host.to_string()).into()));
        }
        let mut wait = left;
        if let Some(address) = addresses.next() {
            let sender = sender.clone();
            std::thread::spawn(move || {
                let _ = sender.send(TcpStream::connect_timeout(&address, left));
            });
            running += 1;
            wait = wait.min(STAGGER);
        } else if running == 0 {
            return Err(match failure.map(|error: io::Error| (error.kind(), error)) {
                None => Error::Offline(Reason::NoHost(host.to_string()).into()),
                Some((io::ErrorKind::ConnectionRefused, _)) => Error::Offline(Reason::NobodyIn(host.to_string(), port).into()),
                Some((io::ErrorKind::TimedOut, _)) => Error::Offline(Reason::NoAnswer(host.to_string()).into()),
                Some((_, error)) => error.into(),
            });
        }
        match results.recv_timeout(wait) {
            Ok(Ok(stream)) => {
                let _ = stream.set_nodelay(true);
                keep_alive(&stream);
                stream.set_read_timeout(Some(REPLY_TIMEOUT))?;
                stream.set_write_timeout(Some(REPLY_TIMEOUT))?;
                return Ok(stream);
            }
            Ok(Err(error)) => {
                running -= 1;
                failure = Some(error);
            }
            Err(_) => {}
        }
    }
}

/// IPv6 and IPv4 in turn, the family the system put first leading.
fn interleaved(addresses: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let first = addresses.first().is_some_and(SocketAddr::is_ipv6);
    let (mut lead, mut rest): (Vec<_>, Vec<_>) = addresses.into_iter().partition(|address| address.is_ipv6() == first);
    lead.dedup();
    rest.dedup();
    let mut order = Vec::new();
    let (mut lead, mut rest) = (lead.into_iter(), rest.into_iter());
    loop {
        match (lead.next(), rest.next()) {
            (None, None) => return order,
            (a, b) => order.extend(a.into_iter().chain(b)),
        }
    }
}

/// A connection that idles for half an hour must notice a network that went away without a word.
fn keep_alive(stream: &TcpStream) {
    let probes = socket2::TcpKeepalive::new().with_time(Duration::from_secs(60));
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
    let probes = probes.with_interval(Duration::from_secs(15));
    let _ = socket2::SockRef::from(stream).set_tcp_keepalive(&probes);
}

/// The addresses this computer has in the networks it is in. Once they change, the connections made until then may be
/// dead without anyone having said so. Empty where the system has no way to tell.
pub fn own_addresses() -> BTreeSet<IpAddr> {
    let mut found = BTreeSet::new();
    #[cfg(unix)]
    // SAFETY: the list is only read while it is held and given back once, and an address is read as the kind it says it is.
    unsafe {
        let mut first: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut first) != 0 {
            return found;
        }
        let mut next = first;
        while let Some(entry) = next.as_ref() {
            next = entry.ifa_next;
            if entry.ifa_addr.is_null() || entry.ifa_flags & libc::IFF_RUNNING as u32 == 0 {
                continue;
            }
            let address = match i32::from((*entry.ifa_addr).sa_family) {
                libc::AF_INET => IpAddr::V4(Ipv4Addr::from(u32::from_be((*entry.ifa_addr.cast::<libc::sockaddr_in>()).sin_addr.s_addr))),
                libc::AF_INET6 => IpAddr::V6(Ipv6Addr::from((*entry.ifa_addr.cast::<libc::sockaddr_in6>()).sin6_addr.s6_addr)),
                _ => continue,
            };
            found.extend(network(address));
        }
        libc::freeifaddrs(first);
    }
    found
}

/// What an address tells about the network it belongs to; None when it leads nowhere outside. The last half of an IPv6
/// address is made up anew every day and says nothing.
fn network(address: IpAddr) -> Option<IpAddr> {
    match address {
        IpAddr::V4(own) => (!own.is_loopback() && !own.is_link_local() && !own.is_unspecified()).then_some(address),
        IpAddr::V6(own) => {
            let [a, b, c, d, ..] = own.segments();
            (a & 0xe000 == 0x2000).then(|| IpAddr::V6(Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0)))
        }
    }
}

pub fn crypto() -> Arc<rustls::crypto::CryptoProvider> {
    static PROVIDER: OnceLock<Arc<rustls::crypto::CryptoProvider>> = OnceLock::new();
    PROVIDER.get_or_init(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider())).clone()
}

/// The system's trust store, and the certificates the user accepted by fingerprint.
#[derive(Debug)]
struct Verifier {
    accepted: Accepted,
    /// Why the last certificate was refused, with its fingerprint: rustls passes on only the error.
    rejected: Mutex<Option<(Distrust, String)>>,
}

/// The system's verifier; made once, since it holds the parsed trust store on Linux.
fn system() -> Result<&'static rustls_platform_verifier::Verifier, rustls::Error> {
    static SYSTEM: OnceLock<Result<rustls_platform_verifier::Verifier, rustls::Error>> = OnceLock::new();
    SYSTEM.get_or_init(|| rustls_platform_verifier::Verifier::new(crypto())).as_ref().map_err(Clone::clone)
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(&self, certificate: &CertificateDer<'_>, chain: &[CertificateDer<'_>], name: &ServerName<'_>, ocsp: &[u8], now: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        let fingerprint = fingerprint(certificate);
        if self.accepted.contains(&fingerprint) {
            return Ok(ServerCertVerified::assertion());
        }
        system()?.verify_server_cert(certificate, chain, name, ocsp, now).inspect_err(|error| {
            *self.rejected.lock().unwrap() = Some((reason(error), fingerprint));
        })
    }

    fn verify_tls12_signature(&self, message: &[u8], certificate: &CertificateDer<'_>, signature: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, certificate, signature, &crypto().signature_verification_algorithms)
    }

    fn verify_tls13_signature(&self, message: &[u8], certificate: &CertificateDer<'_>, signature: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, certificate, signature, &crypto().signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        crypto().signature_verification_algorithms.supported_schemes()
    }
}

fn reason(error: &rustls::Error) -> Distrust {
    let rustls::Error::InvalidCertificate(certificate) = error else { return Distrust::Else(error.to_string()) };
    match certificate {
        CertificateError::Expired | CertificateError::ExpiredContext { .. } => Distrust::Expired,
        CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. } => Distrust::Early,
        CertificateError::Revoked => Distrust::Revoked,
        CertificateError::UnknownIssuer => Distrust::Issuer,
        CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => Distrust::Host,
        CertificateError::Other(other) => said_by_system(&other.0.to_string()),
        other => Distrust::Else(other.to_string()),
    }
}

/// macOS answers with a sentence and the number of its error behind it.
fn said_by_system(text: &str) -> Distrust {
    match text.rsplit_once(": ") {
        Some((_, "-67818")) => Distrust::Expired,
        Some((_, "-67819")) => Distrust::Early,
        Some((_, "-67843")) => Distrust::Issuer,
        Some((words, code)) if code.parse::<i32>().is_ok() => Distrust::Else(words.to_string()),
        _ => Distrust::Else(text.to_string()),
    }
}

fn fingerprint(certificate: &[u8]) -> String {
    Sha256::digest(certificate).iter().map(|byte| format!("{byte:02X}")).collect::<Vec<_>>().join(":")
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn addresses_alternate_between_families() {
        let order = interleaved(["[::1]:1", "[::2]:1", "1.1.1.1:1", "2.2.2.2:1", "3.3.3.3:1"].iter().map(|address| address.parse().unwrap()).collect());
        assert_eq!(order.iter().map(|address| address.ip().to_string()).collect::<Vec<_>>(), ["::1", "1.1.1.1", "::2", "2.2.2.2", "3.3.3.3"]);
    }

    #[test]
    fn only_what_changes_with_the_network_tells_where_the_computer_is() {
        let told = |address: &str| network(address.parse().unwrap()).map(|address| address.to_string());
        assert_eq!(told("192.168.1.20").as_deref(), Some("192.168.1.20"));
        assert_eq!(told("2001:db8:1:2:a1b2:c3d4:e5f6:7").as_deref(), Some("2001:db8:1:2::"));
        for nowhere in ["127.0.0.1", "169.254.10.1", "::1", "fe80::1", "fd00::5"] {
            assert_eq!(told(nowhere), None, "{nowhere}");
        }
        assert_eq!(own_addresses(), own_addresses());
    }

    #[test]
    fn what_the_system_says_of_a_certificate_loses_its_number() {
        assert_eq!(said_by_system("“localhost” certificate is not trusted: -67843"), Distrust::Issuer);
        assert_eq!(said_by_system("“mail” certificate is odd: -1"), Distrust::Else("“mail” certificate is odd".into()));
        assert_eq!(said_by_system("no numbers here: really"), Distrust::Else("no numbers here: really".into()));
    }

    #[test]
    fn a_closed_port_and_an_unknown_host_are_offline() {
        let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert!(matches!(tcp("127.0.0.1", free, CONNECT_TIMEOUT), Err(Error::Offline(_))));
        assert!(matches!(tcp("host.invalid", 1, CONNECT_TIMEOUT), Err(Error::Offline(_))));
    }

    /// A TLS server with a certificate of its own making, as a home server has.
    fn self_signed() -> u16 {
        let rcgen::CertifiedKey { cert, signing_key } = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let key = rustls::pki_types::PrivateKeyDer::try_from(signing_key.serialize_der()).unwrap();
        let config = rustls::ServerConfig::builder_with_provider(crypto()).with_safe_default_protocol_versions().unwrap().with_no_client_auth();
        let config = Arc::new(config.with_single_cert(vec![cert.der().clone()], key).unwrap());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for tcp in listener.incoming() {
                let mut stream = StreamOwned::new(rustls::ServerConnection::new(config.clone()).unwrap(), tcp.unwrap());
                let _ = stream.write_all(b"hello");
            }
        });
        port
    }

    #[test]
    fn a_self_signed_certificate_is_refused_until_its_fingerprint_is_accepted() {
        let server = Server::new("localhost", self_signed(), Security::Tls, "");
        let Err(Error::Certificate(refused)) = Stream::connect(&server, &vec![]) else { panic!("accepted a self-signed certificate") };
        assert_eq!((refused.host.as_str(), refused.fingerprint.len()), ("localhost", 95));
        #[cfg(target_os = "macos")]
        assert_eq!(refused.reason, Distrust::Issuer);
        let mut stream = Stream::connect(&server, &vec![refused.fingerprint]).unwrap();
        let mut hello = [0; 5];
        stream.read_exact(&mut hello).unwrap();
        assert_eq!(&hello, b"hello");
    }
}
