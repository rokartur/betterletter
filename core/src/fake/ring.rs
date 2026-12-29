//! A keychain in memory, with an authority of its own: for tests and for trying signed and encrypted mail without a
//! certificate.

use std::sync::Mutex;

use aws_lc_rs::agreement;
use aws_lc_rs::encoding::AsDer as _;
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::{
    KeyPair, KeySize, OAEP_SHA1_MGF1SHA1, OAEP_SHA256_MGF1SHA256, OAEP_SHA384_MGF1SHA384, OAEP_SHA512_MGF1SHA512, OaepPrivateDecryptingKey, Pkcs1PrivateDecryptingKey, PrivateDecryptingKey,
};
use aws_lc_rs::signature::{self, EcdsaKeyPair, KeyPair as _, RsaKeyPair};

use crate::asn1;
use crate::error::{Distrust, Error, Reason, Result};
use crate::keyring::Keyring;
use crate::smime::{Hash, Padding};
use crate::x509::{self, Cert, Curve, Key};

/// Somebody with a certificate, and the private key of it as PKCS #8.
struct Person {
    cert: Cert,
    key: Vec<u8>,
    own: bool,
}

/// What kind of key somebody has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Rsa,
    Curve(Curve),
}

/// What a certificate is to say.
#[derive(Clone, Debug)]
pub struct Wish<'a> {
    pub name: &'a str,
    pub email: &'a str,
    pub kind: Kind,
    /// The bits of the key usage, or anything goes.
    pub usage: Option<u8>,
    /// From when on and until when, in seconds since 1970.
    pub span: (i64, i64),
    /// From the authority this ring trusts.
    pub vouched: bool,
    /// The private key is here.
    pub own: bool,
}

/// The keychain. It trusts its own authority and nobody else.
pub struct Ring {
    authority: (Cert, Vec<u8>),
    /// One nobody trusts.
    stranger: (Cert, Vec<u8>),
    people: Mutex<Vec<Person>>,
}

const CURVES: [(Curve, &signature::EcdsaSigningAlgorithm, &agreement::Algorithm); 3] = [
    (Curve::P256, &signature::ECDSA_P256_SHA256_ASN1_SIGNING, &agreement::ECDH_P256),
    (Curve::P384, &signature::ECDSA_P384_SHA384_ASN1_SIGNING, &agreement::ECDH_P384),
    (Curve::P521, &signature::ECDSA_P521_SHA512_ASN1_SIGNING, &agreement::ECDH_P521),
];

fn methods(curve: Curve) -> (&'static signature::EcdsaSigningAlgorithm, &'static agreement::Algorithm) {
    let (_, signs, agrees) = CURVES.into_iter().find(|(own, ..)| *own == curve).expect("all three are there");
    (signs, agrees)
}

/// A new key: the private half as PKCS #8 and the public one as a certificate has it.
fn make(kind: Kind) -> (Vec<u8>, Vec<u8>) {
    match kind {
        Kind::Rsa => {
            let pair = KeyPair::generate(KeySize::Rsa2048).expect("a key");
            let public = asn1::sequence(&[&asn1::sequence(&[&asn1::oid(x509::RSA), &[asn1::NULL, 0]]), &asn1::bits(pair.public_key().as_ref())]);
            (pair.as_der().expect("its own form").as_ref().to_vec(), public)
        }
        Kind::Curve(curve) => {
            let key = EcdsaKeyPair::generate_pkcs8(methods(curve).0, &SystemRandom::new()).expect("a key").as_ref().to_vec();
            let pair = EcdsaKeyPair::from_pkcs8(methods(curve).0, &key).expect("just made");
            let public = asn1::sequence(&[&asn1::sequence(&[&asn1::oid(x509::EC), &asn1::oid(curve.id())]), &asn1::bits(pair.public_key().as_ref())]);
            (key, public)
        }
    }
}

