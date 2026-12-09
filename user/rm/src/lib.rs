//! rm's argument parsing, from Plan 9's rm.c, apart from its system
//! call, so that it can be tested on the host.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use core::ffi::CStr;

/// Parse `argv` into the name to remove: one name, and anything else
/// is a usage error.
pub fn parse<'a>(argv: &[&'a CStr]) -> Option<&'a CStr> {
    match &argv[1..] {
        [name] => Some(name),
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
    fn parses_one_name() {
        let args = argv(&[b"rm\0", b"/dev/new\0"]);
        assert_eq!(parse(&args), Some(args[1]), "one name");
    }

    #[test]
    fn rejects_bad_usage() {
        assert!(parse(&argv(&[b"rm\0"])).is_none(), "no names");
        assert!(parse(&argv(&[b"rm\0", b"a\0", b"b\0"])).is_none(), "two names");
    }
}
