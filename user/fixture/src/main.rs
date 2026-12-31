//! fixture dns|http: the in-guest fixture servers for the Ladybird
//! MVP smoke (#115).  `fixture dns` announces /net/udp port 53 and
//! answers fixture.r9.test with 127.0.0.1; `fixture http` announces
//! /net/tcp port 80 and serves the fixture page at `/` and the
//! cookie, chunked and redirect regressions (#130) at their own
//! paths.  Run both in the background, then ndbdns with 127.0.0.1
//! as its resolver and mount -a '#s/dns' /net, and a ladybird tab
//! can navigate to http://fixture.r9.test/ entirely through /net
//! files.  `fixture fid-access` is the guest half of the fid
//! access regression, run with ladybird mounted at /proc,
//! `fixture net-regression` is the guest /net lifecycle
//! regression (#133), run in the smoke before the servers start,
//! and `fixture exec-cleanup` is the mounted-exec failure
//! regression (#114): a 9P server whose executable's segment
//! read fails past exec's point of no return, asserting the
//! child exits and the opened fid is clunked.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::ffi::CStr;
use core::net::IpAddr;
use fixture::{
    ExecFailServer, dns_answer, http_response, reply, tattach, tclunk, topen, tread, twalk, twrite,
};
use libc::net::{announce_tcp, announce_udp, dial_tcp, dial_udp};
use libc::{
    ERRMAX, Errstr, MREPL, ORDWR, OREAD, OWRITE, RFNAMEG, close, create, exits, fork, fprint,
    mount, open, pipe, pread, pwrite, read, remove, rerrstr, rfork, sleep, unmount, wait, waitread,
    write,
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
    let data_mask = 1u64 << conn.data_fd();
    // No request has been sent, so the external socket cannot have a
    // reply. Include a local cancel pipe while the real NIC is polled:
    // the child writes only after the parent is waiting.
    let mut cancel = [-1; 2];
    if pipe(&mut cancel) != 0 {
        fatal("external udp cancel pipe");
    }
    let [cancel_read, cancel_write] = cancel;
    let child = fork();
    if child < 0 {
        fatal("external udp cancel fork");
    }
    if child == 0 {
        if close(cancel_read) != 0 || sleep(40) != 0 || write(cancel_write, b"x") != 1 {
            exits("external udp child cancel");
        }
        exits("");
    }
    let cancel_mask = 1u64 << cancel_read;
    let mut buf = [0u8; 16];
    if close(cancel_write) != 0
        || waitread(data_mask | cancel_mask, -1) != cancel_mask as i64
        || waitread(data_mask | cancel_mask, 0) != cancel_mask as i64
        || read(cancel_read, &mut buf) != 1
        || buf[0] != b'x'
        || wait().is_none_or(|w| !w.msg().is_empty())
        || close(cancel_read) != 0
        || waitread(data_mask, 0) != 0
    {
        fatal("external udp cancellation readiness");
    }
    for seq in 0..10u8 {
        conn.send(&[b'n', b'9', seq]).unwrap_or_else(|_| fatal("external udp send"));
        // The host deliberately delays the first reply beyond this
        // short deadline. The next wait must pump the native NIC until
        // arrival; a prequeued-packet-only test cannot satisfy this.
        if seq == 0 && waitread(data_mask, 20) != 0 {
            fatal("external udp before delayed reply");
        }
        if waitread(data_mask, 2000) != data_mask as i64
            || waitread(data_mask, 0) != data_mask as i64
        {
            fatal("external udp nonconsuming readiness");
        }
        let n = conn.recv(&mut buf).unwrap_or_else(|_| fatal("external udp receive"));
        if buf[..n] != [b'o', b'k', seq] {
            fatal("external udp unexpected reply");
        }
    }
    drop(conn);
    fprint(1, format_args!("native /net/udp readiness delayed: ok\n"));
    fprint(1, format_args!("native /net/udp peer smoke: ok\n"));
    exits("");
}

