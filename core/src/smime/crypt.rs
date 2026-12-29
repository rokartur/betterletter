//! The methods mail is signed and encrypted with, by the numbers they go by in messages.

use aws_lc_rs::aead::{self, Aad, LessSafeKey, Nonce, UnboundKey};
use aws_lc_rs::agreement::{self, EphemeralPrivateKey};
use aws_lc_rs::cipher::{self, DecryptionContext, PaddedBlockDecryptingKey, PaddedBlockEncryptingKey, UnboundCipherKey};
use aws_lc_rs::digest;
use aws_lc_rs::iv::FixedLength;
use aws_lc_rs::key_wrap::{self, AesKek, KeyWrap as _};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::{KeySize, Pkcs1PublicEncryptingKey, PublicEncryptingKey};
use aws_lc_rs::signature::{self, RsaParameters, RsaPssSaltLength, RsaSignaturePadding, VerificationAlgorithm};

use crate::asn1::{self, Node};
use crate::x509::{self, Curve, Key};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hash {
    /// Only read: old mail is signed with it.
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl Hash {
    pub fn id(self) -> &'static [u8] {
        match self {
            Hash::Sha1 => &[0x2b, 14, 3, 2, 26],
            Hash::Sha256 => &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 2, 1],
            Hash::Sha384 => &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 2, 2],
            Hash::Sha512 => &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 2, 3],
        }
    }

    /// Reads an `AlgorithmIdentifier`.
    pub fn read(method: &Node<'_>) -> Option<Hash> {
        let id = method.nodes().want(asn1::OID)?.inner;
        [Hash::Sha1, Hash::Sha256, Hash::Sha384, Hash::Sha512].into_iter().find(|hash| hash.id() == id)
    }

    fn method(self) -> &'static digest::Algorithm {
        match self {
            Hash::Sha1 => &digest::SHA1_FOR_LEGACY_USE_ONLY,
            Hash::Sha256 => &digest::SHA256,
            Hash::Sha384 => &digest::SHA384,
            Hash::Sha512 => &digest::SHA512,
        }
    }

    pub fn of(self, bytes: &[u8]) -> Vec<u8> {
        digest::digest(self.method(), bytes).as_ref().to_vec()
    }

    /// The one as strong as a key: what it signs with.
    pub fn for_key(key: &Key) -> Hash {
        match key {
            Key::Ec(Curve::P384, _) => Hash::Sha384,
            Key::Ec(Curve::P521, _) => Hash::Sha512,
            _ => Hash::Sha256,
        }
    }
}

const RSA_PSS: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 10];
const RSA_OAEP: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 7];

/// How a signature was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Rsa(Hash),
    /// With so many bytes of salt.
    Pss(Hash, u16),
    Ec(Hash),
}

impl Method {
    /// Reads an `AlgorithmIdentifier`; `hash` is for the methods that leave it to the signer to say.
    pub fn read(method: &Node<'_>, hash: Option<Hash>) -> Option<Method> {
        let mut parts = method.nodes();
        match parts.want(asn1::OID)?.inner {
            x509::RSA => Some(Method::Rsa(hash?)),
            [0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, which] if *which != 10 => Some(Method::Rsa(match which {
                5 => Hash::Sha1,
                11 => Hash::Sha256,
                12 => Hash::Sha384,
                13 => Hash::Sha512,
                _ => return None,
            })),
            RSA_PSS => {
                let mut parts = parts.want(asn1::SEQUENCE)?.nodes();
                let hash = match parts.want(asn1::field(0)) {
                    Some(own) => Hash::read(&own.nodes().next()?)?,
                    None => Hash::Sha1,
                };
                parts.want(asn1::field(1));
                let salt = parts.want(asn1::field(2)).map_or(Some(20), |own| own.nodes().next()?.number())?;
                Some(Method::Pss(hash, u16::try_from(salt).ok()?))
            }
            x509::EC => Some(Method::Ec(hash?)),
            [0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 1] => Some(Method::Ec(Hash::Sha1)),
            [0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3, which] => Some(Method::Ec(match which {
                2 => Hash::Sha256,
                3 => Hash::Sha384,
                4 => Hash::Sha512,
                _ => return None,
            })),
            _ => None,
        }
    }

