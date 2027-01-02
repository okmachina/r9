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
//! does not share the server's codec.  The exec-cleanup
//! regression's 9P server (#114) lives here too, on JetStream's
//! 9P core as every r9 service is: a tree whose executable is a
//! valid ELF header and program header over a segment the server
//! refuses to read, so a mounted exec fails past its point of no
//! return, with the opened fid's Tclunk observable in the tree's
//! own event and status files.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use jetstream_9p::core as p9;
use jetstream_wireformat::{Data, WireFormat};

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
        "/render" | "/render-multi" | "/render-fixed" | "/render-aligned" => ok(
            "",
            &concat!(
                "<!doctype html><title>Native render fixture</title><style>",
                "#scene {color:#123456; width:80px; display:block; font-family:'Fira Code'; font-size:16px; font-weight:400; font-width:100%; line-height:16px; font-variant-emoji:text; math-style:normal; math-shift:normal; math-depth:2}",
                "#scene {background-color:#f4e4c8; padding:2px} #middle {width:60px; display:block; background-color:#89b5a0; padding:2px} #leaf {width:inherit; color:inherit; display:block; background-color:#ffffff} #outside {width:initial; color:#aabbcc; display:block; background-color:#3c5360; padding:2px}",
                "{extra}",
                r#"</style><section id="scene"><article id="middle"><p id="leaf">world hello</p></article><p id="outside">hello</p></section>"#,
            ).replace("{extra}", match path { "/render-multi" => "#middle {font-size:12px; line-height:12px}", "/render-fixed" => "#middle {font-size:12px; line-height:12px} #leaf {height:28px}", "/render-aligned" => "#middle {font-size:12px; line-height:12px; text-align:center} #leaf {text-align-last:right} #outside {text-align:end}", _ => "" }),
        ),
        // Unmodified upstream reftest bytes; verified again independently
        // against the pinned archive inside the native renderer.
        "/ref/input/color-rgb.html" => ok("", include_str!("ladybird-reftest/color-rgb.html")),
        "/ref/expected/color-rgb-ref.html" => ok("", include_str!("ladybird-reftest/color-rgb-ref.html")),
        "/ref/input/color-hwb.html" => ok("", include_str!("ladybird-reftest/color-hwb.html")),
        "/ref/expected/color-hwb-ref.html" => ok("", include_str!("ladybird-reftest/color-hwb-ref.html")),
        "/ref/input/color-oklch.html" => ok("", include_str!("ladybird-reftest/color-oklch.html")),
        "/ref/expected/color-oklch-ref.html" => ok("", include_str!("ladybird-reftest/color-oklch-ref.html")),
        "/render-ua" => ok(
            "",
            concat!(
                "<!doctype html><title>Native UA fixture</title><style>",
                "body {margin-left:12px}",
                "#a {width:100px; height:20px; background-color:#008040}",
                "#b {width:auto; height:25px; background-color:transparent}",
                "#c {width:160px; height:20px; background-color:rgb(255 30 40)}",
                r#"</style><body><div id="a"></div><div id="b"></div><div id="c"></div></body>"#,
            ),
        ),
        "/render-auto-margins" => ok(
            "",
            concat!(
                "<!doctype html><title>Native auto margins fixture</title><style>",
                "#scene {display:block; box-sizing:border-box; width:200px; height:132px; background-color:#e0e8f0; padding:4px; border:2px solid #263238}",
                "#a {display:block; width:94px; height:20px; margin-left:auto; margin-right:auto; background-color:#008040}",
                "#b {display:block; width:80px; height:22px; margin-left:auto; margin-right:10px; background-color:#1d4ed8}",
                "#c {display:block; width:80px; height:24px; margin-left:10px; margin-right:auto; background-color:rgb(255 30 40)}",
                "#d {display:block; width:auto; height:22px; margin-left:auto; margin-right:auto; background-color:#fcba03}",
                "#e {display:block; width:100px; height:20px; margin-left:auto; margin-right:100px; background-color:#902020}",
                r#"</style><section id="scene"><div id="a"></div><div id="b"></div><div id="c"></div><div id="d"></div><div id="e"></div></section>"#,
            ),
        ),
        "/render-minmax" => ok(
            "",
            concat!(
                "<!doctype html><title>Native minmax fixture</title><style>",
                "#scene {display:block; box-sizing:border-box; width:207px; max-width:200px; height:120px; min-height:132px; background-color:#e0e8f0; padding:4px; border:2px solid #263238}",
                "#a {display:block; box-sizing:border-box; width:25%; min-width:50%; max-width:40%; height:50%; max-height:25%; padding:4px; border:2px solid #902020; background-color:#008040}",
                "#b {display:block; box-sizing:content-box; width:75%; max-width:50%; height:10%; min-height:25%; max-height:20%; padding:4px; border:2px solid #1d4ed8; background-color:#f4e4c8}",
                "#c {display:block; box-sizing:border-box; width:100%; max-width:90px; height:25%; min-height:35%; padding:1px; border:1px solid #263238; background-color:rgb(255 30 40)}",
                r#"</style><section id="scene"><div id="a"></div><div id="b"></div><div id="c"></div></section>"#,
            ),
        ),
        "/render-sizing" => ok(
            "",
            concat!(
                "<!doctype html><title>Native sizing fixture</title><style>",
                "#scene {display:block; box-sizing:border-box; width:200px; height:132px; background-color:#e0e8f0; padding:4px; border:2px solid #263238}",
                "#a {display:block; box-sizing:border-box; width:50%; height:25%; padding:4px; border:2px solid #902020; background-color:#008040}",
                "#b {display:block; box-sizing:content-box; width:50%; height:25%; padding:4px; border:2px solid #1d4ed8; background-color:#f4e4c8}",
                "#c {display:block; box-sizing:border-box; width:100%; height:25%; padding:1px; border:1px solid #263238; background-color:rgb(255 30 40)}",
                r#"</style><section id="scene"><div id="a"></div><div id="b"></div><div id="c"></div></section>"#,
            ),
        ),
        "/render-margins" => ok(
            "",
            concat!(
                "<!doctype html><title>Native margins fixture</title><style>",
                "#scene {display:block; width:auto; background-color:#e0e8f0; padding:4px}",
                "#a {display:block; width:100px; height:20px; margin:3px 0 8px 6px; background-color:#008040}",
                "#b {display:block; width:auto; height:20px; margin:12px 7px 9px 20px; background-color:#1d4ed8}",
                "#c {display:block; width:160px; height:20px; margin:-4px 0 -6px 4px; background-color:rgb(255 30 40)}",
                "#d {display:block; width:120px; height:18px; margin:-3px 0 5px 0; background-color:#fcba03}",
                r#"</style><section id="scene"><div id="a"></div><div id="b"></div><div id="c"></div><div id="d"></div></section>"#,
            ),
        ),
        "/render-borders" => ok(
            "",
            concat!(
                "<!doctype html><title>Native borders fixture</title><style>",
                "#scene {display:block; width:auto; color:#000000; background-color:#e0e8f0; padding:4px; border-width:2px 3px 4px 5px; border-style:solid; border-color:#263238}",
                "#a {display:block; width:100px; height:20px; padding:2px; color:#902020; background-color:#008040; border-width:1px 2px 3px 4px; border-style:solid; border-color:currentColor}",
                "#b {display:block; width:auto; height:25px; padding:1px; background-color:transparent; border:2px solid #1d4ed8}",
                "#c {display:block; width:160px; height:20px; background-color:rgb(255 30 40)}",
                r#"</style><section id="scene"><div id="a"></div><div id="b"></div><div id="c"></div></section>"#,
            ),
        ),
        "/render-boxes" => ok(
            "",
            concat!(
                "<!doctype html><title>Native boxes fixture</title><style>",
                "#scene {display:block; width:auto; color:#000000; background-color:#e0e8f0; padding:4px}",
                "#a {display:block; width:100px; height:20px; background-color:#008040}",
                "#b {display:block; width:auto; height:25px; background-color:transparent}",
                "#c {display:block; width:160px; height:20px; background-color:rgb(255 30 40)}",
                r#"</style><section id="scene"><div id="a"></div><div id="b"></div><div id="c"></div></section>"#,
            ),
        ),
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

