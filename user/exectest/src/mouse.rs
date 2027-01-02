//! Exercise the mouse device, #m, from a real user process: the
//! write-only mousein and mousectl, the cursor file's round-trip and
//! reset, the mouse file's exclusive open, its 49-byte records through
//! mousein feeds, buttonmap and scrollswap at read time, the queue's
//! discard-on-full policy, the warp, and a read that blocks until a
//! child feeds it. Positions stay inside 320x240 so the checks hold
//! whether or not the framebuffer registered that screen (std-smoke)
//! or the device is tracking unbounded (the plain boot).

use libc::{close, exits, fork, open, pread, pwrite, read, sleep, wait, write, ORDWR, OREAD, OWRITE};

/// The default arrow cursor's 72 file bytes, as devmouse's ARROW:
/// offset -1, -1, then clr, then set.
const ARROW: [u8; 72] = [
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, //
    0xFF, 0xFF, 0x80, 0x01, 0x80, 0x02, 0x80, 0x0C, 0x80, 0x10, 0x80, 0x10, 0x80, 0x08, 0x80, 0x04,
    0x80, 0x02, 0x80, 0x01, 0x80, 0x02, 0x8C, 0x04, 0x92, 0x08, 0x91, 0x10, 0xA0, 0xA0, 0xC0, 0x40,
    0x00, 0x00, 0x7F, 0xFE, 0x7F, 0xFC, 0x7F, 0xF0, 0x7F, 0xE0, 0x7F, 0xE0, 0x7F, 0xF0, 0x7F, 0xF8,
    0x7F, 0xFC, 0x7F, 0xFE, 0x7F, 0xFC, 0x73, 0xF8, 0x61, 0xF0, 0x60, 0xE0, 0x40, 0x40, 0x00, 0x00,
];

/// A record's fields: its letter, then x, y, buttons and msec, parsed
/// out of their 11-wide fields at their fixed offsets.
fn fields(buf: &[u8]) -> (u8, i64, i64, i64, i64) {
    let field = |r: core::ops::Range<usize>| -> i64 {
        let mut v: i64 = 0;
        let mut neg = false;
        let mut any = false;
        for &b in &buf[r] {
            match b {
                b' ' if !any => {}
                b'-' if !any => neg = true,
                b'0'..=b'9' => {
                    any = true;
                    v = v * 10 + i64::from(b - b'0');
                }
                _ => break,
            }
        }
        if neg {
            -v
        } else {
            v
        }
    };
    (buf[0], field(1..12), field(13..24), field(25..36), field(37..48))
}

/// Read one record from `fd` and check it is exactly `want`.
fn expect(fd: i32, want: (u8, i64, i64, i64, i64), what: &str) {
    let mut buf = [0u8; 64];
    if read(fd, &mut buf) != 49 || buf[48] != b' ' || fields(&buf) != want {
        exits(what);
    }
}

/// Feed one mousein line, which must be taken whole.
fn feed(fd: i32, line: &[u8], what: &str) {
    if write(fd, line) != line.len() as isize {
        exits(what);
    }
}

