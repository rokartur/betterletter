//! Private keys and trust, for mail sealed with S/MIME. The keys stay with whoever holds them, which is the system's
//! keychain; this app only asks for them to be used.

use crate::error::{Distrust, Error, Reason, Result};
use crate::smime::{Hash, Padding};
use crate::x509::Cert;

pub trait Keyring: Send + Sync {
    /// The certificates whose private keys are here.
    fn own(&self) -> Result<Vec<Cert>>;

    /// The certificates of others that are kept for an address.
    fn others(&self, email: &str) -> Vec<Cert>;

    /// What goes along with a certificate so that others can follow it to an authority they know, without that one.
    fn along(&self, cert: &Cert) -> Vec<Cert>;

    /// Signs `words` with the key of `cert`: PKCS #1 with RSA, the usual two numbers with a curve.
    fn sign(&self, cert: &Cert, hash: Hash, words: &[u8]) -> Result<Vec<u8>>;

    /// Opens a short key that was sealed for the RSA key of `cert`.
    fn open(&self, cert: &Cert, padding: Padding, sealed: &[u8]) -> Result<Vec<u8>>;

    /// The secret the key of `cert`, which is on a curve, has in common with the owner of this point.
    fn share(&self, cert: &Cert, point: &[u8]) -> Result<Vec<u8>>;

    /// None when the first of these certificates could be trusted for mail at that time; otherwise what is wrong. The
    /// others may help to follow it to an authority. Not `online`, nobody is asked whether it was revoked.
    fn judge(&self, certs: &[Cert], at: i64, online: bool) -> Option<Distrust>;
}

/// No keys, and trust in nobody: where there is no keychain.
pub struct Nobody;

impl Keyring for Nobody {
    fn own(&self) -> Result<Vec<Cert>> {
        Ok(Vec::new())
    }

    fn others(&self, _: &str) -> Vec<Cert> {
        Vec::new()
    }

    fn along(&self, _: &Cert) -> Vec<Cert> {
        Vec::new()
    }

    fn sign(&self, _: &Cert, _: Hash, _: &[u8]) -> Result<Vec<u8>> {
        Err(Error::Refused(Reason::NoKey.into()))
    }

    fn open(&self, _: &Cert, _: Padding, _: &[u8]) -> Result<Vec<u8>> {
        Err(Error::Refused(Reason::NoKey.into()))
    }

    fn share(&self, _: &Cert, _: &[u8]) -> Result<Vec<u8>> {
        Err(Error::Refused(Reason::NoKey.into()))
    }

    fn judge(&self, _: &[Cert], _: i64, _: bool) -> Option<Distrust> {
        Some(Distrust::Issuer)
    }
}

/// The certificate to sign mail from `email` with: the newest one that is good for it at that time.
pub fn signer(own: &[Cert], email: &str, at: i64) -> Option<Cert> {
    newest(own.iter().filter(|cert| cert.is_for(email) && cert.signs() && cert.is_valid(at)))
}

/// The certificate to encrypt mail for `email` with.
pub fn reader(certs: &[Cert], email: &str, at: i64) -> Option<Cert> {
    newest(certs.iter().filter(|cert| cert.is_for(email) && cert.seals() && cert.is_valid(at)))
}

fn newest<'a>(certs: impl Iterator<Item = &'a Cert>) -> Option<Cert> {
    certs.max_by_key(|cert| cert.starts).cloned()
}

#[cfg(target_os = "macos")]
pub use system::System;

#[cfg(target_os = "macos")]
mod system {
    use core_foundation::base::TCFType as _;
    use core_foundation::data::CFData;
    use core_foundation::date::CFDate;
    use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
    use core_foundation::error::{CFError, CFErrorRef};
    use core_foundation::string::{CFString, CFStringRef};
    use security_framework::certificate::SecCertificate;
    use security_framework::identity::SecIdentity;
    use security_framework::item::{ItemClass, ItemSearchOptions, Limit, Reference, SearchResult};
    use security_framework::key::{Algorithm, SecKey};
    use security_framework::policy::SecPolicy;
    use security_framework::trust::SecTrust;
    use security_framework_sys::base::SecPolicyRef;
    use security_framework_sys::certificate::kSecPolicyAppleSMIME;
    use security_framework_sys::item::{kSecAttrKeyClass, kSecAttrKeyClassPublic, kSecAttrKeyType, kSecAttrKeyTypeECSECPrimeRandom};
    use security_framework_sys::key::SecKeyCreateWithData;

    use super::{Cert, Distrust, Error, Hash, Keyring, Padding, Reason, Result};
    use crate::x509::Key;

    /// The keychain of the user, and whom the system and the user trust. The system itself asks before a key is used for
    /// the first time.
    pub struct System;

    /// `errSecItemNotFound`.
    const NOT_FOUND: i32 = -25300;

    unsafe extern "C" {
        fn SecPolicyCreateWithProperties(identifier: CFStringRef, properties: CFDictionaryRef) -> SecPolicyRef;
    }

    fn refused(why: impl ToString) -> Error {
        Error::Refused(Reason::Keychain(why.to_string()).into())
    }