    /// Whether `signature` was made of `words` with the private half of `key`. None when nobody here can tell.
    pub fn verify(self, key: &Key, words: &[u8], signature: &[u8]) -> Option<bool> {
        let fits = |method: &dyn VerificationAlgorithm, key: &[u8]| Some(method.verify_sig(key, words, signature).is_ok());
        match (self, key) {
            (Method::Rsa(hash), Key::Rsa(key)) => {
                let size = RsaParameters::public_modulus_len(key).ok().filter(|size| (1024..=8192).contains(size))?;
                match hash {
                    Hash::Sha1 => fits(&signature::RSA_PKCS1_1024_8192_SHA1_FOR_LEGACY_USE_ONLY, key),
                    Hash::Sha256 => fits(&signature::RSA_PKCS1_1024_8192_SHA256_FOR_LEGACY_USE_ONLY, key),
                    Hash::Sha384 if size < 2048 => None,
                    Hash::Sha384 => fits(&signature::RSA_PKCS1_2048_8192_SHA384, key),
                    Hash::Sha512 => fits(&signature::RSA_PKCS1_1024_8192_SHA512_FOR_LEGACY_USE_ONLY, key),
                }
            }
            (Method::Pss(hash, salt), Key::Rsa(key)) => {
                RsaParameters::public_modulus_len(key).ok().filter(|size| (2048..=8192).contains(size))?;
                fits(&RsaParameters::get(RsaSignaturePadding::PSS, hash.method(), KeySize::Rsa2048)?.copy_with_pss_salt_length(RsaPssSaltLength::Custom(salt)), key)
            }
            (Method::Ec(hash), Key::Ec(curve, point)) => fits(
                match (curve, hash) {
                    (Curve::P256, Hash::Sha1) => &signature::ECDSA_P256_SHA1_ASN1,
                    (Curve::P256, Hash::Sha256) => &signature::ECDSA_P256_SHA256_ASN1,
                    (Curve::P256, Hash::Sha384) => &signature::ECDSA_P256_SHA384_ASN1,
                    (Curve::P256, Hash::Sha512) => &signature::ECDSA_P256_SHA512_ASN1,
                    (Curve::P384, Hash::Sha1) => return None,
                    (Curve::P384, Hash::Sha256) => &signature::ECDSA_P384_SHA256_ASN1,
                    (Curve::P384, Hash::Sha384) => &signature::ECDSA_P384_SHA384_ASN1,
                    (Curve::P384, Hash::Sha512) => &signature::ECDSA_P384_SHA512_ASN1,
                    (Curve::P521, Hash::Sha1) => &signature::ECDSA_P521_SHA1_ASN1,
                    (Curve::P521, Hash::Sha256) => &signature::ECDSA_P521_SHA256_ASN1,
                    (Curve::P521, Hash::Sha384) => &signature::ECDSA_P521_SHA384_ASN1,
                    (Curve::P521, Hash::Sha512) => &signature::ECDSA_P521_SHA512_ASN1,
                },
                point,
            ),
            _ => None,
        }
    }
}

/// The `AlgorithmIdentifier` of a signature this app makes with such a key.
pub fn method(key: &Key, hash: Hash) -> Vec<u8> {
    let which = match hash {
        Hash::Sha1 | Hash::Sha256 => 2,
        Hash::Sha384 => 3,
        Hash::Sha512 => 4,
    };
    match key {
        Key::Ec(..) => asn1::sequence(&[&asn1::oid(&[0x2a, 0x86, 0x48, 0xce, 0x3d, 4, 3, which])]),
        _ => asn1::sequence(&[&asn1::oid(x509::RSA), &[asn1::NULL, 0]]),
    }
}

/// How the key of a message is sealed for an RSA key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Padding {
    Pkcs1,
    Oaep(Hash),
}

impl Padding {
    pub fn read(method: &Node<'_>) -> Option<Padding> {
        let mut parts = method.nodes();
        match parts.want(asn1::OID)?.inner {
            x509::RSA => Some(Padding::Pkcs1),
            RSA_OAEP => {
                let mut parts = parts.next().map(|own| own.nodes()).unwrap_or(asn1::Nodes::new(&[]));
                let hash = |own: Option<Node<'_>>| own.map_or(Some(Hash::Sha1), |own| Hash::read(&own.nodes().next()?));
                let own = hash(parts.want(asn1::field(0)))?;
                // The mask is made with a hash of its own, and nobody makes it with another one.
                let mask = parts.want(asn1::field(1)).and_then(|own| own.nodes().next()).map_or(Some(Hash::Sha1), |mask| Hash::read(&mask.nodes().nth(1)?))?;
                (own == mask).then_some(Padding::Oaep(own))
            }
            _ => None,
        }
    }
}

