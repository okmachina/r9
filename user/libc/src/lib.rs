//! The user library, after Plan 9's libc: the program's entry, system calls,
//! a heap and formatted output, and the number parsing, math, line reading
//! and wait messages the commands use.  A program is a `no_main` binary that defines
//! `#[unsafe(no_mangle)] extern "C" fn main(argc: usize, argv: *const *const
//! u8)`, and calls exits.
//!
//! The parsing, math, line reading and wait messages are pure, so they're
//! tested on the host.  The rest is
//! only for r9, so on any other target it's absent: a crate that uses this
//! one can still build its library, and test it, on the host.

#![cfg_attr(not(test), no_std)]
// Weak C++ init/fini hooks in the one program startup (runtime.rs, #146).
#![cfg_attr(target_os = "none", feature(linkage))]

extern crate alloc;

#[cfg(any(test, target_os = "none", target_os = "r9"))]
mod clock;
mod dir;
#[cfg(any(test, target_os = "none", target_os = "r9"))]
mod heap;
mod lines;
mod math;
pub mod net;
mod parse;
#[cfg(any(target_os = "none", target_os = "r9"))]
mod runtime;
mod wait;

#[cfg(any(target_os = "none", target_os = "r9"))]
pub use clock::{ClockError, monotonic_clock};
pub use dir::{Entry, StatFields, entries, nulldir, nulldir_length, stat_fields, stat_length};
pub use lines::Lines;
pub use math::{
    acos, acosf, acosh, acoshf, asin, asinf, asinh, asinhf, atan, atan2, atan2f, atanf, atanh,
    atanhf, cbrt, cbrtf, ceil, ceilf, copysign, copysignf, cos, cosf, cosh, coshf, exp, exp2,
    exp2f, exp10, exp10f, expf, expm1, expm1f, fabs, fabsf, fdim, fdimf, floor, floorf, fma, fmaf,
    fmax, fmaxf, fmin, fminf, fmod, fmodf, frexp, frexpf, hypot, hypotf, ldexp, ldexpf, log, log1p,
    log1pf, log2, log2f, log10, log10f, logf, modf, modff, nextafter, nextafterf, pow, powf,
    remainder, remainderf, rint, rintf, round, roundf, scalbn, scalbnf, sin, sincos, sincosf, sinf,
    sinh, sinhf, sqrt, sqrtf, tan, tanf, tanh, tanhf, trunc, truncf,
};
pub use parse::{atof, strtol};
#[cfg(any(target_os = "none", target_os = "r9"))]
pub use runtime::{
    DMDIR, ERRMAX, Errstr, MAFTER, MBEFORE, MCACHE, MCREATE, MORDER, MREPL, OAPPEND, OCEXEC, OEXEC,
    ONONBLOCK, OPATH, ORCLOSE, ORDWR, OREAD, OTRUNC, OWRITE, RFCENVG, RFCFDG, RFCNAMEG, RFENVG,
    RFFDG, RFMEM, RFNAMEG, RFNOMNT, RFNOTEG, RFNOWAIT, RFPROC, RFREND, r#await, bind, brk, brk_,
    chdir, close, create, dup, errstr, exec, exits, fdctl_append, fdctl_cexec, fdctl_nonblock,
    fork, fprint, fstat, fwstat, heap_allocate, heap_reallocate, heap_release, mount, open, pipe,
    pipe_mode, pread, pread_raw, pwrite, pwrite_raw, read, remove, rerrstr, rfork, sbrk,
    secure_random, seek, serve, sleep, stat, unmount, vmcommit, vmdecommit, vmrelease, vmreserve,
    wait, waitread, werrstr, word_wait, word_wake, write, wstat,
};
pub use wait::{Waitmsg, parse_waitmsg, tokenize};
