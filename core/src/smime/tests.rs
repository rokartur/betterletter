use super::*;
use crate::asn1;
use crate::error::Distrust;
use crate::fake::Ring;
use crate::fake::ring::{Kind, Wish};
use crate::mime::Whole;
use crate::x509::Curve;

const NOW: i64 = 1_800_000_000;

/// A message with a letter outside ASCII, a file, and words a careless splitter would trip over.
const MESSAGE: &str = "From: Jan Nowak <jan@example.org>\r\nTo: Anna <anna@example.org>\r\nSubject: Umowa\r\n =?utf-8?q?_na_=C5=82=C3=B3d=C5=BA?=\r\nMIME-Version: 1.0\r\n\
Content-Type: multipart/mixed;\r\n boundary=\"inner\"\r\n\r\n--inner\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n\
Dzie=C5=84 dobry,\r\n--inner-not\r\nto jest umowa. \r\n\r\n--inner\r\nContent-Type: application/pdf; name=\"umowa.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\
Content-Disposition: attachment; filename=\"umowa.pdf\"\r\n\r\nJVBERi0=\r\n--inner--\r\n";

fn text(raw: &[u8]) -> (String, Vec<String>) {
    let whole = Whole::parse(raw.to_vec()).unwrap();
    (whole.body().text, whole.attachments().into_iter().map(|(file, bytes)| format!("{} {}", file.name, String::from_utf8_lossy(&bytes))).collect())
}

/// `message` with the words inside the signature, where not every program can read them. This app only reads such mail.
pub(crate) fn closed(message: &[u8], cert: &Cert, at: i64, ring: &Ring) -> Vec<u8> {
    let words = entity(message);
    let beside = cms::sign(&words, cert, &[], None, at, ring).unwrap();
    let mut nodes = crate::asn1::read(&beside).unwrap();
    let kind = nodes.nodes().next().unwrap();
    nodes = nodes.nodes().nth(1).unwrap().nodes().next().unwrap();
    let parts: Vec<_> = nodes.nodes().collect();
    let held = asn1::sequence(&[parts[2].inner, &asn1::value(asn1::field(0), &asn1::octets(&words))]);
    let data = asn1::sequence(&[parts[0].whole, parts[1].whole, &held, parts[3].whole, parts[4].whole]);
    let shell = asn1::sequence(&[kind.whole, &asn1::value(asn1::field(0), &data)]);
    let head = "Content-Type: application/pkcs7-mime; smime-type=signed-data; name=\"smime.p7m\"\r\nContent-Transfer-Encoding: base64\r\n\r\n";
    dressed(message, &[head.as_bytes(), lines(&shell).as_bytes()].concat())
}

fn person(ring: &Ring, email: &str, kind: Kind) -> Cert {
    ring.make(&Wish { name: email.split('@').next().unwrap(), email, kind, usage: None, span: (NOW - 1000, NOW + 1000), vouched: true, own: true })
}

#[test]
fn a_signed_message_stays_open_and_is_checked() {
    let ring = Ring::new();
    for kind in [Kind::Rsa, Kind::Curve(Curve::P256), Kind::Curve(Curve::P384), Kind::Curve(Curve::P521)] {
        let jan = person(&ring, "jan@example.org", kind);
        let signed = dressed(MESSAGE.as_bytes(), &sign(&entity(MESSAGE.as_bytes()), &jan, &[], Some(&jan), NOW, &ring).unwrap());
        assert_eq!(text(&signed), text(MESSAGE.as_bytes()), "everyone can read it, and the signature is no file");
        let head = String::from_utf8_lossy(halves(&signed).0).into_owned();
        assert!(head.starts_with("From: Jan Nowak <jan@example.org>\r\nTo:") && head.contains("\r\nSubject: Umowa\r\n =?utf-8?q?_na") && head.matches("Content-Type:").count() == 1, "{head}");
        let found = unseal(&signed, &ring).unwrap().unwrap();
        let signature = found.signature.unwrap();
        assert_eq!((found.encrypted, found.message, signature.check, signature.at), (false, None, Check::Holds, Some(NOW)), "{kind:?}");
        assert_eq!((signature.certs.len(), &signature.certs[0]), (1, &jan));
        assert_eq!(ring.judge(&signature.certs, NOW, false), None);
        // One letter less, and one with the line ends of a file.
        let changed = String::from_utf8(signed.clone()).unwrap().replace("to jest umowa", "to nie umowa");
        assert_eq!(unseal(changed.as_bytes(), &ring).unwrap().unwrap().signature.unwrap().check, Check::Changed);
        let kept = String::from_utf8(signed).unwrap().replace("\r\n", "\n");
        assert_eq!(unseal(kept.as_bytes(), &ring).unwrap().unwrap().signature.unwrap().check, Check::Holds);
    }
}