fn signed(key: &Key, private: &[u8], hash: Hash, words: &[u8]) -> Vec<u8> {
    let random = SystemRandom::new();
    match key {
        Key::Ec(curve, _) => EcdsaKeyPair::from_pkcs8(methods(*curve).0, private).expect("a key").sign(&random, words).expect("a signature").as_ref().to_vec(),
        _ => {
            let pair = RsaKeyPair::from_pkcs8(private).expect("a key");
            let mut signature = vec![0; pair.public_modulus_len()];
            let method = match hash {
                Hash::Sha512 => &signature::RSA_PKCS1_SHA512,
                Hash::Sha384 => &signature::RSA_PKCS1_SHA384,
                _ => &signature::RSA_PKCS1_SHA256,
            };
            pair.sign(method, &random, words, &mut signature).expect("a signature");
            signature
        }
    }
}

fn distinguished(name: &str) -> Vec<u8> {
    asn1::sequence(&[&asn1::value(asn1::SET, &asn1::sequence(&[&asn1::oid(&[0x55, 4, 3]), &asn1::value(asn1::UTF8, name.as_bytes())]))])
}

/// A certificate for `wish`, vouched for by `by`, or by its own key when there is nobody.
fn certificate(wish: &Wish<'_>, by: Option<&(Cert, Vec<u8>)>) -> (Cert, Vec<u8>) {
    let (key, public) = make(wish.kind);
    let subject = distinguished(wish.name);
    let mut serial = [0u8; 16];
    getrandom::fill(&mut serial).expect("random numbers");
    serial[0] = serial[0] & 0x7f | 1;
    let extension = |id: u8, value: &[u8]| asn1::sequence(&[&asn1::oid(&[0x55, 0x1d, id]), &asn1::octets(value)]);
    let mut extensions = vec![extension(14, &asn1::octets(&Hash::Sha1.of(&public)))];
    if let Some(usage) = wish.usage {
        extensions.push(extension(15, &asn1::value(asn1::BITS, &[0, usage])));
    }
    if by.is_none() {
        extensions.push(extension(19, &asn1::sequence(&[&[asn1::BOOLEAN, 1, 0xff]])));
    } else {
        extensions.push(extension(17, &asn1::sequence(&[&asn1::value(0x81, wish.email.as_bytes())])));
        extensions.push(extension(37, &asn1::sequence(&[&asn1::oid(&[0x2b, 6, 1, 5, 5, 7, 3, 4])])));
    }
    let extensions: Vec<&[u8]> = extensions.iter().map(Vec::as_slice).collect();
    // Authorities here have keys on the first curve.
    let method = asn1::sequence(&[&asn1::oid(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3, 2])]);
    let words = asn1::sequence(&[
        &asn1::value(asn1::field(0), &asn1::number(2)),
        &asn1::value(asn1::INTEGER, &serial),
        &method,
        by.map_or(&subject, |(cert, _)| &cert.subject),
        &asn1::sequence(&[&asn1::time(wish.span.0), &asn1::time(wish.span.1)]),
        &subject,
        &public,
        &asn1::value(asn1::field(3), &asn1::sequence(&extensions)),
    ]);
    let signature = signed(&Key::Ec(Curve::P256, Vec::new()), by.map_or(&key, |(_, key)| key), Hash::Sha256, &words);
    (Cert::read(&asn1::sequence(&[&words, &method, &asn1::bits(&signature)])).expect("just made"), key)
}

const YEAR: i64 = 366 * 86_400;

impl Default for Ring {
    fn default() -> Ring {
        Ring::new()
    }
}

impl Ring {
    pub fn new() -> Ring {
        let now = crate::oauth::now();
        let authority = |name| certificate(&Wish { name, email: "", kind: Kind::Curve(Curve::P256), usage: None, span: (now - 5 * YEAR, now + 5 * YEAR), vouched: false, own: false }, None);
        Ring { authority: authority("Sample Mail Authority"), stranger: authority("Unknown Authority"), people: Mutex::default() }
    }

    /// The certificate of the authority this ring trusts.
    pub fn authority(&self) -> &Cert {
        &self.authority.0
    }

    /// Somebody with a usual certificate; `own` if the private key is here too.
    pub fn add(&self, name: &str, email: &str, own: bool) -> Cert {
        let now = crate::oauth::now();
        self.make(&Wish { name, email, kind: Kind::Rsa, usage: None, span: (now - YEAR, now + YEAR), vouched: true, own })
    }

