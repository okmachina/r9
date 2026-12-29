//! Guest regression for representable monotonic timer deadlines.

use libc::{close, exits, read, rerrstr, sleep, write};

pub(crate) fn monotonic_ns() -> u128 {
    let fd = libc::open(c"#c/time", libc::OREAD);
    let mut buf = [0; 128];
    let n = read(fd, &mut buf);
    if fd < 0 || n <= 0 || close(fd) != 0 {
        exits("deadline test: clock");
    }
    let Ok(text) = core::str::from_utf8(&buf[..n as usize]) else {
        exits("deadline test: clock text");
    };
    let mut fields = text.split_ascii_whitespace().skip(2);
    let Some(ticks) = fields.next().and_then(|s| s.parse::<u64>().ok()) else {
        exits("deadline test: clock ticks");
    };
    let Some(freq) = fields.next().and_then(|s| s.parse::<u64>().ok()).filter(|&f| f != 0) else {
        exits("deadline test: clock frequency");
    };
    u128::from(ticks) * 1_000_000_000 / u128::from(freq)
}

pub(crate) fn smoke() {
    // The previous kernel saturated duration-to-counts then added now,
    // panicking instead of returning the error on these guest requests.
    for delay in [i64::MAX / 2, i64::MAX] {
        if sleep(delay) != -1 {
            exits("sleep deadline: unrepresentable delay accepted");
        }
        let mut err = [0; sys::ERRMAX];
        rerrstr(&mut err);
        if !err.starts_with(b"bad arg in system call\0") {
            exits("sleep deadline: wrong error");
        }
        // A rejected arm must not poison the process timer. The next
        // ordinary positive sleep still wakes, and does not wake early.
        let before = monotonic_ns();
        if sleep(20) != 0 || monotonic_ns().saturating_sub(before) < 20_000_000 {
            exits("sleep deadline: ordinary sleep after error");
        }
    }
    // Non-positive sleeps still yield rather than arm a timer.
    if sleep(0) != 0 || sleep(-1) != 0 {
        exits("sleep deadline: yield");
    }
    let marker = b"sleep deadline: ok\n";
    if write(1, marker) != marker.len() as isize {
        exits("sleep deadline: marker");
    }
}
