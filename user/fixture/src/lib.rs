//! The deterministic Ladybird MVP fixture servers (#88/#115): a DNS
//! server answering A queries for fixture.r9.test with 127.0.0.1,
//! and an HTTP server answering ladybird's FIXTURE_RESPONSE at `/`
//! and the cookie, chunked and redirect regressions (#130) at
//! their own paths.  Both speak only through /net files
//! (libc::net announce/listen and UDP headers mode), in the guest,
//! so the smoke needs no host-side service and no QEMU network
//! device.  The packet and response logic is pure, tested on the
//! host; main.rs is the file I/O.  The 9P frame builders for the
//! fid-access regression live here too, hand-rolled so the check
//! does not share the server's codec.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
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

/// A small page, as the regression routes serve.
fn page(title: &str, heading: &str, line: &str) -> String {
    format!(
        "<html><head><title>{title}</title></head>\
         <body><h1>{heading}</h1><p>{line}</p></body></html>"
    )
}

fn ok(extra_headers: &str, body: &str) -> Vec<u8> {
    format!("HTTP/1.0 200 OK\r\nContent-Type: text/html\r\n{extra_headers}\r\n{body}").into_bytes()
}

/// The HTTP fixture's answer to one request head, routed by path
/// (the query is not part of the route, so `/?from=redirect` is
/// the root page).  `/` is FIXTURE_RESPONSE byte for byte;
/// `/set-cookie` stores a cookie in the tab's jar, `/echo-cookie`
/// reports the Cookie header it was sent, `/chunked` sends its
/// page in chunks with a trailer, `/redirect` answers 302 to
/// `/landed` setting a cookie on the hop, `/landed` reports the
/// Cookie header the redirect's second fetch carried, and
/// `/redirect-query` answers 302 with a query-only authority
/// Location (`//fixture.r9.test?from=redirect`).  Anything else
/// is a 404, so a mistyped smoke path fails the navigation
/// instead of serving a page that looks close.
pub fn http_response(request: &[u8]) -> Vec<u8> {
    let head = String::from_utf8_lossy(request);
    let target = head.lines().next().and_then(|line| line.split_whitespace().nth(1)).unwrap_or("/");
    let path = target.split('?').next().unwrap_or("/");
    let cookie = head
        .lines()
        .skip(1)
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.trim().eq_ignore_ascii_case("cookie"))
        .map(|(_, value)| value.trim().to_string())
        .unwrap_or_else(|| "none".into());
    match path {
        "/" => FIXTURE_RESPONSE.to_vec(),
        "/http-head"
            if head.starts_with("HEAD /http-head HTTP/1.1\r\n")
                && head.contains("Host: fixture.r9.test:80\r\n")
                && head.contains("Connection: close\r\n") =>
        {
            b"HTTP/1.1 200 OK\r\nContent-Length: 90000000\r\n\r\n".to_vec()
        }
        "/http-fixed" => b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_vec(),
        "/http-ambiguous" => {
            b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec()
        }
        "/http-bad-trailer" => {
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\nX-Bad: a\x01b\r\n\r\n"
                .to_vec()
        }
        "/http-truncated" => b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nx".to_vec(),
        "/set-cookie" => ok(
            "Set-Cookie: session=guest42; Path=/\r\n",
            &page("Set Cookie", "cookie set", "Stored from Set-Cookie."),
        ),
        "/echo-cookie" => ok("", &page("Echo Cookie", "cookie echo", &format!("Cookie: {cookie}"))),
        "/chunked" => {
            // The page in three chunks, the middle one carrying an
            // extension, then a trailer: the shapes the decoder
            // must ride over, framed by the lengths themselves.
            let body = page("Chunked", "chunked body", "Decoded from chunks.");
            let (first, rest) = body.split_at(17);
            let (second, third) = rest.split_at(23);
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\
                 Transfer-Encoding: chunked\r\nTrailer: X-Fixture\r\n\r\n\
                 {:x}\r\n{first}\r\n{:x};ext=1\r\n{second}\r\n{:x}\r\n{third}\r\n\
                 0\r\nX-Fixture: done\r\n\r\n",
                first.len(),
                second.len(),
                third.len()
            )
            .into_bytes()
        }
        "/redirect" => b"HTTP/1.0 302 Found\r\nLocation: /landed\r\n\
            Set-Cookie: hop=landed; Path=/\r\nContent-Length: 0\r\n\r\n"
            .to_vec(),
        "/landed" => ok("", &page("Landed", "redirect landed", &format!("Cookie: {cookie}"))),
        "/redirect-query" => b"HTTP/1.0 302 Found\r\n\
            Location: //fixture.r9.test?from=redirect\r\nContent-Length: 0\r\n\r\n"
            .to_vec(),
        _ => b"HTTP/1.0 404 Not Found\r\nContent-Type: text/html\r\n\r\n\
            <html><head><title>Missing</title></head><body><h1>no such fixture</h1></body></html>"
            .to_vec(),
    }
}