#[test]
fn words_inside_a_signature_are_read_without_a_key() {
    let ring = Ring::new();
    let jan = person(&ring, "jan@example.org", Kind::Rsa);
    let sealed = closed(MESSAGE.as_bytes(), &jan, NOW, &ring);
    assert_eq!(seal(&Whole::parse(sealed.clone()).unwrap().structure), Seal::Closed);
    let found = unseal(&sealed, &Nobody).unwrap().unwrap();
    assert_eq!((found.encrypted, found.signature.unwrap().check), (false, Check::Holds));
    assert_eq!(text(&found.message.unwrap()), text(MESSAGE.as_bytes()));
    // Without its seal it is a message like any other, and so is one with the signature beside the words.
    let signed = dressed(MESSAGE.as_bytes(), &sign(&entity(MESSAGE.as_bytes()), &jan, &[], None, NOW, &ring).unwrap());
    for own in [&sealed, &signed] {
        let bare = bare(own).unwrap();
        assert_eq!((unseal(&bare, &Nobody), text(&bare)), (Ok(None), text(MESSAGE.as_bytes())));
        assert_eq!(Whole::parse(bare).unwrap().headers().subject, "Umowa na łódź");
    }
    let locked = dressed(MESSAGE.as_bytes(), &encrypt(&entity(MESSAGE.as_bytes()), &[jan]).unwrap());
    assert_eq!((bare(&locked), bare(MESSAGE.as_bytes())), (None, None));
}

#[test]
fn an_encrypted_message_opens_only_for_its_readers() {
    let ring = Ring::new();
    let (jan, anna, ewa) = (person(&ring, "jan@example.org", Kind::Rsa), person(&ring, "anna@example.org", Kind::Curve(Curve::P256)), person(&ring, "ewa@example.org", Kind::Rsa));
    let olaf = person(&ring, "olaf@example.org", Kind::Curve(Curve::P521));
    let own = entity(MESSAGE.as_bytes());
    let signed = sign(&own, &jan, &[], None, NOW, &ring).unwrap();
    let sealed = dressed(MESSAGE.as_bytes(), &encrypt(&signed, &[jan.clone(), anna.clone(), olaf.clone()]).unwrap());
    let shown = String::from_utf8_lossy(&sealed).into_owned();
    assert!(!shown.contains("inner") && !shown.contains("umowa") && shown.lines().all(|line| line.len() <= 78), "nothing of it shows");
    assert_eq!(seal(&Whole::parse(sealed.clone()).unwrap().structure), Seal::Encrypted);
    for reader in [&jan, &anna, &olaf] {
        let found = unseal(&sealed, &ring.at(reader)).unwrap().unwrap();
        assert!(found.encrypted);
        assert_eq!(found.signature.unwrap().check, Check::Holds);
        let message = found.message.unwrap();
        assert_eq!(text(&message), text(MESSAGE.as_bytes()));
        assert_eq!(Whole::parse(message).unwrap().headers().subject, "Umowa na łódź");
    }
    assert_eq!(unseal(&sealed, &ring.at(&ewa)), Err(Error::Refused(Reason::NoKey.into())));
    // Some programs hide the subject as well and say it inside.
    let hidden = dressed(b"Subject: ...\r\n\r\n", &encrypt(&[b"Subject: Tajne\r\n", &own[..]].concat(), std::slice::from_ref(&jan)).unwrap());
    let found = unseal(&hidden, &ring).unwrap().unwrap();
    assert_eq!((found.subject.as_deref(), text(&found.message.unwrap())), (Some("Tajne"), text(MESSAGE.as_bytes())));
    // Damaged on the way, wherever it was: this encryption does not notice it by itself, but the signature does.
    let start = shown.find("\r\n\r\n").unwrap() + 4;
    for at in (start..shown.len()).step_by(397).filter(|at| sealed[*at].is_ascii_alphanumeric()) {
        let mut damaged = sealed.clone();
        damaged[at] = if damaged[at] == b'A' { b'B' } else { b'A' };
        let found = unseal(&damaged, &ring.at(&jan)).ok().flatten().and_then(|found| found.signature);
        // A few letters belong to the shares of the other two readers.
        assert!(found.is_none_or(|signature| signature.check != Check::Holds) || at < start + 1200, "letter {at} of {}", shown.len());
    }
}

