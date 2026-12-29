//! POSIX-shaped file-descriptor surface for LibCore (#179), over
//! real Plan 9 fds: open/create/read/write/close/lseek/dup/stat/
//! fstat/ftruncate/unlink/usleep/fcntl. This is the substrate
//! pinned upstream Core::File runs on; it is not a POSIX libc.
//! Semantics that Plan 9 cannot honour fail honestly instead of
//! pretending, and nothing is touched before such a refusal:
//! O_CREAT|O_EXCL (MustBeNew) is ENOSYS, because Plan 9 create
//! truncates an existing writable file and r9 has no atomic
//! create-exclusive primitive yet, so a stat-then-create check
//! could neither prevent collisions nor avoid destroying an
//! existing file under O_TRUNC. Plain O_CREAT's create fallback
//! is likewise non-atomic against a concurrent creator: a file
//! created and written between the missing check and create
//! would be truncated by create, so O_CREAT without O_EXCL is
//! not a safe-create guarantee either — exclusion is ENOSYS,
//! never approximated. O_NONBLOCK is honoured only where it is
//! vacuous (the kernel's own seekable regular trees, boot and
//! environment, whose reads and writes never block — as POSIX
//! says O_NONBLOCK has no effect on regular files) and is
//! ENOSYS for devices whose I/O may block and for mounted
//! trees, whose server-supplied stat metadata cannot prove
//! readiness; flock is ENOSYS (in the libcore
//! shim); O_NOFOLLOW is a no-op (namespaces have no symlinks);
//! and O_APPEND is tracked per fd here because Plan 9 has no
//! append mode.

// Linux O_* numbers, matching tools/ladybird/libcore_shim/fcntl.h.
pub(super) const O_ACCMODE: i32 = 3;
pub(super) const O_CREAT: i32 = 0o100;
pub(super) const O_EXCL: i32 = 0o200;
pub(super) const O_TRUNC: i32 = 0o1000;
pub(super) const O_APPEND: i32 = 0o2000;
pub(super) const O_NONBLOCK: i32 = 0o4000;
pub(super) const O_DIRECTORY: i32 = 0o200000;
pub(super) const O_CLOEXEC: i32 = 0o2000000;
pub(super) const O_PATH: i32 = 0o10000000;

pub(super) const ENOENT: i32 = 2;
pub(super) const EACCES: i32 = 13;
pub(super) const EEXIST: i32 = 17;
pub(super) const ENOTDIR: i32 = 20;
pub(super) const EISDIR: i32 = 21;

/// What a POSIX open becomes on Plan 9, decided purely so it is
/// host-testable: the Plan 9 access mode for open (OREAD/OWRITE/
/// ORDWR with OTRUNC/OCEXEC), the mode for create if the file is
/// missing (access with OCEXEC; create makes a new empty file,
/// so OTRUNC has nothing to truncate, but OCEXEC must survive or
/// the descriptor leaks across exec), whether a missing file may
/// be created, and the flags cabi tracks per fd.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct OpenPlan {
    pub plan9_mode: u32,
    pub create_mode: u32,
    pub create_if_missing: bool,
    pub want_directory: bool,
    pub append: bool,
    pub path_only: bool,
    pub nonblocking: bool,
}

pub(super) fn plan_open(flags: i32) -> Result<OpenPlan, i32> {
    // Plan 9 constants (sys crate values, spelled out so this
    // module stays host-testable without the target-only runtime).
    const OREAD: u32 = 0;
    const OWRITE: u32 = 1;
    const ORDWR: u32 = 2;
    const OTRUNC: u32 = 16;
    const OCEXEC: u32 = 32;
    const ENOSYS: i32 = 38;
    const EINVAL: i32 = 22;

    if flags & O_EXCL != 0 {
        // MustBeNew: no atomic create-exclusive primitive exists
        // to honour this with (see the module note), so refuse
        // before touching anything rather than race a
        // stat-then-create or truncate an existing file. O_EXCL
        // without O_CREAT is undefined by POSIX and upstream
        // never asks for it; that is a plain bad argument.
        return Err(if flags & O_CREAT != 0 { ENOSYS } else { EINVAL });
    }
    let access = match flags & O_ACCMODE {
        0 => OREAD,
        1 => OWRITE,
        2 => ORDWR,
        _ => return Err(EINVAL),
    };
    let mut plan9_mode = access;
    if flags & O_TRUNC != 0 {
        if access == OREAD {
            return Err(EINVAL);
        }
        plan9_mode |= OTRUNC;
    }
    if flags & O_CLOEXEC != 0 {
        plan9_mode |= OCEXEC;
    }
    Ok(OpenPlan {
        plan9_mode,
        create_mode: plan9_mode & (3 | OCEXEC),
        create_if_missing: flags & O_CREAT != 0,
        want_directory: flags & O_DIRECTORY != 0,
        append: flags & O_APPEND != 0,
        path_only: flags & O_PATH != 0,
        nonblocking: flags & O_NONBLOCK != 0,
    })
}

