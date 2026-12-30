//! Narrow C ABI for Lagom's native r9 platform, implemented on top of
//! the Rust Plan 9 user library. This is not a POSIX libc.
#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "r9", feature(restricted_std, rt))]
#[cfg(target_os = "r9")]
mod mixed;
#[cfg(target_os = "r9")]
mod net;

#[cfg(any(test, target_os = "none", target_os = "r9"))]
mod env;
#[cfg(any(test, target_os = "none", target_os = "r9"))]
mod exit;
// The POSIX fd surface serves the C++ guests on both targets:
// akhello/cabismoke on none, and the mixed native-std guests
// (stdhttp, #193) whose upstream AK/LibHTTP TUs call write(2)
// over real Plan 9 fds. std's own file I/O is separate.
#[cfg(any(test, target_os = "none", target_os = "r9"))]
mod fd;
#[cfg(any(target_os = "none", target_os = "r9"))]
mod native;
// Real threads are aarch64-only for now: the trampolines install
// SP/TPIDR_EL0 in assembly, as the RFMEM guest proof does. Other
// architectures keep no pthread surface rather than a fake one.
#[cfg(all(any(target_os = "none", target_os = "r9"), target_arch = "aarch64"))]
mod guard;
#[cfg(all(target_os = "none", target_arch = "aarch64"))]
mod pthread;
// The slot/key state machines pthread.rs runs, extracted so their
// interleavings host-test (pthread.rs is guest-only assembly).
#[cfg(any(test, all(target_os = "none", target_arch = "aarch64")))]
mod pthread_state;
#[cfg(any(test, target_os = "none", target_os = "r9"))]
mod stdio;
#[cfg(any(test, target_os = "none", target_os = "r9"))]
mod unsigned;

// Linked only into the guest fixture archive, not the normal C ABI.
#[cfg(all(target_os = "none", feature = "guest-test"))]
mod guest_test;
