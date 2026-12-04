//! unmount's argument parsing, from Plan 9's unmount.c, apart from its
//! system calls, so that it can be tested on the host.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use core::ffi::CStr;

/// Parse `argv` into the mounted tree and the mount point: one name
/// unmounts everything at it, two unmount that tree there, and anything
/// else is a usage error.
pub fn parse<'a>(argv: &[&'a CStr]) -> Option<(Option<&'a CStr>, &'a CStr)> {
    match &argv[1..] {
        [target] => Some((None, target)),
        [mounted, target] => Some((Some(mounted), target)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    /// The arguments as CStrs, from byte slices, for the parse.
    fn argv<'a>(args: &[&'a [u8]]) -> Vec<&'a CStr> {
        args.iter().map(|a| CStr::from_bytes_with_nul(a).expect("NUL-terminated")).collect()
    }

    #[test]
    fn parses_one_or_two_names() {
        let args = argv(&[b"unmount\0", b"/dev\0"]);
        assert_eq!(parse(&args), Some((None, args[1])), "one name");
        let args = argv(&[b"unmount\0", b"#/\0", b"/dev\0"]);
        assert_eq!(parse(&args), Some((Some(args[1]), args[2])), "two names");
    }

    #[test]
    fn rejects_bad_usage() {
        assert!(parse(&argv(&[b"unmount\0"])).is_none(), "no names");
        assert!(parse(&argv(&[b"unmount\0", b"#/\0", b"/dev\0", b"x\0"])).is_none(), "three names");
    }
}