/// Whether O_NONBLOCK can be honoured on a channel whose
/// kernel device letter is `dev`: only the seekable regular
/// trees (the boot tree '/' and the environment 'e') never
/// block on read or write, so nonblocking is already true of
/// them, directories included. Every other device (console,
/// pipe, proc, net, a mount 'M', …) may block, and r9 has no
/// nonblocking fd mode or write readiness to offer instead, so
/// those opens refuse with ENOSYS.
///
/// The letter must be the kernel's, read from #p/<pid>/fd (see
/// kernel_dev_letter), never a stat record's type field: a 9P
/// server supplies that field and can claim '/' or DMDIR for a
/// file whose reads rendezvous. A stat type is used only as a
/// pre-open screen (refusing known-blocking devices before an
/// open with side effects); the opened channel's kernel letter
/// is what decides. Decided purely so it is host-testable.
pub(super) fn nonblocking_supported(dev: u16) -> bool {
    dev == b'/' as u16 || dev == b'e' as u16
}

/// Parse one #p/<pid>/fd listing (port/src/devproc.rs
/// procfdprint: fd, mode, kernel device letter, qid path, qid
/// kind, offset) for `fd`'s device letter. Pure, host-testable.
pub(super) fn fd_listing_dev_letter(listing: &[u8], fd: i32) -> Option<u16> {
    for line in listing.split(|&b| b == b'\n') {
        let mut fields = line.split(|&b| b == b' ').filter(|f| !f.is_empty());
        let Some(number) = fields.next() else { continue };
        let Ok(number) = core::str::from_utf8(number) else { continue };
        if number.parse::<i32>() != Ok(fd) {
            continue;
        }
        let _mode = fields.next()?;
        let letter = fields.next()?;
        return (letter.len() == 1).then(|| letter[0] as u16);
    }
    None
}

/// The directory a path's last element sits in, for checking a
/// to-be-created file's tree before creating it: "/" for a name
/// in the root, "." for a bare relative name, else the path up
/// to its last slash.
pub(super) fn parent_path(path: &str) -> &str {
    match path.rfind('/') {
        None => ".",
        Some(0) => "/",
        Some(i) => &path[..i],
    }
}

/// Map a Plan 9 error string onto the errno LibCore checks for.
/// r9 name errors quote the offending name before the device error,
/// so match on the suffix, as stdio's missing check does.
pub(super) fn errno_from_errstr(error: &[u8]) -> i32 {
    const EIO: i32 = 5;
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
        38 // ENOSYS: a device refusing what it does not implement.
    } else if ends(b"fd out of range or not open") {
        9 // EBADF
    } else {
        EIO
    }
}

#[cfg(target_os = "none")]
mod native {
    use super::{
        EACCES, EISDIR, ENOTDIR, errno_from_errstr, fd_listing_dev_letter, nonblocking_supported,
        parent_path, plan_open,
    };
    use crate::native::{EBADF, EINVAL, EIO, ENOSYS, set_errno};
    use core::ffi::{CStr, c_char, c_int, c_long, c_uint, c_void};

    // Layout must match libcore_shim/sys/stat.h struct stat.
    #[repr(C)]
    pub struct Stat {
        st_mode: c_uint,
        st_size: c_long,
        st_atime: c_long,
        st_mtime: c_long,
        st_ino: u64,
    }

    const S_IFREG: u32 = 0o100000;
    const S_IFDIR: u32 = 0o040000;

    // O_APPEND, O_PATH and O_NONBLOCK have no Plan 9 fd mode, so
    // cabi tracks them per fd (single-threaded ABI): append
    // writes seek to the live end first, path-only fds refuse
    // read/write, and nonblocking is reported by fcntl F_GETFL
    // for the regular files and directories it was accepted on
    // (their I/O never blocks, so no EAGAIN path is needed).
    // Fds beyond the table refuse those flags with ENOSYS at open.
    const FD_TABLE: usize = 256;
    static mut APPEND_FDS: [bool; FD_TABLE] = [false; FD_TABLE];
    static mut PATH_ONLY_FDS: [bool; FD_TABLE] = [false; FD_TABLE];
    static mut NONBLOCK_FDS: [bool; FD_TABLE] = [false; FD_TABLE];
    // Open-description groups: dup aliases share one group, and
    // F_SETFL updates every fd in it, so mutable status flags
    // cannot diverge between aliases of one description.
    static mut GROUP_FDS: [u32; FD_TABLE] = [0; FD_TABLE];
    static mut NEXT_GROUP: u32 = 1;

