//! mount's argument parsing, from Plan 9's mount.c, apart from its
//! system calls, so that it can be tested on the host.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use core::ffi::CStr;

use sys::{MAFTER, MBEFORE, MCACHE, MCREATE, MORDER, MREPL};

/// Parse `argv` into the mount flag, whether to be quiet, the
/// connection's name, the mount point, and the attach specifier, if
/// any.  The flags are -a (after), -b (before), -c (create) and -C
/// (cache), as Plan 9's mount(1), each a letter, so -bc is -b and -c,
/// and -n (no auth) and -q (quiet), which r9 accepts and does nothing
/// with: r9 has no auth, so a mount is always unauthenticated, and -q
/// only matters on an open failure.  The default order is replace, and
/// the last of -a and -b wins, as bind's does; an unknown flag, or
/// anything but a connection, a mount point and an optional spec after
/// them, is a usage error.
pub fn parse<'a>(argv: &[&'a CStr]) -> Option<(u32, bool, &'a CStr, &'a CStr, Option<&'a CStr>)> {
    let mut flag = MREPL;
    let mut quiet = false;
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
                b'c' => flag |= MCREATE,
                b'C' => flag |= MCACHE,
                b'n' => {}
                b'q' => quiet = true,
                _ => return None,
            }
        }
        i += 1;
    }
    let (conn, target) = (argv.get(i)?, argv.get(i + 1)?);
    let spec = argv.get(i + 2);
    if argv.get(i + 3).is_some() {
        return None;
    }
    Some((flag, quiet, conn, target, spec.copied()))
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
        let args = argv(&[b"mount\0", b"/srv/foo\0", b"/mnt\0"]);
        assert_eq!(parse(&args).map(|(f, q, _, _, _)| (f, q)), Some((MREPL, false)), "the default");
        let args = argv(&[b"mount\0", b"-a\0", b"/srv/foo\0", b"/mnt\0"]);
        assert_eq!(parse(&args).map(|(f, _, _, _, _)| f), Some(MAFTER), "-a");
        let args = argv(&[b"mount\0", b"-b\0", b"/srv/foo\0", b"/mnt\0"]);
        assert_eq!(parse(&args).map(|(f, _, _, _, _)| f), Some(MBEFORE), "-b");
        let args = argv(&[b"mount\0", b"-bc\0", b"/srv/foo\0", b"/mnt\0"]);
        assert_eq!(parse(&args).map(|(f, _, _, _, _)| f), Some(MBEFORE | MCREATE), "-bc");
        let args = argv(&[b"mount\0", b"-C\0", b"/srv/foo\0", b"/mnt\0"]);
        assert_eq!(parse(&args).map(|(f, _, _, _, _)| f), Some(MREPL | MCACHE), "-C");
        let args = argv(&[b"mount\0", b"-q\0", b"/srv/foo\0", b"/mnt\0"]);
        assert_eq!(parse(&args).map(|(_, q, _, _, _)| q), Some(true), "-q");
        let args = argv(&[b"mount\0", b"-n\0", b"/srv/foo\0", b"/mnt\0"]);
        assert!(parse(&args).is_some(), "-n is accepted");
    }

    #[test]
    fn parses_names_and_spec() {
        let args = argv(&[b"mount\0", b"/srv/foo\0", b"/mnt\0", b"spec\0"]);
        let (flag, _, conn, target, spec) = parse(&args).expect("a spec");
        assert_eq!(flag, MREPL, "the default flag");
        assert_eq!(conn.to_bytes(), b"/srv/foo", "the connection");
        assert_eq!(target.to_bytes(), b"/mnt", "the mount point");
        assert_eq!(spec.map(|s| s.to_bytes()), Some(b"spec".as_slice()), "the spec");
        let args = argv(&[b"mount\0", b"/srv/foo\0", b"/mnt\0"]);
        assert_eq!(parse(&args).map(|(_, _, _, _, s)| s), Some(None), "no spec");
    }

    #[test]
    fn rejects_bad_usage() {
        assert!(parse(&argv(&[b"mount\0"])).is_none(), "no names");
        assert!(parse(&argv(&[b"mount\0", b"/srv/foo\0"])).is_none(), "one name");
        assert!(
            parse(&argv(&[b"mount\0", b"-x\0", b"/srv/foo\0", b"/mnt\0"])).is_none(),
            "an unknown flag"
        );
        assert!(
            parse(&argv(&[b"mount\0", b"/srv/foo\0", b"/mnt\0", b"s\0", b"x\0"])).is_none(),
            "too many names"
        );
    }
}
