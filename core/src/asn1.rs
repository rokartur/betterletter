//! Just enough ASN.1 for signed and encrypted mail: a reader of DER and of the looser BER that other mail programs and
//! gateways write, and a writer of DER.

use std::borrow::Cow;

use jiff::civil::DateTime;
use jiff::tz::TimeZone;

pub const BOOLEAN: u8 = 0x01;
pub const INTEGER: u8 = 0x02;
pub const BITS: u8 = 0x03;
pub const OCTETS: u8 = 0x04;
pub const NULL: u8 = 0x05;
pub const OID: u8 = 0x06;
pub const UTF8: u8 = 0x0c;
pub const SEQUENCE: u8 = 0x30;
pub const SET: u8 = 0x31;
const UTC_TIME: u8 = 0x17;
const LONG_TIME: u8 = 0x18;

/// Values that hold others have this bit in their tag.
const HOLDS: u8 = 0x20;

/// How deep values may stand in one another. Real messages need about ten; a made up one must not run out of stack.
const DEEPEST: usize = 40;

/// The tag of the field `[n]` that holds others.
pub const fn field(n: u8) -> u8 {
    0xa0 | n
}

/// The tag of the field `[n]` that is nothing but bytes.
pub const fn plain(n: u8) -> u8 {
    0x80 | n
}

/// One value: its kind, the whole of it as it was written, and what is inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Node<'a> {
    pub tag: u8,
    pub whole: &'a [u8],
    pub inner: &'a [u8],
}

/// The values that stand one after another in some bytes. It ends early where the bytes make no sense.
#[derive(Clone, Copy, Debug)]
pub struct Nodes<'a>(&'a [u8]);

/// The one value the bytes begin with.
pub fn read(bytes: &[u8]) -> Option<Node<'_>> {
    split(bytes, 0).map(|(node, _)| node)
}

fn split(bytes: &[u8], depth: usize) -> Option<(Node<'_>, &[u8])> {
    let (&tag, after) = bytes.split_first()?;
    // Kinds with a number above thirty take several bytes; nothing in mail has them.
    if tag & 0x1f == 0x1f || depth > DEEPEST {
        return None;
    }
    let (&first, after) = after.split_first()?;
    if first == 0x80 {
        // The length was not known when the value was begun: it goes on until two zeros.
        if tag & HOLDS == 0 {
            return None;
        }
        let mut rest = after;
        loop {
            if let Some(behind) = rest.strip_prefix(&[0, 0]) {
                return Some((Node { tag, whole: &bytes[..bytes.len() - behind.len()], inner: &after[..after.len() - rest.len()] }, behind));
            }
            rest = split(rest, depth + 1)?.1;
        }
    }
    let (length, after) = if first < 0x80 {
        (first as usize, after)
    } else {
        let (digits, after) = after.split_at_checked(first as usize & 0x7f)?;
        (digits.iter().try_fold(0usize, |sum, digit| sum.checked_mul(256)?.checked_add(*digit as usize))?, after)
    };
    let (inner, behind) = after.split_at_checked(length)?;
    Some((Node { tag, whole: &bytes[..bytes.len() - behind.len()], inner }, behind))
}

impl<'a> Nodes<'a> {
    pub fn new(bytes: &'a [u8]) -> Nodes<'a> {
        Nodes(bytes)
    }

    /// The next value if it is a `tag`; otherwise it stays where it is, as optional fields need.
    pub fn want(&mut self, tag: u8) -> Option<Node<'a>> {
        let (node, rest) = split(self.0, 0).filter(|(node, _)| node.tag == tag)?;
        self.0 = rest;
        Some(node)
    }
}

impl<'a> Iterator for Nodes<'a> {
    type Item = Node<'a>;

    fn next(&mut self) -> Option<Node<'a>> {
        let (node, rest) = split(self.0, 0)?;
        self.0 = rest;
        Some(node)
    }
}

