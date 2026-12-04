//! bind's flag parsing, from Plan 9's bind.c, apart from its system calls,
//! so that it can be tested on the host.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use core::ffi::CStr;

use sys::{MAFTER, MBEFORE, MCREATE, MORDER, MREPL};

/// Parse `argv` into the mount flag and the source and target names.
/// The flags are -a (after), -b (before, the default), -r (replace) and
/// -c (create), as Plan 9's bind(1), each a letter, so -bc is -b and -c;
/// a flag of -a and -b together, an unknown flag, or anything but two
/// names after them, is a usage error.
pub fn parse<'a>(argv: &[&'a CStr]) -> Option<(u32, &'a CStr, &'a CStr)> {
    let mut flag = MBEFORE;
    let mut i = 1;
    while let Some(arg) = argv.get(i) {
        let Some(flags) = arg.to_bytes().strip_prefix(b"-") else { break };
        if flags.is_empty() {
            break;
        }
        for f in flags {
            match f {
                b'a' => flag = (flag & !MORDER) | MAFTER,
                b'b' => flag = (flag & !MORDER) | MBEFORE,
                b'r' => flag = (flag & !MORDER) | MREPL,
                b'c' => flag |= MCREATE,
                _ => return None,
            }
        }
        i += 1;
    }
    let (source, target) = (argv.get(i)?, argv.get(i + 1)?);
    if argv.get(i + 2).is_some() {
        return None;
    }
    Some((flag, source, target))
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
    fn parses_its_flags() {
        let args = argv(&[b"bind\0", b"#c\0", b"/dev\0"]);
        assert_eq!(parse(&args).map(|(f, _, _)| f), Some(MBEFORE), "the default");
        let args = argv(&[b"bind\0", b"-a\0", b"#c\0", b"/dev\0"]);
        assert_eq!(parse(&args).map(|(f, _, _)| f), Some(MAFTER), "-a");
        let args = argv(&[b"bind\0", b"-r\0", b"#c\0", b"/dev\0"]);
        assert_eq!(parse(&args).map(|(f, _, _)| f), Some(MREPL), "-r");
        let args = argv(&[b"bind\0", b"-bc\0", b"#c\0", b"/dev\0"]);
        assert_eq!(parse(&args).map(|(f, _, _)| f), Some(MBEFORE | MCREATE), "-bc");
        let args = argv(&[b"bind\0", b"-a\0", b"-b\0", b"#c\0", b"/dev\0"]);
        assert_eq!(parse(&args).map(|(f, _, _)| f), Some(MBEFORE), "the last order wins");
        let args = argv(&[b"bind\0", b"-a\0", b"-c\0", b"#c\0", b"/dev\0"]);
        assert_eq!(parse(&args).map(|(f, _, _)| f), Some(MAFTER | MCREATE), "-a -c");
    }

    #[test]
    fn parses_its_names() {
        let args = argv(&[b"bind\0", b"#c\0", b"/dev\0"]);
        let (_, source, target) = parse(&args).expect("two names");
        assert_eq!(source.to_bytes(), b"#c");
        assert_eq!(target.to_bytes(), b"/dev");
    }

    #[test]
    fn rejects_bad_usage() {
        assert!(parse(&argv(&[b"bind\0"])).is_none(), "no names");
        assert!(parse(&argv(&[b"bind\0", b"#c\0"])).is_none(), "one name");
        assert!(parse(&argv(&[b"bind\0", b"#c\0", b"/dev\0", b"x\0"])).is_none(), "three");
        assert!(parse(&argv(&[b"bind\0", b"-z\0", b"#c\0", b"/dev\0"])).is_none(), "a bad flag");
    }
}
