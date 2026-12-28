//! fixture dns|http: the in-guest fixture servers for the Ladybird
//! MVP smoke (#115).  `fixture dns` announces /net/udp port 53 and
//! answers fixture.r9.test with 127.0.0.1; `fixture http` announces
//! /net/tcp port 80 and serves the fixture page.  Run both in the
//! background, then ndbdns with 127.0.0.1 as its resolver and
//! mount -a '#s/dns' /net, and a ladybird tab can navigate to
//! http://fixture.r9.test/ entirely through /net files.

#![no_std]
#![no_main]

extern crate alloc;

use core::ffi::CStr;
use core::net::IpAddr;
use fixture::{FIXTURE_RESPONSE, dns_answer};
use libc::net::{announce_tcp, announce_udp, dial_udp};
use libc::{Errstr, exits, fprint};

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
        let mut rest = FIXTURE_RESPONSE;
        while !rest.is_empty() {
            match conn.write(rest) {
                Ok(0) | Err(_) => break,
                Ok(n) => rest = &rest[n..],
            }
        }
        // Dropping conn closes data (FIN) then ctl.
    }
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
        "external-udp" => external_udp(),
        _ => {
            fprint(2, format_args!("usage: fixture dns|http|external-udp\n"));
            exits("usage");
        }
    }
}