#[test]
fn trust_is_another_question_than_the_signature() {
    let ring = Ring::new();
    let wish = Wish { name: "Obcy", email: "jan@example.org", kind: Kind::Curve(Curve::P256), usage: None, span: (NOW - 1000, NOW + 1000), vouched: false, own: true };
    let stranger = ring.make(&wish);
    let signed = dressed(MESSAGE.as_bytes(), &sign(&entity(MESSAGE.as_bytes()), &stranger, &[], None, NOW, &ring).unwrap());
    let signature = unseal(&signed, &ring).unwrap().unwrap().signature.unwrap();
    assert_eq!(signature.check, Check::Holds);
    assert_eq!(ring.judge(&signature.certs, NOW, false), Some(Distrust::Issuer));
    let jan = person(&ring, "jan@example.org", Kind::Rsa);
    assert_eq!([NOW - 2000, NOW, NOW + 2000].map(|at| ring.judge(std::slice::from_ref(&jan), at, false)), [Some(Distrust::Early), None, Some(Distrust::Expired)]);
}

#[test]
fn what_is_not_sealed_is_left_alone() {
    let ring = Ring::new();
    let pgp = "Content-Type: multipart/signed; boundary=b; protocol=\"application/pgp-signature\"\r\n\r\n--b\r\n\r\nx\r\n--b\r\nContent-Type: application/pgp-signature\r\n\r\ny\r\n--b--\r\n";
    for plain in [MESSAGE, "", "\r\n", "Subject: x\r\n\r\ntext", pgp] {
        assert_eq!(unseal(plain.as_bytes(), &ring), Ok(None), "{plain:?}");
    }
    let nonsense = "Content-Type: application/pkcs7-mime; smime-type=enveloped-data\r\nContent-Transfer-Encoding: base64\r\n\r\nAAAA\r\n";
    assert_eq!(unseal(nonsense.as_bytes(), &ring), Err(Error::Refused(Reason::BadSeal.into())));
    // A signature nobody can read is one nobody can confirm; the words are there all the same.
    let odd = "Content-Type: multipart/signed; boundary=b; protocol=\"application/pkcs7-signature\"\r\n\r\n--b\r\n\r\nx\r\n--b\r\nContent-Type: application/pkcs7-signature\r\n\r\ny\r\n--b--\r\n";
    let found = unseal(odd.as_bytes(), &ring).unwrap().unwrap();
    assert_eq!((found.signature.unwrap().check, found.message), (Check::Unknown, None));
}

#[test]
fn parts_are_taken_byte_for_byte() {
    let body = "before\r\n--b\r\nA\r\n\r\n--b \r\n\r\n--bc\r\nB\r\n--b--\r\nafter\r\n--b\r\n";
    assert_eq!(pieces(body.as_bytes(), "b"), [&b"A\r\n"[..], b"\r\n--bc\r\nB"]);
    assert_eq!(pieces(b"--b\nA\n--b--", "b"), [b"A"]);
    assert!(pieces(b"--b\r\nA", "b").is_empty() && pieces(b"--\r\nA\r\n--\r\n", "").is_empty());
}

