//! Plan 9's mount (sys/src/cmd/mount.c): mount a 9P connection on a name.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use core::ffi::CStr;
use libc::{Errstr, ORDWR, close, exits, fprint, open};
use mount::parse;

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
    let Some((flag, quiet, conn, target, spec)) = parse(&args) else {
        fprint(2, format_args!("usage: mount [-abcnqC] connection target [spec]\n"));
        exits("usage");
    };
    let fd = open(conn, ORDWR);
    if fd < 0 {
        if quiet {
            exits("");
        }
        fprint(
            2,
            format_args!(
                "mount: can't open {}: {Errstr}\n",
                String::from_utf8_lossy(conn.to_bytes())
            ),
        );
        exits("open");
    }
    if libc::mount(fd, -1, target, flag, spec) < 0 {
        fprint(2, format_args!("mount: {Errstr}\n"));
        close(fd);
        exits("mount");
    }
    exits("");
}
