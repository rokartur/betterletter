//! Modified UTF-7 (RFC 3501, 5.1.3), which IMAP writes folder names in: `Wys&AUI-ane` is `Wysłane`.

use base64::Engine as _;
use base64::alphabet::Alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};

fn base64() -> GeneralPurpose {
    let alphabet = Alphabet::new("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+,").expect("64 distinct characters");
    // Some servers leave bits set after the last character.
    GeneralPurpose::new(&alphabet, GeneralPurposeConfig::new().with_encode_padding(false).with_decode_padding_mode(DecodePaddingMode::Indifferent).with_decode_allow_trailing_bits(true))
}

/// The name a folder's path spells. A path that is not valid modified UTF-7, such as one from a server that sends
/// plain UTF-8, comes back as it is.
pub fn decode(path: &str) -> String {
    let mut text = String::with_capacity(path.len());
    let mut rest = path;
    while let Some(at) = rest.find('&') {
        text.push_str(&rest[..at]);
        let Some(end) = rest[at..].find('-') else { return path.to_string() };
        let encoded = &rest[at + 1..at + end];
        if encoded.is_empty() {
            text.push('&');
        } else {
            let Ok(bytes) = base64().decode(encoded) else { return path.to_string() };
            let units: Vec<u16> = bytes.as_chunks().0.iter().map(|pair| u16::from_be_bytes(*pair)).collect();
            let Ok(decoded) = String::from_utf16(&units) else { return path.to_string() };
            text.push_str(&decoded);
        }
        rest = &rest[at + end + 1..];
    }
    text + rest
}

pub fn encode(name: &str) -> String {
    let mut path = String::with_capacity(name.len());
    let mut waiting: Vec<u8> = Vec::new();
    let flush = |waiting: &mut Vec<u8>, path: &mut String| {
        if !waiting.is_empty() {
            path.push('&');
            path.push_str(&base64().encode(std::mem::take(waiting)));
            path.push('-');
        }
    };
    for c in name.chars() {
        if (' '..='~').contains(&c) {
            flush(&mut waiting, &mut path);
            path.push(c);
            if c == '&' {
                path.push('-');
            }
        } else {
            let mut units = [0; 2];
            waiting.extend(c.encode_utf16(&mut units).iter().flat_map(|unit| unit.to_be_bytes()));
        }
    }
    flush(&mut waiting, &mut path);
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_go_both_ways() {
        for (name, path) in
            [("Wysłane", "Wys&AUI-ane"), ("Entwürfe", "Entw&APw-rfe"), ("Kosz & śmieci", "Kosz &- &AVs-mieci"), ("台北", "&U,BTFw-"), ("INBOX", "INBOX"), ("📬 Ważne", "&2D3c7A- Wa&AXw-ne")]
        {
            assert_eq!(encode(name), path);
            assert_eq!(decode(path), name);
        }
    }

    #[test]
    fn a_name_in_plain_utf8_or_a_broken_one_stays_as_it_is() {
        for path in ["Wysłane", "Q&A", "a&!!!-b", "&", "&2D0-"] {
            assert_eq!(decode(path), path);
        }
    }
}
