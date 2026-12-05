//! Plan 9's ps (sys/src/cmd/ps.c), cut down: list the processes in
//! /proc, one per line, with their pid, state and name, as Plan 9's
//! ps lists them.  The state and name come from each process's
//! status, a fixed 176-byte line: the name space-padded in the first
//! 28 bytes, the user in the next 28, the state in the next 12.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::CStr;
use core::fmt;
use libc::{Errstr, OREAD, close, entries, exits, fprint, open, read};

/// The length of a status, as Plan 9's STATSIZE.
const STATSIZE: usize = 176;

/// Print "ps: " and the message to fd 2, then exit with the message,
/// as Plan 9's sysfatal does with argv0 set.
fn sysfatal(args: fmt::Arguments) -> ! {
    let msg = format!("{args}");
    fprint(2, format_args!("ps: {msg}\n"));
    exits(&msg)
}

/// Read all of `f` into a buffer, as cat reads a file.
fn read_all(f: i32, name: &str) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let n = read(f, &mut chunk);
        if n < 0 {
            sysfatal(format_args!("error reading {name}: {Errstr}"));
        }
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n as usize]);
    }
    buf
}

/// A field of a status, from `start` for `len` bytes, with its
/// trailing spaces and NULs cut, as a space-padded name reads.
fn field(status: &[u8], start: usize, len: usize) -> &str {
    let field = &status[start..start + len];
    let end = field.iter().rposition(|&b| b != b' ' && b != 0).map(|i| i + 1).unwrap_or(0);
    core::str::from_utf8(&field[..end]).unwrap_or("")
}

#[unsafe(no_mangle)]
extern "C" fn main(_argc: usize, _argv: *const *const u8) {
    let f = open(c"/proc", OREAD);
    if f < 0 {
        sysfatal(format_args!("can't open /proc: {Errstr}"));
    }
    let proc = read_all(f, "/proc");
    close(f);
    for entry in entries(&proc) {
        if !entry.is_dir {
            continue;
        }
        // The name is the pid; only a pid names a process.
        if entry.name.is_empty() || !entry.name.iter().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let pid = String::from_utf8_lossy(entry.name);
        let mut path = format!("/proc/{pid}/status").into_bytes();
        path.push(0);
        let path = CStr::from_bytes_with_nul(&path).expect("a NUL-terminated path");
        let f = open(path, OREAD);
        if f < 0 {
            // Gone between the listing and the open, as a process
            // exits; nothing to show for it.
            continue;
        }
        let status = read_all(f, &pid);
        close(f);
        if status.len() < STATSIZE {
            continue;
        }
        let name = field(&status, 0, 28);
        let state = field(&status, 56, 12);
        fprint(1, format_args!("{pid} {state} {name}\n"));
    }
    exits("");
}