impl<'a> Node<'a> {
    pub fn nodes(&self) -> Nodes<'a> {
        Nodes(self.inner)
    }

    /// The bytes of a string, joined when it came in pieces.
    pub fn octets(&self) -> Option<Cow<'a, [u8]>> {
        if self.tag & HOLDS == 0 {
            return Some(Cow::Borrowed(self.inner));
        }
        fn gather(inner: &[u8], all: &mut Vec<u8>, depth: usize) -> Option<()> {
            let mut rest = inner;
            while !rest.is_empty() {
                let (piece, behind) = split(rest, depth)?;
                if piece.tag & HOLDS == 0 {
                    all.extend_from_slice(piece.inner)
                } else {
                    gather(piece.inner, all, depth + 1)?
                }
                rest = behind;
            }
            Some(())
        }
        let mut all = Vec::with_capacity(self.inner.len());
        gather(self.inner, &mut all, 1)?;
        Some(Cow::Owned(all))
    }

    /// The bytes of a bit string whose bits fill them, as in keys and signatures.
    pub fn bits(&self) -> Option<&'a [u8]> {
        self.inner.split_first().filter(|(unused, _)| self.tag == BITS && **unused == 0).map(|(_, bits)| bits)
    }

    pub fn number(&self) -> Option<u64> {
        (self.tag == INTEGER && self.inner.len() <= 9).then(|| self.inner.iter().fold(0, |sum: u64, byte| sum << 8 | *byte as u64))
    }

    /// The words in one of the many kinds of text a name may be written in.
    pub fn text(&self) -> String {
        let wide = |size: usize| self.inner.chunks_exact(size).map(|unit| unit.iter().fold(0u32, |sum, byte| sum << 8 | *byte as u32));
        match self.tag {
            0x1e => char::decode_utf16(wide(2).map(|unit| unit as u16)).map(|c| c.unwrap_or('\u{fffd}')).collect(),
            0x1c => wide(4).map(|unit| char::from_u32(unit).unwrap_or('\u{fffd}')).collect(),
            // What calls itself Teletex is Latin-1 or, just as often, UTF-8.
            _ => String::from_utf8(self.inner.to_vec()).unwrap_or_else(|_| self.inner.iter().map(|byte| *byte as char).collect()),
        }
    }

    /// Seconds since 1970 of a time.
    pub fn time(&self) -> Option<i64> {
        let text = std::str::from_utf8(self.inner).ok()?;
        let (digits, zone) = text.split_at(text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len()));
        let (year, rest) = digits.split_at_checked(if self.tag == UTC_TIME { 2 } else { 4 }).filter(|_| matches!(self.tag, UTC_TIME | LONG_TIME))?;
        let year: i16 = year.parse().ok()?;
        // Two digits stand for the years 1950 to 2049.
        let year = if self.tag == UTC_TIME { if year < 50 { 2000 + year } else { 1900 + year } } else { year };
        let part = |at: usize| rest.get(at * 2..at * 2 + 2).map_or(Some(0), |two| two.parse::<i8>().ok());
        let time = DateTime::new(year, part(0)?, part(1)?, part(2)?, part(3)?, part(4)?, 0).ok()?.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp().as_second();
        // `Z`, a fraction before it, or the difference to UTC, which only old programs write.
        let away = zone.find(['+', '-']).and_then(|at| {
            let (sign, clock) = zone[at..].split_at(1);
            let minutes = clock.get(0..2)?.parse::<i64>().ok()? * 60 + clock.get(2..4)?.parse::<i64>().ok()?;
            Some(if sign == "+" { minutes } else { -minutes } * 60)
        });
        Some(time - away.unwrap_or(0))
    }
}

/// A value of the kind `tag` around `inner`.
pub fn value(tag: u8, inner: &[u8]) -> Vec<u8> {
    let mut whole = Vec::with_capacity(inner.len() + 6);
    whole.push(tag);
    if inner.len() < 0x80 {
        whole.push(inner.len() as u8);
    } else {
        let digits = inner.len().to_be_bytes();
        let digits = &digits[digits.iter().take_while(|digit| **digit == 0).count()..];
        whole.push(0x80 | digits.len() as u8);
        whole.extend_from_slice(digits);
    }
    whole.extend_from_slice(inner);
    whole
}

pub fn sequence(parts: &[&[u8]]) -> Vec<u8> {
    value(SEQUENCE, &parts.concat())
}

/// A set, in the order DER wants its members in.
pub fn set(mut members: Vec<Vec<u8>>) -> Vec<u8> {
    members.sort();
    value(SET, &members.concat())
}

pub fn number(number: u64) -> Vec<u8> {
    let bytes = number.to_be_bytes();
    let mut digits = bytes[bytes.iter().take_while(|byte| **byte == 0).count().min(7)..].to_vec();
    // A first bit that is set would make it negative.
    if digits[0] & 0x80 != 0 {
        digits.insert(0, 0);
    }
    value(INTEGER, &digits)
}

pub fn oid(id: &[u8]) -> Vec<u8> {
    value(OID, id)
}

pub fn octets(bytes: &[u8]) -> Vec<u8> {
    value(OCTETS, bytes)
}