    // SAFETY (both): table is one of the statics above and the
    // ABI is single-threaded, so no aliasing reference exists.
    unsafe fn fd_flag(table: *mut [bool; FD_TABLE], fd: c_int) -> bool {
        usize::try_from(fd).ok().and_then(|i| unsafe { (*table).get(i) }).copied().unwrap_or(false)
    }
    unsafe fn set_fd_flag(table: *mut [bool; FD_TABLE], fd: c_int, value: bool) {
        if let Ok(i) = usize::try_from(fd)
            && let Some(slot) = unsafe { (*table).get_mut(i) }
        {
            *slot = value;
        }
    }
    // SAFETY (both): as fd_flag above.
    unsafe fn group_of(fd: c_int) -> u32 {
        let table: *const [u32; FD_TABLE] = &raw const GROUP_FDS;
        usize::try_from(fd).ok().and_then(|i| unsafe { (*table).get(i) }).copied().unwrap_or(0)
    }
    unsafe fn set_group(fd: c_int, group: u32) {
        let table: *mut [u32; FD_TABLE] = &raw mut GROUP_FDS;
        if let Ok(i) = usize::try_from(fd)
            && let Some(slot) = unsafe { (*table).get_mut(i) }
        {
            *slot = group;
        }
    }
    fn track_open(fd: c_int, plan: &super::OpenPlan) -> Result<c_int, c_int> {
        if (plan.append || plan.path_only || plan.nonblocking)
            && !(0..FD_TABLE as c_int).contains(&fd)
        {
            libc::close(fd);
            return Err(ENOSYS);
        }
        // SAFETY: single-threaded ABI, statics only touched here.
        unsafe {
            set_fd_flag(&raw mut APPEND_FDS, fd, plan.append);
            set_fd_flag(&raw mut PATH_ONLY_FDS, fd, plan.path_only);
            set_fd_flag(&raw mut NONBLOCK_FDS, fd, plan.nonblocking);
            set_group(fd, NEXT_GROUP);
            NEXT_GROUP = NEXT_GROUP.wrapping_add(1).max(1);
        }
        Ok(fd)
    }

    fn fail<T>(error: c_int, value: T) -> T {
        set_errno(error);
        value
    }

    fn fail_from_errstr<T>(value: T) -> T {
        let mut error = [0; libc::ERRMAX];
        libc::rerrstr(&mut error);
        let n = error.iter().position(|&b| b == 0).unwrap_or(error.len());
        fail(errno_from_errstr(&error[..n]), value)
    }

    fn fill_stat(record: &[u8], out: *mut Stat) -> bool {
        let Some(fields) = libc::stat_fields(record) else {
            return false;
        };
        let kind = if fields.mode & libc::DMDIR != 0 { S_IFDIR } else { S_IFREG };
        // SAFETY: caller supplies a writable struct stat.
        unsafe {
            out.write(Stat {
                st_mode: kind | (fields.mode & 0o777),
                st_size: fields.length as c_long,
                st_atime: fields.atime as c_long,
                st_mtime: fields.mtime as c_long,
                st_ino: fields.qid_path,
            });
        }
        true
    }

    fn stat_record(path: &CStr, out: *mut Stat) -> c_int {
        let mut record = [0; 8192];
        let n = libc::stat(path, &mut record);
        if n <= 0 || n as usize > record.len() {
            return fail_from_errstr(-1);
        }
        if fill_stat(&record[..n as usize], out) { 0 } else { fail(EIO, -1) }
    }

    /// The stat fields of the file `path` names, or none with
    /// errno set as stat_record sets it.
    fn path_fields(path: &CStr) -> Option<libc::StatFields> {
        let mut record = [0; 8192];
        let n = libc::stat(path, &mut record);
        if n <= 0 || n as usize > record.len() {
            fail_from_errstr(());
            return None;
        }
        match libc::stat_fields(&record[..n as usize]) {
            Some(fields) => Some(fields),
            None => {
                fail(EIO, ());
                None
            }
        }
    }

