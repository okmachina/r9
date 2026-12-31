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
//! does not share the server's codec, as does the exec-cleanup
//! regression's 9P server (#114): a tree whose one file is a
//! valid ELF header and program header over a segment the server
//! refuses to read, so a mounted exec fails past its point of no
//! return and the opened fid's Tclunk is observable.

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

/// Tversion, offering `msize` and 9P2000.
pub fn tversion(tag: u16, msize: u32) -> Vec<u8> {
    let mut body = msize.to_le_bytes().to_vec();
    p9_string(&mut body, "9P2000");
    frame(100, tag, &body)
}

/// Tstat `fid`.
pub fn tstat(tag: u16, fid: u32) -> Vec<u8> {
    frame(124, tag, &fid.to_le_bytes())
}

/// The exec-cleanup file's length, as its stat reports it: the
/// header page and the segment page, so the ELF header, the
/// program-header extent and the segment's file extent are all
/// within the file the kernel validates before exec commits.
pub const EXECFAIL_LEN: u64 = 8192;
/// Where the one PT_LOAD segment's file bytes start, and where
/// this server starts refusing reads: the header and program
/// headers read fine, the segment read — past exec's point of
/// no return — fails.
pub const EXECFAIL_SEGMENT_OFFSET: u64 = 4096;

/// The exec-cleanup file's first bytes: an ELF64 header and one
/// program header, a valid static aarch64 ET_EXEC whose text
/// segment is the file's second page at UTZERO (0x10000, where
/// r9 user programs load), entry at its start.  The rest of the
/// header page reads as zeroes.  Only the segment read fails,
/// so the failure is the loader's, not the parser's.
pub fn execfail_header() -> [u8; 120] {
    let mut image = [0u8; 120];
    image[..4].copy_from_slice(b"\x7fELF");
    image[4] = 2; // ELFCLASS64
    image[5] = 1; // ELFDATA2LSB
    image[6] = 1; // EV_CURRENT
    let put16 = |image: &mut [u8; 120], at: usize, value: u16| {
        image[at..at + 2].copy_from_slice(&value.to_le_bytes());
    };
    let put32 = |image: &mut [u8; 120], at: usize, value: u32| {
        image[at..at + 4].copy_from_slice(&value.to_le_bytes());
    };
    let put64 = |image: &mut [u8; 120], at: usize, value: u64| {
        image[at..at + 8].copy_from_slice(&value.to_le_bytes());
    };
    put16(&mut image, 16, 2); // ET_EXEC
    put16(&mut image, 18, 183); // AArch64
    put32(&mut image, 20, 1); // EV_CURRENT
    put64(&mut image, 24, 0x1_0000); // entry, in the text segment
    put64(&mut image, 32, 64); // phoff, right after the header
    put16(&mut image, 52, 64); // ehsize
    put16(&mut image, 54, 56); // phentsize
    put16(&mut image, 56, 1); // phnum
    // The one program header, at 64: PT_LOAD, R+X, the file's
    // second page at UTZERO, file and memory size one page.
    put32(&mut image, 64, 1); // PT_LOAD
    put32(&mut image, 68, 5); // PF_R | PF_X
    put64(&mut image, 72, EXECFAIL_SEGMENT_OFFSET); // offset
    put64(&mut image, 80, 0x1_0000); // vaddr
    put64(&mut image, 88, 0x1_0000); // paddr
    put64(&mut image, 96, 4096); // filesz
    put64(&mut image, 104, 4096); // memsz
    put64(&mut image, 112, 4096); // align
    image
}

/// Which file of the exec-cleanup tree a fid stands on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExecFailNode {
    Root,
    BadExec,
}

impl ExecFailNode {
    /// The node's qid: type, version, path, as 9P lays it out.
    fn qid(self) -> [u8; 13] {
        let (ty, path): (u8, u64) = match self {
            ExecFailNode::Root => (0x80, 1),    // QTDIR
            ExecFailNode::BadExec => (0x00, 2), // QTFILE
        };
        let mut qid = [0u8; 13];
        qid[0] = ty;
        qid[5..13].copy_from_slice(&path.to_le_bytes());
        qid
    }