/// Seals a short key for an RSA key.
pub fn seal_key(key: &[u8], rsa: &[u8]) -> Option<Vec<u8>> {
    let info = asn1::sequence(&[&asn1::sequence(&[&asn1::oid(x509::RSA), &[asn1::NULL, 0]]), &asn1::bits(rsa)]);
    let public = PublicEncryptingKey::from_der(&info).ok()?;
    let mut sealed = vec![0; public.key_size_bytes()];
    let size = Pkcs1PublicEncryptingKey::new(public).ok()?.encrypt(key, &mut sealed).ok()?.len();
    sealed.truncate(size);
    Some(sealed)
}

const AES: [u8; 8] = [0x60, 0x86, 0x48, 1, 0x65, 3, 4, 1];
const TRIPLE_DES: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 3, 7];

/// What the words of a message are encrypted with.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Cipher {
    /// AES in blocks chained from this start; the length of the key is told by its use.
    Chain(Vec<u8>),
    /// AES that notices a change, with this number used once.
    Counter(Vec<u8>),
    /// The same for the 3DES of old programs.
    Old(Vec<u8>),
}

/// The method the words of a message are encrypted with, and the length of its key.
pub struct Lock {
    cipher: Cipher,
    pub size: usize,
}

impl Lock {
    pub fn read(method: &Node<'_>) -> Option<Lock> {
        let mut parts = method.nodes();
        let id = parts.want(asn1::OID)?.inner;
        if id == TRIPLE_DES {
            return Some(Lock { cipher: Cipher::Old(parts.want(asn1::OCTETS)?.inner.to_vec()), size: 24 });
        }
        let which = *id.strip_prefix(&AES)?.first()?;
        let size = match which {
            2 | 6 => 16,
            22 | 26 => 24,
            42 | 46 => 32,
            _ => return None,
        };
        if which % 20 == 2 {
            return Some(Lock { cipher: Cipher::Chain(parts.want(asn1::OCTETS)?.inner.to_vec()), size });
        }
        let mut parts = parts.want(asn1::SEQUENCE)?.nodes();
        let once = parts.want(asn1::OCTETS)?.inner.to_vec();
        // Only the full length of the check is supported; twelve bytes is what a missing one stands for.
        let tag = parts.want(asn1::INTEGER).map_or(Some(12), |own| own.number())?;
        (tag == 16 && once.len() == 12).then_some(Lock { cipher: Cipher::Counter(once), size })
    }

    /// Opens the words in place of the sealed ones. `attributes` and `tag` belong to the method that notices a change.
    pub fn open(&self, key: &[u8], mut words: Vec<u8>, attributes: &[u8], tag: &[u8]) -> Option<Vec<u8>> {
        if key.len() != self.size {
            return None;
        }
        let chained = |method: &'static cipher::Algorithm, start: DecryptionContext, words: &mut Vec<u8>| {
            let key = PaddedBlockDecryptingKey::cbc_pkcs7(UnboundCipherKey::new(method, key).ok()?).ok()?;
            Some(key.decrypt(words, start).ok()?.len())
        };
        let size = match &self.cipher {
            Cipher::Chain(start) => {
                let method = match key.len() {
                    16 => &cipher::AES_128,
                    24 => &cipher::AES_192,
                    _ => &cipher::AES_256,
                };
                chained(method, DecryptionContext::Iv128(FixedLength::try_from(&start[..]).ok()?), &mut words)?
            }
            #[allow(deprecated)]
            Cipher::Old(start) => chained(&cipher::DES_EDE3_FOR_LEGACY_USE_ONLY, DecryptionContext::Iv64(FixedLength::try_from(&start[..]).ok()?), &mut words)?,
            Cipher::Counter(once) => {
                let method = match key.len() {
                    16 => &aead::AES_128_GCM,
                    24 => &aead::AES_192_GCM,
                    _ => &aead::AES_256_GCM,
                };
                let key = LessSafeKey::new(UnboundKey::new(method, key).ok()?);
                words.extend_from_slice(tag);
                key.open_in_place(Nonce::try_assume_unique_for_key(once).ok()?, Aad::from(attributes), &mut words).ok()?.len()
            }
        };
        words.truncate(size);
        Some(words)
    }
}

