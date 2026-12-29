//! Exercise the pipe syscall from a real aarch64 user process.

use libc::{close, exits, fork, pipe, read, sleep, wait, waitread, write};

/// Check both directions and that closing a writer preserves its queued bytes.
pub fn smoke() {
    let mut fds = [-1i32; 2];
    let result: i64;
    // SAFETY: PIPE writes exactly two i32 file descriptors to this writable array.
    unsafe {
        core::arch::asm!(
            "svc #0",
            inlateout("x0") fds.as_mut_ptr().addr() as i64 => result,
            in("x8") sys::PIPE,
        );
    }
    let [a, b] = fds;
    if result != 0 || a < 0 || b < 0 || a == b {
        exits("pipe smoke: create");
    }

    let mut buf = [0u8; 16];
    if write(a, b"there") != 5 || read(b, &mut buf) != 5 || &buf[..5] != b"there" {
        exits("pipe smoke: first direction");
    }
    if write(b, b"back") != 4 || read(a, &mut buf) != 4 || &buf[..4] != b"back" {
        exits("pipe smoke: reverse direction");
    }
    if write(a, b"drain") != 5 || close(a) != 0 {
        exits("pipe smoke: queue before close");
    }
    if read(b, &mut buf) != 5 || &buf[..5] != b"drain" {
        exits("pipe smoke: buffered data lost on close");
    }
    if read(b, &mut buf) != 0 || close(b) != 0 {
        exits("pipe smoke: EOF and close");
    }
    readiness();
    let marker = b"pipe smoke: ok\n";
    if write(1, marker) != marker.len() as isize {
        exits("pipe smoke: write result");
    }
}

fn readiness() {
    let mut data = [-1; 2];
    let mut cancel = [-1; 2];
    if pipe(&mut data) != 0 || pipe(&mut cancel) != 0 {
        exits("waitread: pipe");
    }
    let [a, b] = data;
    let [c, d] = cancel;
    let mask = (1u64 << b) | (1u64 << d);
    let before = monotonic_ns();
    if waitread(mask, 0) != 0
        || waitread(mask, 20) != 0
        || monotonic_ns().saturating_sub(before) < 20_000_000
        || waitread(0, 0) != -1
        || waitread(1 << 63, 0) != -1
        || waitread(1 << 1, 0) != -1
        || waitread(mask, -2) != -1
    {
        exits("waitread: empty, timeout or invalid");
    }
    let unsupported = libc::open(c"#c/time", libc::OREAD);
    if unsupported < 0 {
        exits("waitread: open unsupported device");
    }
    let mut preflight = [0; 1];
    if write(a, b"1") != 1
        || write(c, b"2") != 1
        || waitread(mask | (1 << unsupported), 0) != -1
        || close(unsupported) != 0
        || waitread(mask, 0) != mask as i64
        || waitread(mask, 0) != mask as i64
        || read(b, &mut preflight) != 1
        || preflight != *b"1"
        || waitread(mask, 0) != 1 << d
        || read(d, &mut preflight) != 1
        || preflight != *b"2"
        || waitread(mask, 0) != 0
    {
        exits("waitread: multiple ready fds");
    }
    let pid = fork();
    if pid < 0 {
        exits("waitread: fork");
    }
    if pid == 0 {
        if close(b) != 0 || close(d) != 0 || sleep(40) != 0 || write(c, b"x") != 1 {
            exits("waitread: child cancel");
        }
        // Wait for an acknowledgment before producing data, so cancellation
        // and data notification are independently observable, not races.
        let mut ack = [0];
        if read(c, &mut ack) != 1 || ack != *b"a" || write(a, b"data") != 4 {
            exits("waitread: child data");
        }
        // Keep the writer alive until the owner observes the data. A
        // hangup wake cannot accidentally satisfy the data-wake test.
        if read(a, &mut ack) != 1 || ack != *b"d" {
            exits("waitread: child data acknowledgment");
        }
        exits("");
    }
    let mut buf = [0; 8];
    let before_cancel = monotonic_ns();
    if close(a) != 0
        || close(c) != 0
        || waitread(mask, 2000) != (1i64 << d)
        || monotonic_ns().saturating_sub(before_cancel) >= 1_500_000_000
        || waitread(mask, 0) != (1i64 << d)
        || read(d, &mut buf) != 1
        || buf[0] != b'x'
        || write(d, b"a") != 1
    {
        exits("waitread: cancellation nonconsuming");
    }
    if waitread(1 << b, -1) != (1i64 << b)
        || waitread(1 << b, 0) != (1i64 << b)
        || read(b, &mut buf) != 4
        || &buf[..4] != b"data"
        || write(b, b"d") != 1
        || waitread(1 << b, 2000) != (1i64 << b)
        || read(b, &mut buf) != 0
    {
        exits("waitread: data or EOF readiness");
    }
    if wait().is_none_or(|w| !w.msg().is_empty()) || close(b) != 0 || close(d) != 0 {
        exits("waitread: wait or close");
    }
    let marker = b"pipe readiness: ok\n";
    if write(1, marker) != marker.len() as isize {
        exits("waitread: marker");
    }
}

fn monotonic_ns() -> u128 {
    let fd = libc::open(c"#c/time", libc::OREAD);
    let mut buf = [0; 128];
    let n = read(fd, &mut buf);
    if fd < 0 || n <= 0 || close(fd) != 0 {
        exits("waitread: clock");
    }
    let Ok(text) = core::str::from_utf8(&buf[..n as usize]) else {
        exits("waitread: clock text");
    };
    let mut fields = text.split_ascii_whitespace().skip(2);
    let Some(ticks) = fields.next().and_then(|s| s.parse::<u64>().ok()) else {
        exits("waitread: clock ticks");
    };
    let Some(freq) = fields.next().and_then(|s| s.parse::<u64>().ok()).filter(|&f| f != 0) else {
        exits("waitread: clock frequency");
    };
    u128::from(ticks) * 1_000_000_000 / u128::from(freq)
}
