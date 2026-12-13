//! Plan 9's chmod (sys/src/cmd/chmod.c), cut down: give each file
//! named the octal mode, with a wstat that changes nothing else.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec::Vec;
use chmod::parse;
use core::ffi::CStr;
use libc::{Errstr, exits, fprint, nulldir, wstat};

#[unsafe(no_mangle)]
extern "C" fn main(argc: usize, argv: *const *const u8) {
    let mut args = Vec::new();
    if args.try_reserve_exact(argc).is_err() {
        exits("no memory");
    }
    for i in 0..argc {
        // SAFETY: the kernel pushed argc pointers to NUL-terminated strings.
        args.push(unsafe { CStr::from_ptr(*argv.add(i) as *const _) });
    }
    let Some((mode, names)) = parse(&args) else {
        fprint(2, format_args!("usage: chmod mode file...\n"));
        exits("usage");
    };
    let record = nulldir(mode);
    let mut failed = false;
    for name in names {
        if wstat(name, &record) < 0 {
            fprint(2, format_args!("chmod: {Errstr}\n"));
            failed = true;
        }
    }
    exits(if failed { "chmod" } else { "" });
}