pub fn smoke() {
    // mousein and mousectl are write-only.
    if open(c"#m/mousein", OREAD) >= 0 || open(c"#m/mousectl", OREAD) >= 0 {
        exits("mouse smoke: mousein or mousectl readable");
    }

    // The cursor: a full write sets it and reads back, a short write
    // resets it to the arrow. It is a record file, so pwrite/pread at
    // offset 0, as its Plan 9 users do: a plain read after a write
    // would start at the write's end.
    let cur = open(c"#m/cursor", ORDWR);
    if cur < 0 {
        exits("mouse smoke: open cursor");
    }
    let mut pattern = [0x55u8; 72];
    pattern[0..8].copy_from_slice(&[3, 0, 0, 0, 4, 0, 0, 0]);
    pattern[8..40].fill(0xAA);
    if pwrite(cur, &pattern, 0) != 72 {
        exits("mouse smoke: write cursor");
    }
    let mut buf = [0u8; 72];
    if pread(cur, &mut buf, 0) != 72 || buf != pattern {
        exits("mouse smoke: read cursor");
    }
    if pwrite(cur, &[1, 2, 3], 0) != 3 || pread(cur, &mut buf, 0) != 72 || buf != ARROW {
        exits("mouse smoke: short cursor write resets");
    }
    if close(cur) != 0 {
        exits("mouse smoke: close cursor");
    }

    let mousein = open(c"#m/mousein", OWRITE);
    let ctl = open(c"#m/mousectl", OWRITE);
    let mouse = open(c"#m/mouse", ORDWR);
    if mousein < 0 || ctl < 0 || mouse < 0 {
        exits("mouse smoke: open mouse files");
    }
    if open(c"#m/mouse", ORDWR) >= 0 {
        exits("mouse smoke: second mouse open");
    }
    if write(mousein, b"m 3 4") >= 0 {
        exits("mouse smoke: short mousein taken");
    }

    // Motion, then a click: one record, at the moved-to point.
    feed(mousein, b"m 10 4 0 100", "mouse smoke: feed motion");
    feed(mousein, b"m 0 0 1 110", "mouse smoke: feed click");
    expect(mouse, (b'm', 10, 4, 1, 110), "mouse smoke: first record");

    // buttonmap 321 makes physical button 1 report as button 3 (4);
    // a bare buttonmap restores the identity.
    feed(mousein, b"m 0 0 0 120", "mouse smoke: feed release");
    expect(mouse, (b'm', 10, 4, 0, 120), "mouse smoke: release record");
    feed(ctl, b"buttonmap 321", "mouse smoke: buttonmap 321");
    feed(mousein, b"m 0 0 1 130", "mouse smoke: feed mapped click");
    expect(mouse, (b'm', 10, 4, 4, 130), "mouse smoke: mapped record");
    feed(ctl, b"buttonmap", "mouse smoke: buttonmap reset");
    feed(mousein, b"m 0 0 0 140", "mouse smoke: feed release");
    expect(mouse, (b'm', 10, 4, 0, 140), "mouse smoke: unmapped release");
    feed(mousein, b"m 0 0 1 150", "mouse smoke: feed click");
    expect(mouse, (b'm', 10, 4, 1, 150), "mouse smoke: identity record");

    // scrollswap exchanges a lone scroll-up (8) for scroll-down (16).
    feed(mousein, b"m 0 0 0 160", "mouse smoke: feed release");
    expect(mouse, (b'm', 10, 4, 0, 160), "mouse smoke: release record");
    feed(mousein, b"m 0 0 8 170", "mouse smoke: feed scroll");
    expect(mouse, (b'm', 10, 4, 8, 170), "mouse smoke: scroll record");
    feed(ctl, b"scrollswap", "mouse smoke: scrollswap");
    feed(mousein, b"m 0 0 0 180", "mouse smoke: feed release");
    expect(mouse, (b'm', 10, 4, 0, 180), "mouse smoke: release record");
    feed(mousein, b"m 0 0 8 190", "mouse smoke: feed scroll");
    expect(mouse, (b'm', 10, 4, 16, 190), "mouse smoke: swapped scroll record");
    feed(ctl, b"scrollswap", "mouse smoke: scrollswap back");

    // Seventeen button changes with no reader: the queue fills at
    // sixteen and is discarded, so the read reports the current state
    // (the seventeenth), and queueing then resumes.
    for i in 0..17i64 {
        let line = [
            b'm',
            b' ',
            b'0',
            b' ',
            b'0',
            b' ',
            if i % 2 == 0 { b'1' } else { b'0' },
            b' ',
            b'2',
            b'0' + (i / 10) as u8,
            b'0' + (i % 10) as u8,
        ];
        feed(mousein, &line, "mouse smoke: feed queue fill");
    }
    expect(mouse, (b'm', 10, 4, 1, 216), "mouse smoke: full queue reads current");
    feed(mousein, b"m 0 0 0 220", "mouse smoke: feed after full");
    expect(mouse, (b'm', 10, 4, 0, 220), "mouse smoke: queueing resumed");

    // A write to mouse warps the pointer; the next button change
    // then reports the warped-to point, not the pre-warp one.
    if write(mouse, b"m 7 9") != 5 {
        exits("mouse smoke: warp write");
    }
    feed(mousein, b"m 0 0 1 230", "mouse smoke: feed at warp");
    expect(mouse, (b'm', 7, 9, 1, 230), "mouse smoke: warped record");
    feed(mousein, b"m 0 0 0 240", "mouse smoke: feed release");
    expect(mouse, (b'm', 7, 9, 0, 240), "mouse smoke: release record");

    // A read with nothing fed blocks until a child feeds it.
    let pid = fork();
    if pid < 0 {
        exits("mouse smoke: fork");
    }
    if pid == 0 {
        if sleep(50) != 0 || write(mousein, b"m 0 0 2 300") != 11 {
            exits("mouse smoke: child feed");
        }
        exits("");
    }
    expect(mouse, (b'm', 7, 9, 2, 300), "mouse smoke: blocking read record");
    if wait().is_none_or(|w| !w.msg().is_empty()) {
        exits("mouse smoke: wait");
    }

    if close(mouse) != 0 || close(mousein) != 0 || close(ctl) != 0 {
        exits("mouse smoke: close");
    }
    let marker = b"mouse smoke: ok\n";
    if write(1, marker) != marker.len() as isize {
        exits("mouse smoke: marker");
    }
}
