//! Unbuffered C stdio, adapted from the translated Plan 9 APE stdio
//! sources. See docs/user-stdio.md for the original sources and changes.
//! The native descriptors remain the only underlying file handles.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Mode {
    read: bool,
    write: bool,
    truncate: bool,
    append: bool,
}

impl Mode {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let (&first, rest) = bytes.split_first()?;
        let update = match rest {
            b"" | b"b" => false,
            b"+" | b"b+" | b"+b" => true,
            _ => return None,
        };
        match first {
            b'r' => Some(Self { read: true, write: update, truncate: false, append: false }),
            b'w' => Some(Self { read: update, write: true, truncate: true, append: false }),
            b'a' => Some(Self { read: update, write: true, truncate: false, append: true }),
            _ => None,
        }
    }
}

/// Map a Plan 9 error string onto the errno the C surface
/// reports. r9 name errors quote the offending name before the
/// device error, so match on the suffix. Shared by stdio and
/// the POSIX fd surface (fd.rs), which must agree on what a
/// refusal means: a device refusing what it does not implement
/// ("not supported", e.g. OAPPEND on a mounted tree) is
/// ENOSYS, never a generic EIO, and an oversized write is
/// EFBIG. Pure, host-testable.
pub(super) fn errno_from_errstr(error: &[u8]) -> i32 {
    const ENOENT: i32 = 2;
    const EIO: i32 = 5;
    const EBADF: i32 = 9;
    const EACCES: i32 = 13;
    const EEXIST: i32 = 17;
    const ENOTDIR: i32 = 20;
    const EISDIR: i32 = 21;
    const EFBIG: i32 = 27;
    const ENOSYS: i32 = 38;
    let ends = |suffix: &[u8]| error == suffix || error.ends_with(suffix);
    if ends(b"file does not exist") || ends(b"does not exist") {
        ENOENT
    } else if ends(b"permission denied") || ends(b"access denied") {
        EACCES
    } else if ends(b"file exists") || ends(b"already exists") {
        EEXIST
    } else if ends(b"not a directory") {
        ENOTDIR
    } else if ends(b"is a directory") {
        EISDIR
    } else if ends(b"not supported") {
        ENOSYS
    } else if ends(b"read or write too large") {
        EFBIG
    } else if ends(b"fd out of range or not open") {
        EBADF
    } else {
        EIO
    }
}

/// Native create may replace/truncate an existing file on some
/// mounted trees, so only a kernel-proven "not found" from the
/// failed open itself can authorize the create fallback — not
/// a permission or I/O error, and not an ordinary stat probe:
/// after an append open the kernel refused (a mounted tree it
/// would not cross into for OAPPEND), a stat would re-enter
/// that very server and can rendezvous indefinitely, undoing
/// the refusal. The open's own error already distinguishes
/// ENOENT (missing in a kernel tree, where create carries the
/// same flags and the kernel re-proves the parent) from
/// ENOSYS (append unsupported here), exactly as the POSIX fd
/// surface's append open decides (fd.rs). Each attempt yields
/// its fd and, on failure, the errno its error string maps to,
/// so fopen reports the real refusal instead of EIO.
fn open_or_create(
    mode: Mode,
    open: impl FnOnce() -> (i32, i32),
    create: impl FnOnce() -> (i32, i32),
) -> (i32, i32) {
    const ENOENT: i32 = 2;
    let (fd, errno) = open();
    if fd < 0 && (mode.truncate || mode.append) && errno == ENOENT { create() } else { (fd, errno) }
}

fn missing_error(error: &[u8]) -> bool {
    // r9 name errors quote the offending name before the device error.
    error == b"file does not exist"
        || error
            .strip_suffix(b" file does not exist")
            .is_some_and(|name| name.starts_with(b"'") && name.ends_with(b"'"))
}

#[cfg(any(target_os = "none", target_os = "r9"))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PathState {
    Present,
    Missing,
    Unknown,
}