#[test]
fn the_best_certificate_is_the_newest_that_fits() {
    let ring = Ring::new();
    let make = |usage, span| ring.make(&Wish { name: "Jan", email: "jan@example.org", kind: Kind::Rsa, usage, span, vouched: true, own: true });
    let (old, new) = (make(None, (NOW - 1000, NOW + 1000)), make(None, (NOW - 10, NOW + 1000)));
    let (signs, seals, later) = (make(Some(0x80), (NOW - 5, NOW + 5)), make(Some(0x20), (NOW - 4, NOW + 5)), make(None, (NOW + 1, NOW + 1000)));
    let all = [old.clone(), new.clone(), signs.clone(), seals.clone(), later];
    assert_eq!(crate::keyring::signer(&all, "JAN@example.org", NOW), Some(signs));
    assert_eq!(crate::keyring::reader(&all, "jan@example.org", NOW), Some(seals));
    assert_eq!(crate::keyring::reader(&all[..1], "jan@example.org", NOW), Some(old));
    assert_eq!(crate::keyring::signer(&all, "anna@example.org", NOW), None);
}

#[test]
fn broken_messages_are_refused_and_nothing_else() {
    let ring = Ring::new();
    let jan = person(&ring, "jan@example.org", Kind::Curve(Curve::P256));
    let signed = cms::sign(b"words", &jan, &[], Some(&jan), NOW, &ring).unwrap();
    let sealed = cms::encrypt(b"words", std::slice::from_ref(&jan)).unwrap();
    let mut dice = 0x9e37_79b9_7f4a_7c15_u64;
    let mut roll = |sides: usize| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        dice as usize % sides
    };
    for round in 0..6000 {
        let mut bytes = [&signed[..], &sealed, jan.der()][round % 3].to_vec();
        for _ in 0..1 + roll(4) {
            let at = roll(bytes.len());
            match roll(4) {
                0 => bytes[at] = [0, 1, 0x7f, 0x80, 0x84, 0xff, 0x30, 0xa0][roll(8)],
                1 => bytes[at] ^= 1 << roll(8),
                2 => bytes.truncate(at + 1),
                _ => drop(bytes.splice(at..(at + roll(9)).min(bytes.len()), [0x30, 0x80, 0, 0].into_iter().take(roll(5))).collect::<Vec<_>>()),
            }
        }
        let _ = cms::read(&bytes, &ring);
        let _ = Cert::read(&bytes).map(|cert| (cert.holder(), cert.issued_by(), cert.vouched().is_some()));
        // A signature that holds is still over the same words.
        assert!(cms::check(&bytes, b"other words").is_none_or(|signature| signature.check != Check::Holds));
    }
}

/// Runs OpenSSL in a folder of its own; `OPENSSL` names the program.
struct OpenSsl(std::path::PathBuf);