    /// The node's stat record, as convD2M lays it out: size,
    /// type, dev, qid, mode, times, length, and the names.
    fn stat(self) -> Vec<u8> {
        let (mode, length, name): (u32, u64, &str) = match self {
            ExecFailNode::Root => (0x8000_0000 | 0o555, 0, "/"),
            ExecFailNode::BadExec => (0o555, EXECFAIL_LEN, "badexec"),
        };
        let mut record = Vec::new();
        record.extend_from_slice(&[0, 0]); // size, filled in below
        record.extend_from_slice(&u16::from(b'M').to_le_bytes());
        record.extend_from_slice(&0u32.to_le_bytes()); // dev
        record.extend_from_slice(&self.qid());
        record.extend_from_slice(&mode.to_le_bytes());
        record.extend_from_slice(&0u32.to_le_bytes()); // atime
        record.extend_from_slice(&0u32.to_le_bytes()); // mtime
        record.extend_from_slice(&length.to_le_bytes());
        for text in [name, "eve", "eve", "eve"] {
            p9_string(&mut record, text);
        }
        let size = (record.len() - 2) as u16;
        record[..2].copy_from_slice(&size.to_le_bytes());
        record
    }
}

/// One fid of the exec-cleanup tree: where it stands, and
/// whether it was opened — the opened fid is the one exec holds
/// as its text channel, whose Tclunk the regression asserts.
struct ExecFailFid {
    fid: u32,
    node: ExecFailNode,
    opened: bool,
}

/// The exec-cleanup 9P server (#114), pure: `dispatch` takes one
/// T-frame and returns the R-frame and the events it observed,
/// as lines for the harness.  It serves a root holding one file,
/// `badexec` (see `execfail_header`), refusing reads at the
/// segment offset with "permission denied" — a string devmnt
/// maps back to itself, so the exec'ing child's exit names it.
/// Hand-rolled, as the fid-access frames are, so the guest check
/// speaks 9P the kernel must decode, not a shared codec.
pub struct ExecFailServer {
    msize: u32,
    fids: Vec<ExecFailFid>,
    /// Topens of `badexec`, refused segment reads, and Tclunks
    /// of an opened `badexec` fid, over the server's life.
    pub opens: u32,
    pub segment_failures: u32,
    pub opened_clunks: u32,
}

impl Default for ExecFailServer {
    fn default() -> Self {
        Self::new()
    }
}

impl ExecFailServer {
    pub fn new() -> ExecFailServer {
        ExecFailServer {
            msize: 8192 + 24,
            fids: Vec::new(),
            opens: 0,
            segment_failures: 0,
            opened_clunks: 0,
        }
    }

    /// The counts, as the harness's summary line.
    pub fn summary(&self) -> String {
        format!(
            "opens={} segment-failures={} opened-clunks={}",
            self.opens, self.segment_failures, self.opened_clunks
        )
    }

    fn fid(&self, fid: u32) -> Option<&ExecFailFid> {
        self.fids.iter().find(|f| f.fid == fid)
    }

    /// Answer one T-frame, with the events it observed.  Events
    /// are returned for the caller to report before it writes
    /// the reply, so a harness that sees the exec'ing child exit
    /// already holds the Tclunk event that preceded the exit.
    pub fn dispatch(&mut self, request: &[u8]) -> (Vec<u8>, Vec<String>) {
        let mut events = Vec::new();
        let reply = self.answer(request, &mut events);
        (reply, events)
    }

