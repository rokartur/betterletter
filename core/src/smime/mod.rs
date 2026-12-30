//! Mail sealed with S/MIME (RFC 8551): checking and opening what others signed and encrypted, signing and encrypting
//! one's own. Private keys never come here; a `Keyring` uses them.

mod cms;
mod crypt;

use std::borrow::Cow;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

pub use crypt::{Hash, Padding};
#[cfg(all(test, target_os = "macos"))]
pub(crate) use crypt::{method, seal_key};

use crate::asn1::Node;
use crate::error::{Error, Reason, Result};
use crate::imap::structure::Part;
use crate::keyring::{Keyring, Nobody};
use crate::mime::{self, Whole};
use crate::model::Seal;
use crate::x509::{Cert, Key};

/// How many seals may stand in one another: signed, encrypted and signed again is as far as anyone goes.
const DEEPEST: usize = 4;

/// Whether the words are as the signer left them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    Holds,
    /// They were changed afterwards, or the signature is another one's.
    Changed,
    /// Nobody here can tell: the signer's certificate did not come along, or the method is not known.
    Unknown,
}

/// A signature on a message. Whether its signer can be trusted is a question of its own (`Keyring::judge`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    /// The certificates that came along: the signer's first, unless it did not come.
    pub certs: Vec<Cert>,
    /// When the signer says to have signed, in seconds since 1970.
    pub at: Option<i64>,
    pub check: Check,
}

/// What was found under the seals of a message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unsealed {
    pub encrypted: bool,
    pub signature: Option<Signature>,
    /// The message as it was before, with its own headers. None when everything stands open in the sealed one.
    pub message: Option<Vec<u8>>,
    /// The subject that was encrypted with the words, where the one on the outside says nothing.
    pub subject: Option<String>,
}

/// How a message is sealed, as far as its structure tells.
pub fn seal(structure: &Part) -> Seal {
    match structure.mime.as_str() {
        "multipart/signed" if structure.param("protocol").is_some_and(|protocol| protocol.to_ascii_lowercase().contains("pkcs7-signature")) => {
            // What was signed may be closed itself.
            structure.children.first().map(seal).filter(|own| own.is_closed()).unwrap_or(Seal::Signed)
        }
        "application/pkcs7-mime" | "application/x-pkcs7-mime" => match structure.param("smime-type").unwrap_or_default().to_ascii_lowercase().as_str() {
            "signed-data" | "compressed-data" => Seal::Closed,
            // Certificates sent alone are a file like any other.
            "certs-only" => Seal::None,
            _ => Seal::Encrypted,
        },
        _ => Seal::None,
    }
}

/// Opens a message as far as it can be opened, and checks who signed it. None when it is not sealed.
pub fn unseal(raw: &[u8], keyring: &dyn Keyring) -> Result<Option<Unsealed>> {
    let mut found = Unsealed::default();
    let mut entity = Cow::Borrowed(raw);
    // The words have been taken out of something, so the message itself does not show them.
    let mut inside = false;
    let mut depth = 0;
    while depth < DEEPEST {
        let (head, body) = halves(&entity);
        let Some(own) = Whole::parse(head.to_vec()).map(|whole| whole.structure) else { break };
        let next = match seal(&own) {
            Seal::None => break,
            Seal::Signed => {
                let pieces = pieces(body, own.param("boundary").unwrap_or_default());
                let [words, signature, ..] = pieces[..] else { break };
                let (head, body) = halves(signature);
                let encoding = mime::header(&String::from_utf8_lossy(head), "Content-Transfer-Encoding").unwrap_or_default();
                let signature = mime::decode(&encoding, body);
                let unknown = || Signature { certs: Vec::new(), at: None, check: Check::Unknown };
                let mut check = cms::check(&signature, words).unwrap_or_else(unknown);
                // Kept by a program that writes lines its own way: the signature was made of the way they travel.
                if check.check == Check::Changed && words.split(|byte| *byte == b'\n').rev().skip(1).any(|line| !line.ends_with(b"\r")) {
                    check = cms::check(&signature, &wired(words)).unwrap_or_else(unknown);
                }
                found.signature = Some(check);
                words.to_vec()
            }
            Seal::Closed | Seal::Encrypted => match cms::read(&mime::decode(&own.encoding, body), keyring)? {
                cms::Held::Signed(signature, words) => {
                    found.signature = Some(signature);
                    inside = true;
                    words
                }
                cms::Held::Encrypted(words) => {
                    found.encrypted = true;
                    inside = true;
                    words
                }
                cms::Held::Compressed(words) => {
                    inside = true;
                    words
                }
                cms::Held::Nothing => break,
            },
        };
        entity = Cow::Owned(next);
        depth += 1;
    }
    if depth == 0 {
        return Ok(None);
    }
    if inside {
        let head = String::from_utf8_lossy(halves(&entity).0).into_owned();
        found.subject = mime::header(&head, "Subject").filter(|subject| found.encrypted && !subject.is_empty());
        found.message = Some(dressed(raw, &entity));
    }
    Ok(Some(found))
}

