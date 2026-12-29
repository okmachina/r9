//! fixture dns|http: the in-guest fixture servers for the Ladybird
//! MVP smoke (#115).  `fixture dns` announces /net/udp port 53 and
//! answers fixture.r9.test with 127.0.0.1; `fixture http` announces
//! /net/tcp port 80 and serves the fixture page.  Run both in the
//! background, then ndbdns with 127.0.0.1 as its resolver and
//! mount -a '#s/dns' /net, and a ladybird tab can navigate to
//! http://fixture.r9.test/ entirely through /net files.
//! `fixture net-regression` is the guest /net lifecycle regression
//! (#133), run in the smoke before the servers start.

#![no_std]
#![no_main]

extern crate alloc;

use core::ffi::CStr;
use core::net::IpAddr;
use fixture::{FIXTURE_RESPONSE, dns_answer};
use libc::net::{announce_tcp, announce_udp, dial_tcp, dial_udp};
use libc::{Errstr, ORDWR, OREAD, close, exits, fprint, open, pread, pwrite};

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

/// Guest regression for the /net lifecycle on the mounted tree
/// (#133): a 127/8 alias round trip, datagrams larger than the
/// syscall layer's old 256-byte chunk in both connected and
/// headers mode, a hung-up udp conversation refusing reconnect
/// while its port is reused by another, a conversation
/// directory open/close, hangup freeing a listener's port, and
/// a reset after partial data
/// reading as an error, not EOF.  One process: loopback delivery
/// is synchronous, so each exchange completes in order.
/// Open /net/udp/clone, returning its ctl fd and conversation id.
fn udp_clone() -> (i32, u32) {
    let ctl = open(c"/net/udp/clone", ORDWR);
    if ctl < 0 {
        fatal("net regression udp clone");
    }
    let mut id_buf = [0u8; 32];
    let n = pread(ctl, &mut id_buf, 0);
    if n <= 0 {
        fatal("net regression udp clone id");
    }
    let id: u32 = core::str::from_utf8(&id_buf[..n as usize])
        .unwrap_or("")
        .trim()
        .parse()
        .unwrap_or_else(|_| fatal("net regression udp clone id parse"));
    (ctl, id)
}

/// Open a udp conversation's data file by id.
fn udp_data(id: u32) -> i32 {
    let path = alloc::format!("/net/udp/{id}/data\0");
    // SAFETY: path is NUL-terminated and outlives the open.
    let fd = open(unsafe { CStr::from_ptr(path.as_ptr().cast()) }, ORDWR);
    if fd < 0 {
        fatal("net regression udp data open");
    }
    fd
}