    /// The stat fields of the file on `fd`, or none with errno set.
    fn fd_fields(fd: c_int) -> Option<libc::StatFields> {
        let mut record = [0; 8192];
        let n = libc::fstat(fd, &mut record);
        if n <= 0 || n as usize > record.len() {
            fail_from_errstr(());
            return None;
        }
        match libc::stat_fields(&record[..n as usize]) {
            Some(fields) => Some(fields),
            None => {
                fail(EIO, ());
                None
            }
        }
    }

    /// The kernel device letter of the channel on `fd`, from
    /// #p/<pid>/fd: devproc prints chan.dev().dc(), which for a
    /// mounted file is 'M' whatever type the 9P server claimed
    /// in its stat record. This — not server metadata — is the
    /// capability proof O_NONBLOCK acceptance rests on. None
    /// if the listing cannot be read or has no such fd.
    fn kernel_dev_letter(fd: c_int) -> Option<u16> {
        // Our pid from #c/pid (direct # names do not cross mounts).
        let pid_fd = libc::open(c"#c/pid", 0);
        if pid_fd < 0 {
            return None;
        }
        let mut pid_buf = [0u8; 32];
        let n = libc::read(pid_fd, &mut pid_buf);
        libc::close(pid_fd);
        if n <= 0 {
            return None;
        }
        let pid: u32 = core::str::from_utf8(&pid_buf[..n as usize]).ok()?.trim().parse().ok()?;
        let mut path = [0u8; 32];
        let text = alloc_format_pid(&mut path, pid)?;
        let listing_fd = libc::open(text, 0);
        if listing_fd < 0 {
            return None;
        }
        let mut listing = [0u8; 8192];
        let mut done = 0usize;
        loop {
            let n = libc::read(listing_fd, &mut listing[done..]);
            if n < 0 {
                libc::close(listing_fd);
                return None;
            }
            if n == 0 {
                break;
            }
            done += n as usize;
            if done == listing.len() {
                break;
            }
        }
        libc::close(listing_fd);
        fd_listing_dev_letter(&listing[..done], fd)
    }

