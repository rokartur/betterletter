//! The messages of RFC 5652 that stand inside sealed mail: signed, encrypted and compressed data.

use std::borrow::Cow;
use std::io::Read as _;

use super::crypt::{self, Agreement, Hash, Lock, Method, Padding};
use super::{Check, Signature};
use crate::asn1::{self, Node};
use crate::error::{Error, Reason, Result};
use crate::keyring::Keyring;
use crate::x509::{self, Cert, Key};

const DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 7, 1];
const SIGNED: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 7, 2];
const ENVELOPED: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 7, 3];
const COMPRESSED: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 16, 1, 9];
const ENVELOPED_CHECKED: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 16, 1, 23];

const CONTENT_TYPE: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 3];
const MESSAGE_DIGEST: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 4];
const SIGNING_TIME: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 5];
const CAPABILITIES: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 15];
const PREFERRED_KEY: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 16, 2, 11];
const AES_128_CBC: &[u8] = &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 1, 2];
const AES_256_CBC: &[u8] = &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 1, 42];

/// More than any mail unpacks to; what grows beyond it was made to fill the disk.
const MOST: u64 = 200 << 20;

/// What a message held.
pub enum Held {
    Signed(Signature, Vec<u8>),
    Encrypted(Vec<u8>),
    Compressed(Vec<u8>),
    /// Certificates, and no words.
    Nothing,
}

fn broken() -> Error {
    Error::Refused(Reason::BadSeal.into())
}

/// Reads a message and what is in it.
pub fn read(message: &[u8], keyring: &dyn Keyring) -> Result<Held> {
    let (kind, held) = content(message).ok_or_else(broken)?;
    match kind {
        SIGNED => match signed(&held, None).ok_or_else(broken)? {
            (Some(signature), words) => Ok(Held::Signed(signature, words.into_owned())),
            (None, _) => Ok(Held::Nothing),
        },
        ENVELOPED | ENVELOPED_CHECKED => open(&held, keyring).map(Held::Encrypted),
        COMPRESSED => unpack(&held).map(Held::Compressed).ok_or_else(broken),
        _ => Err(broken()),
    }
}

/// Checks the signature that stands beside the words it was made of.
pub fn check(message: &[u8], words: &[u8]) -> Option<Signature> {
    let (kind, held) = content(message)?;
    (kind == SIGNED).then(|| signed(&held, Some(words))).flatten()?.0
}

/// The outer shell: what kind of data it is, and the data.
fn content(message: &[u8]) -> Option<(&[u8], Node<'_>)> {
    let mut parts = asn1::read(message)?.nodes();
    Some((parts.want(asn1::OID)?.inner, parts.want(asn1::field(0))?.nodes().next()?))
}

/// A kind of data and the data, where it is not kept beside the message.
type Enclosed<'a> = (&'a [u8], Option<Cow<'a, [u8]>>);

/// The words inside a message, with the kind they say they are of.
fn enclosed<'a>(info: &Node<'a>) -> Option<Enclosed<'a>> {
    let mut parts = info.nodes();
    let kind = parts.want(asn1::OID)?.inner;
    let words = match parts.want(asn1::field(0)) {
        Some(own) => Some(own.nodes().next()?.octets()?),
        None => None,
    };
    Some((kind, words))
}

fn signed<'a>(data: &Node<'a>, beside: Option<&'a [u8]>) -> Option<(Option<Signature>, Cow<'a, [u8]>)> {
    let mut parts = data.nodes();
    parts.want(asn1::INTEGER)?;
    parts.want(asn1::SET)?;
    let (kind, inside) = enclosed(&parts.want(asn1::SEQUENCE)?)?;
    let certs: Vec<Cert> = parts.want(asn1::field(0)).map(|own| own.nodes().filter_map(|cert| Cert::read(cert.whole)).collect()).unwrap_or_default();
    parts.want(asn1::field(1));
    let signers = parts.want(asn1::SET)?;
    let words = beside.map(Cow::Borrowed).or(inside).unwrap_or_default();
    // Where several have signed, one signature that holds is as good as it gets.
    let mut best: Option<Signature> = None;
    for signer in signers.nodes() {
        let signature = checked(&signer, kind, &words, &certs).unwrap_or(Signature { certs: certs.clone(), at: None, check: Check::Unknown });
        if best.as_ref().is_none_or(|best| signature.check == Check::Holds && best.check != Check::Holds) {
            best = Some(signature);
        }
    }
    Some((best, words))
}