/// The message without its seal, as nobody signed it. None when it takes a key, or when there is no seal.
pub fn bare(raw: &[u8]) -> Option<Vec<u8>> {
    let found = unseal(raw, &Nobody).ok()??;
    found.message.or_else(|| {
        let (head, body) = halves(raw);
        let own = Whole::parse(head.to_vec())?.structure;
        Some(dressed(raw, pieces(body, own.param("boundary")?).first()?))
    })
}

/// The header of an entity with the empty line that ends it, and its body.
fn halves(entity: &[u8]) -> (&[u8], &[u8]) {
    let mut at = 0;
    for line in entity.split_inclusive(|byte| *byte == b'\n') {
        at += line.len();
        if matches!(line, b"\n" | b"\r\n") {
            break;
        }
    }
    entity.split_at(at)
}

/// The parts of a multipart body, byte for byte as they stand between its boundaries.
fn pieces<'a>(body: &'a [u8], boundary: &str) -> Vec<&'a [u8]> {
    let (mut pieces, mut start, mut at) = (Vec::new(), None, 0);
    for line in body.split_inclusive(|byte| *byte == b'\n') {
        let rest = line.strip_prefix(b"--").and_then(|line| line.strip_prefix(boundary.as_bytes())).filter(|_| !boundary.is_empty());
        let last = rest.is_some_and(|rest| rest.starts_with(b"--"));
        if last || rest.is_some_and(|rest| rest.trim_ascii().is_empty()) {
            if let Some(start) = start {
                // The line break before a boundary belongs to the boundary.
                let piece: &[u8] = &body[start..at];
                pieces.push(piece.strip_suffix(b"\r\n").or_else(|| piece.strip_suffix(b"\n")).unwrap_or(piece));
            }
            start = (!last).then_some(at + line.len());
            if last {
                break;
            }
        }
        at += line.len();
    }
    pieces
}

/// The same words with the line ends mail travels with.
fn wired(words: &[u8]) -> Vec<u8> {
    let mut wired = Vec::with_capacity(words.len() + words.len() / 40);
    for line in words.split_inclusive(|byte| *byte == b'\n') {
        match line.strip_suffix(b"\n") {
            Some(line) => {
                wired.extend_from_slice(line.strip_suffix(b"\r").unwrap_or(line));
                wired.extend_from_slice(b"\r\n");
            }
            None => wired.extend_from_slice(line),
        }
    }
    wired
}

