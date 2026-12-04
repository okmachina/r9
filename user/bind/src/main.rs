//! Plan 9's bind (sys/src/cmd/bind.c): bind a name on another.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::vec::Vec;
use bind::parse;
use core::ffi::CStr;
use libc::{Errstr, bind, exits, fprint};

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
    let Some((flag, source, target)) = parse(&args) else {
        fprint(2, format_args!("usage: bind [-abcr] source target\n"));
        exits("usage");
    };
    if bind(source, target, flag) < 0 {
        fprint(2, format_args!("bind: {Errstr}\n"));
        exits("bind");
    }
    exits("");
}