    fn answer(&mut self, request: &[u8], events: &mut Vec<String>) -> Vec<u8> {
        if request.len() < 7 {
            let mut body = Vec::new();
            p9_string(&mut body, "bad 9P frame");
            return frame(107, 0, &body);
        }
        let tag = u16::from_le_bytes([request[5], request[6]]);
        let body = &request[7..];
        let error = |message: &str| {
            let mut body = Vec::new();
            p9_string(&mut body, message);
            frame(107, tag, &body)
        };
        // A little reader over the body, refusing to run off it.
        let mut at = 0usize;
        let mut take = |n: usize| -> Option<&[u8]> {
            let slice = body.get(at..at + n)?;
            at += n;
            Some(slice)
        };
        let u32_at = |slice: &[u8]| u32::from_le_bytes(slice.try_into().expect("4 bytes"));
        match request[4] {
            100 => {
                // Tversion: msize, version.  Negotiate down to
                // what r9's mount offers at most, MAXRPC.
                let Some(msize) = take(4).map(u32_at) else { return error("bad Tversion") };
                let Some(version) = take_string(body, &mut at) else {
                    return error("bad Tversion");
                };
                if version != "9P2000" || msize < 24 {
                    return error("bad 9P2000 version");
                }
                self.msize = msize.min(8192 + 24);
                let mut reply = self.msize.to_le_bytes().to_vec();
                p9_string(&mut reply, "9P2000");
                frame(101, tag, &reply)
            }
            104 => {
                // Tattach: fid, afid, uname, aname.
                let Some(fid) = take(4).map(u32_at) else { return error("bad Tattach") };
                if self.fid(fid).is_some() {
                    return error("fid in use");
                }
                self.fids.push(ExecFailFid { fid, node: ExecFailNode::Root, opened: false });
                frame(105, tag, &ExecFailNode::Root.qid())
            }
            110 => {
                // Twalk: fid, newfid, nwname, names.
                let (Some(fid), Some(newfid), Some(count)) = (
                    take(4).map(u32_at),
                    take(4).map(u32_at),
                    take(2).map(|s| u16::from_le_bytes(s.try_into().expect("2 bytes"))),
                ) else {
                    return error("bad Twalk");
                };
                let Some(start) = self.fid(fid).map(|f| f.node) else {
                    return error("bad fid");
                };
                if newfid != fid && self.fid(newfid).is_some() {
                    return error("fid in use");
                }
                let mut node = start;
                let mut qids = Vec::new();
                for _ in 0..count {
                    let Some(name) = take_string(body, &mut at) else {
                        return error("bad Twalk");
                    };
                    let next = match (node, name.as_str()) {
                        (ExecFailNode::Root, "badexec") => ExecFailNode::BadExec,
                        (_, "..") => ExecFailNode::Root,
                        _ => break,
                    };
                    node = next;
                    qids.extend_from_slice(&node.qid());
                }
                if qids.is_empty() && count > 0 {
                    return error("file does not exist");
                }
                if qids.len() / 13 == count as usize {
                    match self.fids.iter_mut().find(|f| f.fid == newfid) {
                        Some(slot) => {
                            slot.node = node;
                            slot.opened = false;
                        }
                        None => self.fids.push(ExecFailFid { fid: newfid, node, opened: false }),
                    }
                }
                let mut reply = ((qids.len() / 13) as u16).to_le_bytes().to_vec();
                reply.extend_from_slice(&qids);
                frame(111, tag, &reply)
            }
            112 => {
                // Topen: fid, mode.  Exec opens OEXEC, which
                // devmnt folds to OREAD; refuse a write open.
                let (Some(fid), Some(mode)) = (take(4).map(u32_at), take(1)) else {
                    return error("bad Topen");
                };
                if mode[0] & 3 == 1 {
                    return error("permission denied");
                }
                let Some(slot) = self.fids.iter_mut().find(|f| f.fid == fid) else {
                    return error("bad fid");
                };
                if slot.opened {
                    return error("fid already opened");
                }
                slot.opened = true;
                let node = slot.node;
                if node == ExecFailNode::BadExec {
                    self.opens += 1;
                }
                let mut reply = node.qid().to_vec();
                reply.extend_from_slice(&(self.msize - 24).to_le_bytes());
                frame(113, tag, &reply)
            }
            116 => {
                // Tread: fid, offset, count.
                let (Some(fid), Some(offset), Some(count)) = (
                    take(4).map(u32_at),
                    take(8).map(|s| u64::from_le_bytes(s.try_into().expect("8 bytes"))),
                    take(4).map(u32_at),
                ) else {
                    return error("bad Tread");
                };
                let Some(entry) = self.fid(fid) else { return error("bad fid") };
                if !entry.opened {
                    return error("fid not open");
                }
                let node = entry.node;
                let count = count.min(self.msize - 24) as usize;
                let data: Vec<u8> = match node {
                    ExecFailNode::Root => {
                        let record = ExecFailNode::BadExec.stat();
                        let start = (offset as usize).min(record.len());
                        record[start..(start + count).min(record.len())].to_vec()
                    }
                    ExecFailNode::BadExec => {
                        if offset >= EXECFAIL_SEGMENT_OFFSET {
                            self.segment_failures += 1;
                            events.push(format!("segment-read fid={fid} offset={offset}"));
                            return error("permission denied");
                        }
                        let header = execfail_header();
                        let start = offset as usize;
                        let end = (start + count).min(EXECFAIL_SEGMENT_OFFSET as usize);
                        (start..end).map(|i| if i < header.len() { header[i] } else { 0 }).collect()
                    }
                };
                let mut reply = (data.len() as u32).to_le_bytes().to_vec();
                reply.extend_from_slice(&data);
                frame(117, tag, &reply)
            }
            120 => {
                // Tclunk: fid.  An opened badexec fid clunking
                // is the event the regression exists to observe.
                let Some(fid) = take(4).map(u32_at) else { return error("bad Tclunk") };
                let Some(pos) = self.fids.iter().position(|f| f.fid == fid) else {
                    return error("bad fid");
                };
                let entry = self.fids.remove(pos);
                if entry.opened && entry.node == ExecFailNode::BadExec {
                    self.opened_clunks += 1;
                    events.push(format!("opened-clunk fid={fid}"));
                }
                frame(121, tag, &[])
            }
            124 => {
                // Tstat: fid.  The record rides behind its own
                // size, as Rstat lays it out.
                let Some(fid) = take(4).map(u32_at) else { return error("bad Tstat") };
                let Some(entry) = self.fid(fid) else { return error("bad fid") };
                frame(125, tag, &entry.node.stat())
            }
            108 => frame(109, tag, &[]), // Tflush
            _ => error("not supported"),
        }
    }
}