/// Which file of the exec-cleanup tree a fid stands on: the
/// executable, and the observation files.  The file contract is
/// the whole interface, as AGENTS.md requires of every service:
/// `badexec` is the executable whose segment read fails,
/// `event` is the log of what the server observed (segment
/// reads refused and opened fids clunked, in order), and
/// `status` is the counts with the exact opened fids clunked.
/// There is no second channel: the harness reads its evidence
/// through the same mounted tree the exec went through.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExecFailNode {
    Root,
    BadExec,
    Event,
    Status,
}

impl ExecFailNode {
    fn qid(self) -> p9::Qid {
        let (ty, path) = match self {
            ExecFailNode::Root => (p9::P9_QTDIR, 1),
            ExecFailNode::BadExec => (p9::P9_QTFILE, 2),
            ExecFailNode::Event => (p9::P9_QTFILE, 3),
            ExecFailNode::Status => (p9::P9_QTFILE, 4),
        };
        p9::Qid { ty, version: 0, path }
    }

    fn name(self) -> &'static str {
        match self {
            ExecFailNode::Root => "/",
            ExecFailNode::BadExec => "badexec",
            ExecFailNode::Event => "event",
            ExecFailNode::Status => "status",
        }
    }

    fn mode(self) -> u32 {
        match self {
            ExecFailNode::Root => p9::P9_DMDIR | 0o555,
            _ => 0o444,
        }
    }
}