/// A bit string of whole bytes.
pub fn bits(bytes: &[u8]) -> Vec<u8> {
    value(BITS, &[&[0], bytes].concat())
}

/// A moment, given in seconds since 1970.
pub fn time(at: i64) -> Vec<u8> {
    let at = jiff::Timestamp::from_second(at).unwrap_or_default().to_zoned_datetime(TimeZone::UTC);
    if (1950..2050).contains(&at.year()) { value(UTC_TIME, at.strftime("%y%m%d%H%M%SZ").to_string().as_bytes()) } else { value(LONG_TIME, at.strftime("%Y%m%d%H%M%SZ").to_string().as_bytes()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_read_back() {
        let long = vec![7u8; 70_000];
        let whole = sequence(&[&number(0), &number(127), &number(128), &number(u64::MAX), &oid(&[42, 3]), &octets(&long), &bits(&[1, 2]), &time(1_800_000_000), &time(3_000_000_000)]);
        let mut parts = read(&whole).unwrap().nodes();
        assert_eq!([(); 4].map(|_| parts.next().unwrap().number().unwrap()), [0, 127, 128, u64::MAX]);
        assert_eq!(parts.next().unwrap(), Node { tag: OID, whole: &[6, 2, 42, 3], inner: &[42, 3] });
        assert!(parts.want(BITS).is_none(), "the next one is a string, and it stays");
        assert_eq!(parts.want(OCTETS).unwrap().octets().unwrap().as_ref(), &long[..]);
        assert_eq!(parts.next().unwrap().bits().unwrap(), [1, 2]);
        assert_eq!([(); 2].map(|_| parts.next().unwrap().time().unwrap()), [1_800_000_000, 3_000_000_000]);
        assert!(parts.next().is_none());
        assert_eq!(whole[..5], [0x30, 0x83, 0x01, 0x11, 0xb3][..]);
    }

    #[test]
    fn lengths_left_open_end_with_two_zeros() {
        // SEQUENCE { [0] { OCTET STRING in pieces: "ab" "c" }, INTEGER 5 }
        let open = [0x30, 0x80, 0xa0, 0x80, 0x24, 0x80, 4, 2, b'a', b'b', 4, 1, b'c', 0, 0, 0, 0, 2, 1, 5, 0, 0, 9, 9];
        let whole = read(&open).unwrap();
        assert_eq!(whole.whole.len(), open.len() - 2);
        let mut parts = whole.nodes();
        let string = parts.want(field(0)).unwrap().nodes().next().unwrap();
        assert_eq!(string.octets().unwrap().as_ref(), b"abc");
        assert_eq!(parts.next().unwrap().number(), Some(5));
        assert!(parts.next().is_none());
    }

    #[test]
    fn broken_bytes_are_no_value() {
        for bytes in [&[][..], &[0x30], &[0x30, 5, 1], &[0x30, 0x80, 4, 1, 1], &[0x04, 0x80, 0, 0], &[0x1f, 1, 1], &[0x30, 0x89, 1, 1, 1, 1, 1, 1, 1, 1, 1]] {
            assert_eq!(read(bytes), None, "{bytes:?}");
        }
        let deep: Vec<u8> = [0x30u8, 0x80].repeat(100_000);
        assert_eq!(read(&deep), None);
    }

    #[test]
    fn times_come_in_many_forms() {
        let time = |tag, text: &str| read(&value(tag, text.as_bytes())).unwrap().time();
        assert_eq!(time(UTC_TIME, "700101000000Z"), Some(0));
        assert_eq!(time(UTC_TIME, "7001010000Z"), Some(0));
        assert_eq!(time(LONG_TIME, "19700101010000.5+0100"), Some(0));
        assert_eq!(time(UTC_TIME, "700101000000-0130"), Some(5400));
        assert_eq!((time(UTC_TIME, "701301000000Z"), time(UTC_TIME, "x"), time(OCTETS, "700101000000Z")), (None, None, None));
    }

    #[test]
    fn names_are_read_in_every_kind_of_text() {
        let text = |tag, bytes: &[u8]| read(&value(tag, bytes)).unwrap().text();
        assert_eq!(text(UTF8, "Łucja".as_bytes()), "Łucja");
        assert_eq!(text(0x14, &[b'J', 0xf3, b'z']), "Józ");
        assert_eq!(text(0x1e, &[0x01, 0x41, 0, b'a']), "Ła");
        assert_eq!(text(0x1c, &[0, 0, 1, 0x41]), "Ł");
    }
}