/// One 9P2000 frame: size, type, tag, then the body, as the
/// protocol lays it out.  Hand-rolled for the fid-access
/// regression so it checks ladybird's server with an independent
/// encoding, not the codec the server itself decodes with.
fn frame(ty: u8, tag: u16, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(7 + body.len());
    out.extend_from_slice(&((7 + body.len()) as u32).to_le_bytes());
    out.push(ty);
    out.extend_from_slice(&tag.to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn p9_string(body: &mut Vec<u8>, text: &str) {
    body.extend_from_slice(&(text.len() as u16).to_le_bytes());
    body.extend_from_slice(text.as_bytes());
}

/// Tattach `fid` to the tree root, no auth fid.
pub fn tattach(tag: u16, fid: u32) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&fid.to_le_bytes());
    body.extend_from_slice(&u32::MAX.to_le_bytes()); // NOFID
    p9_string(&mut body, "eve");
    p9_string(&mut body, "");
    frame(104, tag, &body)
}

/// Twalk `fid` to `newfid` through `names`.
pub fn twalk(tag: u16, fid: u32, newfid: u32, names: &[&str]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&fid.to_le_bytes());
    body.extend_from_slice(&newfid.to_le_bytes());
    body.extend_from_slice(&(names.len() as u16).to_le_bytes());
    for name in names {
        p9_string(&mut body, name);
    }
    frame(110, tag, &body)
}

/// Topen `fid` in `mode` (0 OREAD, 1 OWRITE, 2 ORDWR).
pub fn topen(tag: u16, fid: u32, mode: u8) -> Vec<u8> {
    let mut body = fid.to_le_bytes().to_vec();
    body.push(mode);
    frame(112, tag, &body)
}

/// Tread `count` bytes from `fid` at `offset`.
pub fn tread(tag: u16, fid: u32, offset: u64, count: u32) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&fid.to_le_bytes());
    body.extend_from_slice(&offset.to_le_bytes());
    body.extend_from_slice(&count.to_le_bytes());
    frame(116, tag, &body)
}

/// Twrite `data` to `fid` at `offset`.
pub fn twrite(tag: u16, fid: u32, offset: u64, data: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&fid.to_le_bytes());
    body.extend_from_slice(&offset.to_le_bytes());
    body.extend_from_slice(&(data.len() as u32).to_le_bytes());
    body.extend_from_slice(data);
    frame(118, tag, &body)
}

/// Tclunk `fid`.
pub fn tclunk(tag: u16, fid: u32) -> Vec<u8> {
    frame(120, tag, &fid.to_le_bytes())
}