/// Encrypts `words` with AES-256 under a new key: that key, the method as messages name it, and what came out.
pub fn lock(words: &[u8]) -> Option<([u8; 32], Vec<u8>, Vec<u8>)> {
    let mut key = [0; 32];
    getrandom::fill(&mut key).ok()?;
    let mut sealed = Vec::with_capacity(words.len() + 16);
    sealed.extend_from_slice(words);
    let context = PaddedBlockEncryptingKey::cbc_pkcs7(UnboundCipherKey::new(&cipher::AES_256, &key).ok()?).ok()?.encrypt(&mut sealed).ok()?;
    let start: &[u8] = (&context).try_into().ok()?;
    Some((key, asn1::sequence(&[&asn1::oid(&[&AES[..], &[42]].concat()), &asn1::octets(start)]), sealed))
}

/// The ways two keys on a curve come to a common one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Agreement(Hash);

impl Agreement {
    /// Reads the number of the method. That it multiplies by the cofactor changes nothing: on these curves it is one.
    pub fn read(id: &[u8]) -> Option<Agreement> {
        Some(Agreement(match id {
            [0x2b, 0x81, 5, 16, 0x86, 0x48, 63, 0, 2 | 3] => Hash::Sha1,
            [0x2b, 0x81, 4, 1, 11 | 14, 1] => Hash::Sha256,
            [0x2b, 0x81, 4, 1, 11 | 14, 2] => Hash::Sha384,
            [0x2b, 0x81, 4, 1, 11 | 14, 3] => Hash::Sha512,
            _ => return None,
        }))
    }

    /// The key that opens the sealed one, from the shared secret (ANSI X9.63). `wrap` is the method of sealing as the
    /// message writes it, `random` what the sender may have added.
    pub fn key(self, secret: &[u8], wrap: &Node<'_>, random: Option<&[u8]>) -> Option<Vec<u8>> {
        let size = match *wrap.nodes().want(asn1::OID)?.inner.strip_prefix(&AES)?.first()? {
            5 => 16,
            45 => 32,
            _ => return None,
        };
        let random = random.map(|random| asn1::value(asn1::field(0), &asn1::octets(random))).unwrap_or_default();
        let about = asn1::sequence(&[wrap.whole, &random, &asn1::value(asn1::field(2), &asn1::octets(&(size as u32 * 8).to_be_bytes()))]);
        let mut key = Vec::new();
        for count in 1u32.. {
            if key.len() >= size {
                break;
            }
            key.extend(self.0.of(&[secret, &count.to_be_bytes(), &about].concat()));
        }
        key.truncate(size);
        Some(key)
    }
}

/// Takes a key out of another one that seals it.
pub fn unwrap_key(key: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    let method = if key.len() == 16 { &key_wrap::AES_128 } else { &key_wrap::AES_256 };
    let mut open = vec![0; sealed.len()];
    let size = AesKek::new(method, key).ok()?.unwrap(sealed, &mut open).ok()?.len();
    open.truncate(size);
    Some(open)
}

/// Seals `key` for a key on a curve with one made for this message only: its public point, the method, and the result.
pub fn seal_for_point(key: &[u8], curve: Curve, point: &[u8]) -> Option<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    let method = match curve {
        Curve::P256 => &agreement::ECDH_P256,
        Curve::P384 => &agreement::ECDH_P384,
        Curve::P521 => &agreement::ECDH_P521,
    };
    let (hash, number) = match curve {
        Curve::P256 => (Hash::Sha256, 1),
        Curve::P384 => (Hash::Sha384, 2),
        Curve::P521 => (Hash::Sha512, 3),
    };
    let own = EphemeralPrivateKey::generate(method, &SystemRandom::new()).ok()?;
    let public = own.compute_public_key().ok()?.as_ref().to_vec();
    let wrap = asn1::sequence(&[&asn1::oid(&[&AES[..], &[45]].concat())]);
    let common = agreement::agree_ephemeral(own, agreement::UnparsedPublicKey::new(method, point), (), |secret| Agreement(hash).key(secret, &asn1::read(&wrap).ok_or(())?, None).ok_or(())).ok()?;
    let mut sealed = vec![0; key.len() + 8];
    AesKek::new(&key_wrap::AES_256, &common).ok()?.wrap(key, &mut sealed).ok()?;
    Some((public, asn1::sequence(&[&asn1::oid(&[0x2b, 0x81, 4, 1, 11, number]), &wrap]), sealed))
}
