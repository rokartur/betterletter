//! The two DNS records mail is found by, MX and SRV, asked through the system's resolver. The standard library only
//! looks up addresses.

use std::ffi::CString;

use crate::address::ascii_domain;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mx {
    pub preference: u16,
    pub host: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Srv {
    pub priority: u16,
    pub weight: u16,
    pub port: u16,
    pub host: String,
}

const MX: u16 = 15;
const SRV: u16 = 33;

/// The hosts that take mail for `domain`, the preferred first; empty when there are none or no answer came.
pub fn mx(domain: &str) -> Vec<Mx> {
    let mut found: Vec<Mx> = query(domain, MX)
        .map(|answer| records(&answer, MX))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(at, answer)| {
            let preference = u16::from_be_bytes(answer.get(at..at + 2)?.try_into().ok()?);
            // A lone `.` says the domain takes no mail.
            Some(Mx { preference, host: name(&answer, at + 2)?.0 }).filter(|mx| !mx.host.is_empty())
        })
        .collect();
    found.sort_by_key(|mx| mx.preference);
    found
}

/// The hosts that offer `service`, such as `_imaps._tcp`, for `domain`.
pub fn srv(service: &str, domain: &str) -> Vec<Srv> {
    let name_of = format!("{service}.{}", ascii_domain(domain));
    let mut found: Vec<Srv> = query(&name_of, SRV).map(|answer| records(&answer, SRV)).unwrap_or_default().into_iter().filter_map(|(at, answer)| srv_record(&answer, at)).collect();
    found.sort_by_key(|srv| (srv.priority, std::cmp::Reverse(srv.weight)));
    found
}

fn srv_record(answer: &[u8], at: usize) -> Option<Srv> {
    let number = |offset: usize| Some(u16::from_be_bytes(answer.get(at + offset..at + offset + 2)?.try_into().ok()?));
    // The target `.` says the service is not offered.
    Some(Srv { priority: number(0)?, weight: number(2)?, port: number(4)?, host: name(answer, at + 6)?.0 }).filter(|srv| !srv.host.is_empty())
}

/// Asks with a resolver state of its own, so that lookups can run side by side.
#[cfg(unix)]
fn query(domain: &str, kind: u16) -> Option<Vec<u8>> {
    /// `struct __res_state`: about 560 bytes on macOS and glibc, opaque here but for its first two numbers, the seconds
    /// before an ask is repeated and how often it is.
    #[repr(C, align(16))]
    struct State([libc::c_int; 1024]);
    #[link(name = "resolv")]
    unsafe extern "C" {
        #[cfg_attr(target_os = "macos", link_name = "res_9_ninit")]
        #[cfg_attr(target_os = "linux", link_name = "__res_ninit")]
        fn res_ninit(state: *mut State) -> libc::c_int;
        #[cfg_attr(target_os = "macos", link_name = "res_9_nquery")]
        #[cfg_attr(target_os = "linux", link_name = "__res_nquery")]
        fn res_nquery(state: *mut State, name: *const libc::c_char, class: libc::c_int, kind: libc::c_int, answer: *mut u8, length: libc::c_int) -> libc::c_int;
        #[cfg_attr(target_os = "macos", link_name = "res_9_nclose")]
        #[cfg_attr(target_os = "linux", link_name = "__res_nclose")]
        fn res_nclose(state: *mut State);
    }
    const INTERNET: libc::c_int = 1;
    let name = CString::new(if domain.contains("._tcp.") { domain.to_string() } else { ascii_domain(domain) }).ok()?;
    let mut answer = vec![0; 16 << 10];
    let mut state = Box::new(State([0; 1024]));
    // SAFETY: the state is zeroed and larger than the real one, the name ends in NUL, and the resolver writes at most
    // the length it is given.
    let length = unsafe {
        if res_ninit(&mut *state) != 0 {
            return None;
        }
        (state.0[0], state.0[1]) = (2, 2);
        let length = res_nquery(&mut *state, name.as_ptr(), INTERNET, i32::from(kind), answer.as_mut_ptr(), answer.len() as libc::c_int);
        res_nclose(&mut *state);
        length
    };
    let length = usize::try_from(length).ok()?.min(answer.len());
    answer.truncate(length);
    Some(answer)
}