/// A reply frame's type and tag, and its Rerror string when it is
/// one.  None for a frame too short to hold either.
pub fn reply(frame_bytes: &[u8]) -> Option<(u8, u16, Option<String>)> {
    if frame_bytes.len() < 7 {
        return None;
    }
    let ty = frame_bytes[4];
    let tag = u16::from_le_bytes([frame_bytes[5], frame_bytes[6]]);
    let error = if ty == 107 {
        let len = u16::from_le_bytes([*frame_bytes.get(7)?, *frame_bytes.get(8)?]) as usize;
        Some(String::from_utf8_lossy(frame_bytes.get(9..9 + len)?).into_owned())
    } else {
        None
    };
    Some((ty, tag, error))
}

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

    fn get(path: &str, cookie: Option<&str>) -> String {
        let cookie = cookie.map(|c| format!("Cookie: {c}\r\n")).unwrap_or_default();
        let request = format!("GET {path} HTTP/1.0\r\nHost: fixture.r9.test\r\n{cookie}\r\n");
        String::from_utf8(http_response(request.as_bytes())).expect("utf8 response")
    }

    #[test]
    fn http_routes() {
        // The root page is the fixture response byte for byte,
        // query or none, as the MVP smoke has always fetched it.
        assert_eq!(http_response(b"GET / HTTP/1.0\r\n\r\n"), FIXTURE_RESPONSE);
        assert_eq!(http_response(b"GET /?from=redirect HTTP/1.0\r\n\r\n"), FIXTURE_RESPONSE);
        let set = get("/set-cookie", None);
        assert!(set.contains("Set-Cookie: session=guest42; Path=/\r\n"), "{set}");
        assert!(set.contains("<h1>cookie set</h1>"), "{set}");
        // The echo reports the header as sent, and its absence.
        assert!(get("/echo-cookie", Some("session=guest42")).contains("Cookie: session=guest42"));
        assert!(get("/echo-cookie", None).contains("Cookie: none"));
        // The redirect sets its hop cookie and lands relative;
        // the query redirect's Location has a query-only authority.
        let redirect = get("/redirect", None);
        assert!(redirect.starts_with("HTTP/1.0 302"), "{redirect}");
        assert!(redirect.contains("Location: /landed\r\n"), "{redirect}");
        assert!(redirect.contains("Set-Cookie: hop=landed; Path=/\r\n"), "{redirect}");
        assert!(
            get("/landed", Some("session=guest42; hop=landed"))
                .contains("Cookie: session=guest42; hop=landed")
        );
        assert!(
            get("/redirect-query", None).contains("Location: //fixture.r9.test?from=redirect\r\n")
        );
        assert!(get("/nosuch", None).starts_with("HTTP/1.0 404"));
    }

    #[test]
    fn chunked_route_frames_its_page() {
        let response = get("/chunked", None);
        let (head, mut rest) = response.split_once("\r\n\r\n").expect("a head");
        assert!(head.contains("Transfer-Encoding: chunked"), "{head}");
        // Walk the chunks by their sizes, extensions and trailer
        // included, and the page comes back whole.
        let mut body = String::new();
        loop {
            let (size_line, after) = rest.split_once("\r\n").expect("a size line");
            let size = usize::from_str_radix(size_line.split(';').next().expect("a size"), 16)
                .expect("a hex size");
            rest = after;
            if size == 0 {
                break;
            }
            body.push_str(&rest[..size]);
            rest = &rest[size + 2..]; // the chunk and its CRLF
        }
        assert_eq!(rest, "X-Fixture: done\r\n\r\n", "the trailer terminates");
        assert_eq!(body, page("Chunked", "chunked body", "Decoded from chunks."));
    }

    #[test]
    fn ninep_frames() {
        // Tattach: size, type 104, tag, fid, NOFID, two strings.
        let attach = tattach(0xf001, 0x7000_0001);
        assert_eq!(&attach[..4], &(attach.len() as u32).to_le_bytes());
        assert_eq!(attach[4], 104);
        assert_eq!(&attach[5..7], &0xf001u16.to_le_bytes());
        assert_eq!(&attach[7..11], &0x7000_0001u32.to_le_bytes());
        assert_eq!(&attach[11..15], &u32::MAX.to_le_bytes());
        assert_eq!(&attach[15..], b"\x03\x00eve\x00\x00");
        // Twalk carries its names as counted strings; Topen its
        // mode byte; Tread and Twrite their fid, offset and count.
        let walk = twalk(2, 1, 2, &["cookies"]);
        assert_eq!(walk[4], 110);
        assert_eq!(&walk[15..], b"\x01\x00\x07\x00cookies");
        assert_eq!(topen(3, 2, 1)[11], 1, "OWRITE");
        let read = tread(4, 2, 0, 64);
        assert_eq!(read[4], 116);
        assert_eq!(&read[19..23], &64u32.to_le_bytes());
        let write = twrite(5, 2, 0, b"evil");
        assert_eq!(write[4], 118);
        assert_eq!(&write[19..], b"\x04\x00\x00\x00evil");
        assert_eq!(tclunk(6, 2)[4], 120);
        // An Rerror reply parses to its string; other replies to
        // no error; a short frame to nothing.
        let mut rerror = vec![0u8; 7];
        rerror[4] = 107;
        rerror[5..7].copy_from_slice(&9u16.to_le_bytes());
        p9_string(&mut rerror, "fid not readable");
        let size = rerror.len() as u32;
        rerror[..4].copy_from_slice(&size.to_le_bytes());
        assert_eq!(reply(&rerror), Some((107, 9, Some("fid not readable".to_string()))));
        assert_eq!(reply(&tclunk(6, 2)), Some((120, 6, None)));
        assert_eq!(reply(b"short"), None);
    }
}
