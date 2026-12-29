//! Certificates as mail needs them: whose they are, what they are good for, and the public key in them. Whether to
//! trust one is not decided here but by the system (`keyring`).

use std::fmt::{self, Write as _};
use std::sync::Arc;

use sha2::{Digest as _, Sha256};

use crate::asn1::{self, Node};

/// A certificate and what it says.
#[derive(Clone)]
pub struct Cert {
    der: Arc<[u8]>,
    /// The signed part of it, for whoever checks the signature of its issuer.
    signed: (usize, usize),
    pub serial: Vec<u8>,
    /// The names as they are written in it, which is how certificates refer to one another.
    pub issuer: Vec<u8>,
    pub subject: Vec<u8>,
    /// In seconds since 1970.
    pub starts: i64,
    pub ends: i64,
    pub key: Key,
    /// The addresses it was made out to.
    pub emails: Vec<String>,
    pub key_id: Option<Vec<u8>>,
    usage: Option<u8>,
    purposes: Option<Vec<Vec<u8>>>,
    /// It vouches for other certificates.
    pub authority: bool,
}

/// A public key, in the form each kind is used in.
#[derive(Clone, PartialEq, Eq)]
pub enum Key {
    /// An `RSAPublicKey`.
    Rsa(Vec<u8>),
    /// A point on the curve, not compressed.
    Ec(Curve, Vec<u8>),
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Curve {
    P256,
    P384,
    P521,
}

pub const RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 1];
pub const EC: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 2, 1];

impl Curve {
    pub fn id(self) -> &'static [u8] {
        match self {
            Curve::P256 => &[0x2a, 0x86, 0x48, 0xce, 0x3d, 3, 1, 7],
            Curve::P384 => &[0x2b, 0x81, 4, 0, 0x22],
            Curve::P521 => &[0x2b, 0x81, 4, 0, 0x23],
        }
    }

    pub fn of(id: &[u8]) -> Option<Curve> {
        [Curve::P256, Curve::P384, Curve::P521].into_iter().find(|curve| curve.id() == id)
    }
}

const COMMON_NAME: &[u8] = &[0x55, 4, 3];
const ORGANIZATION: &[u8] = &[0x55, 4, 10];
const UNIT: &[u8] = &[0x55, 4, 11];
const EMAIL: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 1];

const KEY_ID: &[u8] = &[0x55, 0x1d, 14];
const USAGE: &[u8] = &[0x55, 0x1d, 15];
const OTHER_NAMES: &[u8] = &[0x55, 0x1d, 17];
const CONSTRAINTS: &[u8] = &[0x55, 0x1d, 19];
const PURPOSES: &[u8] = &[0x55, 0x1d, 37];
const ANY_PURPOSE: &[u8] = &[0x55, 0x1d, 37, 0];
const FOR_MAIL: &[u8] = &[0x2b, 6, 1, 5, 5, 7, 3, 4];
/// An address with letters beyond ASCII before the `@` (RFC 9598).
const WIDE_EMAIL: &[u8] = &[0x2b, 6, 1, 5, 5, 7, 8, 9];

// Bits of the key usage, from the first.
const SIGNS: u8 = 0x80;
const SIGNS_FOR_GOOD: u8 = 0x40;
const SEALS_KEYS: u8 = 0x20;
const AGREES: u8 = 0x08;

