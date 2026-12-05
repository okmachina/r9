//! Plan 9's ls (sys/src/cmd/ls.c), cut down: list the names in the
//! directory named, one per line, a directory's with a slash, as Plan
//! 9's ls marks one.  A directory read is 9P stat records, parsed by
//! the library.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::CStr;
use core::fmt;
use libc::{Errstr, OREAD, close, entries, exits, fprint, open, read};

/// Print "ls: " and the message to fd 2, then exit with the message,
/// as Plan 9's sysfatal does with argv0 set.
fn sysfatal(args: fmt::Arguments) -> ! {
    let msg = format!("{args}");
    fprint(2, format_args!("ls: {msg}\n"));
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

#[unsafe(no_mangle)]
extern "C" fn main(argc: usize, argv: *const *const u8) {
    if argc != 2 {
        sysfatal(format_args!("usage: ls dir"));
    }
    // SAFETY: the kernel pushed argc pointers to NUL-terminated strings.
    let arg = unsafe { CStr::from_ptr(*argv.add(1) as *const _) };
    let name = arg.to_string_lossy();
    let f = open(arg, OREAD);
    if f < 0 {
        sysfatal(format_args!("can't open {name}: {Errstr}"));
    }
    let buf = read_all(f, &name);
    close(f);
    for entry in entries(&buf) {
        let name = String::from_utf8_lossy(entry.name);
        if entry.is_dir {
            fprint(1, format_args!("{name}/\n"));
        } else {
            fprint(1, format_args!("{name}\n"));
        }
    }
    exits("");
}