#[cfg(not(unix))]
fn query(_: &str, _: u16) -> Option<Vec<u8>> {
    None
}

/// Where the data of each answer of `kind` starts. The whole message comes along, since names point back into it.
fn records(answer: &[u8], kind: u16) -> Vec<(usize, Vec<u8>)> {
    let number = |at: usize| answer.get(at..at + 2).map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]]));
    let (Some(questions), Some(answers)) = (number(4), number(6)) else { return Vec::new() };
    let mut at = 12;
    for _ in 0..questions {
        let Some((_, end)) = name(answer, at) else { return Vec::new() };
        at = end + 4;
    }
    let mut found = Vec::new();
    for _ in 0..answers {
        let Some((_, end)) = name(answer, at) else { break };
        let (Some(own), Some(length)) = (number(end), number(end + 8)) else { break };
        if own == kind {
            found.push((end + 10, answer.to_vec()));
        }
        at = end + 10 + usize::from(length);
    }
    found
}

/// The name at `at` and where the bytes after it start.
fn name(answer: &[u8], at: usize) -> Option<(String, usize)> {
    let (mut labels, mut at, mut end) = (Vec::new(), at, None);
    // A name has at most 127 labels; more steps than that is a pointer loop.
    for _ in 0..255 {
        let length = usize::from(*answer.get(at)?);
        match length {
            0 => return Some((labels.join("."), end.unwrap_or(at + 1))),
            1..=63 => {
                labels.push(String::from_utf8_lossy(answer.get(at + 1..at + 1 + length)?).to_string());
                at += 1 + length;
            }
            _ if length & 0xc0 == 0xc0 => {
                end.get_or_insert(at + 2);
                at = (length & 0x3f) << 8 | usize::from(*answer.get(at + 1)?);
            }
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An answer to `example.com MX` with two records whose names point into the question.
    fn answer() -> Vec<u8> {
        let mut bytes = vec![0, 1, 0x81, 0x80, 0, 1, 0, 2, 0, 0, 0, 0];
        bytes.extend(b"\x07example\x03com\x00\x00\x0f\x00\x01");
        for (preference, host) in [(20u16, b"\x02mb"), (10, b"\x02ma")] {
            bytes.extend([0xc0, 12, 0, 15, 0, 1, 0, 0, 1, 0, 0, 7]);
            bytes.extend(preference.to_be_bytes());
            bytes.extend(host);
            bytes.extend([0xc0, 12]);
        }
        bytes
    }

    #[test]
    fn reads_records_with_compressed_names() {
        let answer = answer();
        let hosts: Vec<String> = records(&answer, MX).iter().map(|(at, answer)| name(answer, at + 2).unwrap().0).collect();
        assert_eq!(hosts, ["mb.example.com", "ma.example.com"]);
        assert!(records(&answer, SRV).is_empty());
        let mut srv = vec![0, 1, 0, 2, 3, 225, 4];
        srv.extend(b"imap\x01x\x00");
        assert_eq!(srv_record(&srv, 0), Some(Srv { priority: 1, weight: 2, port: 993, host: "imap.x".into() }));
        assert_eq!(srv_record(&[0, 0, 0, 0, 0, 0, 0], 0), None);
    }

    #[test]
    fn a_broken_answer_is_no_answer() {
        let answer = answer();
        for end in 0..answer.len() {
            let _ = records(&answer[..end], MX).iter().filter_map(|(at, answer)| name(answer, at + 2)).count();
        }
        // A name that points at itself.
        assert_eq!(name(&[0xc0, 0], 0), None);
        assert_eq!(name(&[0x80], 0), None);
    }
}