/// The 9P string at `at` in `body`, advancing past it.
fn take_string(body: &[u8], at: &mut usize) -> Option<String> {
    let len = u16::from_le_bytes(body.get(*at..*at + 2)?.try_into().ok()?) as usize;
    let bytes = body.get(*at + 2..*at + 2 + len)?;
    *at += 2 + len;
    Some(String::from_utf8_lossy(bytes).into_owned())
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

    /// The exec-cleanup image is a valid ELF extent: header and
    /// program headers within the file, the segment's file bytes
    /// within it too, and the entry in the segment — so exec
    /// commits before the segment read is refused.
    #[test]
    fn execfail_header_is_a_valid_elf_extent() {
        let image = execfail_header();
        let u16_at = |at: usize| u16::from_le_bytes(image[at..at + 2].try_into().unwrap());
        let u32_at = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().unwrap());
        let u64_at = |at: usize| u64::from_le_bytes(image[at..at + 8].try_into().unwrap());
        assert_eq!(&image[..4], b"\x7fELF");
        assert_eq!((image[4], image[5], image[6]), (2, 1, 1), "ELF64, little-endian, current");
        assert_eq!((u16_at(16), u16_at(18)), (2, 183), "ET_EXEC, AArch64");
        let (entry, phoff) = (u64_at(24), u64_at(32));
        let (phentsize, phnum) = (u64::from(u16_at(54)), u64::from(u16_at(56)));
        assert_eq!((phentsize, phnum), (56, 1));
        assert!(phoff + phnum * phentsize <= EXECFAIL_LEN, "phdr extent within the file");
        let ph = phoff as usize;
        assert_eq!((u32_at(ph), u32_at(ph + 4)), (1, 5), "PT_LOAD, R+X");
        let (offset, vaddr, filesz, memsz) =
            (u64_at(ph + 8), u64_at(ph + 16), u64_at(ph + 32), u64_at(ph + 40));
        assert_eq!(offset, EXECFAIL_SEGMENT_OFFSET);
        assert!(offset + filesz <= EXECFAIL_LEN, "segment extent within the file");
        assert!(filesz <= memsz && (vaddr..vaddr + filesz).contains(&entry), "entry in text");
    }

    /// One exec attempt against the server, as the kernel drives
    /// it: walk to badexec, clone and open, stat, read the
    /// header and program headers, then — for a segment attempt
    /// — the refused segment read.  The walked fid clunks after
    /// the open, as open_name drops it; the opened fid clunks
    /// last, as exec's cleanup must.  Returns the events.
    fn exec_attempt(server: &mut ExecFailServer, base: u32, segment: bool) -> Vec<String> {
        let (walked, opened) = (base, base + 1);
        let rpc = |server: &mut ExecFailServer, request: Vec<u8>| {
            let (frame, events) = server.dispatch(&request);
            assert_eq!(frame[5..7], request[5..7], "the reply's tag");
            (frame, events)
        };
        let tag = base as u16;
        let mut events = Vec::new();
        let (frame, seen) = rpc(server, twalk(tag + 1, 1, walked, &["badexec"]));
        assert_eq!(reply(&frame).map(|r| r.0), Some(111), "Rwalk");
        events.extend(seen);
        let (frame, seen) = rpc(server, twalk(tag + 1, walked, opened, &[]));
        assert_eq!(reply(&frame).map(|r| r.0), Some(111), "Rwalk clone");
        events.extend(seen);
        let (frame, seen) = rpc(server, topen(tag + 1, opened, 0));
        assert_eq!(reply(&frame).map(|r| r.0), Some(113), "Ropen");
        events.extend(seen);
        let (frame, seen) = rpc(server, tstat(tag + 1, opened));
        assert_eq!(reply(&frame).map(|r| r.0), Some(125), "Rstat");
        // The stat record: size, type, dev, qid, mode and the
        // two times precede the length, 33 bytes into it.
        let length = u64::from_le_bytes(frame[7 + 33..7 + 41].try_into().unwrap());
        assert_eq!(length, EXECFAIL_LEN, "the length exec validates against");
        events.extend(seen);
        let (frame, seen) = rpc(server, tclunk(tag + 1, walked));
        assert_eq!(reply(&frame).map(|r| r.0), Some(121), "Rclunk walked");
        events.extend(seen);
        for (offset, count) in [(0, 64), (64, 56)] {
            let (frame, seen) = rpc(server, tread(tag + 1, opened, offset, count));
            assert_eq!(reply(&frame).map(|r| r.0), Some(117), "Rread header");
            let data = &frame[11..];
            assert_eq!(data, &execfail_header()[offset as usize..offset as usize + count as usize]);
            events.extend(seen);
        }
        if segment {
            let (frame, seen) = rpc(server, tread(tag + 1, opened, EXECFAIL_SEGMENT_OFFSET, 4096));
            assert_eq!(
                reply(&frame),
                Some((107, tag + 1, Some("permission denied".to_string()))),
                "the segment read is refused"
            );
            events.extend(seen);
        }
        let (frame, seen) = rpc(server, tclunk(tag + 1, opened));
        assert_eq!(reply(&frame).map(|r| r.0), Some(121), "Rclunk opened");
        events.extend(seen);
        events
    }

    #[test]
    fn execfail_server_observes_the_opened_fid_clunk() {
        let mut server = ExecFailServer::new();
        let (frame, events) = server.dispatch(&tversion(1, 8192 + 24));
        assert_eq!(reply(&frame).map(|r| r.0), Some(101), "Rversion");
        assert!(events.is_empty());
        let (frame, _) = server.dispatch(&tattach(2, 1));
        assert_eq!(reply(&frame).map(|r| r.0), Some(105), "Rattach");
        // Two segment failures, then the invalid-argv shape: the
        // header reads succeed and the opened fid clunks with
        // no segment read at all.
        assert_eq!(
            exec_attempt(&mut server, 10, true),
            ["segment-read fid=11 offset=4096", "opened-clunk fid=11"]
        );
        assert_eq!(
            exec_attempt(&mut server, 20, true),
            ["segment-read fid=21 offset=4096", "opened-clunk fid=21"]
        );
        assert_eq!(exec_attempt(&mut server, 30, false), ["opened-clunk fid=31"]);
        assert_eq!(server.summary(), "opens=3 segment-failures=2 opened-clunks=3");
        // A clunk of a fid that was never opened is not an
        // opened clunk, and an unknown fid is an error.
        let (frame, events) = server.dispatch(&tclunk(3, 1));
        assert_eq!(reply(&frame).map(|r| r.0), Some(121), "Rclunk root");
        assert!(events.is_empty());
        let (frame, _) = server.dispatch(&tclunk(4, 99));
        assert_eq!(reply(&frame).map(|r| r.0), Some(107), "unknown fid");
        assert_eq!(server.opened_clunks, 3);
    }
}