impl Cert {
    pub fn read(der: &[u8]) -> Option<Cert> {
        let whole = asn1::read(der)?;
        let signed = whole.nodes().next()?;
        let start = signed.whole.as_ptr() as usize - der.as_ptr() as usize;
        let mut parts = signed.nodes();
        parts.want(asn1::field(0));
        let serial = parts.want(asn1::INTEGER)?.inner.to_vec();
        parts.want(asn1::SEQUENCE)?;
        let issuer = parts.want(asn1::SEQUENCE)?;
        let mut span = parts.want(asn1::SEQUENCE)?.nodes();
        let (starts, ends) = (span.next()?.time()?, span.next()?.time()?);
        let subject = parts.want(asn1::SEQUENCE)?;
        let key = Key::read(&parts.want(asn1::SEQUENCE)?)?;
        let mut cert = Cert {
            der: whole.whole.into(),
            signed: (start, signed.whole.len()),
            serial,
            issuer: issuer.whole.to_vec(),
            subject: subject.whole.to_vec(),
            starts,
            ends,
            key,
            emails: names(&subject, EMAIL),
            key_id: None,
            usage: None,
            purposes: None,
            authority: false,
        };
        let extensions = parts.find(|part| part.tag == asn1::field(3)).and_then(|part| part.nodes().next());
        for extension in extensions.iter().flat_map(Node::nodes) {
            let mut parts = extension.nodes();
            let Some(kind) = parts.want(asn1::OID) else { continue };
            parts.want(asn1::BOOLEAN);
            let Some(value) = parts.want(asn1::OCTETS).and_then(|value| asn1::read(value.inner)) else { continue };
            match kind.inner {
                KEY_ID => cert.key_id = Some(value.inner.to_vec()),
                USAGE => cert.usage = Some(value.inner.get(1).copied().unwrap_or(0)),
                CONSTRAINTS => cert.authority = value.nodes().want(asn1::BOOLEAN).is_some_and(|own| own.inner != [0]),
                PURPOSES => cert.purposes = Some(value.nodes().map(|purpose| purpose.inner.to_vec()).collect()),
                OTHER_NAMES => cert.emails.extend(value.nodes().filter_map(|name| match name.tag {
                    0x81 => Some(name.text()),
                    0xa0 => {
                        let mut parts = name.nodes();
                        parts.want(asn1::OID).filter(|kind| kind.inner == WIDE_EMAIL)?;
                        Some(parts.next()?.nodes().next()?.text())
                    }
                    _ => None,
                })),
                _ => {}
            }
        }
        let mut seen: Vec<String> = Vec::new();
        cert.emails.retain(|email| {
            let new = !seen.iter().any(|own| own.eq_ignore_ascii_case(email));
            seen.push(email.clone());
            new
        });
        Some(cert)
    }

    pub fn der(&self) -> &[u8] {
        &self.der
    }

    /// What its issuer signed, with which method, and the signature.
    pub fn vouched(&self) -> Option<(&[u8], Node<'_>, &[u8])> {
        let mut parts = asn1::read(&self.der)?.nodes();
        parts.next()?;
        Some((&self.der[self.signed.0..][..self.signed.1], parts.want(asn1::SEQUENCE)?, parts.next()?.bits()?))
    }

    pub fn is_for(&self, email: &str) -> bool {
        self.emails.iter().any(|own| own.eq_ignore_ascii_case(email))
    }

    fn is_for_mail(&self) -> bool {
        self.purposes.as_ref().is_none_or(|purposes| purposes.iter().any(|purpose| [ANY_PURPOSE, FOR_MAIL].contains(&&purpose[..])))
    }

    fn allows(&self, bits: u8) -> bool {
        self.usage.is_none_or(|usage| usage & bits != 0) && self.is_for_mail()
    }

    /// Mail may be signed with its key.
    pub fn signs(&self) -> bool {
        self.key != Key::Other && self.allows(SIGNS | SIGNS_FOR_GOOD)
    }

    /// Mail may be encrypted for its key.
    pub fn seals(&self) -> bool {
        match self.key {
            Key::Rsa(_) => self.allows(SEALS_KEYS),
            Key::Ec(..) => self.allows(AGREES),
            Key::Other => false,
        }
    }

    pub fn is_valid(&self, at: i64) -> bool {
        (self.starts..=self.ends).contains(&at)
    }

    /// Whom it was made out to: a name, or else an address.
    pub fn holder(&self) -> String {
        self.holder_name().or_else(|| self.emails.first().cloned()).unwrap_or_default()
    }

    /// The name in it, if there is one that is no address.
    pub fn holder_name(&self) -> Option<String> {
        name(&self.subject, &[COMMON_NAME, ORGANIZATION]).filter(|name| !name.contains('@'))
    }

    pub fn issued_by(&self) -> String {
        name(&self.issuer, &[COMMON_NAME, ORGANIZATION, UNIT]).unwrap_or_default()
    }

    /// Its number and its fingerprint, the way certificates are compared by eye.
    pub fn serial_text(&self) -> String {
        pairs(self.serial.strip_prefix(&[0]).filter(|rest| !rest.is_empty()).unwrap_or(&self.serial))
    }

    pub fn fingerprint(&self) -> String {
        pairs(&Sha256::digest(&self.der))
    }

    /// `other` is what this one names as its issuer.
    pub fn is_issued_by(&self, other: &Cert) -> bool {
        self.issuer == other.subject
    }
}

impl PartialEq for Cert {
    fn eq(&self, other: &Cert) -> bool {
        self.der == other.der
    }
}

impl Eq for Cert {}

impl fmt::Debug for Cert {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Cert({} {:?} by {})", self.holder(), self.emails, self.issued_by())
    }
}