#[cfg(any(target_os = "none", target_os = "r9"))]
pub(super) fn path_state(path: &core::ffi::CStr) -> PathState {
    let mut stat = [0; 8192];
    if libc::stat(path, &mut stat) >= 0 {
        return PathState::Present;
    }
    // Do not mistake a failed or inaccessible stat for absence.
    let mut error = [0; libc::ERRMAX];
    libc::rerrstr(&mut error);
    let n = error.iter().position(|&b| b == 0).unwrap_or(error.len());
    if missing_error(&error[..n]) { PathState::Missing } else { PathState::Unknown }
}

#[cfg(any(target_os = "none", target_os = "r9"))]
mod native {
    use super::{Mode, errno_from_errstr, open_or_create};
    use crate::native::{EBADF, EINVAL, EIO, EMFILE, EOVERFLOW, set_errno};
    use core::ffi::{CStr, c_char, c_int, c_long, c_void};
    use core::ptr;

    const EOF: c_int = -1;
    // Match APE's FOPEN_MAX. Three separate inherited stream objects and
    // 87 recyclable opaque file slots, no secondary heap or fd table.
    const FILE_SLOTS: usize = 87;

    #[derive(Clone, Copy)]
    struct Stream {
        fd: c_int,
        mode: Mode,
        failed: bool,
        eof: bool,
    }

    impl Stream {
        const CLOSED: Self = Self::new(-1, false, false);

        const fn new(fd: c_int, read: bool, write: bool) -> Self {
            Self {
                fd,
                mode: Mode { read, write, truncate: false, append: false },
                failed: false,
                eof: false,
            }
        }

        fn fail(&mut self, errno: c_int) {
            self.failed = true;
            set_errno(errno);
        }
    }

    // The C ABI is single-threaded and non-reentrant, including signal
    // handlers. FILE pointers identify only these live static slots.
    static mut IN: Stream = Stream::new(0, true, false);
    static mut OUT: Stream = Stream::new(1, false, true);
    static mut ERR: Stream = Stream::new(2, false, true);
    static mut FILES: [Stream; FILE_SLOTS] = [Stream::CLOSED; FILE_SLOTS];

    #[unsafe(no_mangle)]
    static mut stdin: *mut Stream = &raw mut IN;
    #[unsafe(no_mangle)]
    static mut stdout: *mut Stream = &raw mut OUT;
    #[unsafe(no_mangle)]
    static mut stderr: *mut Stream = &raw mut ERR;

    fn slots() -> impl Iterator<Item = *mut Stream> {
        let base = (&raw mut FILES).cast::<Stream>();
        (0..FILE_SLOTS).map(move |i| {
            // SAFETY: i is in the static array.
            unsafe { base.add(i) }
        })
    }