/// One fid of the exec-cleanup tree: where it stands, and
/// whether it was opened — the opened fid is the one exec holds
/// as its text channel, whose Tclunk the regression asserts.
#[derive(Clone, Copy)]
struct ExecFailFid {
    fid: u32,
    node: ExecFailNode,
    opened: bool,
}

/// The exec-cleanup 9P server (#114), pure: `dispatch` takes one
/// T-message and returns the R-message, speaking JetStream's
/// 9P2000 core as every r9 9P service does.  It serves `badexec`
/// (see `execfail_header`), refusing reads at the segment offset
/// with "permission denied" — a string devmnt maps back to
/// itself, so the exec'ing child's exit names it — and records
/// each refused segment read and each opened fid's Tclunk in
/// `event`/`status` before the reply that completes it, so a
/// harness that has waited for the child to exit already finds
/// the observation in the tree.
pub struct ExecFailServer {
    msize: u32,
    fids: Vec<ExecFailFid>,
    /// Topens of `badexec`, refused segment reads, and Tclunks
    /// of an opened `badexec` fid, over the server's life, with
    /// the exact opened fids clunked, in order.
    pub opens: u32,
    pub segment_failures: u32,
    pub opened_clunks: u32,
    pub clunked_opened_fids: Vec<u32>,
    events: Vec<String>,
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
            clunked_opened_fids: Vec::new(),
            events: Vec::new(),
        }
    }

    /// The `event` file's contents: one observation per line.
    pub fn event_text(&self) -> String {
        self.events.iter().map(|event| format!("{event}\n")).collect()
    }

    /// The `status` file's contents: the counts and the exact
    /// opened fids clunked, on one line.
    pub fn status_text(&self) -> String {
        let fids: Vec<String> =
            self.clunked_opened_fids.iter().map(|fid| fid.to_string()).collect();
        format!(
            "opens={} segment-failures={} opened-clunks={} clunked-opened-fids={}\n",
            self.opens,
            self.segment_failures,
            self.opened_clunks,
            fids.join(",")
        )
    }

    fn fid(&self, fid: u32) -> Option<ExecFailFid> {
        self.fids.iter().find(|f| f.fid == fid).copied()
    }

    fn stat_of(&self, node: ExecFailNode) -> p9::Stat {
        let length = match node {
            ExecFailNode::Root => 0,
            ExecFailNode::BadExec => EXECFAIL_LEN,
            ExecFailNode::Event => self.event_text().len() as u64,
            ExecFailNode::Status => self.status_text().len() as u64,
        };
        p9::Stat {
            ty: 'M' as u16,
            dev: 0,
            qid: node.qid(),
            mode: node.mode(),
            atime: 0,
            mtime: 0,
            length,
            name: node.name().to_string(),
            uid: "eve".into(),
            gid: "eve".into(),
            muid: "eve".into(),
        }
    }

    /// A file's bytes, or the root's stat records.
    fn content(&self, node: ExecFailNode) -> Vec<u8> {
        match node {
            ExecFailNode::Root => {
                let mut bytes = Vec::new();
                for node in [ExecFailNode::BadExec, ExecFailNode::Event, ExecFailNode::Status] {
                    let stat = self.stat_of(node);
                    let mut buf = alloc::vec![0u8; stat.byte_size() as usize];
                    let mut out: &mut [u8] = &mut buf;
                    if stat.encode(&mut out).is_ok() {
                        bytes.extend_from_slice(&buf);
                    }
                }
                bytes
            }
            ExecFailNode::BadExec => {
                // The header page; the segment page is refused
                // in read(), never served.
                let mut bytes = alloc::vec![0u8; EXECFAIL_SEGMENT_OFFSET as usize];
                bytes[..120].copy_from_slice(&execfail_header());
                bytes
            }
            ExecFailNode::Event => self.event_text().into_bytes(),
            ExecFailNode::Status => self.status_text().into_bytes(),
        }
    }

    /// Dispatch one T-message, as exportfs's fcalls table does.
    pub fn dispatch(&mut self, msg: p9::Tmessage) -> p9::Rmessage {
        match msg {
            p9::Tmessage::Version { msize, version } => {
                if version != p9::VERSION_9P2000 || msize < 24 {
                    return err("bad 9P2000 version");
                }
                self.msize = msize.min(8192 + 24);
                p9::Rmessage::Version { msize: self.msize, version: p9::VERSION_9P2000.into() }
            }
            p9::Tmessage::Auth { .. } => err("execfail: authentication not required"),
            p9::Tmessage::Flush { .. } => p9::Rmessage::Flush,
            p9::Tmessage::Attach { fid, .. } => {
                if self.fid(fid).is_some() {
                    return err("fid in use");
                }
                self.fids.push(ExecFailFid { fid, node: ExecFailNode::Root, opened: false });
                p9::Rmessage::Attach { qid: ExecFailNode::Root.qid() }
            }
            p9::Tmessage::Walk { fid, newfid, wname } => self.walk(fid, newfid, &wname),
            p9::Tmessage::Open { fid, mode } => self.open(fid, mode),
            p9::Tmessage::Create { .. } => err("not supported"),
            p9::Tmessage::Read { fid, offset, count } => self.read(fid, offset, count),
            p9::Tmessage::Write { .. } => err("permission denied"),
            p9::Tmessage::Clunk { fid } => {
                let Some(pos) = self.fids.iter().position(|f| f.fid == fid) else {
                    return err("bad fid");
                };
                let entry = self.fids.remove(pos);
                if entry.opened && entry.node == ExecFailNode::BadExec {
                    self.opened_clunks += 1;
                    self.clunked_opened_fids.push(fid);
                    self.events.push(format!("opened-clunk fid={fid}"));
                }
                p9::Rmessage::Clunk
            }
            p9::Tmessage::Remove { .. } => err("not supported"),
            p9::Tmessage::Stat { fid } => match self.fid(fid) {
                Some(entry) => p9::Rmessage::Stat { stat: self.stat_of(entry.node) },
                None => err("bad fid"),
            },
            p9::Tmessage::Wstat { .. } => err("not supported"),
        }
    }

    fn walk(&mut self, fid: u32, newfid: u32, wname: &[String]) -> p9::Rmessage {
        let Some(mut node) = self.fid(fid).map(|f| f.node) else {
            return err("bad fid");
        };
        if newfid != fid && self.fid(newfid).is_some() {
            return err("fid in use");
        }
        let mut qids = Vec::new();
        for elem in wname {
            let next = match (node, elem.as_str()) {
                (ExecFailNode::Root, "badexec") => ExecFailNode::BadExec,
                (ExecFailNode::Root, "event") => ExecFailNode::Event,
                (ExecFailNode::Root, "status") => ExecFailNode::Status,
                (_, "..") => ExecFailNode::Root,
                _ => break,
            };
            node = next;
            qids.push(node.qid());
        }
        if qids.is_empty() && !wname.is_empty() {
            return err("file does not exist");
        }
        if qids.len() == wname.len() {
            match self.fids.iter_mut().find(|f| f.fid == newfid) {
                Some(slot) => {
                    slot.node = node;
                    slot.opened = false;
                }
                None => self.fids.push(ExecFailFid { fid: newfid, node, opened: false }),
            }
        }
        p9::Rmessage::Walk { qid: qids }
    }

    fn open(&mut self, fid: u32, mode: u8) -> p9::Rmessage {
        // Exec opens OEXEC, which devmnt folds to OREAD; refuse
        // a write open, and OEXEC on anything but the executable.
        let access = mode & 3;
        let Some(slot) = self.fids.iter_mut().find(|f| f.fid == fid) else {
            return err("bad fid");
        };
        if slot.opened {
            return err("fid already opened");
        }
        if access == 1
            || access == 2
            || (access == p9::P9_OEXEC && slot.node != ExecFailNode::BadExec)
        {
            return err("permission denied");
        }
        slot.opened = true;
        let node = slot.node;
        if node == ExecFailNode::BadExec {
            self.opens += 1;
        }
        p9::Rmessage::Open { qid: node.qid(), iounit: self.msize - 24 }
    }

    fn read(&mut self, fid: u32, offset: u64, count: u32) -> p9::Rmessage {
        let Some(entry) = self.fid(fid) else {
            return err("bad fid");
        };
        if !entry.opened {
            return err("fid not open");
        }
        if entry.node == ExecFailNode::BadExec && offset >= EXECFAIL_SEGMENT_OFFSET {
            self.segment_failures += 1;
            self.events.push(format!("segment-read fid={fid} offset={offset}"));
            return err("permission denied");
        }
        let content = self.content(entry.node);
        let start = (offset as usize).min(content.len());
        let end = (start + count.min(self.msize - 24) as usize).min(content.len());
        p9::Rmessage::Read { data: Data(content[start..end].to_vec()) }
    }
}