    /// "#p/<pid>/fd" as a C string in `buf`, without alloc.
    fn alloc_format_pid(buf: &mut [u8; 32], pid: u32) -> Option<&CStr> {
        let mut digits = [0u8; 10];
        let mut value = pid;
        let mut count = 0;
        loop {
            digits[count] = b'0' + (value % 10) as u8;
            count += 1;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        let mut at = 0;
        for &b in b"#p/" {
            buf[at] = b;
            at += 1;
        }
        for i in (0..count).rev() {
            buf[at] = digits[i];
            at += 1;
        }
        for &b in b"/fd\0" {
            buf[at] = b;
            at += 1;
        }
        CStr::from_bytes_until_nul(&buf[..at]).ok()
    }

    /// Refuse an O_NONBLOCK open of a file that may block, before
    /// opening it: opening a device can have side effects (a tab
    /// created, a pipe rendezvous), so the check stats first and
    /// touches nothing on refusal. The stat type is only a
    /// screen — a server can claim '/' — so finish_open verifies
    /// the opened channel's kernel device letter before the fd
    /// is the caller's; a mounted file claiming a regular tree
    /// is closed and refused there, before any read can block.
    /// A missing file that may be created is checked by its
    /// parent directory's tree. Any other stat failure refuses
    /// too: proceeding would open first and ask later, which is
    /// exactly the side effect this check exists to prevent.
    fn check_nonblocking(path: &CStr, plan: &super::OpenPlan) -> Result<(), c_int> {
        if !plan.nonblocking {
            return Ok(());
        }
        match path_fields(path) {
            Some(fields) => {
                if nonblocking_supported(fields.dev) {
                    Ok(())
                } else {
                    Err(ENOSYS)
                }
            }
            None if crate::native::errno_value() == super::ENOENT && plan.create_if_missing => {
                let Ok(text) = path.to_str() else {
                    return Err(ENOSYS);
                };
                let parent = parent_path(text);
                // A parent path with a NUL cannot occur: it is a
                // prefix of the NUL-terminated path itself.
                let mut buf = [0u8; 1024];
                if parent.len() >= buf.len() {
                    return Err(ENOSYS);
                }
                buf[..parent.len()].copy_from_slice(parent.as_bytes());
                let Ok(parent) = CStr::from_bytes_until_nul(&buf[..=parent.len()]) else {
                    return Err(ENOSYS);
                };
                match path_fields(parent) {
                    Some(fields) if nonblocking_supported(fields.dev) => Ok(()),
                    Some(_) => Err(ENOSYS),
                    None => Err(crate::native::errno_value()),
                }
            }
            None => Err(crate::native::errno_value()),
        }
    }

    /// The checks every successful open/create passes before the
    /// fd is the caller's: O_NONBLOCK re-checked on the opened
    /// file itself (the name could have been replaced since the
    /// pre-check), O_DIRECTORY enforced, per-fd flags tracked.
    /// A failed check closes the fd and reports the error.
    fn finish_open(fd: c_int, plan: &super::OpenPlan) -> c_int {
        if plan.nonblocking && !kernel_dev_letter(fd).is_some_and(nonblocking_supported) {
            // The kernel letter decides, not the stat type a 9P
            // server supplied: a mounted file claiming '/' or a
            // directory mode is refused here, unread.
            libc::close(fd);
            return fail(ENOSYS, -1);
        }
        if plan.want_directory {
            match fd_fields(fd) {
                Some(fields) => {
                    if plan.want_directory && fields.mode & libc::DMDIR == 0 {
                        libc::close(fd);
                        return fail(ENOTDIR, -1);
                    }
                }
                None => {
                    let error = crate::native::errno_value();
                    libc::close(fd);
                    return fail(error, -1);
                }
            }
        }
        match track_open(fd, plan) {
            Ok(fd) => fd,
            Err(error) => fail(error, -1),
        }
    }

    /// # Safety
    /// `path` is a NUL-terminated string; with O_CREAT the caller
    /// passes a mode argument, as POSIX requires.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn open(path: *const c_char, flags: c_int, mut args: ...) -> c_int {
        if path.is_null() {
            return fail(EINVAL, -1);
        }
        // SAFETY: caller contract above.
        let path = unsafe { CStr::from_ptr(path) };
        let plan = match plan_open(flags) {
            Ok(plan) => plan,
            Err(error) => return fail(error, -1),
        };
        if let Err(error) = check_nonblocking(path, &plan) {
            return fail(error, -1);
        }
        // O_PATH/O_DIRECTORY on a directory: Plan 9 opens a
        // directory OREAD; finish_open enforces the directory
        // part honestly.
        let mut fd = libc::open(path, plan.plan9_mode);
        if fd < 0 && plan.create_if_missing {
            let mut probe = Stat { st_mode: 0, st_size: 0, st_atime: 0, st_mtime: 0, st_ino: 0 };
            if stat_record(path, &mut probe) == 0 {
                // Exists but open failed (permission): report that,
                // do not truncate it through create.
                return fail(EACCES, -1);
            }
            if crate::native::errno_value() != super::ENOENT {
                return -1;
            }
            // SAFETY: O_CREAT caller passes the mode (contract).
            let mode: c_uint = unsafe { args.next_arg() };
            // create_mode keeps OCEXEC: masking to the access
            // alone leaked freshly created descriptors across
            // exec, where opening an existing file preserved it.
            fd = libc::create(path, plan.create_mode, mode & 0o777);
            if fd < 0 {
                return fail_from_errstr(-1);
            }
            return finish_open(fd, &plan);
        }
        if fd < 0 {
            return fail_from_errstr(-1);
        }
        finish_open(fd, &plan)
    }

    #[unsafe(no_mangle)]
    extern "C" fn close(fd: c_int) -> c_int {
        // SAFETY: single-threaded ABI.
        unsafe {
            set_fd_flag(&raw mut APPEND_FDS, fd, false);
            set_fd_flag(&raw mut PATH_ONLY_FDS, fd, false);
            set_fd_flag(&raw mut NONBLOCK_FDS, fd, false);
            set_group(fd, 0);
        }
        if libc::close(fd) < 0 { fail_from_errstr(-1) } else { 0 }
    }