/// Whether `id` names this certificate, by its issuer and number or by its key.
fn names(id: &Node<'_>, cert: &Cert) -> bool {
    match id.tag {
        asn1::SEQUENCE => {
            let mut parts = id.nodes();
            parts.next().is_some_and(|issuer| issuer.whole == cert.issuer) && parts.next().is_some_and(|serial| serial.inner == cert.serial)
        }
        // `[0]`, once as plain bytes and once as a sequence of the key's number and other things.
        0x80 => cert.key_id.as_deref() == Some(id.inner),
        0xa0 => cert.key_id.as_deref() == id.nodes().want(asn1::OCTETS).map(|key| key.inner),
        _ => false,
    }
}

fn checked(signer: &Node<'_>, kind: &[u8], words: &[u8], certs: &[Cert]) -> Option<Signature> {
    let mut parts = signer.nodes();
    parts.want(asn1::INTEGER)?;
    let id = parts.next()?;
    let hash = Hash::read(&parts.want(asn1::SEQUENCE)?);
    let attributes = parts.want(asn1::field(0));
    let method = parts.want(asn1::SEQUENCE)?;
    let signature = parts.want(asn1::OCTETS)?.octets()?;
    let own = certs.iter().position(|cert| names(&id, cert));
    let mut certs = certs.to_vec();
    if let Some(own) = own {
        certs[..=own].rotate_right(1);
    }
    let mut found = Signature { certs, at: None, check: Check::Unknown };
    let attribute = |wanted: &[u8]| attributes?.nodes().find(|one| one.nodes().next().is_some_and(|id| id.inner == wanted))?.nodes().nth(1)?.nodes().next();
    found.at = attribute(SIGNING_TIME).and_then(|time| time.time());
    let (Some(_), Some(hash)) = (own, hash) else { return Some(found) };
    // With attributes the signature is over them, and the words only have to have the hash that stands there.
    let signed = match attributes {
        Some(attributes) => {
            let same = attribute(MESSAGE_DIGEST).and_then(|own| own.octets()).is_some_and(|own| own.as_ref() == hash.of(words)) && attribute(CONTENT_TYPE).is_none_or(|own| own.inner == kind);
            if !same {
                found.check = Check::Changed;
                return Some(found);
            }
            Cow::Owned(asn1::value(asn1::SET, attributes.inner))
        }
        None => Cow::Borrowed(words),
    };
    found.check = match Method::read(&method, Some(hash)).and_then(|method| method.verify(&found.certs[0].key, &signed, &signature)) {
        Some(true) => Check::Holds,
        Some(false) => Check::Changed,
        None => Check::Unknown,
    };
    Some(found)
}

fn unpack(data: &Node<'_>) -> Option<Vec<u8>> {
    let mut parts = data.nodes();
    parts.want(asn1::INTEGER)?;
    parts.want(asn1::SEQUENCE)?;
    let packed = enclosed(&parts.want(asn1::SEQUENCE)?)?.1?;
    let mut words = Vec::new();
    flate2::read::ZlibDecoder::new(&packed[..]).take(MOST).read_to_end(&mut words).ok()?;
    Some(words)
}

/// The key of a message as it was sealed for one of its readers.
enum Sealed<'a> {
    Rsa { padding: Option<Padding>, key: Cow<'a, [u8]> },
    Curve { point: &'a [u8], agreement: Option<Agreement>, wrap: Node<'a>, random: Option<Cow<'a, [u8]>>, key: Cow<'a, [u8]> },
}