fn err(message: &str) -> p9::Rmessage {
    p9::Rmessage::Error { ename: message.to_string() }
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
    fn render_route_serves_distinct_html_and_css() {
        let response = get("/render", None);
        let (head, body) = response.split_once("\r\n\r\n").expect("HTTP head");
        assert!(head.starts_with("HTTP/1.0 200 OK"));
        assert!(head.contains("Content-Type: text/html"));
        assert!(body.contains("background-color:#f4e4c8"));
        assert!(body.contains(r#"id="leaf">world hello</p>"#));
        let multi = get("/render-multi", None);
        assert!(multi.contains("#middle {font-size:12px; line-height:12px}"));
        assert_eq!(
            multi.replace("#middle {font-size:12px; line-height:12px}", ""),
            response
        );
        let fixed = get("/render-fixed", None);
        assert!(fixed.contains("#leaf {height:28px}"));
        assert_eq!(fixed.replace(" #leaf {height:28px}", ""), multi);
        for (path, source) in [
            (
                "/ref/input/color-rgb.html",
                include_str!("ladybird-reftest/color-rgb.html"),
            ),
            (
                "/ref/expected/color-rgb-ref.html",
                include_str!("ladybird-reftest/color-rgb-ref.html"),
            ),
            (
                "/ref/input/color-hwb.html",
                include_str!("ladybird-reftest/color-hwb.html"),
            ),
            (
                "/ref/expected/color-hwb-ref.html",
                include_str!("ladybird-reftest/color-hwb-ref.html"),
            ),
            (
                "/ref/input/color-oklch.html",
                include_str!("ladybird-reftest/color-oklch.html"),
            ),
            (
                "/ref/expected/color-oklch-ref.html",
                include_str!("ladybird-reftest/color-oklch-ref.html"),
            ),
        ] {
            let response = get(path, None);
            assert_eq!(response.split_once("\r\n\r\n").unwrap().1, source);
        }
        let ua = get("/render-ua", None);
        assert!(ua.contains("body {margin-left:12px}"));
        assert!(!ua.contains("display:block") && !ua.contains("margin:8px"));
        let aligned = get("/render-aligned", None);
        assert!(aligned.contains("text-align:center"));
        assert!(aligned.contains("text-align-last:right"));
        assert!(aligned.contains("text-align:end"));
        let auto_margins = get("/render-auto-margins", None);
        assert!(
            auto_margins.contains("width:94px; height:20px; margin-left:auto; margin-right:auto")
        );
        assert!(auto_margins.contains("margin-left:auto; margin-right:100px"));
        assert!(
            auto_margins.contains("width:auto; height:22px; margin-left:auto; margin-right:auto")
        );
        let minmax = get("/render-minmax", None);
        assert!(minmax.contains("width:207px; max-width:200px; height:120px; min-height:132px"));
        assert!(
            minmax.contains("width:25%; min-width:50%; max-width:40%; height:50%; max-height:25%")
        );
        assert!(
            minmax.contains("width:75%; max-width:50%; height:10%; min-height:25%; max-height:20%")
        );
        assert!(minmax.contains("max-width:90px; height:25%; min-height:35%"));
        let sizing = get("/render-sizing", None);
        assert!(sizing.contains("box-sizing:border-box; width:200px; height:132px"));
        assert!(sizing.contains("box-sizing:content-box; width:50%; height:25%"));
        assert!(sizing.contains("box-sizing:border-box; width:100%; height:25%"));
        let margins = get("/render-margins", None);
        assert!(margins.contains("margin:12px 7px 9px 20px"));
        assert!(margins.contains("margin:-4px 0 -6px 4px"));
        assert!(margins.contains("margin:-3px 0 5px 0"));
        let borders = get("/render-borders", None);
        assert!(borders.contains("border-width:2px 3px 4px 5px"));
        assert!(borders.contains("border-color:currentColor"));
        assert!(borders.contains("width:auto; height:25px; padding:1px; background-color:transparent; border:2px solid #1d4ed8"));
        let boxes = get("/render-boxes", None);
        assert!(boxes.contains("width:auto; height:25px; background-color:transparent"));
        assert!(boxes.contains(r#"<div id="c"></div>"#));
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

    /// One RPC against the server, hand-encoded as the kernel
    /// encodes it and decoded by JetStream's core, the reply
    /// encoded by the core and checked with the hand-rolled
    /// reply parser: the encoding is checked independently of
    /// the codec the server itself uses.
    fn rpc(server: &mut ExecFailServer, request: Vec<u8>) -> Vec<u8> {
        let (tframe, _) = p9::decode_tframe(&request).expect("a T-frame the core decodes");
        let reply = p9::Rframe { tag: tframe.tag, msg: server.dispatch(tframe.msg) };
        let mut frame = alloc::vec![0u8; 8192 + 24];
        let n = p9::encode_rframe(&reply, &mut frame).expect("an R-frame");
        frame.truncate(n);
        assert_eq!(frame[5..7], request[5..7], "the reply's tag");
        frame
    }

    /// Read a whole observation file through the tree, as the
    /// guest harness does: walk from the root, open, read, clunk.
    fn read_observation(server: &mut ExecFailServer, base: u32, name: &str) -> String {
        let frame = rpc(server, twalk(1, 1, base, &[name]));
        assert_eq!(reply(&frame).map(|r| r.0), Some(111), "Rwalk {name}");
        let frame = rpc(server, topen(2, base, 0));
        assert_eq!(reply(&frame).map(|r| r.0), Some(113), "Ropen {name}");
        let frame = rpc(server, tread(3, base, 0, 8192));
        assert_eq!(reply(&frame).map(|r| r.0), Some(117), "Rread {name}");
        let text = String::from_utf8_lossy(&frame[11..]).into_owned();
        let frame = rpc(server, tclunk(4, base));
        assert_eq!(reply(&frame).map(|r| r.0), Some(121), "Rclunk {name}");
        text
    }

    /// One exec attempt against the server, as the kernel drives
    /// it: walk to badexec, clone and open, stat, read the
    /// header and program headers, then — for a segment attempt
    /// — the refused segment read.  The walked fid clunks after
    /// the open, as open_name drops it; the opened fid clunks
    /// last, as exec's cleanup must.
    fn exec_attempt(server: &mut ExecFailServer, base: u32, segment: bool) {
        let (walked, opened) = (base, base + 1);
        let tag = base as u16;
        let frame = rpc(server, twalk(tag + 1, 1, walked, &["badexec"]));
        assert_eq!(reply(&frame).map(|r| r.0), Some(111), "Rwalk");
        let frame = rpc(server, twalk(tag + 1, walked, opened, &[]));
        assert_eq!(reply(&frame).map(|r| r.0), Some(111), "Rwalk clone");
        let frame = rpc(server, topen(tag + 1, opened, 0));
        assert_eq!(reply(&frame).map(|r| r.0), Some(113), "Ropen");
        let frame = rpc(server, tstat(tag + 1, opened));
        assert_eq!(reply(&frame).map(|r| r.0), Some(125), "Rstat");
        // The stat record: size, type, dev, qid, mode and the
        // two times precede the length, 33 bytes into it.
        let length = u64::from_le_bytes(frame[7 + 33..7 + 41].try_into().unwrap());
        assert_eq!(length, EXECFAIL_LEN, "the length exec validates against");
        let frame = rpc(server, tclunk(tag + 1, walked));
        assert_eq!(reply(&frame).map(|r| r.0), Some(121), "Rclunk walked");
        for (offset, count) in [(0, 64), (64, 56)] {
            let frame = rpc(server, tread(tag + 1, opened, offset, count));
            assert_eq!(reply(&frame).map(|r| r.0), Some(117), "Rread header");
            let data = &frame[11..];
            assert_eq!(data, &execfail_header()[offset as usize..offset as usize + count as usize]);
        }
        if segment {
            let frame = rpc(server, tread(tag + 1, opened, EXECFAIL_SEGMENT_OFFSET, 4096));
            assert_eq!(
                reply(&frame),
                Some((107, tag + 1, Some("permission denied".to_string()))),
                "the segment read is refused"
            );
        }
        let frame = rpc(server, tclunk(tag + 1, opened));
        assert_eq!(reply(&frame).map(|r| r.0), Some(121), "Rclunk opened");
    }

    #[test]
    fn execfail_server_observes_the_opened_fid_clunk() {
        let mut server = ExecFailServer::new();
        let frame = rpc(&mut server, tversion(1, 8192 + 24));
        assert_eq!(reply(&frame).map(|r| r.0), Some(101), "Rversion");
        let frame = rpc(&mut server, tattach(2, 1));
        assert_eq!(reply(&frame).map(|r| r.0), Some(105), "Rattach");
        // Two segment failures, then the invalid-argv shape: the
        // header reads succeed and the opened fid clunks with
        // no segment read at all.  The evidence is read back
        // through the tree's own event and status files.
        exec_attempt(&mut server, 10, true);
        assert_eq!(
            read_observation(&mut server, 50, "event"),
            "segment-read fid=11 offset=4096\nopened-clunk fid=11\n"
        );
        assert_eq!(
            read_observation(&mut server, 51, "status"),
            "opens=1 segment-failures=1 opened-clunks=1 clunked-opened-fids=11\n"
        );
        exec_attempt(&mut server, 20, true);
        exec_attempt(&mut server, 30, false);
        assert_eq!(
            read_observation(&mut server, 52, "event"),
            "segment-read fid=11 offset=4096\nopened-clunk fid=11\n\
             segment-read fid=21 offset=4096\nopened-clunk fid=21\n\
             opened-clunk fid=31\n"
        );
        assert_eq!(
            read_observation(&mut server, 53, "status"),
            "opens=3 segment-failures=2 opened-clunks=3 clunked-opened-fids=11,21,31\n"
        );
        // A clunk of a fid that was never opened is not an
        // opened clunk, and an unknown fid is an error.
        let frame = rpc(&mut server, tclunk(3, 1));
        assert_eq!(reply(&frame).map(|r| r.0), Some(121), "Rclunk root");
        let frame = rpc(&mut server, tclunk(4, 99));
        assert_eq!(reply(&frame).map(|r| r.0), Some(107), "unknown fid");
        assert_eq!(server.opened_clunks, 3);
    }
}