    fn search(class: ItemClass) -> Result<Vec<Reference>> {
        match ItemSearchOptions::new().class(class).load_refs(true).limit(Limit::All).search() {
            Ok(found) => Ok(found.into_iter().filter_map(|found| if let SearchResult::Ref(reference) = found { Some(reference) } else { None }).collect()),
            Err(error) if error.code() == NOT_FOUND => Ok(Vec::new()),
            Err(error) => Err(refused(error)),
        }
    }

    fn identities() -> Result<Vec<(SecIdentity, Cert)>> {
        let known = |found| if let Reference::Identity(identity) = found { Some(identity) } else { None };
        Ok(search(ItemClass::identity())?
            .into_iter()
            .filter_map(known)
            .filter_map(|identity| Some((Cert::read(&identity.certificate().ok()?.to_der())?, identity)))
            .map(|(cert, identity)| (identity, cert))
            .collect())
    }

    fn key(cert: &Cert) -> Result<SecKey> {
        let identity = identities()?.into_iter().find(|(_, own)| own == cert).ok_or(Error::Refused(Reason::NoKey.into()))?.0;
        identity.private_key().map_err(refused)
    }

    fn trust(certs: &[Cert]) -> Option<SecTrust> {
        let certs: Vec<SecCertificate> = certs.iter().filter_map(|cert| SecCertificate::from_der(cert.der()).ok()).collect();
        let policy = unsafe { SecPolicyCreateWithProperties(kSecPolicyAppleSMIME, std::ptr::null()) };
        if policy.is_null() || certs.is_empty() {
            return None;
        }
        SecTrust::create_with_certificates(&certs, &[unsafe { SecPolicy::wrap_under_create_rule(policy) }]).ok()
    }

    fn sign(key: &SecKey, public: &Key, hash: Hash, words: &[u8]) -> Result<Vec<u8>> {
        let method = match (public, hash) {
            (Key::Ec(..), Hash::Sha384) => Algorithm::ECDSASignatureMessageX962SHA384,
            (Key::Ec(..), Hash::Sha512) => Algorithm::ECDSASignatureMessageX962SHA512,
            (Key::Ec(..), _) => Algorithm::ECDSASignatureMessageX962SHA256,
            (_, Hash::Sha384) => Algorithm::RSASignatureMessagePKCS1v15SHA384,
            (_, Hash::Sha512) => Algorithm::RSASignatureMessagePKCS1v15SHA512,
            _ => Algorithm::RSASignatureMessagePKCS1v15SHA256,
        };
        key.create_signature(method, words).map_err(refused)
    }

    fn open(key: &SecKey, padding: Padding, sealed: &[u8]) -> Result<Vec<u8>> {
        let method = match padding {
            Padding::Pkcs1 => Algorithm::RSAEncryptionPKCS1,
            Padding::Oaep(Hash::Sha1) => Algorithm::RSAEncryptionOAEPSHA1,
            Padding::Oaep(Hash::Sha256) => Algorithm::RSAEncryptionOAEPSHA256,
            Padding::Oaep(Hash::Sha384) => Algorithm::RSAEncryptionOAEPSHA384,
            Padding::Oaep(Hash::Sha512) => Algorithm::RSAEncryptionOAEPSHA512,
        };
        key.decrypt_data(method, sealed).map_err(refused)
    }

    fn share(key: &SecKey, point: &[u8]) -> Result<Vec<u8>> {
        let public = given(point, unsafe { kSecAttrKeyTypeECSECPrimeRandom }, unsafe { kSecAttrKeyClassPublic })?;
        // The plain secret is as long as a coordinate, whatever is asked for here.
        key.key_exchange(Algorithm::ECDHKeyExchangeStandard, &public, point.len() / 2, None).map_err(refused)
    }

    /// A key from its bytes, which no keychain gets to see.
    fn given(bytes: &[u8], kind: CFStringRef, half: CFStringRef) -> Result<SecKey> {
        unsafe {
            let about = CFDictionary::from_CFType_pairs(&[
                (CFString::wrap_under_get_rule(kSecAttrKeyType), CFString::wrap_under_get_rule(kind)),
                (CFString::wrap_under_get_rule(kSecAttrKeyClass), CFString::wrap_under_get_rule(half)),
            ]);
            let mut error: CFErrorRef = std::ptr::null_mut();
            let key = SecKeyCreateWithData(CFData::from_buffer(bytes).as_concrete_TypeRef(), about.as_concrete_TypeRef(), &mut error);
            match (key.is_null(), error.is_null()) {
                (false, _) => Ok(SecKey::wrap_under_create_rule(key)),
                (true, false) => Err(refused(CFError::wrap_under_create_rule(error))),
                (true, true) => Err(Error::Refused(Reason::BadSeal.into())),
            }
        }
    }

    impl Keyring for System {
        fn own(&self) -> Result<Vec<Cert>> {
            Ok(identities()?.into_iter().map(|(_, cert)| cert).collect())
        }

