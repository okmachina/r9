//! Native /env access adapted from Plan 9's translated getenv/putenv.
//! The environment device is the source of truth, not a second environ table.

use core::ffi::CStr;

const NAME_MAX: usize = 127;
const VALUE_MAX: usize = 16300; // r9's native #e limit

fn path_for<'a>(name: &[u8], path: &'a mut [u8; NAME_MAX + 6]) -> Option<&'a CStr> {
    if name.is_empty()
        || name.len() > NAME_MAX
        || matches!(name, b"." | b"..")
        || name.iter().any(|b| matches!(b, b'/' | b'=' | 0))
        || core::str::from_utf8(name).is_err()
    {
        return None;
    }
    let end = 5 + name.len();
    path[..5].copy_from_slice(b"/env/");
    path[5..end].copy_from_slice(name);
    path[end] = 0;
    CStr::from_bytes_with_nul(&path[..=end]).ok()
}

// Plan 9 string getenv renders interior NUL-separated words as
// space-separated text and preserves an optional terminal NUL.
// A C caller sees one terminated string, not the native raw list.
fn normalize_value(value: &mut [u8]) {
    if let Some((_, interior)) = value.split_last_mut() {
        for byte in interior {
            if *byte == 0 {
                *byte = b' ';
            }
        }
    }
}

#[cfg(any(target_os = "none", target_os = "r9"))]
mod native {
    use super::{NAME_MAX, VALUE_MAX, normalize_value, path_for};
    use crate::native::{EINVAL, EIO, EOVERFLOW, set_errno};
    use crate::stdio::{PathState, path_state};
    use core::ffi::{CStr, c_char, c_int};
    use core::ptr;

    // Bounded by the native device's maximum rather than an unbounded
    // allocation. This returned string is valid until the next getenv;
    // no C thread/TLS support in this ABI.
    static mut VALUE: [u8; VALUE_MAX + 1] = [0; VALUE_MAX + 1];

    #[unsafe(no_mangle)]
    unsafe extern "C" fn getenv(name: *const c_char) -> *mut c_char {
        if name.is_null() {
            return ptr::null_mut();
        }
        let mut path = [0; NAME_MAX + 6];
        // SAFETY: caller supplies a NUL-terminated name; copy it into the
        // path before reusing the value buffer (name may be from getenv).
        let Some(path) = path_for(unsafe { CStr::from_ptr(name) }.to_bytes(), &mut path) else {
            return ptr::null_mut();
        };
        let fd = libc::open(path, libc::OREAD);
        if fd < 0 {
            return ptr::null_mut();
        }
        // SAFETY: single-threaded C scope, no other live Rust references.
        let slot = &raw mut VALUE;
        let value = unsafe { &mut *slot };
        let mut n = 0;
        let mut failed = false;
        loop {
            let got = libc::read(fd, &mut value[n..]);
            if got < 0 || got as usize > value.len() - n {
                failed = true;
                break;
            }
            if got == 0 {
                break;
            }
            n += got as usize;
            if n > VALUE_MAX {
                failed = true;
                set_errno(EOVERFLOW);
                break;
            }
        }
        if libc::close(fd) < 0 || failed {
            return ptr::null_mut();
        }
        normalize_value(&mut value[..n]);
        value[n] = 0;
        (&raw mut VALUE).cast()
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn setenv(
        name: *const c_char,
        value: *const c_char,
        overwrite: c_int,
    ) -> c_int {
        if name.is_null() || value.is_null() {
            set_errno(EINVAL);
            return -1;
        }
        let mut path = [0; NAME_MAX + 6];
        // SAFETY: caller supplies NUL-terminated name/value strings.
        let Some(path) = path_for(unsafe { CStr::from_ptr(name) }.to_bytes(), &mut path) else {
            set_errno(EINVAL);
            return -1;
        };
        let value = unsafe { CStr::from_ptr(value) }.to_bytes();
        if overwrite == 0 {
            match path_state(path) {
                PathState::Present => return 0,
                PathState::Missing => {}
                PathState::Unknown => {
                    set_errno(EIO);
                    return -1;
                }
            }
        }
        // Reject a too-large value before truncating the old one.
        if value.len() > VALUE_MAX {
            set_errno(EOVERFLOW);
            return -1;
        }
        let mut fd = -1;
        if overwrite != 0 {
            fd = libc::open(path, libc::OWRITE | libc::OTRUNC);
        }
        if fd < 0 {
            match path_state(path) {
                PathState::Missing => {
                    fd = libc::create(path, libc::OWRITE, 0o664);
                    // No-overwrite means a concurrent create wins. Never
                    // open OTRUNC after a failed create when overwrite is zero.
                    if fd < 0 && overwrite == 0 && path_state(path) == PathState::Present {
                        return 0;
                    }
                }
                PathState::Present if overwrite == 0 => return 0,
                _ => {}
            }
        }
        if fd < 0 {
            set_errno(EIO);
            return -1;
        }
        let mut done = 0;
        while done < value.len() {
            let n = libc::write(fd, &value[done..]);
            if n <= 0 || n as usize > value.len() - done {
                libc::close(fd);
                set_errno(EIO);
                return -1;
            }
            done += n as usize;
        }
        if libc::close(fd) < 0 {
            set_errno(EIO);
            return -1;
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_names_are_one_bounded_path_component() {
        let mut path = [0; NAME_MAX + 6];
        assert_eq!(path_for(b"hello", &mut path).unwrap(), c"/env/hello");
        for invalid in [b"".as_slice(), b".", b"..", b"a/b", b"a=b", b"a\0b", b"\xff"] {
            assert!(path_for(invalid, &mut path).is_none());
        }
        assert!(path_for(&[b'a'; NAME_MAX], &mut path).is_some());
        assert!(path_for(&[b'a'; NAME_MAX + 1], &mut path).is_none());
        assert_eq!(VALUE_MAX, 16300);
    }

    #[test]
    fn native_lists_normalize_but_terminal_nul_stays() {
        let mut list = *b"one\0two\0";
        normalize_value(&mut list);
        assert_eq!(&list, b"one two\0");
        let mut list = *b"one\0two";
        normalize_value(&mut list);
        assert_eq!(&list, b"one two");
        normalize_value(&mut []);
    }
}
