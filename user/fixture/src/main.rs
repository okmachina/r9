//! fixture dns|http: the in-guest fixture servers for the Ladybird
//! MVP smoke (#115).  `fixture dns` announces /net/udp port 53 and
//! answers fixture.r9.test with 127.0.0.1; `fixture http` announces
//! /net/tcp port 80 and serves the fixture page at `/` and the
//! cookie, chunked and redirect regressions (#130) at their own
//! paths.  Run both in the background, then ndbdns with 127.0.0.1
//! as its resolver and mount -a '#s/dns' /net, and a ladybird tab
//! can navigate to http://fixture.r9.test/ entirely through /net
//! files.  `fixture fid-access` is the guest half of the fid
//! access regression, run with ladybird mounted at /proc.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::CStr;
use core::net::IpAddr;
use fixture::{dns_answer, http_response, reply, tattach, tclunk, topen, tread, twalk, twrite};
use libc::net::{announce_tcp, announce_udp, dial_tcp, dial_udp};
use libc::{
    ERRMAX, Errstr, ORDWR, OREAD, OWRITE, close, exits, fprint, open, read, rerrstr, write,
};

fn fatal(message: &str) -> ! {
    fprint(2, format_args!("fixture: {message}: {Errstr}\n"));
    exits(message)
}

fn dns() -> ! {
    let mut server =
        announce_udp(IpAddr::from([0, 0, 0, 0]), 53).unwrap_or_else(|_| fatal("announce udp 53"));
    let mut buf = [0u8; 512];
    loop {
        let Ok((n, ip, port)) = server.recv_from(&mut buf) else {
            fatal("udp recv");
        };
        if let Some(answer) = dns_answer(&buf[..n]) {
            let _ = server.send_to(ip, port, &answer);
        }
    }
}

fn http() -> ! {
    let mut listener =
        announce_tcp(IpAddr::from([0, 0, 0, 0]), 80).unwrap_or_else(|_| fatal("announce tcp 80"));
    loop {
        let Ok(mut conn) = listener.accept() else {
            fatal("accept");
        };
        // Read the request head, then answer and close, as an
        // HTTP/1.0 server does; the close is the client's EOF.
        let mut request = alloc::vec::Vec::new();
        let mut buf = [0u8; 1024];
        while !request.windows(4).any(|w| w == b"\r\n\r\n") && request.len() < 8192 {
            match conn.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => request.extend_from_slice(&buf[..n]),
                Err(_) => break,
            }
        }
        let response = http_response(&request);
        let mut rest = &response[..];
        while !rest.is_empty() {
            match conn.write(rest) {
                Ok(0) | Err(_) => break,
                Ok(n) => rest = &rest[n..],
            }
        }
        // Dropping conn closes data (FIN) then ctl.
    }
}

