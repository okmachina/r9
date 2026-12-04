//! Exercise the pipe syscall from a real aarch64 user process.

use libc::{close, exits, read, write};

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
    let marker = b"pipe smoke: ok\n";
    if write(1, marker) != marker.len() as isize {
        exits("pipe smoke: write result");
    }
}
