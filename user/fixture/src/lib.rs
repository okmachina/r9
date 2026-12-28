//! The deterministic Ladybird MVP fixture servers (#88/#115): a DNS
//! server answering A queries for fixture.r9.test with 127.0.0.1,
//! and an HTTP server answering ladybird's FIXTURE_RESPONSE.  Both
//! speak only through /net files (libc::net announce/listen and
//! UDP headers mode), in the guest, so the smoke needs no host-side
//! service and no QEMU network device.  The packet and response
//! logic is pure, tested on the host; main.rs is the file I/O.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::vec::Vec;

/// The name the fixture resolves and serves.
pub const FIXTURE_NAME: &str = "fixture.r9.test";

/// The page the HTTP fixture serves: ladybird's FIXTURE_RESPONSE,
/// byte for byte, so a tab navigating to http://fixture.r9.test/
/// reads FIXTURE_TEXT as its body.  Kept as a copy rather than a
/// dependency on the ladybird crate, whose 9P stack this small
/// server has no use for; the guest smoke checks the two agree.
pub const FIXTURE_RESPONSE: &[u8] = b"HTTP/1.0 200 OK\r\nContent-Type: text/html\r\n\r\n\
    <html><head><title>Fixture</title></head>\
    <body><h1>r9 fixture</h1><p>Fetched through /net.</p></body></html>";

/// The answer to a DNS query: fixture.r9.test A is 127.0.0.1, any
/// other name is NXDOMAIN, any other type an empty NOERROR, as a
/// stub authoritative server for one name answers.  None for a
/// packet that isn't a single-question query.
pub fn dns_answer(query: &[u8]) -> Option<Vec<u8>> {
    if query.len() < 12 || query[2] & 0x80 != 0 {
        return None; // short, or a response, not a query
    }
    if u16::from_be_bytes([query[4], query[5]]) != 1 {
        return None;
    }
    // Walk the question name's labels.
    let mut pos = 12;
    let mut name = alloc::string::String::new();
    loop {
        let len = usize::from(*query.get(pos)?);
        if len == 0 {
            pos += 1;
            break;
        }
        if len > 63 || pos + 1 + len > query.len() {
            return None;
        }
        if !name.is_empty() {
            name.push('.');
        }
        name.push_str(core::str::from_utf8(&query[pos + 1..pos + 1 + len]).ok()?);
        pos += 1 + len;
    }
    let qtype = u16::from_be_bytes([*query.get(pos)?, *query.get(pos + 1)?]);
    let qclass = u16::from_be_bytes([*query.get(pos + 2)?, *query.get(pos + 3)?]);
    let question_end = pos + 4;
    let known = name.eq_ignore_ascii_case(FIXTURE_NAME);
    let answer = known && qtype == 1 && qclass == 1;
    let mut out = Vec::with_capacity(question_end + 16);
    out.extend_from_slice(&query[..2]); // id
    // Response, recursion available; NXDOMAIN for another name.
    let flags: u16 = if known { 0x8180 } else { 0x8183 };
    out.extend_from_slice(&flags.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes()); // qdcount
    out.extend_from_slice(&u16::from(answer).to_be_bytes()); // ancount
    out.extend_from_slice(&[0, 0, 0, 0]); // nscount, arcount
    out.extend_from_slice(&query[12..question_end]);
    if answer {
        out.extend_from_slice(&[0xc0, 0x0c]); // name: pointer to the question
        out.extend_from_slice(&1u16.to_be_bytes()); // A
        out.extend_from_slice(&1u16.to_be_bytes()); // IN
        out.extend_from_slice(&60u32.to_be_bytes()); // ttl
        out.extend_from_slice(&4u16.to_be_bytes()); // rdlength
        out.extend_from_slice(&[127, 0, 0, 1]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(name: &str, qtype: u16) -> Vec<u8> {
        let mut q = alloc::vec![0x12, 0x34, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in name.split('.') {
            q.push(label.len() as u8);
            q.extend_from_slice(label.as_bytes());
        }
        q.push(0);
        q.extend_from_slice(&qtype.to_be_bytes());
        q.extend_from_slice(&1u16.to_be_bytes());
        q
    }

    #[test]
    fn answers_the_fixture_name() {
        let q = query("fixture.r9.test", 1);
        let a = dns_answer(&q).expect("an answer");
        assert_eq!(&a[..2], &[0x12, 0x34], "id echoed");
        assert_eq!(u16::from_be_bytes([a[2], a[3]]), 0x8180);
        assert_eq!(u16::from_be_bytes([a[6], a[7]]), 1, "one answer");
        assert_eq!(&a[q.len()..], &[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 127, 0, 0, 1]);
        // Case doesn't matter, as DNS names compare.
        assert!(dns_answer(&query("Fixture.R9.Test", 1)).is_some());
    }

    #[test]
    fn refuses_the_rest() {
        let a = dns_answer(&query("other.test", 1)).expect("nxdomain");
        assert_eq!(u16::from_be_bytes([a[2], a[3]]), 0x8183, "NXDOMAIN");
        assert_eq!(u16::from_be_bytes([a[6], a[7]]), 0);
        let a = dns_answer(&query("fixture.r9.test", 28)).expect("empty");
        assert_eq!(u16::from_be_bytes([a[6], a[7]]), 0, "no AAAA here");
        assert_eq!(dns_answer(b"short"), None);
        assert_eq!(dns_answer(&[0; 12]), None, "no question");
    }
}
