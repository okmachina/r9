//! Plan 9's exportfs (sys/src/cmd/exportfs): serve a file tree on a
//! service.  `exportfs service root` creates #s/service and serves
//! the tree `root` names on it, until the connection closes.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::CStr;
use core::fmt;
use libc::{Errstr, ORDWR, OREAD, close, create, exits, fprint, open, serve};

/// Print "exportfs: " and the message to fd 2, then exit with the
/// message, as Plan 9's sysfatal does with argv0 set.
fn sysfatal(args: fmt::Arguments) -> ! {
    let msg = format!("{args}");
    fprint(2, format_args!("exportfs: {msg}\n"));
    exits(&msg)
}

#[unsafe(no_mangle)]
extern "C" fn main(argc: usize, argv: *const *const u8) {
    if argc != 3 {
        fprint(2, format_args!("usage: exportfs service root\n"));
        exits("usage");
    }
    // SAFETY: the kernel pushed argc pointers to NUL-terminated strings.
    let service = unsafe { CStr::from_ptr(*argv.add(1) as *const _) };
    let root = unsafe { CStr::from_ptr(*argv.add(2) as *const _) };
    // The service's name in #s, as exportfs's srv file is.
    let mut name = Vec::with_capacity(service.to_bytes().len() + 4);
    name.extend_from_slice(b"#s/");
    name.extend_from_slice(service.to_bytes());
    name.push(0);
    let name = CStr::from_bytes_with_nul(&name).expect("a NUL-terminated name");
    let conn = create(name, ORDWR, 0o666);
    if conn < 0 {
        sysfatal(format_args!(
            "can't create {}: {Errstr}",
            String::from_utf8_lossy(name.to_bytes())
        ));
    }
    let rootfd = open(root, OREAD);
    if rootfd < 0 {
        close(conn);
        sysfatal(format_args!(
            "can't open {}: {Errstr}",
            String::from_utf8_lossy(root.to_bytes())
        ));
    }
    if serve(conn, rootfd) < 0 {
        sysfatal(format_args!("{Errstr}"));
    }
    close(conn);
    close(rootfd);
    exits("");
}