impl Key {
    /// Reads a `SubjectPublicKeyInfo`.
    pub fn read(info: &Node<'_>) -> Option<Key> {
        let mut parts = info.nodes();
        let mut kind = parts.want(asn1::SEQUENCE)?.nodes();
        let bits = parts.want(asn1::BITS)?.bits()?;
        Some(match kind.want(asn1::OID)?.inner {
            RSA => Key::Rsa(bits.to_vec()),
            // A point begins with 4 when both its halves are there.
            EC => match kind.want(asn1::OID).and_then(|curve| Curve::of(curve.inner)) {
                Some(curve) if bits.first() == Some(&4) => Key::Ec(curve, bits.to_vec()),
                _ => Key::Other,
            },
            _ => Key::Other,
        })
    }
}

/// The value of the first of `kinds` that a name has.
fn name(whole: &[u8], kinds: &[&[u8]]) -> Option<String> {
    let node = asn1::read(whole)?;
    kinds.iter().find_map(|kind| names(&node, kind).pop())
}

/// Every value of one kind in a name.
fn names(name: &Node<'_>, kind: &[u8]) -> Vec<String> {
    let all = name.nodes().flat_map(|set| set.nodes()).filter_map(|pair| {
        let mut parts = pair.nodes();
        parts.want(asn1::OID).filter(|own| own.inner == kind)?;
        Some(parts.next()?.text().trim().to_string())
    });
    all.filter(|text| !text.is_empty()).collect()
}

/// `0A:1B:2C`.
fn pairs(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 3);
    for (at, byte) in bytes.iter().enumerate() {
        let _ = write!(text, "{}{byte:02X}", if at > 0 { ":" } else { "" });
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcgen::{CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair, KeyUsagePurpose, SanType};

    fn made(change: impl FnOnce(&mut CertificateParams)) -> Cert {
        let mut params = CertificateParams::default();
        params.distinguished_name = rcgen::DistinguishedName::new();
        params.distinguished_name.push(DnType::OrganizationName, "Pracownia");
        params.distinguished_name.push(DnType::CommonName, "Łucja Wrona");
        params.subject_alt_names = vec![SanType::Rfc822Name("lucja@example.org".try_into().unwrap()), SanType::Rfc822Name("l.wrona@example.org".try_into().unwrap())];
        change(&mut params);
        let key = KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        Cert::read(params.self_signed(&key).unwrap().der()).unwrap()
    }

    #[test]
    fn a_certificate_says_whose_it_is() {
        let cert = made(|params| {
            params.not_before = rcgen::date_time_ymd(2026, 1, 2);
            params.not_after = rcgen::date_time_ymd(2061, 1, 2);
        });
        assert_eq!((cert.holder(), cert.issued_by()), ("Łucja Wrona".into(), "Łucja Wrona".into()));
        assert_eq!(cert.emails, ["lucja@example.org", "l.wrona@example.org"]);
        assert!(cert.is_for("Lucja@Example.org") && !cert.is_for("jan@example.org"));
        assert!(cert.is_valid(1_800_000_000) && !cert.is_valid(1_700_000_000) && cert.is_valid(2_871_000_000));
        assert!(matches!(&cert.key, Key::Ec(Curve::P256, point) if point.len() == 65));
        assert!(cert.is_issued_by(&cert) && !cert.authority);
        assert_eq!(cert.fingerprint().len(), 32 * 3 - 1);
        assert_eq!(Cert::read(cert.der()).unwrap(), cert);
        assert_eq!(Cert::read(&cert.der()[..200]), None);
    }

    #[test]
    fn a_certificate_says_what_it_is_good_for() {
        let any = made(|_| {});
        assert!(any.signs() && any.seals(), "one that says nothing forbids nothing");
        let signs = made(|params| params.key_usages = vec![KeyUsagePurpose::DigitalSignature]);
        assert!(signs.signs() && !signs.seals());
        let seals = made(|params| {
            params.key_usages = vec![KeyUsagePurpose::KeyAgreement];
            params.extended_key_usages = vec![ExtendedKeyUsagePurpose::EmailProtection, ExtendedKeyUsagePurpose::ClientAuth];
        });
        assert!(!seals.signs() && seals.seals());
        let web = made(|params| params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth]);
        assert!(!web.signs() && !web.seals());
        let authority = made(|params| params.is_ca = IsCa::Ca(rcgen::BasicConstraints::Unconstrained));
        assert!(authority.authority && authority.key_id.is_some());
    }
}