        fn others(&self, email: &str) -> Vec<Cert> {
            let all = search(ItemClass::certificate()).unwrap_or_default();
            let read = |found: Reference| if let Reference::Certificate(cert) = found { Cert::read(&cert.to_der()) } else { None };
            all.into_iter().filter_map(read).filter(|cert| cert.is_for(email)).collect()
        }

        fn along(&self, cert: &Cert) -> Vec<Cert> {
            let Some(trust) = trust(std::slice::from_ref(cert)) else { return Vec::new() };
            let _ = trust.evaluate_with_error();
            trust.chain().iter().skip(1).filter_map(|cert| Cert::read(&cert.to_der())).filter(|cert| !cert.is_issued_by(cert)).collect()
        }

        fn sign(&self, cert: &Cert, hash: Hash, words: &[u8]) -> Result<Vec<u8>> {
            sign(&key(cert)?, &cert.key, hash, words)
        }

        fn open(&self, cert: &Cert, padding: Padding, sealed: &[u8]) -> Result<Vec<u8>> {
            open(&key(cert)?, padding, sealed)
        }

        fn share(&self, cert: &Cert, point: &[u8]) -> Result<Vec<u8>> {
            share(&key(cert)?, point)
        }

        fn judge(&self, certs: &[Cert], at: i64, online: bool) -> Option<Distrust> {
            let Some(mut trust) = trust(certs) else { return Some(Distrust::Issuer) };
            // The clock of that framework begins with the year 2001.
            let _ = trust.set_trust_verify_date(&CFDate::new(at as f64 - 978_307_200.));
            let _ = trust.set_network_fetch_allowed(online);
            let error = trust.evaluate_with_error().err()?;
            Some(match error.code() as i32 {
                -67818 => Distrust::Expired,
                -67819 => Distrust::Early,
                -67820 => Distrust::Revoked,
                -67843 | -25318 => Distrust::Issuer,
                _ => Distrust::Else(error.description().to_string()),
            })
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::asn1;
        use crate::fake::Ring;
        use crate::fake::ring::{Kind, Wish};
        use crate::x509::Curve;
        use security_framework_sys::item::{kSecAttrKeyClassPrivate, kSecAttrKeyTypeRSA};

        // Nothing here looks into the keychain of whoever runs the tests: trust is judged from certificates in memory.
        #[test]
        fn the_system_trusts_no_authority_it_does_not_know() {
            let ring = Ring::new();
            let cert = ring.add("Jan", "jan@example.org", true);
            assert_eq!(System.judge(std::slice::from_ref(&cert), cert.starts + 60, false), Some(Distrust::Issuer));
            assert_eq!(System.along(&cert), []);
        }

        /// The private key of a certificate of the ring, in the hands of the system and outside every keychain.
        fn held(ring: &Ring, cert: &Cert) -> SecKey {
            let key = ring.key(cert).unwrap();
            let mut parts = asn1::read(&key).unwrap().nodes();
            let inner = parts.find(|part| part.tag == asn1::OCTETS).unwrap().inner;
            match &cert.key {
                // The system wants the public point first and the private number behind it.
                Key::Ec(_, point) => {
                    let number = asn1::read(inner).unwrap().nodes().find(|part| part.tag == asn1::OCTETS).unwrap().inner;
                    given(&[&point[..], number].concat(), unsafe { kSecAttrKeyTypeECSECPrimeRandom }, unsafe { kSecAttrKeyClassPrivate }).unwrap()
                }
                _ => given(inner, unsafe { kSecAttrKeyTypeRSA }, unsafe { kSecAttrKeyClassPrivate }).unwrap(),
            }
        }

        #[test]
        fn the_system_uses_keys_as_the_ring_does() {
            let ring = Ring::new();
            let span = (1_700_000_000, 1_900_000_000);
            let wish = |kind| Wish { name: "Jan", email: "jan@example.org", kind, usage: None, span, vouched: true, own: true };
            for kind in [Kind::Rsa, Kind::Curve(Curve::P256), Kind::Curve(Curve::P384), Kind::Curve(Curve::P521)] {
                let cert = ring.make(&wish(kind));
                let (key, hash) = (held(&ring, &cert), Hash::for_key(&cert.key));
                let signature = sign(&key, &cert.key, hash, b"words").unwrap();
                let method = crate::smime::method(&cert.key, hash);
                assert_eq!(crate::smime::holds(&cert.key, &asn1::read(&method).unwrap(), Some(hash), b"words", &signature), Some(true), "{kind:?}");
                if let Key::Ec(_, _) = &cert.key {
                    let other = ring.make(&wish(kind));
                    let Key::Ec(_, point) = &other.key else { unreachable!() };
                    assert_eq!(share(&key, point).unwrap(), ring.share(&cert, point).unwrap(), "{kind:?}");
                } else {
                    let Key::Rsa(public) = &cert.key else { unreachable!() };
                    let sealed = crate::smime::seal_key(b"a short key", public).unwrap();
                    assert_eq!(open(&key, Padding::Pkcs1, &sealed).unwrap(), b"a short key");
                    assert!(open(&key, Padding::Oaep(Hash::Sha1), &sealed).is_err());
                }
            }
        }
    }
}
