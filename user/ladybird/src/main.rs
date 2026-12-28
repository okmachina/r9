//! Ladybird on r9, MVP slice (#91): serve the acme-style tab file
//! system on #s/ladybird, so `mount '#s/ladybird' /mnt` (or any
//! directory) gives the tree lib.rs describes.  Pages are fetched
//! the Plan 9 way: names resolved by writing to the DNS file
//! server's file and reading the answer, then dialing through
//! /net/tcp clone/ctl/data.  Dot's /net (#89/#94) and DNS server
//! (#90/#95) are not landed yet, so until those files exist a
//! navigation fails with the dial error, honestly; about: pages
//! work now.  No sockets, no embedded resolver.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::ffi::CStr;
use core::fmt;
use jetstream_9p::core as p9;
use ladybird::{
    Browser, MAXRPC, Response, Server, Transport, http_request, parse_response, parse_url,
};
use libc::{Errstr, ORDWR, close, create, exits, fprint, open, read, write};

fn sysfatal(args: fmt::Arguments) -> ! {
    let msg = format!("{args}");
    fprint(2, format_args!("ladybird: {msg}\n"));
    exits(&msg)
}

fn cstr(text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

/// Read a file to its end, or the error string the open gave.
fn read_all(fd: i32) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = read(fd, &mut buf);
        if n < 0 {
            return Err(format!("{Errstr}"));
        }
        if n == 0 {
            return Ok(out);
        }
        out.extend_from_slice(&buf[..n as usize]);
    }
}

/// Resolve `host` through the DNS file server: write the name and
/// the record wanted to its file, read the answer back, as
/// ndb/dns's file is used.  The file is /net/dns in the #88 design;
/// until Dot's server (#90/#95) posts it, this fails and the dial
/// below is tried with the name itself, as Plan 9's dial resolves
/// through the connection server when given a name.
fn resolve(host: &str) -> Option<String> {
    let name = cstr("/net/dns");
    let fd = open(CStr::from_bytes_with_nul(&name).expect("a name"), ORDWR);
    if fd < 0 {
        return None;
    }
    let query = format!("{host} ip\n");
    let answer = (write(fd, query.as_bytes()) >= 0).then(|| read_all(fd).ok()).flatten();
    close(fd);
    let answer = answer?;
    // The answer's first field that looks like an address.
    String::from_utf8_lossy(&answer)
        .split_whitespace()
        .find(|f| f.chars().all(|c| c.is_ascii_digit() || c == '.') && f.contains('.'))
        .map(String::from)
}

/// Dial tcp!host!port through /net: clone a conversation, write
/// connect to its ctl, open its data — Plan 9's dial, file by file.
/// Returns the data fd.  Until Dot's /net (#89/#94) lands, the
/// clone open fails and that error is the navigation's.
fn dial(host: &str, port: u16) -> Result<i32, String> {
    let addr = resolve(host).unwrap_or_else(|| host.into());
    let clone_name = cstr("/net/tcp/clone");
    let ctl = open(CStr::from_bytes_with_nul(&clone_name).expect("a name"), ORDWR);
    if ctl < 0 {
        return Err(format!("dial: {Errstr}"));
    }
    // Reading clone gives the conversation number, as Plan 9's does.
    let mut num = [0u8; 32];
    let n = read(ctl, &mut num);
    if n <= 0 {
        let e = format!("dial: {Errstr}");
        close(ctl);
        return Err(e);
    }
    let conv = String::from_utf8_lossy(&num[..n as usize]).trim().to_string();
    let connect = format!("connect {addr}!{port}");
    if write(ctl, connect.as_bytes()) < 0 {
        let e = format!("dial: {Errstr}");
        close(ctl);
        return Err(e);
    }
    let data_name = cstr(&format!("/net/tcp/{conv}/data"));
    let data = open(CStr::from_bytes_with_nul(&data_name).expect("a name"), ORDWR);
    close(ctl);
    if data < 0 {
        return Err(format!("dial: {Errstr}"));
    }
    Ok(data)
}

/// The guest transport: HTTP over a /net dial.
struct NetTransport;

impl Transport for NetTransport {
    fn fetch(&mut self, url: &str) -> Result<Response, String> {
        let parsed = parse_url(url)?;
        let data = dial(&parsed.host, parsed.port)?;
        let request = http_request(&parsed);
        let result = (|| {
            if write(data, request.as_bytes()) < 0 {
                return Err(format!("write: {Errstr}"));
            }
            parse_response(&read_all(data)?)
        })();
        close(data);
        result
    }
}

/// Read exactly `buf.len()` bytes from the connection, false at EOF.
fn read_exact(fd: i32, mut buf: &mut [u8]) -> bool {
    while !buf.is_empty() {
        let n = read(fd, buf);
        if n <= 0 {
            return false;
        }
        buf = &mut buf[n as usize..];
    }
    true
}

#[unsafe(no_mangle)]
extern "C" fn main(argc: usize, argv: *const *const u8) {
    // ladybird [service]: the service name in #s, ladybird by default.
    let service = if argc > 1 {
        // SAFETY: the kernel pushed argc pointers to NUL-terminated strings.
        unsafe { CStr::from_ptr(*argv.add(1) as *const _) }.to_string_lossy().into_owned()
    } else {
        "ladybird".into()
    };
    let name = cstr(&format!("#s/{service}"));
    let conn = create(CStr::from_bytes_with_nul(&name).expect("a name"), ORDWR, 0o666);
    if conn < 0 {
        sysfatal(format_args!("can't create #s/{service}: {Errstr}"));
    }
    let mut server = Server::new(Browser::new(Box::new(NetTransport)));
    let mut buf = alloc::vec![0u8; MAXRPC];
    loop {
        if !read_exact(conn, &mut buf[..7]) {
            break;
        }
        let size = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        if !(7..=MAXRPC).contains(&size) || !read_exact(conn, &mut buf[7..size]) {
            break;
        }
        let Ok((frame, _)) = p9::decode_tframe(&buf[..size]) else {
            break;
        };
        let reply = p9::Rframe { tag: frame.tag, msg: server.dispatch(frame.msg) };
        let Ok(n) = p9::encode_rframe(&reply, &mut buf) else {
            break;
        };
        let mut out = &buf[..n];
        while !out.is_empty() {
            let written = write(conn, out);
            if written <= 0 {
                close(conn);
                exits("");
            }
            out = &out[written as usize..];
        }
    }
    close(conn);
    exits("");
}