    pub fn make(&self, wish: &Wish<'_>) -> Cert {
        let (cert, key) = certificate(wish, Some(if wish.vouched { &self.authority } else { &self.stranger }));
        self.people.lock().unwrap().push(Person { cert: cert.clone(), key, own: wish.own });
        cert
    }

    /// The same keychain at somebody else's computer: the private key of this certificate is there, and no other one.
    pub fn at(&self, cert: &Cert) -> Ring {
        let key = self.key(cert).expect("one of this ring's");
        Ring { authority: self.authority.clone(), stranger: self.stranger.clone(), people: Mutex::new(vec![Person { cert: cert.clone(), key, own: true }]) }
    }

    /// The private key of a certificate made here, as PKCS #8.
    pub fn key(&self, cert: &Cert) -> Result<Vec<u8>> {
        self.people.lock().unwrap().iter().find(|person| person.cert == *cert).map(|person| person.key.clone()).ok_or(Error::Refused(Reason::NoKey.into()))
    }
}

impl Keyring for Ring {
    fn own(&self) -> Result<Vec<Cert>> {
        Ok(self.people.lock().unwrap().iter().filter(|person| person.own).map(|person| person.cert.clone()).collect())
    }

    fn others(&self, email: &str) -> Vec<Cert> {
        self.people.lock().unwrap().iter().filter(|person| person.cert.is_for(email)).map(|person| person.cert.clone()).collect()
    }

    fn along(&self, _: &Cert) -> Vec<Cert> {
        Vec::new()
    }

    fn sign(&self, cert: &Cert, hash: Hash, words: &[u8]) -> Result<Vec<u8>> {
        Ok(signed(&cert.key, &self.key(cert)?, hash, words))
    }

    fn open(&self, cert: &Cert, padding: Padding, sealed: &[u8]) -> Result<Vec<u8>> {
        let refused = || Error::Refused(Reason::Keychain("the key does not fit".into()).into());
        let key = PrivateDecryptingKey::from_pkcs8(&self.key(cert)?).map_err(|_| refused())?;
        let mut open = vec![0; key.key_size_bytes()];
        let size = match padding {
            Padding::Pkcs1 => Pkcs1PrivateDecryptingKey::new(key).map_err(|_| refused())?.decrypt(sealed, &mut open).map_err(|_| refused())?.len(),
            Padding::Oaep(hash) => {
                let method = match hash {
                    Hash::Sha1 => &OAEP_SHA1_MGF1SHA1,
                    Hash::Sha256 => &OAEP_SHA256_MGF1SHA256,
                    Hash::Sha384 => &OAEP_SHA384_MGF1SHA384,
                    Hash::Sha512 => &OAEP_SHA512_MGF1SHA512,
                };
                OaepPrivateDecryptingKey::new(key).map_err(|_| refused())?.decrypt(method, sealed, &mut open, None).map_err(|_| refused())?.len()
            }
        };
        open.truncate(size);
        Ok(open)
    }

    fn share(&self, cert: &Cert, point: &[u8]) -> Result<Vec<u8>> {
        let refused = || Error::Refused(Reason::Keychain("the key does not fit".into()).into());
        let Key::Ec(curve, _) = cert.key else { return Err(refused()) };
        let method = methods(curve).1;
        let key = agreement::PrivateKey::from_private_key_der(method, &self.key(cert)?).map_err(|_| refused())?;
        agreement::agree(&key, agreement::UnparsedPublicKey::new(method, point), refused(), |secret| Ok(secret.to_vec()))
    }

    fn judge(&self, certs: &[Cert], at: i64, _: bool) -> Option<Distrust> {
        let cert = certs.first()?;
        if at < cert.starts {
            return Some(Distrust::Early);
        }
        if at > cert.ends {
            return Some(Distrust::Expired);
        }
        let vouched = || {
            let (words, method, signature) = cert.vouched()?;
            crate::smime::holds(&self.authority.0.key, &method, None, words, signature)
        };
        (vouched() != Some(true)).then_some(Distrust::Issuer)
    }
}
