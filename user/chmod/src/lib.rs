//! chmod's argument parsing, from Plan 9's chmod.c, apart from its
//! system call, so that it can be tested on the host: an octal mode
//! and the files to give it.  Plan 9's chmod also takes +w and the
//! like, and an l to change a file's length; r9's takes the octal
//! mode only, which is what a wstat of the mode is.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::vec::Vec;
use core::ffi::CStr;

/// Parse `argv` into the mode and the names to give it: an octal
/// mode of at most 0777 and one name at least, and anything else is
/// a usage error.
pub fn parse<'a>(argv: &[&'a CStr]) -> Option<(u32, Vec<&'a CStr>)> {
    let (mode, names) = argv[1..].split_first()?;
    if names.is_empty() {
        return None;
    }
    let mode = core::str::from_utf8(mode.to_bytes()).ok()?;
    if mode.is_empty() || !mode.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
        return None;
    }
    let mode = u32::from_str_radix(mode, 8).ok()?;
    (mode <= 0o777).then(|| (mode, names.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The arguments as CStrs, from byte slices, for the parse.
    fn argv<'a>(args: &[&'a [u8]]) -> Vec<&'a CStr> {
        args.iter().map(|a| CStr::from_bytes_with_nul(a).expect("NUL-terminated")).collect()
    }

    #[test]
    fn parses_a_mode_and_names() {
        let args = argv(&[b"chmod\0", b"600\0", b"#s/boot\0", b"/bin/echo\0"]);
        let (mode, names) = parse(&args).expect("a mode and names");
        assert_eq!(mode, 0o600, "the mode, in octal");
        assert_eq!(names, [args[2], args[3]], "the names");
        let args = argv(&[b"chmod\0", b"0\0", b"x\0"]);
        assert_eq!(parse(&args).expect("zero").0, 0, "no permissions");
    }

    #[test]
    fn rejects_bad_usage() {
        assert!(parse(&argv(&[b"chmod\0"])).is_none(), "nothing");
        assert!(parse(&argv(&[b"chmod\0", b"600\0"])).is_none(), "no names");
        assert!(parse(&argv(&[b"chmod\0", b"9\0", b"x\0"])).is_none(), "not octal");
        assert!(parse(&argv(&[b"chmod\0", b"+w\0", b"x\0"])).is_none(), "not a mode");
        assert!(parse(&argv(&[b"chmod\0", b"1000\0", b"x\0"])).is_none(), "past 0777");
    }
}