/// The errstr as a string, captured before anything else can
/// replace it.
fn errstr() -> String {
    let mut buf = [0u8; ERRMAX];
    rerrstr(&mut buf);
    let n = buf.iter().position(|&b| b == 0).unwrap_or(0);
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

/// Write all of `bytes` to `fd`, or die trying.
fn write_all(fd: i32, mut bytes: &[u8], what: &str) {
    while !bytes.is_empty() {
        let n = write(fd, bytes);
        if n <= 0 {
            fatal(what);
        }
        bytes = &bytes[n as usize..];
    }
}

/// Read exactly `buf.len()` bytes from `fd`, or die trying.
fn read_exact(fd: i32, mut buf: &mut [u8], what: &str) {
    while !buf.is_empty() {
        let n = read(fd, buf);
        if n <= 0 {
            fatal(what);
        }
        buf = &mut buf[n as usize..];
    }
}

/// One raw 9P RPC on the ladybird service connection: write the
/// frame, read the reply frame whole, and check its tag is the
/// request's.  The mount is idle while this runs — the shell is
/// waiting for this program — so no kernel RPC is in flight on
/// the shared service pipe to race the reply, and the fids and
/// tags used here sit far above the kernel's sequential ones.
fn rpc(conn: i32, request: &[u8]) -> Vec<u8> {
    write_all(conn, request, "9p write");
    let mut head = [0u8; 7];
    read_exact(conn, &mut head, "9p read");
    let size = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
    if !(7..=8192).contains(&size) {
        fatal("9p reply size");
    }
    let mut frame = head.to_vec();
    frame.resize(size, 0);
    read_exact(conn, &mut frame[7..], "9p read");
    if frame[5..7] != request[5..7] {
        fatal("9p reply tag");
    }
    frame
}

/// An RPC that must succeed with reply type `want`.
fn rpc_ok(conn: i32, request: &[u8], want: u8, what: &str) {
    let frame = rpc(conn, request);
    match reply(&frame) {
        Some((ty, _, None)) if ty == want => {}
        Some((_, _, Some(error))) => {
            fprint(2, format_args!("fixture: {what}: {error}\n"));
            exits(what);
        }
        _ => fatal(what),
    }
}

/// An RPC that must fail with exactly the Rerror `want`.
fn rpc_err(conn: i32, request: &[u8], want: &str, what: &str) {
    let frame = rpc(conn, request);
    match reply(&frame) {
        Some((107, _, Some(error))) if error == want => {}
        Some((_, _, Some(error))) => {
            fprint(2, format_args!("fixture: {what}: {error}, want {want}\n"));
            exits(what);
        }
        _ => fatal(what),
    }
}

/// Guest regression for fid access (#130), with ladybird mounted
/// at /proc.  Through the mount, a read on an OWRITE fd and a
/// write on an OREAD fd are refused before they can become a
/// Tread or Twrite — the kernel's fdtochan checks the channel's
/// access, as Plan 9's does — so the server's own check is
/// exercised the only way a mismatched fid can reach it: raw 9P
/// frames on the mounted server's service connection, a Tread on
/// an OWRITE fid and a Twrite on an OREAD fid, each refused with
/// the server's Rerror and the cookie jar untouched.
fn fid_access() -> ! {
    // Through the mount: cookies opened write-only cannot be
    // read, and read-only cannot be written.
    let fd = open(c"/proc/cookies", OWRITE);
    if fd < 0 {
        fatal("open cookies OWRITE");
    }
    let mut buf = [0u8; 64];
    if read(fd, &mut buf) >= 0 {
        fatal("mounted OWRITE read succeeded");
    }
    let error = errstr();
    if error != "inappropriate use of fd" {
        fprint(2, format_args!("fixture: mounted OWRITE read: {error}\n"));
        exits("mounted OWRITE read");
    }
    fprint(1, format_args!("mounted OWRITE read: {error}\n"));
    close(fd);
    let fd = open(c"/proc/cookies", OREAD);
    if fd < 0 {
        fatal("open cookies OREAD");
    }
    if write(fd, b"fixture.r9.test session=evil\n") >= 0 {
        fatal("mounted OREAD write succeeded");
    }
    let error = errstr();
    if error != "inappropriate use of fd" {
        fprint(2, format_args!("fixture: mounted OREAD write: {error}\n"));
        exits("mounted OREAD write");
    }
    fprint(1, format_args!("mounted OREAD write: {error}\n"));
    close(fd);

    // Raw 9P on the service connection the mount itself speaks
    // over: attach, walk to cookies, open it write-only and
    // Tread it; open it read-only and Twrite it.
    let conn = open(c"#s/ladybird", ORDWR);
    if conn < 0 {
        fatal("open #s/ladybird");
    }
    const ROOT: u32 = 0x7000_0001;
    const WRITE_ONLY: u32 = 0x7000_0002;
    const READ_ONLY: u32 = 0x7000_0003;
    rpc_ok(conn, &tattach(0xf001, ROOT), 105, "tattach");
    rpc_ok(conn, &twalk(0xf002, ROOT, WRITE_ONLY, &["cookies"]), 111, "twalk cookies");
    rpc_ok(conn, &topen(0xf003, WRITE_ONLY, 1), 113, "topen OWRITE");
    rpc_err(conn, &tread(0xf004, WRITE_ONLY, 0, 64), "fid not readable", "tread on OWRITE fid");
    fprint(1, format_args!("9P Tread on OWRITE fid: fid not readable\n"));
    rpc_ok(conn, &tclunk(0xf005, WRITE_ONLY), 121, "tclunk write-only");
    rpc_ok(conn, &twalk(0xf006, ROOT, READ_ONLY, &["cookies"]), 111, "twalk cookies");
    rpc_ok(conn, &topen(0xf007, READ_ONLY, 0), 113, "topen OREAD");
    rpc_err(
        conn,
        &twrite(0xf008, READ_ONLY, 0, b"fixture.r9.test session=evil\n"),
        "fid not writable",
        "twrite on OREAD fid",
    );
    fprint(1, format_args!("9P Twrite on OREAD fid: fid not writable\n"));
    rpc_ok(conn, &tclunk(0xf009, READ_ONLY), 121, "tclunk read-only");
    rpc_ok(conn, &tclunk(0xf00a, ROOT), 121, "tclunk root");
    close(conn);
    fprint(1, format_args!("fid access smoke: ok\n"));
    exits("");
}

/// Independent guest userspace regression: use only the native /net file
/// client. The external fixture is not reachable on the guest loopback.
fn external_udp() -> ! {
    let mut conn =
        dial_udp(IpAddr::from([10, 0, 2, 2]), 15353).unwrap_or_else(|_| fatal("external udp dial"));
    let mut buf = [0u8; 16];
    for seq in 0..10u8 {
        conn.send(&[b'n', b'9', seq]).unwrap_or_else(|_| fatal("external udp send"));
        let n = conn.recv(&mut buf).unwrap_or_else(|_| fatal("external udp receive"));
        if buf[..n] != [b'o', b'k', seq] {
            fatal("external udp unexpected reply");
        }
    }
    drop(conn);
    fprint(1, format_args!("native /net/udp peer smoke: ok\n"));
    exits("");
}

/// Real external TCP: write a multi-segment byte stream, read an exact
/// transformed response until the peer's FIN, and close both native fds.
fn external_tcp() -> ! {
    let mut conn = dial_tcp("10.0.2.2", 18080).unwrap_or_else(|_| fatal("external tcp dial"));
    let mut payload = [0; 1600];
    for (i, byte) in payload.iter_mut().enumerate() {
        *byte = (i % 251) as u8;
    }
    let mut sent = 0;
    while sent < payload.len() {
        let n = conn.write(&payload[sent..]).unwrap_or_else(|_| fatal("external tcp send"));
        if n == 0 {
            fatal("external tcp short write");
        }
        sent += n;
    }
    let mut buf = [0; 257];
    let mut received = 0;
    loop {
        let n = conn.read(&mut buf).unwrap_or_else(|_| fatal("external tcp recv"));
        if n == 0 {
            break;
        }
        if received + n > payload.len() {
            fatal("external tcp oversized reply");
        }
        for (i, b) in buf[..n].iter().enumerate() {
            if *b != payload[received + i] ^ 0x5a {
                fatal("external tcp invalid reply");
            }
        }
        received += n;
    }
    if received != payload.len() {
        fatal("external tcp incomplete reply");
    }
    drop(conn);
    fprint(1, format_args!("native /net/tcp peer smoke: ok\n"));
    exits("");
}

#[unsafe(no_mangle)]
extern "C" fn main(argc: usize, argv: *const *const u8) {
    let arg = if argc > 1 {
        // SAFETY: the kernel's argv contains argc NUL-terminated strings.
        unsafe { CStr::from_ptr((*argv.add(1)).cast()) }.to_str().unwrap_or("")
    } else {
        ""
    };
    match arg {
        "dns" => dns(),
        "http" => http(),
        "fid-access" => fid_access(),
        "external-udp" => external_udp(),
        "external-tcp" => external_tcp(),
        _ => {
            fprint(
                2,
                format_args!("usage: fixture dns|http|fid-access|external-udp|external-tcp\n"),
            );
            exits("usage");
        }
    }
}