fn open(data: &Node<'_>, keyring: &dyn Keyring) -> Result<Vec<u8>> {
    let own = keyring.own()?;
    let (readers, lock, words, attributes, tag) = envelope(data).ok_or_else(broken)?;
    let mut failure = None;
    for reader in readers.nodes() {
        for cert in &own {
            // Somebody else's, or one sealed for a password.
            let Some(sealed) = sealed(&reader, cert) else { continue };
            let Some(lock) = &lock else { return Err(broken()) };
            match unsealed(&sealed, cert, keyring).map(|key| key.and_then(|key| lock.open(&key, words.to_vec(), &attributes, &tag))) {
                Ok(Some(words)) => return Ok(words),
                Ok(None) => failure = failure.or(Some(broken())),
                // The keychain, or the user it asked, said no.
                Err(error) => failure = Some(error),
            }
        }
    }
    Err(failure.unwrap_or(Error::Refused(Reason::NoKey.into())))
}

type Envelope<'a> = (Node<'a>, Option<Lock>, Cow<'a, [u8]>, Vec<u8>, Cow<'a, [u8]>);

/// The readers, the method, the sealed words, and what the method that notices changes needs besides.
fn envelope<'a>(data: &Node<'a>) -> Option<Envelope<'a>> {
    let mut parts = data.nodes();
    parts.want(asn1::INTEGER)?;
    parts.want(asn1::field(0));
    let readers = parts.want(asn1::SET)?;
    let mut info = parts.want(asn1::SEQUENCE)?.nodes();
    info.want(asn1::OID)?;
    let lock = Lock::read(&info.want(asn1::SEQUENCE)?);
    let words = info.want(asn1::field(0)).or_else(|| info.want(asn1::plain(0)))?.octets()?;
    let attributes = parts.want(asn1::field(1)).map(|own| asn1::value(asn1::SET, own.inner)).unwrap_or_default();
    let tag = parts.want(asn1::OCTETS).and_then(|tag| tag.octets()).unwrap_or_default();
    Some((readers, lock, words, attributes, tag))
}

/// What a reader's part of the envelope holds for the owner of `cert`.
fn sealed<'a>(reader: &Node<'a>, cert: &Cert) -> Option<Sealed<'a>> {
    let mut parts = reader.nodes();
    parts.want(asn1::INTEGER)?;
    if reader.tag == asn1::SEQUENCE {
        names(&parts.next()?, cert).then_some(())?;
        let padding = Padding::read(&parts.want(asn1::SEQUENCE)?);
        return Some(Sealed::Rsa { padding, key: parts.want(asn1::OCTETS)?.octets()? });
    }
    if reader.tag != asn1::field(1) {
        return None;
    }
    // The sender's key, made for this message: an algorithm and a point.
    let sender = parts.want(asn1::field(0))?.nodes().want(asn1::field(1))?;
    let point = sender.nodes().nth(1)?.bits()?;
    let random = parts.want(asn1::field(1)).and_then(|own| own.nodes().next()?.octets());
    let mut method = parts.want(asn1::SEQUENCE)?.nodes();
    let agreement = Agreement::read(method.want(asn1::OID)?.inner);
    let wrap = method.want(asn1::SEQUENCE)?;
    let key = parts.want(asn1::SEQUENCE)?.nodes().find_map(|own| {
        let mut parts = own.nodes();
        names(&parts.next()?, cert).then_some(())?;
        parts.want(asn1::OCTETS)?.octets()
    })?;
    Some(Sealed::Curve { point, agreement, wrap, random, key })
}

/// The key of the message. None when it is sealed in a way nobody here knows, or does not come out whole.
fn unsealed(sealed: &Sealed<'_>, cert: &Cert, keyring: &dyn Keyring) -> Result<Option<Vec<u8>>> {
    match (sealed, &cert.key) {
        (Sealed::Rsa { padding: Some(padding), key }, Key::Rsa(_)) => keyring.open(cert, *padding, key).map(Some),
        (Sealed::Curve { point, agreement: Some(agreement), wrap, random, key }, Key::Ec(..)) => {
            let secret = keyring.share(cert, point)?;
            Ok(agreement.key(&secret, wrap, random.as_deref()).and_then(|own| crypt::unwrap_key(&own, key)))
        }
        _ => Ok(None),
    }
}

/// `SEQUENCE { issuer, number }`: how a certificate is named.
fn name(cert: &Cert) -> Vec<u8> {
    asn1::sequence(&[&cert.issuer, &asn1::value(asn1::INTEGER, &cert.serial)])
}