/// Real external TCP: write a multi-segment byte stream, read an exact
/// transformed response until the peer's FIN, and close both native fds.
fn external_tcp() -> ! {
    let mut conn = dial_tcp("10.0.2.2", 18080).unwrap_or_else(|_| fatal("external tcp dial"));
    let data_mask = 1u64 << conn.data_fd();
    // The host sends a delayed greeting before receiving application
    // writes, so a TCP ACK/data packet processed by write() cannot
    // accidentally prequeue the data that this wait is meant to prove.
    if waitread(data_mask, 20) != 0
        || waitread(data_mask, 2000) != data_mask as i64
        || waitread(data_mask, 0) != data_mask as i64
    {
        fatal("external tcp delayed greeting readiness");
    }
    let mut greeting = [0; 1];
    if conn.read(&mut greeting).unwrap_or_else(|_| fatal("external tcp greeting")) != 1
        || greeting != *b"!"
    {
        fatal("external tcp invalid greeting");
    }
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
        if waitread(data_mask, 2000) != data_mask as i64
            || waitread(data_mask, 0) != data_mask as i64
        {
            fatal("external tcp nonconsuming readiness");
        }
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
    fprint(1, format_args!("native /net/tcp readiness delayed: ok\n"));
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
    let server_mask = 1u64 << server.data_fd();
    let client_mask = 1u64 << client.data_fd();
    if waitread(server_mask | client_mask, 0) != 0 {
        fatal("net readiness udp empty");
    }
    let child = fork();
    if child < 0 {
        fatal("net readiness udp fork");
    }
    if child == 0 {
        if sleep(40) != 0 || client.send(&payload).is_err() {
            exits("net readiness delayed udp send");
        }
        // Keep the writer alive until the receiver explicitly observes
        // the datagram. Process teardown cannot masquerade as a wake.
        let mut ack = [0; 3];
        if client.recv(&mut ack) != Ok(3) || ack != *b"ack" {
            exits("net readiness udp acknowledgment");
        }
        exits("");
    }
    // Loopback has no polled medium. Only state publication can wake
    // this indefinite wait, not a periodic readiness timer.
    if waitread(server_mask | client_mask, -1) != server_mask as i64
        || waitread(server_mask, 0) != server_mask as i64
    {
        fatal("net readiness udp wake");
    }
    let mut buf = [0u8; 1024];
    let (n, ip, port) =
        server.recv_from(&mut buf).unwrap_or_else(|_| fatal("net regression udp recv"));
    if n != payload.len() || buf[..n] != payload || waitread(server_mask, 0) != 0 {
        fatal("net regression udp datagram split or truncated");
    }
    server.send_to(ip, port, b"ack").unwrap_or_else(|_| fatal("net readiness udp ack"));
    if wait().is_none_or(|w| !w.msg().is_empty()) {
        fatal("net readiness udp child");
    }
    let mut reply = [0u8; 700];
    for (i, byte) in reply.iter_mut().enumerate() {
        *byte = ((i * 7) % 251) as u8;
    }
    server.send_to(ip, port, &reply).unwrap_or_else(|_| fatal("net regression udp reply 700"));
    if waitread(server_mask | client_mask, 0) != client_mask as i64 {
        fatal("net readiness udp reply");
    }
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
    let listen_mask = 1u64 << listen;
    if waitread(listen_mask, 0) != 0 {
        fatal("net readiness listener empty");
    }
    let mut conn =
        dial_tcp("127.0.0.2", 41102).unwrap_or_else(|_| fatal("net regression tcp dial alias"));
    if waitread(listen_mask, 0) != listen_mask as i64
        || waitread(listen_mask, 0) != listen_mask as i64
    {
        fatal("net readiness pending accept");
    }
    let n = pread(listen, &mut id_buf, 0);
    if waitread(listen_mask, 0) != 0 {
        fatal("net readiness listener after accept");
    }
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
    let accepted_mask = 1u64 << accepted;
    let client_mask = 1u64 << conn.data_fd();
    if waitread(accepted_mask | client_mask, 0) != 0 {
        fatal("net readiness tcp empty");
    }
    conn.write(b"ping").unwrap_or_else(|_| fatal("net regression tcp write"));
    if waitread(accepted_mask, 0) != accepted_mask as i64 {
        fatal("net readiness tcp stream");
    }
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
    if waitread(client_mask, 0) != client_mask as i64 {
        fatal("net readiness tcp queued before reset");
    }
    let n = conn.read(&mut buf).unwrap_or_else(|_| fatal("net regression tcp drain"));
    if n != 7 || &buf[..7] != b"partial" {
        fatal("net regression tcp partial read");
    }
    if waitread(client_mask, 0) != client_mask as i64 || conn.read(&mut buf).is_ok() {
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
    if waitread(listen_mask, 0) != listen_mask as i64 {
        fatal("net readiness listener hangup");
    }
    close(listen);
    close(ctl);
    if dial_tcp("127.0.0.2", 41102).is_ok() {
        fatal("net regression connect after listener hangup");
    }
    let listener = announce_tcp(IpAddr::from([127, 0, 0, 2]), 41102)
        .unwrap_or_else(|_| fatal("net regression re-announce after hangup"));
    drop(listener);
    fprint(1, format_args!("native /net readiness: ok\n"));
    fprint(1, format_args!("native /net regression: ok\n"));
    exits("");
}

const VM_PAGE: usize = 4096;

fn vm_expect(ok: bool, what: &str) {
    if !ok {
        fatal(what);
    }
}

fn vm_reserve(len: usize) -> usize {
    let p = libc::vmreserve(len);
    vm_expect(p > 0, "vmreserve");
    p as usize
}

unsafe fn vm_read(addr: usize) -> u8 {
    // SAFETY: the caller supplies a mapped user byte.
    unsafe { core::ptr::with_exposed_provenance::<u8>(addr).read_volatile() }
}

unsafe fn vm_write(addr: usize, value: u8) {
    // SAFETY: the caller supplies a committed data byte.
    unsafe { core::ptr::with_exposed_provenance_mut::<u8>(addr).write_volatile(value) }
}

fn vm_fault(addr: usize) {
    let pid = fork();
    vm_expect(pid >= 0, "vm fault fork");
    if pid == 0 {
        // The child must die of a genuine protection fault, not return a
        // plausible zero value for an uncommitted region.
        // A raw load instruction is used for an intentional fault rather
        // than a Rust reference or a volatile read of invalid Rust memory.
        #[cfg(target_arch = "aarch64")]
        unsafe {
            core::arch::asm!("ldrb w8, [{addr}]", addr = in(reg) addr, out("w8") _, options(nostack, readonly, preserves_flags));
        }
        #[cfg(target_arch = "x86_64")]
        unsafe {
            core::arch::asm!("mov al, byte ptr [{addr}]", addr = in(reg) addr, out("al") _, options(nostack, readonly, preserves_flags));
        }
        exits("reserved memory was readable");
    }
    let w = wait().unwrap_or_else(|| fatal("vm fault wait"));
    let expected = alloc::format!("fixture {pid}: sys: trap: fault read va={addr:#x}");
    vm_expect(
        w.pid == pid && w.msg() == expected.as_bytes(),
        "expected actual reserved-page fault",
    );
}

fn vm_exec_reset(expected: &str) -> ! {
    let expected = usize::from_str_radix(expected, 16).unwrap_or_else(|_| fatal("vm exec address"));
    let p = vm_reserve(4 * VM_PAGE);
    vm_expect(p == expected, "exec retained old VM reservations");
    vm_expect(unsafe { libc::vmrelease(p, 4 * VM_PAGE) } == 0, "vm exec release");
    exits("");
}

fn vm_regression() -> ! {
    use libc::{vmcommit, vmdecommit, vmrelease, vmreserve};
    let page = VM_PAGE;
    vm_expect(vmreserve(0) == -1 && vmreserve(page - 1) == -1, "invalid vmreserve lengths");
    let base = vm_reserve(4 * page);
    let another = vm_reserve(page);
    vm_expect(another + page <= base, "reserved VM ranges overlap");
    vm_fault(base);
    vm_expect(vmcommit(base + 1, page) == -1 && vmcommit(base, 5 * page) == -1, "invalid vmcommit");
    vm_expect(vmcommit(base, 2 * page) == 0 && vmcommit(base, 2 * page) == -1, "VM double commit");
    vm_expect(
        unsafe { vm_read(base) == 0 && vm_read(base + page) == 0 },
        "new VM bytes aren't zero",
    );
    unsafe {
        vm_write(base, 0x42);
        vm_write(base + page, 0x96);
    }
    vm_expect(vmcommit(base + page, 2 * page) == -1, "VM overlap commit accepted");
    vm_fault(base + 2 * page);
    vm_expect(unsafe { vm_read(base + page) == 0x96 }, "failed commit modified mapping");
    vm_expect(vmcommit(base + 2 * page, 2 * page) == 0, "VM adjacent commit");
    vm_expect(unsafe { vmdecommit(base + page, 2 * page) } == 0, "VM middle decommit");
    vm_fault(base + page);
    vm_expect(
        unsafe { vm_read(base) == 0x42 && vm_read(base + 3 * page) == 0 },
        "decommit damaged neighbors",
    );
    vm_expect(vmcommit(base + page, 2 * page) == 0, "VM recommit");
    vm_expect(
        unsafe { vm_read(base + page) == 0 && vm_read(base + 2 * page) == 0 },
        "recommitted memory wasn't zero",
    );
    vm_expect(unsafe { vmrelease(base, page) } == -1, "partial reservation release accepted");
    let huge_len = 1usize << 40;
    let huge = vm_reserve(huge_len);
    vm_expect(huge + huge_len <= another, "large reservation overlap");
    vm_expect(libc::brk_(huge + page) == -1, "brk invaded an uncommitted reservation");
    vm_expect(vmcommit(huge, huge_len) == -1, "oversized physical commit succeeded");
    vm_expect(vmcommit(huge, page) == 0, "failed commit did not roll back");
    vm_expect(unsafe { vmrelease(huge, huge_len) } == 0, "release sparse reservation");
    vm_expect(
        libc::exec(c"/bin/no-such-vm-fixture", &[c"missing"]) == -1,
        "failed exec returned success",
    );
    vm_expect(unsafe { vm_read(base) == 0x42 }, "failed exec damaged VM");
    let pid = fork();
    vm_expect(pid >= 0, "VM private fork");
    if pid == 0 {
        vm_expect(unsafe { vm_read(base) == 0x42 }, "VM fork didn't inherit mapping");
        unsafe {
            vm_write(base, 0x51);
        }
        vm_expect(unsafe { vmdecommit(base + page, page) } == 0, "child VM metadata absent");
        vm_expect(unsafe { vmrelease(base, 4 * page) } == 0, "child release");
        exits("");
    }
    let w = wait().unwrap_or_else(|| fatal("VM child wait"));
    vm_expect(w.pid == pid && w.msg().is_empty(), "VM child failed");
    vm_expect(
        unsafe { vm_read(base) == 0x42 && vm_read(base + page) == 0 },
        "private fork aliases VM",
    );
    let pid = fork();
    vm_expect(pid >= 0, "VM exec fork");
    if pid == 0 {
        let address = alloc::ffi::CString::new(alloc::format!("{base:x}")).unwrap();
        let _ = libc::exec(c"/bin/fixture", &[c"fixture", c"vm-exec-reset", address.as_c_str()]);
        fatal("VM exec returned");
    }
    let w = wait().unwrap_or_else(|| fatal("VM exec wait"));
    vm_expect(w.pid == pid && w.msg().is_empty(), "VM exec reset failed");
    vm_expect(unsafe { vmrelease(base, 4 * page) } == 0, "VM release");
    vm_fault(base);
    vm_expect(unsafe { vmrelease(another, page) } == 0, "VM release second region");
    let reused = vm_reserve(4 * page);
    vm_expect(reused == base, "released reservation not reused");
    vm_expect(unsafe { vmrelease(reused, 4 * page) } == 0, "reused VM release");
    let mut reserved = [0usize; 64];
    for p in &mut reserved {
        *p = vm_reserve(page);
    }
    vm_expect(vmreserve(page) == -1, "VM reservation metadata limit");
    for p in reserved {
        vm_expect(unsafe { vmrelease(p, page) } == 0, "release bounded reservations");
    }
    let last = vm_reserve(page);
    vm_expect(last == base + 3 * page, "VM metadata slot not reusable");
    vm_expect(unsafe { vmrelease(last, page) } == 0, "last reservation release");
    fprint(1, format_args!("native VM region regression: ok\n"));
    exits("");
}

/// The server half of the exec-cleanup regression: serve the
/// exec-fail tree on `conn` over JetStream's 9P core, as every
/// r9 9P service does, until the mount and the posted service
/// are gone and the connection closes.  Observations are
/// recorded in the tree's own `event` and `status` files before
/// the reply that completes them, so the Tclunk is in `event`
/// before the exec'ing child can exit, and the parent reading
/// `event` after wait() is not racing the server.  There is no
/// second channel between the processes: 9P files are the
/// interface, for the evidence as for the exec.
fn serve_execfail(conn: i32) -> ! {
    let mut server = ExecFailServer::new();
    let mut buf = alloc::vec![0u8; 8192 + 24];
    loop {
        // Read one frame whole: the 7-byte head, then the rest.
        let mut head = [0u8; 7];
        let mut have = 0;
        while have < head.len() {
            let n = read(conn, &mut head[have..]);
            if n == 0 && have == 0 {
                // The mount is gone, the service removed, and
                // the connection closed: exit.
                exits("");
            }
            if n <= 0 {
                exits("execfail server read");
            }
            have += n as usize;
        }
        let size = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
        if !(7..=buf.len()).contains(&size) {
            exits("execfail server frame size");
        }
        buf[..7].copy_from_slice(&head);
        read_exact(conn, &mut buf[7..size], "execfail server read");
        let Ok((frame, _)) = jetstream_9p::core::decode_tframe(&buf[..size]) else {
            exits("execfail server frame decode");
        };
        let reply = jetstream_9p::core::Rframe { tag: frame.tag, msg: server.dispatch(frame.msg) };
        let Ok(n) = jetstream_9p::core::encode_rframe(&reply, &mut buf) else {
            exits("execfail server reply encode");
        };
        write_all(conn, &buf[..n], "execfail server write");
    }
}

/// Read a whole observation file from the mounted tree, closing
/// its fid before returning, as the harness reads its evidence.
fn read_observation(path: &CStr) -> String {
    let fd = open(path, OREAD);
    if fd < 0 {
        fatal("exec cleanup open observation");
    }
    let mut text = Vec::new();
    let mut chunk = [0u8; 512];
    loop {
        let n = read(fd, &mut chunk);
        if n < 0 {
            fatal("exec cleanup read observation");
        }
        if n == 0 {
            break;
        }
        text.extend_from_slice(&chunk[..n as usize]);
    }
    close(fd);
    String::from_utf8_lossy(&text).into_owned()
}

/// Assert the tree's `event` and `status` files hold exactly
/// the observations `attempts` exec attempts should have made:
/// a refused segment read and an opened-fid clunk per segment
/// attempt, in order, with the status counts and the exact
/// clunked opened fids agreeing.  Returns the clunked fids.
fn assert_observations(segment_attempts: usize, invalid_argv: bool) -> Vec<String> {
    let event = read_observation(c"/env/event");
    let status = read_observation(c"/env/status");
    let mut fids = Vec::new();
    let mut lines = event.lines();
    for _ in 0..segment_attempts {
        let segment = lines.next().unwrap_or_default();
        let Some(fid) = segment
            .strip_prefix("segment-read fid=")
            .and_then(|rest| rest.strip_suffix(" offset=4096"))
        else {
            fprint(2, format_args!("fixture: exec cleanup event {event:?}\n"));
            exits("exec cleanup event");
        };
        if lines.next() != Some(alloc::format!("opened-clunk fid={fid}").as_str()) {
            fprint(2, format_args!("fixture: exec cleanup event {event:?}\n"));
            exits("exec cleanup event");
        }
        fids.push(fid.to_string());
    }
    if invalid_argv {
        let clunk = lines.next().unwrap_or_default();
        let Some(fid) = clunk.strip_prefix("opened-clunk fid=") else {
            fprint(2, format_args!("fixture: exec cleanup event {event:?}\n"));
            exits("exec cleanup event");
        };
        fids.push(fid.to_string());
    }
    if lines.next().is_some() {
        fprint(2, format_args!("fixture: exec cleanup event {event:?}\n"));
        exits("exec cleanup event");
    }
    let opens = segment_attempts + usize::from(invalid_argv);
    let want = alloc::format!(
        "opens={opens} segment-failures={segment_attempts} opened-clunks={opens} \
         clunked-opened-fids={}\n",
        fids.join(",")
    );
    if status != want {
        fprint(2, format_args!("fixture: exec cleanup status {status:?}, want {want:?}\n"));
        exits("exec cleanup status");
    }
    fids
}

/// Whether the process `pid` has exited, from its /proc status
/// state — lifecycle observation through files, as ps does.
fn process_dead(pid: i32) -> bool {
    let path = alloc::format!("/proc/{pid}/status\0");
    // SAFETY: path is NUL-terminated and outlives the open.
    let fd = open(unsafe { CStr::from_ptr(path.as_ptr().cast()) }, OREAD);
    if fd < 0 {
        return true;
    }
    let mut status = [0u8; 256];
    let n = read(fd, &mut status);
    close(fd);
    // The state field, space-padded at offset 56, as ps reads
    // it; an exited process's state is "Dead".
    n > 68 && String::from_utf8_lossy(&status[56..68]).trim() == "Dead"
}

/// exec(name, argv) with argv an unmapped address, by the raw
/// syscall as exectest makes it: libc's exec builds a valid argv
/// array, and this regression needs the kernel's copy_argv to
/// meet a bad one, after the header and program headers have
/// been read from the mount.  It returns only if exec fails
/// before that, which the caller reports.
fn exec_bad_argv(name: &CStr) -> i64 {
    #[cfg(target_arch = "aarch64")]
    {
        let r: u64;
        // SAFETY: the kernel reads the name and refuses the argv
        // address without dereferencing it, and changes only x0.
        unsafe {
            core::arch::asm!(
                "svc #0",
                inlateout("x0") name.as_ptr().addr() as u64 => r,
                in("x1") 1u64,
                in("x8") sys::EXEC,
                options(nostack),
            )
        };
        r as i64
    }
    #[cfg(target_arch = "x86_64")]
    {
        let r: u64;
        // SAFETY: as the aarch64 arm; SYSCALL clobbers rcx/r11.
        unsafe {
            core::arch::asm!(
                "syscall",
                inlateout("rax") sys::EXEC => r,
                in("rdi") name.as_ptr().addr() as u64,
                in("rsi") 1u64,
                lateout("rcx") _,
                lateout("r11") _,
                options(nostack),
            )
        };
        r as i64
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        let _ = name;
        -1
    }
}

/// Guest regression for mounted-exec failure cleanup (#114).
/// A native guest 9P server (lib.rs's ExecFailServer, on
/// JetStream's 9P core) posts #s/execfail and is mounted over
/// /env in this process's own name space (RFNAMEG, so the
/// shell's is untouched).  Its `badexec` file is a valid ELF
/// header and program-header extent whose segment read the
/// server refuses, so a child exec'ing it fails after exec's
/// point of no return, in pexit, which never unwinds the
/// syscall stack: the opened fid must still be clunked, by
/// close_on_exit dropping the text channel.  Twice, so a fid
/// leaked by the first failure cannot hide behind the second,
/// then once with an invalid argv, which drops the opened
/// channel before bad_address.  Each attempt asserts the
/// child's exit message, then reads the evidence from the
/// tree's `event` and `status` files — the server's Tclunk of
/// the very fid it opened, the counts, and the exact clunked
/// fids.  Final counts are read while mounted; then the
/// observation fids are closed, the tree unmounted and the
/// posted service removed, and the server must see EOF and
/// exit: a leaked mount-side fid would hold the connection
/// open and fail that bounded completion check.
fn exec_cleanup() -> ! {
    if rfork(RFNAMEG) != 0 {
        fatal("exec cleanup rfork RFNAMEG");
    }
    // A service left by an earlier failed run in this boot
    // would make the create fail; the name is this regression's.
    remove(c"#s/execfail");
    let srv = create(c"#s/execfail", ORDWR, 0o666);
    if srv < 0 {
        fatal("exec cleanup create #s/execfail");
    }
    let server = fork();
    if server < 0 {
        fatal("exec cleanup server fork");
    }
    if server == 0 {
        serve_execfail(srv);
    }
    close(srv);
    let conn = open(c"#s/execfail", ORDWR);
    if conn < 0 {
        fatal("exec cleanup open #s/execfail");
    }
    if mount(conn, -1, c"/env", MREPL, None) < 0 {
        fatal("exec cleanup mount");
    }
    close(conn);

    // Two segment-read failures past the point of no return.
    for attempt in 1..=2 {
        let child = fork();
        if child < 0 {
            fatal("exec cleanup fork");
        }
        if child == 0 {
            libc::exec(c"/env/badexec", &[c"badexec"]);
            exits("exec cleanup exec returned");
        }
        let w = wait().unwrap_or_else(|| fatal("exec cleanup wait"));
        let want = alloc::format!("fixture {child}: permission denied");
        if w.pid != child || w.msg() != want.as_bytes() {
            fprint(
                2,
                format_args!(
                    "fixture: exec cleanup child exit {:?}, want {want:?}\n",
                    String::from_utf8_lossy(w.msg())
                ),
            );
            exits("exec cleanup child exit");
        }
        assert_observations(attempt, false);
        fprint(
            1,
            format_args!(
                "exec cleanup segment failure {attempt}: child exited, opened fid clunked\n"
            ),
        );
    }

    // Invalid argv: the header reads succeed, copy_argv meets
    // the bad address, and the opened channel — not yet the
    // text channel — is dropped before bad_address, clunking
    // its fid in the child's context.
    let child = fork();
    if child < 0 {
        fatal("exec cleanup fork");
    }
    if child == 0 {
        exec_bad_argv(c"/env/badexec");
        exits("exec cleanup bad-argv exec returned");
    }
    let w = wait().unwrap_or_else(|| fatal("exec cleanup wait"));
    let want = alloc::format!("fixture {child}: sys: bad address in syscall");
    if w.pid != child || w.msg() != want.as_bytes() {
        fprint(
            2,
            format_args!(
                "fixture: exec cleanup child exit {:?}, want {want:?}\n",
                String::from_utf8_lossy(w.msg())
            ),
        );
        exits("exec cleanup child exit");
    }
    assert_observations(2, true);
    fprint(1, format_args!("exec cleanup invalid argv: child exited, opened fid clunked\n"));

    // Unmounting drops the attach fid and the mount's hold on
    // the connection.  The posted service itself also retains
    // the client end in devsrv's registry, independently of
    // the mount, so remove it too: only then can the server
    // see EOF and exit.  A leaked mount-side fid would still
    // hold the connection open, so the server would not exit
    // within the bound — reported as the failure it is, with
    // no smoke timeout change.
    if unmount(None, c"/env") != 0 {
        fatal("exec cleanup unmount");
    }
    if remove(c"#s/execfail") != 0 {
        fatal("exec cleanup remove #s/execfail");
    }
    let mut waited = 0;
    while !process_dead(server) {
        if waited >= 5000 {
            fatal("exec cleanup server did not exit (mount-side fid leaked?)");
        }
        sleep(50);
        waited += 50;
    }
    let w = wait().unwrap_or_else(|| fatal("exec cleanup server wait"));
    if w.pid != server || !w.msg().is_empty() {
        fatal("exec cleanup server exit");
    }
    fprint(
        1,
        format_args!("exec cleanup: ok (3 opens, 2 segment failures, 3 opened-fid clunks)\n"),
    );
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
        "net-regression" => net_regression(),
        "vm-regression" => vm_regression(),
        "exec-cleanup" => exec_cleanup(),
        "vm-exec-reset" if argc == 3 => {
            let expected = unsafe { CStr::from_ptr((*argv.add(2)).cast()) }.to_str().unwrap_or("");
            vm_exec_reset(expected)
        }
        _ => {
            fprint(
                2,
                format_args!(
                    "usage: fixture dns|http|fid-access|external-udp|external-tcp|net-regression|vm-regression|exec-cleanup\n"
                ),
            );
            exits("usage");
        }
    }
}