    /// # Safety
    /// `buf` describes `count` writable bytes.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize {
        if buf.is_null() && count > 0 {
            return fail(EINVAL, -1);
        }
        // SAFETY: single-threaded ABI.
        if unsafe { fd_flag(&raw mut PATH_ONLY_FDS, fd) } {
            return fail(EBADF, -1);
        }
        // SAFETY: caller contract above; pread_raw forms no slice.
        let n = unsafe { libc::pread_raw(fd, buf.cast(), count, -1) };
        if n < 0 { fail_from_errstr(-1) } else { n }
    }

    /// # Safety
    /// `buf` describes `count` readable bytes.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn write(fd: c_int, buf: *const c_void, count: usize) -> isize {
        if buf.is_null() && count > 0 {
            return fail(EINVAL, -1);
        }
        // SAFETY: single-threaded ABI.
        if unsafe { fd_flag(&raw mut PATH_ONLY_FDS, fd) } {
            return fail(EBADF, -1);
        }
        // SAFETY: single-threaded ABI.
        if unsafe { fd_flag(&raw mut APPEND_FDS, fd) } && lseek(fd, 0, 2) < 0 {
            return -1;
        }
        // SAFETY: caller contract above; pwrite_raw forms no slice.
        let n = unsafe { libc::pwrite_raw(fd, buf.cast(), count, -1) };
        if n < 0 { fail_from_errstr(-1) } else { n }
    }

    #[unsafe(no_mangle)]
    extern "C" fn lseek(fd: c_int, offset: c_long, whence: c_int) -> c_long {
        // SEEK_SET/CUR/END are 0/1/2, Plan 9 seek's kinds likewise.
        // SEEK_END uses the live fstat length, as stdio does: the
        // channel's open-time length may be stale after writes.
        let result = if whence == 2 {
            let mut record = [0; 8192];
            let n = libc::fstat(fd, &mut record);
            if n <= 0 || n as usize > record.len() {
                return fail_from_errstr(-1);
            }
            match libc::stat_length(&record[..n as usize])
                .and_then(|length| i64::try_from(length).ok())
                .and_then(|length| length.checked_add(offset))
                .filter(|&pos| pos >= 0)
            {
                Some(pos) => libc::seek(fd, pos, 0),
                None => return fail(EINVAL, -1),
            }
        } else if whence == 0 || whence == 1 {
            libc::seek(fd, offset, whence)
        } else {
            return fail(EINVAL, -1);
        };
        if result < 0 { fail_from_errstr(-1) } else { result }
    }

    /// Carry the per-fd flags cabi tracks from `from` to its dup
    /// `to`, as dup shares the open file description they belong
    /// to. A dup beyond the table loses them, as an open there
    /// would have refused them.
    fn copy_fd_flags(from: c_int, to: c_int) {
        // SAFETY: single-threaded ABI.
        unsafe {
            let append = fd_flag(&raw mut APPEND_FDS, from);
            let path_only = fd_flag(&raw mut PATH_ONLY_FDS, from);
            let nonblocking = fd_flag(&raw mut NONBLOCK_FDS, from);
            set_fd_flag(&raw mut APPEND_FDS, to, append);
            set_fd_flag(&raw mut PATH_ONLY_FDS, to, path_only);
            set_fd_flag(&raw mut NONBLOCK_FDS, to, nonblocking);
            set_group(to, group_of(from));
        }
    }

    #[unsafe(no_mangle)]
    extern "C" fn dup(fd: c_int) -> c_int {
        let result = libc::dup(fd, -1);
        if result < 0 {
            return fail_from_errstr(-1);
        }
        copy_fd_flags(fd, result);
        result
    }

    #[unsafe(no_mangle)]
    extern "C" fn dup2(old: c_int, new: c_int) -> c_int {
        if old == new {
            // POSIX: dup2 to itself succeeds if old is open.
            let mut record = [0; 8192];
            return if libc::fstat(old, &mut record) > 0 { new } else { fail(EBADF, -1) };
        }
        let result = libc::dup(old, new);
        if result < 0 {
            return fail_from_errstr(-1);
        }
        copy_fd_flags(old, result);
        result
    }

    /// # Safety
    /// `out` is a writable struct stat.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn stat(path: *const c_char, out: *mut Stat) -> c_int {
        if path.is_null() || out.is_null() {
            return fail(EINVAL, -1);
        }
        // SAFETY: caller contract above.
        stat_record(unsafe { CStr::from_ptr(path) }, out)
    }

    /// # Safety
    /// `out` is a writable struct stat. Plan 9 has no symlinks, so
    /// lstat is stat.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn lstat(path: *const c_char, out: *mut Stat) -> c_int {
        // SAFETY: same contract as stat.
        unsafe { stat(path, out) }
    }

    /// # Safety
    /// `out` is a writable struct stat.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn fstat(fd: c_int, out: *mut Stat) -> c_int {
        if out.is_null() {
            return fail(EINVAL, -1);
        }
        let mut record = [0; 8192];
        let n = libc::fstat(fd, &mut record);
        if n <= 0 || n as usize > record.len() {
            return fail_from_errstr(-1);
        }
        if fill_stat(&record[..n as usize], out) { 0 } else { fail(EIO, -1) }
    }

    #[unsafe(no_mangle)]
    extern "C" fn ftruncate(fd: c_int, length: c_long) -> c_int {
        if length < 0 {
            return fail(EINVAL, -1);
        }
        // Plan 9 truncates through fwstat's length field; whether a
        // given file tree honours growing is the tree's answer.
        let record = libc::nulldir_length(length as u64);
        if libc::fwstat(fd, &record) < 0 { fail_from_errstr(-1) } else { 0 }
    }

    #[unsafe(no_mangle)]
    extern "C" fn fchmod(fd: c_int, mode: c_uint) -> c_int {
        let record = libc::nulldir(mode & 0o777);
        if libc::fwstat(fd, &record) < 0 { fail_from_errstr(-1) } else { 0 }
    }

    /// # Safety
    /// `path` is a NUL-terminated string.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn unlink(path: *const c_char) -> c_int {
        if path.is_null() {
            return fail(EINVAL, -1);
        }
        // Plan 9 remove removes files and empty directories alike;
        // POSIX unlink refuses directories, so check first.
        let mut st = Stat { st_mode: 0, st_size: 0, st_atime: 0, st_mtime: 0, st_ino: 0 };
        // SAFETY: caller contract above; st is a live local.
        if unsafe { stat(path, &mut st) } == 0 && st.st_mode & S_IFDIR != 0 {
            return fail(EISDIR, -1);
        }
        // SAFETY: caller contract above.
        if libc::remove(unsafe { CStr::from_ptr(path) }) < 0 { fail_from_errstr(-1) } else { 0 }
    }

    #[unsafe(no_mangle)]
    extern "C" fn usleep(microseconds: c_uint) -> c_int {
        // Plan 9 sleep is millisecond-granular; round up so the
        // caller sleeps at least as long as it asked.
        let ms = (microseconds as i64 + 999) / 1000;
        if libc::sleep(ms) < 0 { fail_from_errstr(-1) } else { 0 }
    }

    /// Fill `buf` from the native secure random device
    /// (#c/random via libc::secure_random, #174/#201): 0 on
    /// success, -1 with errno ENOSYS if entropy is unavailable.
    /// Never a predictable substitute; on failure libc zeroes
    /// the buffer rather than return partial entropy.
    ///
    /// # Safety
    /// `buf` describes `len` writable bytes.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn r9_secure_random(buf: *mut c_void, len: usize) -> c_int {
        if buf.is_null() && len > 0 {
            return fail(EINVAL, -1);
        }
        // SAFETY: caller contract above.
        let slice = unsafe { core::slice::from_raw_parts_mut(buf.cast::<u8>(), len) };
        if libc::secure_random(slice) { 0 } else { fail(ENOSYS, -1) }
    }

    /// fcntl subset: F_GETFL reports the tracked O_APPEND/
    /// O_NONBLOCK flags, F_SETFL sets or clears them on every
    /// alias of the open description (setting O_NONBLOCK only
    /// where the kernel device letter proves I/O cannot block,
    /// else ENOSYS). F_GETFD/F_SETFD are ENOSYS: OCEXEC is
    /// chosen at open/create and the kernel offers no
    /// per-descriptor query or change, so reporting or accepting
    /// a value would pretend a protection that may not exist.
    /// Descriptor validity and device letter come from
    /// #p/<pid>/fd, not fstat: some valid devices (the console)
    /// have no stat, and a mounted file's stat type is the
    /// server's claim, not the kernel's.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn fcntl(fd: c_int, command: c_int, mut args: ...) -> c_int {
        const F_GETFD: c_int = 1;
        const F_SETFD: c_int = 2;
        const F_GETFL: c_int = 3;
        const F_SETFL: c_int = 4;
        let Some(letter) = kernel_dev_letter(fd) else {
            return fail(EBADF, -1);
        };
        match command {
            F_GETFL => {
                let mut flags = 0;
                // SAFETY: single-threaded ABI.
                unsafe {
                    if fd_flag(&raw mut APPEND_FDS, fd) {
                        flags |= super::O_APPEND;
                    }
                    if fd_flag(&raw mut NONBLOCK_FDS, fd) {
                        flags |= super::O_NONBLOCK;
                    }
                }
                flags
            }
            F_GETFD | F_SETFD => fail(ENOSYS, -1),
            F_SETFL => {
                // SAFETY: F_SETFL caller passes the flags argument.
                let flags: c_int = unsafe { args.next_arg() };
                let nonblocking = flags & super::O_NONBLOCK != 0;
                if nonblocking && !nonblocking_supported(letter) {
                    return fail(ENOSYS, -1);
                }
                // SAFETY: single-threaded ABI. Update every alias
                // in fd's open-description group; an untracked fd
                // (group 0, beyond the table) updates only itself
                // if it is in the table at all.
                unsafe {
                    let group = group_of(fd);
                    for i in 0..FD_TABLE {
                        let in_group = if group != 0 {
                            group_of(i as c_int) == group
                        } else {
                            i as c_int == fd
                        };
                        if in_group {
                            set_fd_flag(
                                &raw mut APPEND_FDS,
                                i as c_int,
                                flags & super::O_APPEND != 0,
                            );
                            set_fd_flag(&raw mut NONBLOCK_FDS, i as c_int, nonblocking);
                        }
                    }
                }
                0
            }
            _ => fail(EINVAL, -1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_open_translates_access_trunc_cloexec() {
        // O_RDWR | O_CREAT | O_TRUNC | O_CLOEXEC -> ORDWR|OTRUNC|OCEXEC
        // for open, and ORDWR|OCEXEC for create: OCEXEC survives
        // creation, OTRUNC does not need to.
        let plan = plan_open(2 | O_CREAT | O_TRUNC | O_CLOEXEC).unwrap();
        assert_eq!(plan.plan9_mode, 2 | 16 | 32);
        assert_eq!(plan.create_mode, 2 | 32);
        assert!(plan.create_if_missing);
        // Without O_CLOEXEC the create mode is the access alone.
        assert_eq!(plan_open(1 | O_CREAT).unwrap().create_mode, 1);
        assert_eq!(plan_open(0).unwrap().plan9_mode, 0);
    }

    #[test]
    fn plan_open_refuses_exclusive_create_and_bad_access() {
        // MustBeNew is ENOSYS in every combination, including the
        // destructive O_TRUNC one, and O_EXCL alone is EINVAL.
        assert_eq!(plan_open(O_CREAT | O_EXCL | 1), Err(38));
        assert_eq!(plan_open(O_CREAT | O_EXCL | O_TRUNC | 1), Err(38));
        assert_eq!(plan_open(O_CREAT | O_EXCL | O_CLOEXEC | 2), Err(38));
        assert_eq!(plan_open(O_EXCL), Err(22));
        assert_eq!(plan_open(3), Err(22));
        assert_eq!(plan_open(O_TRUNC), Err(22));
    }

    #[test]
    fn nonblocking_only_where_it_cannot_block() {
        // The upstream regular-file opener's flags plan fine.
        let plan = plan_open(O_NONBLOCK | O_CLOEXEC).unwrap();
        assert!(plan.nonblocking);
        // Only the kernel's seekable trees accept it; every
        // other device — console, pipe, and a mount, whatever
        // directory mode or type its server claimed — refuses.
        assert!(nonblocking_supported(b'/' as u16));
        assert!(nonblocking_supported(b'e' as u16));
        assert!(!nonblocking_supported(b'c' as u16));
        assert!(!nonblocking_supported(b'|' as u16));
        assert!(!nonblocking_supported(b'M' as u16));
        // The kernel letter comes from the fd listing, where a
        // mounted file is 'M' even if its stat claimed '/'.
        let listing = b"  0 r  c 0000000000000000 00        0\n  5 rw M 0000000000000001 00       12\n  6 r  / 0000000000000002 00        0\n";
        assert_eq!(fd_listing_dev_letter(listing, 5), Some(b'M' as u16));
        assert_eq!(fd_listing_dev_letter(listing, 6), Some(b'/' as u16));
        assert_eq!(fd_listing_dev_letter(listing, 7), None);
        assert_eq!(parent_path("/bin/akhello"), "/bin");
        assert_eq!(parent_path("/akhello"), "/");
        assert_eq!(parent_path("akhello"), ".");
        assert_eq!(parent_path("/env/akhello-libcore"), "/env");
    }

    #[test]
    fn errno_mapping_reads_r9_name_errors() {
        assert_eq!(errno_from_errstr(b"'/nope' file does not exist"), ENOENT);
        assert_eq!(errno_from_errstr(b"permission denied"), EACCES);
        assert_eq!(errno_from_errstr(b"'/env/x' not supported"), 38);
        assert_eq!(errno_from_errstr(b"fd out of range or not open"), 9);
        assert_eq!(errno_from_errstr(b"something else"), 5);
    }
}