fn shell(kind: &[u8], data: &[u8]) -> Vec<u8> {
    asn1::sequence(&[&asn1::oid(kind), &asn1::value(asn1::field(0), data)])
}

/// Signs `words`, which are to stand beside the result, with the key of `cert`. The certificates in `along` go with it,
/// and `reply` is the one answers are to be encrypted for.
pub fn sign(words: &[u8], cert: &Cert, along: &[Cert], reply: Option<&Cert>, at: i64, keyring: &dyn Keyring) -> Result<Vec<u8>> {
    let hash = Hash::for_key(&cert.key);
    let attribute = |id: &[u8], value: &[u8]| asn1::sequence(&[&asn1::oid(id), &asn1::value(asn1::SET, value)]);
    let mut attributes = vec![
        attribute(CONTENT_TYPE, &asn1::oid(DATA)),
        attribute(SIGNING_TIME, &asn1::time(at)),
        attribute(MESSAGE_DIGEST, &asn1::octets(&hash.of(words))),
        attribute(CAPABILITIES, &asn1::sequence(&[&asn1::sequence(&[&asn1::oid(AES_256_CBC)]), &asn1::sequence(&[&asn1::oid(AES_128_CBC)])])),
    ];
    if let Some(reply) = reply {
        attributes.push(attribute(PREFERRED_KEY, &asn1::value(asn1::field(0), asn1::read(&name(reply)).expect("just written").inner)));
    }
    let attributes = asn1::set(attributes);
    let signature = keyring.sign(cert, hash, &attributes)?;
    let method = asn1::sequence(&[&asn1::oid(hash.id())]);
    let mut certs = vec![cert];
    certs.extend(reply);
    certs.extend(along);
    let mut seen: Vec<&Cert> = Vec::new();
    certs.retain(|cert| {
        !seen.contains(cert) && {
            seen.push(cert);
            true
        }
    });
    let inner = asn1::read(&attributes).expect("just written").inner;
    let signer = asn1::sequence(&[&asn1::number(1), &name(cert), &method, &asn1::value(asn1::field(0), inner), &crypt::method(&cert.key, hash), &asn1::octets(&signature)]);
    let certs: Vec<u8> = certs.iter().flat_map(|cert| cert.der().to_vec()).collect();
    Ok(shell(
        SIGNED,
        &asn1::sequence(&[&asn1::number(1), &asn1::value(asn1::SET, &method), &asn1::sequence(&[&asn1::oid(DATA)]), &asn1::value(asn1::field(0), &certs), &asn1::value(asn1::SET, &signer)]),
    ))
}

/// Encrypts `words` for the owners of these certificates. None when one of them has a key nobody here knows.
pub fn encrypt(words: &[u8], readers: &[Cert]) -> Option<Vec<u8>> {
    let (key, method, sealed) = crypt::lock(words)?;
    let mut curves = false;
    let readers = readers.iter().map(|cert| match &cert.key {
        Key::Rsa(own) => {
            let method = asn1::sequence(&[&asn1::oid(x509::RSA), &[asn1::NULL, 0]]);
            Some(asn1::sequence(&[&asn1::number(0), &name(cert), &method, &asn1::octets(&crypt::seal_key(&key, own)?)]))
        }
        Key::Ec(curve, point) => {
            curves = true;
            let (own, method, sealed) = crypt::seal_for_point(&key, *curve, point)?;
            let kind = asn1::sequence(&[&asn1::oid(x509::EC), &asn1::oid(curve.id())]);
            let sender = asn1::value(asn1::field(0), &asn1::value(asn1::field(1), &[kind, asn1::bits(&own)].concat()));
            let keys = asn1::sequence(&[&asn1::sequence(&[&name(cert), &asn1::octets(&sealed)])]);
            Some(asn1::value(asn1::field(1), &[asn1::number(3), sender, method, keys].concat()))
        }
        Key::Other => None,
    });
    let readers = asn1::set(readers.collect::<Option<Vec<_>>>()?);
    let words = asn1::sequence(&[&asn1::oid(DATA), &method, &asn1::value(asn1::plain(0), &sealed)]);
    Some(shell(ENVELOPED, &asn1::sequence(&[&asn1::number(if curves { 2 } else { 0 }), &readers, &words])))
}