    fn stream(file: *mut Stream) -> Option<&'static mut Stream> {
        // Use the known pointer (not one derived from an arbitrary C
        // address); equality matches a slot without dereferencing file.
        let known = [&raw mut IN, &raw mut OUT, &raw mut ERR]
            .into_iter()
            .chain(slots())
            .find(|&slot| slot == file);
        if let Some(slot) = known {
            // SAFETY: static slot, single-threaded non-reentrant calls.
            let s = unsafe { &mut *slot };
            if s.fd >= 0 {
                return Some(s);
            }
        }
        set_errno(EBADF);
        None
    }

    /// Whether `s`'s descriptor is currently path-only.
    /// dup2 can replace a live FILE's descriptor with an
    /// O_PATH one (fd.rs copies the tracked flag), and a
    /// path-only descriptor is not open for I/O: fread,
    /// fwrite, fseek and ftell refuse EBADF before any
    /// native transfer or seek, exactly as read/write/
    /// lseek do, instead of trusting the stream's
    /// open-time mode. Only the none target has the POSIX
    /// fd surface that can create O_PATH descriptors; the
    /// r9 std lane has no such descriptor to gate.
    fn path_only(s: &Stream) -> bool {
        #[cfg(target_os = "none")]
        {
            crate::fd::path_only_flag(s.fd)
        }
        #[cfg(not(target_os = "none"))]
        {
            let _ = s;
            false
        }
    }

    /// One native open/create attempt with the errno its
    /// failure maps to, captured from the error string before
    /// anything else can overwrite it.
    fn attempt(fd: c_int) -> (c_int, c_int) {
        if fd >= 0 {
            return (fd, 0);
        }
        let mut error = [0; libc::ERRMAX];
        libc::rerrstr(&mut error);
        let n = error.iter().position(|&b| b == 0).unwrap_or(error.len());
        (fd, errno_from_errstr(&error[..n]))
    }

    fn open_file(path: &CStr, mode: Mode) -> (c_int, c_int) {
        let access = match (mode.read, mode.write) {
            (true, true) => libc::ORDWR,
            (false, true) => libc::OWRITE,
            _ => libc::OREAD,
        };
        // Append is the kernel's OAPPEND channel flag, not a
        // seek before each write: the device selects the live
        // end and writes under its lock, atomically across
        // processes, and refuses the open where it cannot
        // (a mounted or boot tree) before anything is
        // created or truncated. The create fallback carries
        // it too, and only the failed open's own ENOENT — a
        // proven-missing name — reaches it: no stat probe
        // re-enters a mounted server the kernel just refused
        // to cross into, and an unsupported-append refusal
        // surfaces as ENOSYS (see open_or_create).
        let append = if mode.append { libc::OAPPEND } else { 0 };
        let flags = access | append | if mode.truncate { libc::OTRUNC } else { 0 };
        open_or_create(
            mode,
            || attempt(libc::open(path, flags)),
            || attempt(libc::create(path, access | append, 0o666)),
        )
    }

    // Native SEEK_END currently uses the channel's open-time length;
    // a growing file needs live fstat. Use the native wire parser and
    // absolute seek, rather than a second cached length in stdio.
    fn seek_end(fd: c_int, offset: i64) -> i64 {
        let mut stat = [0; 8192];
        let n = libc::fstat(fd, &mut stat);
        if n <= 0 || n as usize > stat.len() {
            return -1;
        }
        let Some(end) = libc::stat_length(&stat[..n as usize])
            .and_then(|length| i64::try_from(length).ok())
            .and_then(|length| length.checked_add(offset))
            .filter(|&pos| pos >= 0)
        else {
            return -1;
        };
        libc::seek(fd, end, 0)
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn fopen(path: *const c_char, mode: *const c_char) -> *mut Stream {
        if path.is_null() || mode.is_null() {
            set_errno(EINVAL);
            return ptr::null_mut();
        }
        // SAFETY: C caller supplies NUL-terminated mode and path strings.
        let Some(mode) = Mode::parse(unsafe { CStr::from_ptr(mode) }.to_bytes()) else {
            set_errno(EINVAL);
            return ptr::null_mut();
        };
        // Find a vacant slot before performing any open/create/truncate.
        let Some(slot) = slots().find(|&slot| unsafe { (*slot).fd < 0 }) else {
            set_errno(EMFILE);
            return ptr::null_mut();
        };
        let (fd, errno) = open_file(unsafe { CStr::from_ptr(path) }, mode);
        if fd < 0 {
            // The refusal as it happened — ENOSYS for append
            // where it cannot be atomic, ENOENT for a missing
            // name — not an unconditional EIO.
            set_errno(errno);
            return ptr::null_mut();
        }
        // The descriptor joins the POSIX fd surface's tracking
        // lifecycle (none target): F_SETFL on fileno(stream)
        // is recorded, and fclose forgets it, so flags set on
        // this stream cannot leak into a later file that
        // reuses the descriptor number. Any tracking a
        // previous owner of the number left is replaced whole.
        #[cfg(target_os = "none")]
        crate::fd::track_stdio_fd(
            fd,
            match (mode.read, mode.write) {
                (true, true) => 2,
                (false, true) => 1,
                _ => 0,
            },
        );
        // Append-only starts at EOF where the file has one to
        // seek to, so ftell reports it; append-update starts
        // at the beginning for reading. The seek is only the
        // initial position: writes append in the kernel
        // wherever the position stands, and a stream with no
        // seekable end (the console, a pipe) simply keeps
        // the offset the open left.
        if mode.append && !mode.read {
            let _ = seek_end(fd, 0);
        }
        // SAFETY: vacant known slot, no reentrancy.
        unsafe { slot.write(Stream { fd, mode, failed: false, eof: false }) };
        slot
    }

    #[unsafe(no_mangle)]
    extern "C" fn fclose(file: *mut Stream) -> c_int {
        let Some(s) = stream(file) else { return EOF };
        let fd = s.fd;
        // Unbuffered: no pending bytes to flush. Regardless of close
        // outcome the caller's FILE lifetime is over.
        *s = Stream::CLOSED;
        // Forget tracked fd flags before the number can be
        // reused: a nonblock flag set through
        // fcntl(fileno(stream)) must not leak into the next
        // file on this descriptor. (Append is the kernel
        // channel's flag and dies with the close.) Closing
        // the native descriptor directly, without this, was
        // the leak.
        #[cfg(target_os = "none")]
        crate::fd::forget_fd(fd);
        if libc::close(fd) < 0 {
            set_errno(EIO);
            EOF
        } else {
            0
        }
    }

    fn transfer_size(size: usize, count: usize, s: &mut Stream) -> Option<usize> {
        let bytes = size.checked_mul(count).filter(|&n| n <= isize::MAX as usize);
        if bytes.is_none() {
            s.fail(EOVERFLOW);
        }
        bytes
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn fread(
        output: *mut c_void,
        size: usize,
        count: usize,
        file: *mut Stream,
    ) -> usize {
        if size == 0 || count == 0 {
            return 0;
        }
        let Some(s) = stream(file) else { return 0 };
        let Some(total) = transfer_size(size, count, s) else { return 0 };
        if !s.mode.read {
            s.fail(EBADF);
            return 0;
        }
        if path_only(s) {
            s.fail(EBADF);
            return 0;
        }
        if s.eof {
            return 0;
        }
        let mut done = 0;
        while done < total {
            // SAFETY: C provides total writable bytes, possibly
            // uninitialized. Do not construct a Rust byte slice.
            let n =
                unsafe { libc::pread_raw(s.fd, output.cast::<u8>().add(done), total - done, -1) };
            if n == 0 {
                s.eof = true;
                break;
            }
            if n < 0 || n as usize > total - done {
                s.fail(EIO);
                break;
            }
            done += n as usize;
        }
        done / size
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn fwrite(
        input: *const c_void,
        size: usize,
        count: usize,
        file: *mut Stream,
    ) -> usize {
        if size == 0 || count == 0 {
            return 0;
        }
        let Some(s) = stream(file) else { return 0 };
        let Some(total) = transfer_size(size, count, s) else { return 0 };
        if !s.mode.write {
            s.fail(EBADF);
            return 0;
        }
        // A path-only descriptor must not be written,
        // however append was set on it.
        if path_only(s) {
            s.fail(EBADF);
            return 0;
        }
        // No append seek: an append stream's descriptor
        // carries the kernel's OAPPEND flag from fopen, and
        // F_SETFL on fileno(stream) toggles that same flag,
        // so fwrite appends atomically in the kernel or
        // writes at the position, exactly as the descriptor
        // currently stands. Seeking to the end first would
        // be the cross-process race OAPPEND removes.
        let mut done = 0;
        while done < total {
            // SAFETY: C promises total readable bytes of object
            // representation; padding need not be initialized.
            let n =
                unsafe { libc::pwrite_raw(s.fd, input.cast::<u8>().add(done), total - done, -1) };
            if n <= 0 || n as usize > total - done {
                s.fail(EIO);
                break;
            }
            done += n as usize;
        }
        done / size
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn fputs(text: *const c_char, file: *mut Stream) -> c_int {
        // SAFETY: caller supplies a valid NUL-terminated C string.
        let n = unsafe { CStr::from_ptr(text) }.to_bytes().len();
        let Some(s) = stream(file) else { return EOF };
        if !s.mode.write {
            s.fail(EBADF);
            return EOF;
        }
        if unsafe { fwrite(text.cast(), 1, n, file) } == n { 0 } else { EOF }
    }

    #[unsafe(no_mangle)]
    extern "C" fn fputc(c: c_int, file: *mut Stream) -> c_int {
        let byte = c as u8;
        // SAFETY: one initialized byte lives until fwrite returns.
        if unsafe { fwrite((&raw const byte).cast(), 1, 1, file) } == 1 {
            c_int::from(byte)
        } else {
            EOF
        }
    }

    #[unsafe(no_mangle)]
    extern "C" fn fgetc(file: *mut Stream) -> c_int {
        let mut byte = 0u8;
        // SAFETY: one writable byte lives until fread returns.
        if unsafe { fread((&raw mut byte).cast(), 1, 1, file) } == 1 {
            c_int::from(byte)
        } else {
            EOF
        }
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn puts(text: *const c_char) -> c_int {
        // SAFETY: caller supplies a C string; stdout is initialized.
        if unsafe { fputs(text, stdout) } == EOF || fputc(b'\n'.into(), unsafe { stdout }) == EOF {
            EOF
        } else {
            0
        }
    }

    #[unsafe(no_mangle)]
    extern "C" fn putchar(c: c_int) -> c_int {
        fputc(c, unsafe { stdout })
    }

    #[unsafe(no_mangle)]
    extern "C" fn getchar() -> c_int {
        fgetc(unsafe { stdin })
    }

    #[unsafe(no_mangle)]
    extern "C" fn feof(file: *mut Stream) -> c_int {
        stream(file).map_or(0, |s| c_int::from(s.eof))
    }

    #[unsafe(no_mangle)]
    extern "C" fn ferror(file: *mut Stream) -> c_int {
        stream(file).map_or(1, |s| c_int::from(s.failed))
    }

    #[unsafe(no_mangle)]
    extern "C" fn clearerr(file: *mut Stream) {
        if let Some(s) = stream(file) {
            s.failed = false;
            s.eof = false;
        }
    }

    #[unsafe(no_mangle)]
    extern "C" fn fileno(file: *mut Stream) -> c_int {
        stream(file).map_or(-1, |s| s.fd)
    }

    #[unsafe(no_mangle)]
    extern "C" fn fflush(file: *mut Stream) -> c_int {
        // Unbuffered output; NULL flushes all output streams. There is
        // no input buffer to discard; reject input-only flush.
        if file.is_null() {
            return 0;
        }
        match stream(file) {
            Some(s) if s.mode.write => 0,
            Some(_) => {
                set_errno(EINVAL);
                EOF
            }
            None => EOF,
        }
    }

    #[unsafe(no_mangle)]
    extern "C" fn fseek(file: *mut Stream, offset: c_long, whence: c_int) -> c_int {
        let Some(s) = stream(file) else { return EOF };
        if path_only(s) {
            set_errno(EBADF);
            return EOF;
        }
        let pos = match whence {
            0 | 1 => libc::seek(s.fd, offset, whence),
            2 => seek_end(s.fd, offset),
            _ => {
                set_errno(EINVAL);
                return EOF;
            }
        };
        if pos < 0 {
            set_errno(EIO);
            return EOF;
        }
        s.eof = false;
        0
    }

    #[unsafe(no_mangle)]
    extern "C" fn ftell(file: *mut Stream) -> c_long {
        let Some(s) = stream(file) else { return -1 };
        if path_only(s) {
            set_errno(EBADF);
            return -1;
        }
        let pos = libc::seek(s.fd, 0, 1);
        if pos < 0 {
            set_errno(EIO);
        }
        pos
    }

    #[unsafe(no_mangle)]
    extern "C" fn rewind(file: *mut Stream) {
        fseek(file, 0, 0);
        clearerr(file);
    }

    #[unsafe(no_mangle)]
    unsafe extern "C" fn remove(path: *const c_char) -> c_int {
        if path.is_null() {
            set_errno(EINVAL);
            return EOF;
        }
        // SAFETY: C caller supplies a NUL-terminated path.
        if libc::remove(unsafe { CStr::from_ptr(path) }) < 0 {
            set_errno(EIO);
            EOF
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Mode, errno_from_errstr, missing_error, open_or_create};
    use std::cell::Cell;

    #[test]
    fn standard_binary_and_update_modes() {
        for (modes, expected) in [
            (
                &[b"r".as_slice(), b"rb"][..],
                Mode { read: true, write: false, append: false, truncate: false },
            ),
            (
                &[b"r+".as_slice(), b"r+b", b"rb+"][..],
                Mode { read: true, write: true, append: false, truncate: false },
            ),
            (
                &[b"w".as_slice(), b"wb"][..],
                Mode { read: false, write: true, append: false, truncate: true },
            ),
            (
                &[b"w+".as_slice(), b"wb+", b"w+b"][..],
                Mode { read: true, write: true, append: false, truncate: true },
            ),
            (
                &[b"a".as_slice(), b"ab"][..],
                Mode { read: false, write: true, append: true, truncate: false },
            ),
            (
                &[b"a+".as_slice(), b"a+b", b"ab+"][..],
                Mode { read: true, write: true, append: true, truncate: false },
            ),
        ] {
            for mode in modes {
                assert_eq!(Mode::parse(mode), Some(expected));
            }
        }
        for invalid in [b"".as_slice(), b"x", b"rr", b"r++", b"rbb", b"wb+x", b"r\0"] {
            assert_eq!(Mode::parse(invalid), None);
        }
    }
    #[test]
    fn failed_open_does_not_create_over_an_existing_or_unknown_file() {
        // The decision rests on the failed open's own errno
        // alone — there is no stat probe to consult (the
        // closures here are the whole interface). Only a
        // proven-missing name (ENOENT) in a creating mode
        // reaches create; an unsupported-append refusal
        // (ENOSYS, a mounted/boot tree) and every other
        // failure surface with their errno intact and create
        // nothing.
        const ENOENT: i32 = 2;
        const EACCES: i32 = 13;
        const ENOSYS: i32 = 38;
        let created = Cell::new(false);
        let create = || {
            created.set(true);
            (5, 0)
        };
        for spelling in [b"a".as_slice(), b"a+", b"w", b"w+"] {
            let mode = Mode::parse(spelling).unwrap();
            for errno in [ENOSYS, EACCES] {
                assert_eq!(open_or_create(mode, || (-1, errno), create), (-1, errno));
                assert!(!created.get(), "{spelling:?} errno {errno} created");
            }
        }
        for spelling in [b"a".as_slice(), b"a+", b"w", b"w+"] {
            let mode = Mode::parse(spelling).unwrap();
            assert_eq!(open_or_create(mode, || (-1, ENOENT), create), (5, 0));
            assert!(created.get());
            created.set(false);
        }
        // A read mode never creates, even for a missing name,
        // and a successful open is the answer as it stands.
        assert_eq!(
            open_or_create(Mode::parse(b"r").unwrap(), || (-1, ENOENT), || panic!("create")),
            (-1, ENOENT)
        );
        assert_eq!(
            open_or_create(Mode::parse(b"w").unwrap(), || (8, 0), || panic!("create")),
            (8, 0)
        );
        // A create that itself fails reports its own errno.
        assert_eq!(
            open_or_create(Mode::parse(b"a").unwrap(), || (-1, ENOENT), || (-1, ENOSYS)),
            (-1, ENOSYS)
        );
    }

    #[test]
    fn errstr_mapping_keeps_refusals_distinct() {
        assert_eq!(errno_from_errstr(b"'/bin/echo' not supported"), 38, "ENOSYS");
        assert_eq!(errno_from_errstr(b"'/env/new' file does not exist"), 2, "ENOENT");
        assert_eq!(errno_from_errstr(b"read or write too large"), 27, "EFBIG");
        assert_eq!(errno_from_errstr(b"permission denied"), 13, "EACCES");
        assert_eq!(errno_from_errstr(b"something else"), 5, "EIO");
    }

    #[test]
    fn only_native_absence_error_authorizes_create() {
        assert!(missing_error(b"file does not exist"));
        assert!(missing_error(b"'/env/new' file does not exist"));
        for err in [
            b"permission denied".as_slice(),
            b"'/env/x' permission denied",
            b"I/O error",
            b"bad file does not exist",
        ] {
            assert!(!missing_error(err));
        }
    }
}