/// The header fields of a message with the lines they go on in: first those about its content, then the others.
fn fields(head: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let (mut content, mut others) = (Vec::new(), Vec::new());
    let mut of_content = false;
    for line in head.split_inclusive(|byte| *byte == b'\n') {
        if matches!(line, b"\n" | b"\r\n") {
            break;
        }
        if !line.starts_with(b" ") && !line.starts_with(b"\t") {
            of_content = line.get(..8).is_some_and(|start| start.eq_ignore_ascii_case(b"content-"));
        }
        if of_content { &mut content } else { &mut others }.extend_from_slice(line);
    }
    (content, others)
}

/// What there is to seal of a built message: its content with the header fields about it.
pub fn entity(message: &[u8]) -> Vec<u8> {
    let (head, body) = halves(message);
    wired(&[&fields(head).0, &b"\r\n"[..], body].concat())
}

/// A message with another content.
pub fn dressed(message: &[u8], entity: &[u8]) -> Vec<u8> {
    let (head, body) = halves(entity);
    let others = fields(halves(message).0).1;
    let version = if others.to_ascii_lowercase().windows(13).any(|own| own == b"mime-version:") { &b""[..] } else { b"MIME-Version: 1.0\r\n" };
    [&others, version, &fields(head).0, b"\r\n", body].concat()
}

/// Whether `signature` was made of `words` with the private half of `key`, by a method as certificates name it; `hash`
/// is for the names that leave it open. None when nobody here can tell.
pub fn holds(key: &Key, method: &Node<'_>, hash: Option<Hash>, words: &[u8], signature: &[u8]) -> Option<bool> {
    crypt::Method::read(method, hash)?.verify(key, words, signature)
}

/// Base64 in lines as long as mail has them.
fn lines(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 4 / 3 + bytes.len() / 28 + 8);
    // Fifty-seven bytes make a line of seventy-six letters.
    for line in bytes.chunks(57) {
        STANDARD.encode_string(line, &mut text);
        text += "\r\n";
    }
    text
}

/// Signs an entity with the key of `cert`: the result is an entity again, with the signature beside the words, so that
/// everyone can read them. See `cms::sign` for the rest.
pub fn sign(entity: &[u8], cert: &Cert, along: &[Cert], reply: Option<&Cert>, at: i64, keyring: &dyn Keyring) -> Result<Vec<u8>> {
    let signature = cms::sign(entity, cert, along, reply, at, keyring)?;
    let mut random = [0u8; 12];
    getrandom::fill(&mut random).map_err(|_| Error::Refused(Reason::Bug.into()))?;
    let boundary = random.iter().fold("Signed_".to_string(), |text, byte| format!("{text}{byte:02x}"));
    let hash = match Hash::for_key(&cert.key) {
        Hash::Sha384 => "sha-384",
        Hash::Sha512 => "sha-512",
        _ => "sha-256",
    };
    let head = format!("Content-Type: multipart/signed; boundary=\"{boundary}\";\r\n\tprotocol=\"application/pkcs7-signature\"; micalg={hash}\r\n\r\n--{boundary}\r\n");
    let tail = format!(
        "\r\n--{boundary}\r\nContent-Disposition: attachment; filename=\"smime.p7s\"\r\nContent-Type: application/pkcs7-signature; name=\"smime.p7s\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\n{}\r\n--{boundary}--\r\n",
        lines(&signature)
    );
    Ok([head.as_bytes(), entity, tail.as_bytes()].concat())
}

/// Encrypts an entity so that only the owners of these certificates can read it: an entity again.
pub fn encrypt(entity: &[u8], readers: &[Cert]) -> Result<Vec<u8>> {
    let sealed = cms::encrypt(entity, readers).ok_or(Error::Refused(Reason::BadSeal.into()))?;
    let head = "Content-Type: application/pkcs7-mime; smime-type=enveloped-data;\r\n\tname=\"smime.p7m\"\r\nContent-Transfer-Encoding: base64\r\n\
                Content-Disposition: attachment; filename=\"smime.p7m\"\r\n\r\n";
    Ok([head.as_bytes(), lines(&sealed).as_bytes()].concat())
}

#[cfg(test)]
pub(crate) mod tests;