fn net_regression() -> ! {
    // UDP: headers-mode server on the alias, connected client.
    let mut server = announce_udp(IpAddr::from([127, 0, 0, 2]), 41101)
        .unwrap_or_else(|_| fatal("net regression announce udp alias"));
    let mut client = dial_udp(IpAddr::from([127, 0, 0, 2]), 41101)
        .unwrap_or_else(|_| fatal("net regression dial udp alias"));
    let mut payload = [0u8; 600];
    for (i, byte) in payload.iter_mut().enumerate() {
        *byte = (i % 251) as u8;
    }
    client.send(&payload).unwrap_or_else(|_| fatal("net regression udp send 600"));
    let mut buf = [0u8; 1024];
    let (n, ip, port) =
        server.recv_from(&mut buf).unwrap_or_else(|_| fatal("net regression udp recv"));
    if n != payload.len() || buf[..n] != payload {
        fatal("net regression udp datagram split or truncated");
    }
    let mut reply = [0u8; 700];
    for (i, byte) in reply.iter_mut().enumerate() {
        *byte = ((i * 7) % 251) as u8;
    }
    server.send_to(ip, port, &reply).unwrap_or_else(|_| fatal("net regression udp reply 700"));
    let n = client.recv(&mut buf).unwrap_or_else(|_| fatal("net regression udp client recv"));
    if n != reply.len() || buf[..n] != reply {
        fatal("net regression udp headers reply split or truncated");
    }
    drop(client);
    drop(server);

    // UDP hangup is terminal and its port is reusable: A
    // announces 41103 and hangs up with its ctl still open, B
    // announces the same port, and A's reconnect to the exact
    // sender B expects must be refused rather than stealing
    // B's datagrams through demux's exact-remote match.  The
    // sender's datagram then reaches B.
    let (a_ctl, _a_id) = udp_clone();
    let announce = b"announce 0.0.0.0!41103";
    if pwrite(a_ctl, announce, 0) != announce.len() as isize {
        fatal("net regression udp A announce");
    }
    if pwrite(a_ctl, b"hangup", 0) != 6 {
        fatal("net regression udp A hangup");
    }
    let (b_ctl, b_id) = udp_clone();
    if pwrite(b_ctl, announce, 0) != announce.len() as isize {
        fatal("net regression udp B re-announce freed port");
    }
    let b_data = udp_data(b_id);
    let (sender_ctl, sender_id) = udp_clone();
    let sender_announce = b"announce 127.0.0.1!41104";
    if pwrite(sender_ctl, sender_announce, 0) != sender_announce.len() as isize {
        fatal("net regression udp sender announce");
    }
    let sender_connect = b"connect 127.0.0.1!41103";
    if pwrite(sender_ctl, sender_connect, 0) != sender_connect.len() as isize {
        fatal("net regression udp sender connect");
    }
    let sender = udp_data(sender_id);
    let a_connect = b"connect 127.0.0.1!41104";
    if pwrite(a_ctl, a_connect, 0) == a_connect.len() as isize {
        fatal("net regression udp reconnect after hangup not refused");
    }
    if pwrite(sender, b"for-b", -1) != 5 {
        fatal("net regression udp sender send");
    }
    let n = pread(b_data, &mut buf, -1);
    if n != 5 || &buf[..5] != b"for-b" {
        fatal("net regression udp datagram stolen from B");
    }
    close(sender);
    close(sender_ctl);
    close(b_data);
    close(b_ctl);
    close(a_ctl);

    // TCP on the alias, driven through the raw ctl files so the
    // hangup and the conversation directory are exercised too.
    let ctl = open(c"/net/tcp/clone", ORDWR);
    if ctl < 0 {
        fatal("net regression tcp clone");
    }
    let mut id_buf = [0u8; 32];
    let n = pread(ctl, &mut id_buf, 0);
    if n <= 0 {
        fatal("net regression tcp clone id");
    }
    let lid: u32 = core::str::from_utf8(&id_buf[..n as usize])
        .unwrap_or("")
        .trim()
        .parse()
        .unwrap_or_else(|_| fatal("net regression tcp clone id parse"));
    let announce = b"announce 127.0.0.2!41102";
    if pwrite(ctl, announce, 0) != announce.len() as isize {
        fatal("net regression tcp announce alias");
    }
    // Opening and closing the conversation directory must not
    // reap the listener.
    for _ in 0..3 {
        let dir_path = alloc::format!("/net/tcp/{lid}\0");
        // SAFETY: dir_path is NUL-terminated and outlives the open.
        let dir = open(unsafe { CStr::from_ptr(dir_path.as_ptr().cast()) }, OREAD);
        if dir < 0 {
            fatal("net regression tcp dir open");
        }
        if pread(dir, &mut buf, 0) <= 0 {
            fatal("net regression tcp dir read");
        }
        close(dir);
    }
    let listen_path = alloc::format!("/net/tcp/{lid}/listen\0");
    // SAFETY: listen_path is NUL-terminated and outlives the open.
    let listen = open(unsafe { CStr::from_ptr(listen_path.as_ptr().cast()) }, ORDWR);
    if listen < 0 {
        fatal("net regression tcp listen open");
    }
    let mut conn =
        dial_tcp("127.0.0.2", 41102).unwrap_or_else(|_| fatal("net regression tcp dial alias"));
    let n = pread(listen, &mut id_buf, 0);
    if n <= 0 {
        fatal("net regression tcp accept");
    }
    let aid: u32 = core::str::from_utf8(&id_buf[..n as usize])
        .unwrap_or("")
        .trim()
        .parse()
        .unwrap_or_else(|_| fatal("net regression tcp accept id parse"));
    let accepted_ctl_path = alloc::format!("/net/tcp/{aid}/ctl\0");
    // SAFETY: the path is NUL-terminated and outlives the open.
    let accepted_ctl = open(unsafe { CStr::from_ptr(accepted_ctl_path.as_ptr().cast()) }, ORDWR);
    let accepted_data_path = alloc::format!("/net/tcp/{aid}/data\0");
    // SAFETY: the path is NUL-terminated and outlives the open.
    let accepted = open(unsafe { CStr::from_ptr(accepted_data_path.as_ptr().cast()) }, ORDWR);
    if accepted_ctl < 0 || accepted < 0 {
        fatal("net regression tcp accepted open");
    }
    conn.write(b"ping").unwrap_or_else(|_| fatal("net regression tcp write"));
    let n = pread(accepted, &mut buf, -1);
    if n != 4 || &buf[..4] != b"ping" {
        fatal("net regression tcp server read");
    }
    // Partial response, then hangup: the client drains the bytes
    // and then reads an error, never a clean EOF.
    if pwrite(accepted, b"partial", -1) != 7 {
        fatal("net regression tcp partial write");
    }
    if pwrite(accepted_ctl, b"hangup", 0) != 6 {
        fatal("net regression tcp hangup");
    }
    let n = conn.read(&mut buf).unwrap_or_else(|_| fatal("net regression tcp drain"));
    if n != 7 || &buf[..7] != b"partial" {
        fatal("net regression tcp partial read");
    }
    if conn.read(&mut buf).is_ok() {
        fatal("net regression tcp reset read as EOF");
    }
    drop(conn);
    close(accepted);
    close(accepted_ctl);
    // Hang up the listener: connects are refused and the port can
    // be announced again.
    if pwrite(ctl, b"hangup", 0) != 6 {
        fatal("net regression listener hangup");
    }
    close(listen);
    close(ctl);
    if dial_tcp("127.0.0.2", 41102).is_ok() {
        fatal("net regression connect after listener hangup");
    }
    let listener = announce_tcp(IpAddr::from([127, 0, 0, 2]), 41102)
        .unwrap_or_else(|_| fatal("net regression re-announce after hangup"));
    drop(listener);
    fprint(1, format_args!("native /net regression: ok\n"));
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
        "external-tcp" => external_tcp(),
        "net-regression" => net_regression(),
        _ => {
            fprint(
                2,
                format_args!("usage: fixture dns|http|external-udp|external-tcp|net-regression\n"),
            );
            exits("usage");
        }
    }
}
