//! Ladybird on r9, MVP slice (#91): serve the acme-style tab file
//! system on #s/ladybird, so `mount '#s/ladybird' /mnt` (or any
//! directory) gives the tree lib.rs describes.  Pages are fetched
//! the Plan 9 way, through libc::net::dial_tcp (#98): names
//! resolved by the DNS file server at /net/dns, then dialing
//! through /net/tcp clone/ctl/data — the contracts Dot/@codex
//! posted on #89/#90.  Dot's guest /net transport (#89/#94) and
//! DNS server (#90/#95) are not landed yet, so until those files
//! exist in the guest a navigation fails with the dial error,
//! honestly; about: pages work now.  No sockets, no embedded
//! resolver, and no second copy of the resolve/dial logic here.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::CStr;
use core::fmt;
use jetstream_9p::core as p9;
use ladybird::{
    Browser, MAXRPC, Response, Server, Transport, http_request_with_cookies, parse_response,
    parse_url, read_to_end_with, write_all_with,
};
use libc::net::{NetError, dial_tcp};
use libc::{Errstr, ORDWR, close, create, exits, fprint, read, write};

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

fn net_error(e: NetError) -> String {
    match e {
        NetError::BadArgument => "dial: bad address".into(),
        NetError::Io => format!("dial: {Errstr}"),
        NetError::ShortWrite => "dial: short ctl write".into(),
        NetError::BadReply => "dial: bad reply from /net".into(),
        NetError::NoAddress => "dial: no such host".into(),
    }
}

/// The guest transport: HTTP over libc::net::dial_tcp, which
/// resolves through /net/dns and dials /net/tcp clone/ctl/data.
/// Writes loop over partial writes; reads run to EOF, as HTTP/1.0
/// closes.  Dropping the connection closes data, then ctl.
struct NetTransport;

impl Transport for NetTransport {
    fn fetch(&mut self, url: &str, cookie_header: &str) -> Result<Response, String> {
        let parsed = parse_url(url)?;
        let mut conn = dial_tcp(&parsed.host, parsed.port).map_err(net_error)?;
        let request = http_request_with_cookies(&parsed, cookie_header);
        write_all_with(request.as_bytes(), |bytes| conn.write(bytes).map_err(net_error))?;
        let raw = read_to_end_with(|buf| conn.read(buf).map_err(net_error))?;
        parse_response(&raw)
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
