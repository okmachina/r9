//! Plan 9's rm (sys/src/cmd/rm.c), cut down: remove the file named.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec::Vec;
use core::ffi::CStr;
use libc::{Errstr, exits, fprint, remove};
use rm::parse;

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
    let Some(name) = parse(&args) else {
        fprint(2, format_args!("usage: rm file\n"));
        exits("usage");
    };
    if remove(name) < 0 {
        fprint(2, format_args!("rm: {Errstr}\n"));
        exits("rm");
    }
    exits("");
}