impl OpenSsl {
    fn new() -> OpenSsl {
        let folder = std::env::temp_dir().join(format!("betterletter-openssl-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
        std::fs::create_dir_all(&folder).unwrap();
        OpenSsl(folder)
    }

    /// Runs `openssl cms` with these words; what it wrote, or what it had against it.
    fn cms(&self, words: &str, message: &[u8]) -> Result<Vec<u8>, String> {
        std::fs::write(self.0.join("in"), message).unwrap();
        let program = std::env::var("OPENSSL").unwrap_or("openssl".into());
        let done = std::process::Command::new(program).current_dir(&self.0).args(["cms", "-in", "in", "-out", "out"]).args(words.split_whitespace()).output().unwrap();
        if done.status.success() { Ok(std::fs::read(self.0.join("out")).unwrap()) } else { Err(String::from_utf8_lossy(&done.stderr).into_owned()) }
    }

    /// Puts a certificate and its private key where OpenSSL finds them.
    fn know(&self, ring: &Ring, name: &str, cert: &Cert) {
        let pem = |kind: &str, bytes: &[u8]| format!("-----BEGIN {kind}-----\n{}-----END {kind}-----\n", lines(bytes).replace("\r\n", "\n"));
        std::fs::write(self.0.join(format!("{name}.pem")), pem("CERTIFICATE", cert.der())).unwrap();
        if let Ok(key) = ring.key(cert) {
            std::fs::write(self.0.join(format!("{name}.key")), pem("PRIVATE KEY", &key)).unwrap();
        }
    }
}

impl Drop for OpenSsl {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const KINDS: [(&str, Kind); 4] = [("rsa", Kind::Rsa), ("p256", Kind::Curve(Curve::P256)), ("p384", Kind::Curve(Curve::P384)), ("p521", Kind::Curve(Curve::P521))];

/// A ring with one person of each kind of key, known to OpenSSL by the name of the kind.
fn acquainted() -> (Ring, OpenSsl, Vec<(&'static str, Cert)>) {
    let (ring, openssl) = (Ring::new(), OpenSsl::new());
    let now = crate::oauth::now();
    let people = KINDS.map(|(name, kind)| {
        let cert = ring.make(&Wish { name, email: &format!("{name}@example.org"), kind, usage: None, span: (now - 86_400, now + 86_400), vouched: true, own: true });
        openssl.know(&ring, name, &cert);
        (name, cert)
    });
    openssl.know(&ring, "authority", ring.authority());
    (ring, openssl, people.to_vec())
}

#[test]
#[ignore = "needs the openssl program"]
fn what_openssl_signs_is_checked() {
    let (ring, openssl, people) = acquainted();
    let ways = ["", "-stream", "-nodetach", "-nodetach -stream", "-noattr", "-keyid", "-md sha384", "-md sha512", "-nodetach -noattr -md sha1"];
    for (name, cert) in &people {
        for way in ways {
            if (*name == "p384") && way.contains("sha1") {
                continue;
            }
            let signed = openssl.cms(&format!("-sign -signer {name}.pem -inkey {name}.key {way}"), &entity(MESSAGE.as_bytes())).unwrap();
            let found = unseal(&signed, &ring).unwrap().unwrap();
            let signature = found.signature.unwrap();
            assert_eq!((signature.check, &signature.certs[0], signature.at.is_some()), (Check::Holds, cert, !way.contains("-noattr")), "{name} {way}");
            assert_eq!(found.message.is_some(), way.contains("-nodetach"), "{name} {way}");
            assert_eq!(text(&found.message.unwrap_or(signed)), text(MESSAGE.as_bytes()), "{name} {way}");
        }
    }
    for salt in ["digest", "20", "max"] {
        let signed = openssl.cms(&format!("-sign -signer rsa.pem -inkey rsa.key -keyopt rsa_padding_mode:pss -keyopt rsa_pss_saltlen:{salt}"), MESSAGE.as_bytes()).unwrap();
        assert_eq!(unseal(&signed, &ring).unwrap().unwrap().signature.unwrap().check, Check::Holds, "salt {salt}");
    }
    // Without its certificate nobody can tell who signed.
    let signed = openssl.cms("-sign -signer rsa.pem -inkey rsa.key -nocerts", MESSAGE.as_bytes()).unwrap();
    assert_eq!(unseal(&signed, &ring).unwrap().unwrap().signature.unwrap(), Signature { certs: Vec::new(), at: unseal(&signed, &ring).unwrap().unwrap().signature.unwrap().at, check: Check::Unknown });
    let packed = openssl.cms("-compress", &entity(MESSAGE.as_bytes()));
    if let Ok(packed) = packed {
        assert_eq!(text(&unseal(&packed, &ring).unwrap().unwrap().message.unwrap()), text(MESSAGE.as_bytes()));
    }
}

#[test]
#[ignore = "needs the openssl program"]
fn what_openssl_encrypts_is_opened() {
    let (ring, openssl, people) = acquainted();
    let ways = ["-aes256", "-aes128 -stream", "-aes192", "-des3", "-aes-256-gcm", "-aes-128-gcm", "-aes256 -keyid"];
    for (name, cert) in &people {
        for way in ways {
            let sealed = openssl.cms(&format!("-encrypt {way} -recip {name}.pem"), &entity(MESSAGE.as_bytes())).unwrap();
            let found = unseal(&sealed, &ring.at(cert));
            // The key of a curve is sealed with the method of the words, and two of these are left out on purpose.
            if *name != "rsa" && ["-aes192", "-des3"].contains(&way) {
                assert_eq!(found, Err(Error::Refused(Reason::BadSeal.into())), "{name} {way}");
                continue;
            }
            let found = found.unwrap_or_else(|error| panic!("{name} {way}: {error}")).unwrap();
            assert!(found.encrypted && found.signature.is_none());
            assert_eq!(text(&found.message.unwrap()), text(MESSAGE.as_bytes()), "{name} {way}");
        }
    }
    for way in [
        "-keyopt rsa_padding_mode:oaep",
        "-keyopt rsa_padding_mode:oaep -keyopt rsa_oaep_md:sha256 -keyopt rsa_mgf1_md:sha256",
        "-keyopt rsa_padding_mode:oaep -keyopt rsa_oaep_md:sha512 -keyopt rsa_mgf1_md:sha512",
    ] {
        let sealed = openssl.cms(&format!("-encrypt -aes256 -recip rsa.pem {way}"), &entity(MESSAGE.as_bytes())).unwrap();
        assert_eq!(text(&unseal(&sealed, &ring).unwrap().unwrap().message.unwrap()), text(MESSAGE.as_bytes()), "{way}");
    }
    for way in ["sha256", "sha384", "sha512"] {
        let sealed = openssl.cms(&format!("-encrypt -aes256 -recip p256.pem -keyopt ecdh_kdf_md:{way}"), &entity(MESSAGE.as_bytes())).unwrap();
        assert_eq!(text(&unseal(&sealed, &ring).unwrap().unwrap().message.unwrap()), text(MESSAGE.as_bytes()), "{way}");
    }
    // Signed first and then encrypted for everyone at once.
    let signed = openssl.cms("-sign -signer p256.pem -inkey p256.key", &entity(MESSAGE.as_bytes())).unwrap();
    let sealed = openssl.cms("-encrypt -aes256 -recip rsa.pem -recip p256.pem -recip p521.pem", &signed).unwrap();
    for (name, cert) in &people {
        let found = unseal(&sealed, &ring.at(cert));
        if *name == "p384" {
            assert_eq!(found, Err(Error::Refused(Reason::NoKey.into())));
        } else {
            assert_eq!(found.unwrap().unwrap().signature.unwrap().check, Check::Holds, "{name}");
        }
    }
}

#[test]
#[ignore = "needs the openssl program"]
fn openssl_reads_what_is_sealed_here() {
    let (ring, openssl, people) = acquainted();
    let own = entity(MESSAGE.as_bytes());
    let everyone: Vec<Cert> = people.iter().map(|(_, cert)| cert.clone()).collect();
    for (name, cert) in &people {
        let signed = sign(&own, cert, &[], Some(&everyone[0]), crate::oauth::now(), &ring).unwrap();
        assert_eq!(openssl.cms("-verify -CAfile authority.pem -purpose smimesign", &signed).unwrap(), own, "{name}");
        let sealed = encrypt(&signed, &everyone).unwrap();
        let open = openssl.cms(&format!("-decrypt -recip {name}.pem -inkey {name}.key"), &sealed).unwrap();
        assert_eq!(open, signed, "{name}");
        let dressed = dressed(MESSAGE.as_bytes(), &sealed);
        assert_eq!(openssl.cms(&format!("-decrypt -recip {name}.pem -inkey {name}.key"), &dressed).unwrap(), signed, "{name}, in a whole message");
    }
}
