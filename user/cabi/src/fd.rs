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
//! is likewise non-atomic against a concurrent creator, so
//! O_CREAT without O_EXCL is not a safe-create guarantee
//! either — exclusion is ENOSYS, never approximated.
//! O_NONBLOCK becomes the kernel's ONONBLOCK: the kernel
//! honours it only where it is vacuous (its own seekable
//! regular trees, boot and environment, whose reads and
//! writes never block — as POSIX says O_NONBLOCK has no
//! effect on regular files) and refuses it before any device
//! open, create or truncation, and before crossing into a
//! mounted tree, everywhere else. That ordering is the
//! kernel's, because no user-space stat-then-open can prove
//! it: a 9P server supplies the stat record and can claim a
//! regular tree for a file whose open rendezvouses or whose
//! truncation would destroy data before a post-open check
//! could refuse. flock is ENOSYS (in the libcore
//! shim); O_NOFOLLOW is a no-op (namespaces have no symlinks).
//! O_APPEND becomes the kernel's OAPPEND for the same reason
//! O_NONBLOCK does: appending is selecting the file's live
//! end and writing there as one operation, and no user-space
//! seek to the end followed by a write can promise that
//! across processes — two appenders, each with the file open
//! independently (fork shares the environment group, so the
//! same /env file is one file to both), can both select the
//! same end and one overwrites the other while both report
//! success. The kernel honours OAPPEND only where the
//! atomicity is the device's to give (the environment tree,
//! whose write holds the group lock across selecting the end
//! and writing, and the offset-ignoring console and pipe)
//! and refuses it before any device open, create or
//! truncation, and before crossing into a mounted tree,
//! everywhere else: a 9P server cannot be made to
//! select-and-write atomically. F_SETFL toggles the same
//! kernel flag through fdctl, so dup aliases share it as
//! they share the channel, and F_GETFL reads it back from
//! the kernel's #d metadata — there is no user-space mirror
//! to diverge.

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
    /// The POSIX access mode (O_RDONLY/O_WRONLY/O_RDWR), for
    /// fcntl F_GETFL to report back.
    pub access: i32,
}

pub(super) fn plan_open(flags: i32) -> Result<OpenPlan, i32> {
    // Plan 9 constants (sys crate values, spelled out so this
    // module stays host-testable without the target-only runtime).
    const OREAD: u32 = 0;
    const OWRITE: u32 = 1;
    const ORDWR: u32 = 2;
    const OTRUNC: u32 = 16;
    const OCEXEC: u32 = 32;
    const ONONBLOCK: u32 = 256;
    const OAPPEND: u32 = 512;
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
    if flags & O_DIRECTORY != 0 && access != OREAD {
        // A directory cannot be opened for writing (POSIX
        // EISDIR). Refusing in the plan, before any open, is
        // what makes O_DIRECTORY|O_TRUNC safe: the truncating
        // open never reaches a regular file it would then
        // reject as ENOTDIR with its contents already gone.
        // O_PATH does not exempt it: forwarding OTRUNC with a
        // path-only open would truncate before rejecting.
        return Err(EISDIR);
    }
    if flags & O_PATH != 0
        && flags & (O_CREAT | O_TRUNC | O_APPEND) != 0
    {
        // A path-only descriptor creates, truncates and
        // appends nothing; combinations asking it to are
        // refused before touching anything rather than
        // forwarded to a device open that might.
        return Err(EINVAL);
    }
    if flags & O_CREAT != 0 && flags & O_DIRECTORY != 0 {
        // Creating a directory is mkdir's job; O_CREAT here
        // would create a regular file and then reject it as
        // ENOTDIR, leaving it behind. Refuse before touch.
        return Err(EINVAL);
    }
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
    if flags & O_NONBLOCK != 0 {
        // The kernel's ONONBLOCK, checked by name resolution
        // before any side effect (see the module note).
        plan9_mode |= ONONBLOCK;
    }
    if flags & O_APPEND != 0 {
        // The kernel's OAPPEND, likewise: name resolution
        // refuses a tree that cannot append atomically
        // before opening, creating or truncating anything.
        plan9_mode |= OAPPEND;
    }
    Ok(OpenPlan {
        plan9_mode,
        create_mode: plan9_mode & (3 | OCEXEC | ONONBLOCK | OAPPEND),
        create_if_missing: flags & O_CREAT != 0,
        want_directory: flags & O_DIRECTORY != 0,
        append: flags & O_APPEND != 0,
        path_only: flags & O_PATH != 0,
        nonblocking: flags & O_NONBLOCK != 0,
        access: flags & O_ACCMODE,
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
/// The letter must be the kernel's, read from #p/<pid>/fd,
/// never a stat record's type field: a 9P server supplies
/// that field and can claim '/' or DMDIR for a file whose
/// reads rendezvous. For opens the kernel itself enforces
/// this during name resolution (ONONBLOCK); this predicate
/// is for F_SETFL on an already-open descriptor. Decided
/// purely so it is host-testable.
pub(super) fn nonblocking_supported(dev: u16) -> bool {
    dev == b'/' as u16 || dev == b'e' as u16
}

/// What the kernel's fd listing proves about one descriptor:
/// its access mode, its channel's device letter, and its qid
/// kind (QTDIR for a directory).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FdInfo {
    pub access: i32,
    pub dev: u16,
    pub is_dir: bool,
}

/// Parse one #p/<pid>/fd listing (port/src/devproc.rs
/// procfdprint: fd, mode, kernel device letter, qid path, qid
/// kind, offset) for `fd`'s entry. The mode field is "r ",
/// " w" or "rw" as fdprint writes it, so splitting on spaces
/// leaves "r", "w" or "rw". Pure, host-testable.
pub(super) fn fd_listing_info(listing: &[u8], fd: i32) -> Option<FdInfo> {
    for line in listing.split(|&b| b == b'\n') {
        let mut fields = line.split(|&b| b == b' ').filter(|f| !f.is_empty());
        let Some(number) = fields.next() else { continue };
        let Ok(number) = core::str::from_utf8(number) else { continue };
        if number.parse::<i32>() != Ok(fd) {
            continue;
        }
        let access = match fields.next()? {
            b"r" => 0,
            b"w" => 1,
            b"rw" => 2,
            _ => return None,
        };
        let letter = fields.next()?;
        if letter.len() != 1 {
            return None;
        }
        let _qid_path = fields.next()?;
        let kind = core::str::from_utf8(fields.next()?).ok()?;
        let kind = u8::from_str_radix(kind, 16).ok()?;
        return Some(FdInfo { access, dev: letter[0] as u16, is_dir: kind & 0x80 != 0 });
    }
    None
}

/// The access mode a #d/<fd> stat record's permission bits
/// encode (port/src/devdup.rs dupgen: 0400 read, 0200 write,
/// 0600 both), or none for anything else. Statting #d/<fd>
/// allocates no descriptor, so it proves a descriptor open —
/// and its access — even when the table is full, and a closed
/// descriptor cannot be mistaken for the lookup's own, as an
/// opened listing reusing its number could. Pure.
pub(super) fn access_from_dup_mode(mode: u32) -> Option<i32> {
    match mode & 0o777 {
        0o400 => Some(0),
        0o200 => Some(1),
        0o600 => Some(2),
        _ => None,
    }
}

/// Whether a #d/<fd> stat record's mode carries the
/// close-on-exec bit devdup sets from the channel's CCEXEC.
pub(super) fn cloexec_from_dup_mode(mode: u32) -> bool {
    mode & 0o1000 != 0
}

/// Whether a #d/<fd> stat record's mode carries the append
/// bit devdup sets from the channel's OAPPEND flag, so
/// F_GETFL reports the kernel's append state.
pub(super) fn append_from_dup_mode(mode: u32) -> bool {
    mode & 0o2000 != 0
}

/// Whether ftruncate may issue its fwstat length change:
/// only a descriptor the kernel proves open for writing
/// (access 1 or 2 from #d metadata) and that is not
/// path-only. Plan 9 metadata operations do not enforce
/// POSIX truncate restrictions — a mounted tree that
/// honours length changes would truncate through a
/// read-only descriptor — so the proof comes first, and
/// unknown access metadata rejects rather than guesses.
/// EBADF, as POSIX gives a descriptor not open for
/// writing. Pure, host-testable.
pub(super) fn ftruncate_gate(access: Option<i32>, path_only: bool) -> Result<(), i32> {
    match access {
        Some(1 | 2) if !path_only => Ok(()),
        _ => Err(9), // EBADF
    }
}

/// Whether fchmod may issue its fwstat mode change: any
/// descriptor the kernel proves open, read-only included
/// (POSIX allows fchmod on a read-only descriptor where
/// the tree permits), but never a path-only one — an
/// O_PATH descriptor must not mutate metadata, and on
/// #p/<pid>/status the fwstat would reach devproc's
/// procmode change. Unknown access metadata rejects.
/// Pure, host-testable.
pub(super) fn fchmod_gate(access: Option<i32>, path_only: bool) -> Result<(), i32> {
    match access {
        Some(_) if !path_only => Ok(()),
        _ => Err(9), // EBADF
    }
}

// The Plan 9 error-string to errno mapping is stdio's
// (stdio::errno_from_errstr), shared so the fd surface and
// fopen report the same refusal the same way.
pub(super) use crate::stdio::errno_from_errstr;

#[cfg(target_os = "none")]
mod native {
    use super::{
        EACCES, EISDIR, FdInfo, access_from_dup_mode, append_from_dup_mode,
        errno_from_errstr, fchmod_gate, fd_listing_info, ftruncate_gate, nonblocking_supported,
        plan_open,
    };
    use crate::native::{EBADF, EINVAL, EIO, ENOSYS, set_errno};
    use core::ffi::{CStr, c_char, c_int, c_long, c_uint, c_void};

    const ENOTDIR: i32 = 20;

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

    // O_PATH and O_NONBLOCK have no Plan 9 fd mode, so cabi
    // tracks them per fd (single-threaded ABI): path-only fds
    // refuse read/write, and nonblocking is reported by fcntl
    // F_GETFL for the regular files and directories it was
    // accepted on (their I/O never blocks, so no EAGAIN path
    // is needed). O_APPEND is not tracked: it is the kernel's
    // OAPPEND channel flag, set at open/create, toggled by
    // fdctl at F_SETFL, and read back from #d metadata, so it
    // cannot diverge from what writes actually do. Fds beyond
    // the table refuse the tracked flags with ENOSYS at open.
    const FD_TABLE: usize = 256;
    static mut PATH_ONLY_FDS: [bool; FD_TABLE] = [false; FD_TABLE];
    static mut NONBLOCK_FDS: [bool; FD_TABLE] = [false; FD_TABLE];
    static mut ACCESS_FDS: [i8; FD_TABLE] = [-1; FD_TABLE];
    // Open-description groups: dup aliases share one group, and
    // F_SETFL updates every fd in it, so mutable status flags
    // cannot diverge between aliases of one description.
    static mut GROUP_FDS: [u32; FD_TABLE] = [0; FD_TABLE];
    static mut NEXT_GROUP: u32 = 1;

    fn in_table(fd: c_int) -> bool {
        (0..FD_TABLE as c_int).contains(&fd)
    }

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
    // SAFETY: as fd_flag above.
    unsafe fn access_of(fd: c_int) -> i8 {
        let table: *const [i8; FD_TABLE] = &raw const ACCESS_FDS;
        usize::try_from(fd).ok().and_then(|i| unsafe { (*table).get(i) }).copied().unwrap_or(-1)
    }
    unsafe fn set_access(fd: c_int, access: i8) {
        let table: *mut [i8; FD_TABLE] = &raw mut ACCESS_FDS;
        if let Ok(i) = usize::try_from(fd)
            && let Some(slot) = unsafe { (*table).get_mut(i) }
        {
            *slot = access;
        }
    }

    /// Forget every tracked flag for `fd`. Called by cabi close
    /// and by stdio fclose, so a reused descriptor number never
    /// inherits path/nonblock state from its previous file.
    /// (Append needs no forgetting: it is the kernel channel's
    /// flag and dies with the channel.) A descriptor closed
    /// behind cabi's back (a direct native close) can still
    /// leave stale status flags; the O_NONBLOCK capability
    /// proof never rests on them — it is read fresh from the
    /// kernel's #d metadata.
    pub fn forget_fd(fd: c_int) {
        // SAFETY: single-threaded ABI.
        unsafe {
            set_fd_flag(&raw mut PATH_ONLY_FDS, fd, false);
            set_fd_flag(&raw mut NONBLOCK_FDS, fd, false);
            set_access(fd, -1);
            set_group(fd, 0);
        }
    }

    /// Record a descriptor stdio opened, so its flags live in
    /// the same lifecycle as an open() descriptor: F_SETFL on
    /// fileno(stream) is tracked, and fclose forgets it before
    /// the number can be reused.
    pub fn track_stdio_fd(fd: c_int, access: i32) {
        forget_fd(fd);
        // SAFETY: single-threaded ABI.
        unsafe {
            set_access(fd, access as i8);
            set_group(fd, NEXT_GROUP);
            NEXT_GROUP = NEXT_GROUP.wrapping_add(1).max(1);
        }
    }

    /// The tracked O_PATH state of `fd`: a path-only
    /// descriptor is not open for I/O, so every transfer or
    /// position operation on it refuses EBADF — read/write
    /// and lseek here, fread/fwrite/fseek/ftell in stdio,
    /// which consults this before any native transfer,
    /// because dup2 can put a path-only descriptor under a
    /// live FILE. fstat, fcntl, dup and close remain
    /// available, as on Linux.
    pub fn path_only_flag(fd: c_int) -> bool {
        // SAFETY: single-threaded ABI.
        unsafe { fd_flag(&raw mut PATH_ONLY_FDS, fd) }
    }

    fn track_open(fd: c_int, plan: &super::OpenPlan) -> Result<c_int, c_int> {
        if (plan.path_only || plan.nonblocking) && !in_table(fd) {
            libc::close(fd);
            return Err(ENOSYS);
        }
        forget_fd(fd);
        // SAFETY: single-threaded ABI, statics only touched here.
        unsafe {
            set_fd_flag(&raw mut PATH_ONLY_FDS, fd, plan.path_only);
            set_fd_flag(&raw mut NONBLOCK_FDS, fd, plan.nonblocking);
            set_access(fd, plan.access as i8);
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

    /// What the kernel proves about the channel on `fd`, from
    /// #p/<pid>/fd: devproc prints chan.dev().dc(), which for a
    /// mounted file is 'M' whatever type the 9P server claimed
    /// in its stat record. None if the listing cannot be read
    /// (no spare descriptor when the table is full), has no
    /// such fd, or the lookup's own descriptor reused `fd`'s
    /// number — in which case `fd` was closed and the listing
    /// entry is the lookup itself, not proof of anything.
    fn kernel_fd_info(fd: c_int) -> Option<FdInfo> {
        // Our pid from #c/pid (direct # names do not cross mounts).
        let pid_fd = libc::open(c"#c/pid", 0);
        if pid_fd < 0 {
            return None;
        }
        if pid_fd == fd {
            libc::close(pid_fd);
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
        if listing_fd == fd {
            libc::close(listing_fd);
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
        fd_listing_info(&listing[..done], fd)
    }

    /// The access mode, kernel device letter, close-on-exec
    /// and append state of the open descriptor `fd`, proven
    /// by statting #d/<fd>: that allocates no descriptor, so
    /// it works with a full table, a closed low descriptor
    /// cannot be confused with the lookup's own, and the
    /// letter is the channel's own (a mounted file is 'M'),
    /// never a server's claim and never a cached stat. None
    /// if `fd` is not open.
    fn dup_info(fd: c_int) -> Option<(i32, u16, bool, bool)> {
        if fd < 0 {
            return None;
        }
        // "#d/<fd>" without alloc.
        let mut buf = [0u8; 16];
        let mut digits = [0u8; 10];
        let mut value = fd as u32;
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
        for &b in b"#d/" {
            buf[at] = b;
            at += 1;
        }
        for i in (0..count).rev() {
            buf[at] = digits[i];
            at += 1;
        }
        buf[at] = 0;
        let path = CStr::from_bytes_until_nul(&buf[..=at]).ok()?;
        let mut record = [0; 8192];
        let n = libc::stat(path, &mut record);
        if n <= 0 || n as usize > record.len() {
            return None;
        }
        let fields = libc::stat_fields(&record[..n as usize])?;
        Some((
            access_from_dup_mode(fields.mode)?,
            fields.dev,
            super::cloexec_from_dup_mode(fields.mode),
            append_from_dup_mode(fields.mode),
        ))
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

    /// The checks every successful open/create passes before
    /// the fd is the caller's: O_DIRECTORY enforced on the
    /// opened channel itself (its qid kind from the kernel
    /// listing, or its stat mode where it has one — a device
    /// with no stat, like the console tree, is not a
    /// directory the caller can have), per-fd flags tracked.
    /// O_NONBLOCK needs no re-check here: the kernel refused
    /// it during name resolution, before any side effect, or
    /// the channel is a seekable tree. A failed check closes
    /// the fd and reports the error; nothing was truncated,
    /// because a writing O_DIRECTORY open is refused in the
    /// plan before any open.
    fn finish_open(fd: c_int, plan: &super::OpenPlan) -> c_int {
        if plan.want_directory {
            let is_dir = match kernel_fd_info(fd) {
                Some(info) => info.is_dir,
                // No spare descriptor for a listing (this open
                // took the final slot): the stat mode decides,
                // and a channel with neither proof is refused
                // rather than waved through.
                None => match fd_fields(fd) {
                    Some(fields) => fields.mode & libc::DMDIR != 0,
                    None => false,
                },
            };
            if !is_dir {
                libc::close(fd);
                return fail(ENOTDIR, -1);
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
        // O_NONBLOCK and O_APPEND are the kernel's ONONBLOCK
        // and OAPPEND in plan9_mode: name resolution refuses
        // a blocking, mounted or non-appending target before
        // opening, creating or truncating anything.
        // O_PATH/O_DIRECTORY on a directory: Plan 9 opens a
        // directory OREAD; finish_open enforces the directory
        // part honestly.
        let mut fd = libc::open(path, plan.plan9_mode);
        if fd < 0 && (plan.nonblocking || plan.append) {
            // A nonblocking or append open stays kernel-proven
            // end to end: no ordinary stat probe, which is
            // itself an RPC that can rendezvous if the
            // namespace changed under it, and no create
            // fallback over an existing file the kernel just
            // refused (which would report EACCES for what is
            // honestly ENOSYS, or worse, create where append
            // cannot be honoured). Only a kernel-proven
            // ENOENT — the name missing in a kernel tree,
            // since a mounted binding in the way refuses
            // ENOSYS in union order — may fall through to
            // create, and the create carries the same kernel
            // flags, so the kernel re-proves the parent tree
            // before creating anything.
            let mut error = [0; libc::ERRMAX];
            libc::rerrstr(&mut error);
            let n = error.iter().position(|&b| b == 0).unwrap_or(error.len());
            let errno = errno_from_errstr(&error[..n]);
            if errno != super::ENOENT || !plan.create_if_missing {
                return fail(errno, -1);
            }
        } else if fd < 0 && plan.create_if_missing {
            let mut probe = Stat { st_mode: 0, st_size: 0, st_atime: 0, st_mtime: 0, st_ino: 0 };
            if stat_record(path, &mut probe) == 0 {
                // Exists but open failed (permission): report that,
                // do not truncate it through create.
                return fail(EACCES, -1);
            }
            if crate::native::errno_value() != super::ENOENT {
                return -1;
            }
        }
        if fd < 0 && plan.create_if_missing {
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
        forget_fd(fd);
        if libc::close(fd) < 0 { fail_from_errstr(-1) } else { 0 }
    }

    /// # Safety
    /// `buf` describes `count` writable bytes.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize {
        if buf.is_null() && count > 0 {
            return fail(EINVAL, -1);
        }
        if path_only_flag(fd) {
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
        if path_only_flag(fd) {
            return fail(EBADF, -1);
        }
        // No append seek here: on an O_APPEND descriptor the
        // kernel channel appends, selecting the live end and
        // writing under the device lock in one operation. A
        // seek to the end first would be the cross-process
        // race OAPPEND exists to remove.
        // SAFETY: caller contract above; pwrite_raw forms no slice.
        let n = unsafe { libc::pwrite_raw(fd, buf.cast(), count, -1) };
        if n < 0 { fail_from_errstr(-1) } else { n }
    }

    /// # Safety
    /// `buf` describes `count` writable bytes.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn pread(fd: c_int, buf: *mut c_void, count: usize, offset: c_long) -> isize {
        if buf.is_null() && count > 0 {
            return fail(EINVAL, -1);
        }
        if offset < 0 {
            return fail(EINVAL, -1);
        }
        if path_only_flag(fd) {
            return fail(EBADF, -1);
        }
        // Plan 9 pread at an explicit offset does not move the
        // channel offset, which is exactly POSIX pread (#239,
        // LibCore/AnonymousBuffer snapshot).
        // SAFETY: caller contract above; pread_raw forms no slice.
        let n = unsafe { libc::pread_raw(fd, buf.cast(), count, offset) };
        if n < 0 { fail_from_errstr(-1) } else { n }
    }

    /// # Safety
    /// `buf` describes `count` readable bytes.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn pwrite(
        fd: c_int,
        buf: *const c_void,
        count: usize,
        offset: c_long,
    ) -> isize {
        if buf.is_null() && count > 0 {
            return fail(EINVAL, -1);
        }
        if offset < 0 {
            return fail(EINVAL, -1);
        }
        if path_only_flag(fd) {
            return fail(EBADF, -1);
        }
        // SAFETY: caller contract above; pwrite_raw forms no slice.
        let n = unsafe { libc::pwrite_raw(fd, buf.cast(), count, offset) };
        if n < 0 { fail_from_errstr(-1) } else { n }
    }

    #[unsafe(no_mangle)]
    extern "C" fn lseek(fd: c_int, offset: c_long, whence: c_int) -> c_long {
        if path_only_flag(fd) {
            // A path-only descriptor has no I/O position to
            // move or report (Linux: EBADF); refusing here
            // also keeps SEEK_END's fstat from running on it.
            return fail(EBADF, -1);
        }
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

    /// Whether cabi tracks anything for `fd` that a dup beyond
    /// the table would silently drop.
    fn has_tracked_flags(fd: c_int) -> bool {
        // Append is not tracked and needs no carrying: the
        // duplicate shares the channel, append flag included.
        // SAFETY: single-threaded ABI.
        unsafe {
            fd_flag(&raw mut PATH_ONLY_FDS, fd)
                || fd_flag(&raw mut NONBLOCK_FDS, fd)
                || group_of(fd) != 0
        }
    }

    /// Carry the per-fd flags cabi tracks from `from` to its dup
    /// `to`, as dup shares the open file description they belong
    /// to. The target's previous tracking is replaced whole, so
    /// a dup2 over a tracked descriptor cannot leave its flags
    /// behind for the new file.
    fn copy_fd_flags(from: c_int, to: c_int) {
        // SAFETY: single-threaded ABI.
        unsafe {
            let path_only = fd_flag(&raw mut PATH_ONLY_FDS, from);
            let nonblocking = fd_flag(&raw mut NONBLOCK_FDS, from);
            let access = access_of(from);
            let group = group_of(from);
            forget_fd(to);
            set_fd_flag(&raw mut PATH_ONLY_FDS, to, path_only);
            set_fd_flag(&raw mut NONBLOCK_FDS, to, nonblocking);
            set_access(to, access);
            set_group(to, group);
        }
    }

    #[unsafe(no_mangle)]
    extern "C" fn dup(fd: c_int) -> c_int {
        // Fail closed: a failed metadata lookup is not proof
        // of absent close-on-exec. No #d entry means the
        // descriptor is not open.
        let Some((_, _, cloexec, _)) = dup_info(fd) else {
            return fail(EBADF, -1);
        };
        if cloexec {
            // The kernel dup shares the channel, close-on-exec
            // included, so the duplicate would close on exec
            // where POSIX dup must clear FD_CLOEXEC. There is
            // no per-descriptor flag state to clear it in yet,
            // so refuse honestly rather than report a success
            // with the wrong exec semantics.
            return fail(ENOSYS, -1);
        }
        let result = libc::dup(fd, -1);
        if result < 0 {
            return fail_from_errstr(-1);
        }
        if !in_table(result) && has_tracked_flags(fd) {
            // The duplicate would silently lose its
            // path-only or nonblock protection. Refuse it
            // whole rather than hand back a lesser descriptor.
            // (Unreachable while the kernel's NOPEN is below
            // FD_TABLE; the guard is for when it grows.)
            libc::close(result);
            return fail(ENOSYS, -1);
        }
        copy_fd_flags(fd, result);
        result
    }

    #[unsafe(no_mangle)]
    extern "C" fn dup2(old: c_int, new: c_int) -> c_int {
        if old < 0 || new < 0 {
            // Native dup treats -1 as "allocate a descriptor",
            // so a negative POSIX target must refuse here,
            // before the native call can consume a slot the
            // caller believes was never touched.
            return fail(EBADF, -1);
        }
        if old == new {
            // POSIX: dup2 to itself succeeds if old is open.
            // The kernel dup validates the descriptor itself —
            // no fstat, which a valid console descriptor has
            // none of, and no spare descriptor.
            return if libc::dup(old, old) == old { new } else { fail(EBADF, -1) };
        }
        let Some((_, _, cloexec, _)) = dup_info(old) else {
            return fail(EBADF, -1);
        };
        if cloexec {
            // As dup: the duplicate would inherit close-on-exec
            // through the shared channel. Refuse before
            // replacing `new`, which stays exactly as it was.
            // (dup2 to itself above is a no-op and keeps the
            // flag, as POSIX requires.)
            return fail(ENOSYS, -1);
        }
        if !in_table(new) && has_tracked_flags(old) {
            // As dup: refuse before touching `new`, rather than
            // drop the tracked protection on the floor.
            return fail(ENOSYS, -1);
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
        // Prove writable, non-path-only access from the
        // kernel's #d metadata before the destructive
        // fwstat: a read-only or path-only descriptor on a
        // mounted length-changing tree must not truncate,
        // and a failed metadata lookup is not proof of
        // write access. Nothing is touched on refusal.
        let access = dup_info(fd).map(|(access, _, _, _)| access);
        let path_only = path_only_flag(fd);
        if let Err(error) = ftruncate_gate(access, path_only) {
            return fail(error, -1);
        }
        // Plan 9 truncates through fwstat's length field; whether a
        // given file tree honours growing is the tree's answer.
        let record = libc::nulldir_length(length as u64);
        if libc::fwstat(fd, &record) < 0 { fail_from_errstr(-1) } else { 0 }
    }

    #[unsafe(no_mangle)]
    extern "C" fn fchmod(fd: c_int, mode: c_uint) -> c_int {
        // As ftruncate, prove the descriptor before the
        // metadata fwstat — but read-only is allowed here;
        // only path-only and unknown/closed descriptors
        // refuse, touching nothing.
        let access = dup_info(fd).map(|(access, _, _, _)| access);
        let path_only = path_only_flag(fd);
        if let Err(error) = fchmod_gate(access, path_only) {
            return fail(error, -1);
        }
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
        if len == 0 {
            // Nothing to fill; a null buffer is fine, and
            // forming a slice from it would be UB.
            return 0;
        }
        if buf.is_null() {
            return fail(EINVAL, -1);
        }
        // SAFETY: caller contract above.
        let slice = unsafe { core::slice::from_raw_parts_mut(buf.cast::<u8>(), len) };
        if libc::secure_random(slice) { 0 } else { fail(ENOSYS, -1) }
    }

    /// Whether setting O_NONBLOCK on `fd` is proven safe, by
    /// the kernel device letter in its #d metadata, read
    /// fresh at the call: no cached userspace proof, no
    /// ordinary fstat a remote server can answer for, and no
    /// spare descriptor needed. A mounted or blocking device
    /// refuses — ENOSYS, never a guess.
    fn nonblock_proven(fd: c_int) -> bool {
        dup_info(fd).is_some_and(|(_, dev, _, _)| nonblocking_supported(dev))
    }

    /// fcntl subset: F_GETFL reports the access mode plus
    /// O_APPEND from the kernel's #d metadata and the tracked
    /// O_NONBLOCK/O_PATH flags; F_SETFL sets or clears append
    /// on the kernel channel itself, through fdctl, so every
    /// alias of the open description shares it because they
    /// share the channel (setting it where the device cannot
    /// append atomically is ENOSYS and touches nothing), and
    /// sets or clears nonblock on every tracked alias
    /// (setting O_NONBLOCK only where the kernel device
    /// letter in #d metadata proves I/O cannot block, else
    /// ENOSYS; a descriptor beyond the tracking table refuses
    /// ENOSYS rather than report a success it cannot record).
    /// F_GETFD reports the
    /// kernel-proven close-on-exec bit from #d metadata;
    /// F_SETFD is ENOSYS: OCEXEC is chosen at open/create
    /// and cannot be changed per descriptor, so accepting a
    /// value would pretend a protection that may not exist.
    /// Descriptor validity and access come from
    /// statting #d/<fd>, which allocates nothing: a closed
    /// low descriptor is EBADF even though an opened listing
    /// would reuse its number, a valid descriptor answers
    /// even with the table full, and a console descriptor
    /// with no stat of its own is still told from a bad one.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn fcntl(fd: c_int, command: c_int, mut args: ...) -> c_int {
        const F_GETFD: c_int = 1;
        const F_SETFD: c_int = 2;
        const F_GETFL: c_int = 3;
        const F_SETFL: c_int = 4;
        let Some((access, _dev, cloexec, append)) = dup_info(fd) else {
            return fail(EBADF, -1);
        };
        match command {
            F_GETFL => {
                let mut flags = access;
                if append {
                    flags |= super::O_APPEND;
                }
                // SAFETY: single-threaded ABI.
                unsafe {
                    if fd_flag(&raw mut NONBLOCK_FDS, fd) {
                        flags |= super::O_NONBLOCK;
                    }
                    if fd_flag(&raw mut PATH_ONLY_FDS, fd) {
                        flags |= super::O_PATH;
                    }
                }
                flags
            }
            // F_GETFD answers from the kernel's #d metadata;
            // F_SETFD still refuses: the flag is chosen at
            // open/create and cannot be changed per descriptor.
            F_GETFD => c_int::from(cloexec),
            F_SETFD => fail(ENOSYS, -1),
            F_SETFL => {
                // SAFETY: F_SETFL caller passes the flags argument.
                let flags: c_int = unsafe { args.next_arg() };
                if !in_table(fd) {
                    return fail(ENOSYS, -1);
                }
                let nonblocking = flags & super::O_NONBLOCK != 0;
                if nonblocking && !nonblock_proven(fd) {
                    return fail(ENOSYS, -1);
                }
                // Append first, on the kernel channel: if the
                // device cannot append atomically, fdctl
                // refuses and the tracked nonblock state below
                // is left exactly as it was, so a failed
                // F_SETFL changes nothing at all. No spare
                // descriptor is needed, so this works with a
                // full table too.
                let want_append = flags & super::O_APPEND != 0;
                if want_append != append && libc::fdctl_append(fd, want_append) < 0 {
                    return fail_from_errstr(-1);
                }
                // SAFETY: single-threaded ABI. Update every alias
                // in fd's open-description group; an untracked fd
                // (group 0) updates only itself.
                unsafe {
                    set_access(fd, access as i8);
                    let group = group_of(fd);
                    for i in 0..FD_TABLE {
                        let in_group = if group != 0 {
                            group_of(i as c_int) == group
                        } else {
                            i as c_int == fd
                        };
                        if in_group {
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
#[cfg(target_os = "none")]
pub(super) use native::{forget_fd, path_only_flag, track_stdio_fd};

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
        // O_APPEND carries the kernel's OAPPEND (512) into
        // both the open and create modes, so name resolution
        // refuses a tree that cannot append atomically before
        // any side effect; O_TRUNC still does not survive
        // into the create mode.
        let plan = plan_open(1 | O_CREAT | O_TRUNC | O_APPEND | O_CLOEXEC).unwrap();
        assert!(plan.append);
        assert_eq!(plan.plan9_mode, 1 | 16 | 32 | 512);
        assert_eq!(plan.create_mode, 1 | 32 | 512);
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
        // A writing O_DIRECTORY open is EISDIR in the plan, so
        // O_DIRECTORY|O_TRUNC can never truncate a regular
        // file before rejecting it; O_PATH|O_DIRECTORY (the
        // upstream directory opener) still plans.
        assert_eq!(plan_open(O_DIRECTORY | O_TRUNC | 1), Err(EISDIR));
        assert_eq!(plan_open(O_DIRECTORY | 2), Err(EISDIR));
        assert!(plan_open(O_DIRECTORY | O_PATH | O_CLOEXEC).unwrap().want_directory);
        assert!(plan_open(O_DIRECTORY).unwrap().want_directory);
        // O_PATH does not exempt the writing-directory guard,
        // and destructive O_PATH combinations and
        // O_CREAT|O_DIRECTORY refuse before any touch.
        assert_eq!(plan_open(O_PATH | O_DIRECTORY | O_TRUNC | 1), Err(EISDIR));
        assert_eq!(plan_open(O_PATH | O_TRUNC | 1), Err(22));
        assert_eq!(plan_open(O_PATH | O_CREAT), Err(22));
        assert_eq!(plan_open(O_PATH | O_APPEND | 1), Err(22));
        assert_eq!(plan_open(O_CREAT | O_DIRECTORY), Err(22));
        assert_eq!(plan_open(O_CREAT | O_DIRECTORY | 2), Err(EISDIR));
    }

    #[test]
    fn nonblocking_only_where_it_cannot_block() {
        // The upstream regular-file opener's flags plan fine,
        // carrying the kernel's ONONBLOCK (256) into both the
        // open and create modes, so name resolution refuses a
        // mounted or blocking target before any side effect.
        let plan = plan_open(O_NONBLOCK | O_CLOEXEC).unwrap();
        assert!(plan.nonblocking);
        assert_eq!(plan.plan9_mode, 32 | 256);
        assert_eq!(plan.create_mode, 32 | 256);
        assert_eq!(plan.access, 0);
        assert_eq!(plan_open(2).unwrap().access, 2);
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
        let listing = b"  0 r  c 0000000000000000 00        0\n  5 rw M 0000000000000001 00       12\n  6 r  / 0000000000000002 80        0\n  7  w e 0000000000000003 00        0\n";
        assert_eq!(
            fd_listing_info(listing, 5),
            Some(FdInfo { access: 2, dev: b'M' as u16, is_dir: false })
        );
        assert_eq!(
            fd_listing_info(listing, 6),
            Some(FdInfo { access: 0, dev: b'/' as u16, is_dir: true })
        );
        assert_eq!(
            fd_listing_info(listing, 7),
            Some(FdInfo { access: 1, dev: b'e' as u16, is_dir: false })
        );
        assert_eq!(fd_listing_info(listing, 8), None);
        // #d/<fd> permission bits encode the access mode, for
        // a spare-free validity and F_GETFL access proof.
        assert_eq!(access_from_dup_mode(0o400), Some(0));
        assert_eq!(access_from_dup_mode(0o200), Some(1));
        assert_eq!(access_from_dup_mode(0o600), Some(2));
        assert_eq!(access_from_dup_mode(0o777), None);
        assert_eq!(access_from_dup_mode(0), None);
        // The close-on-exec bit rides above the access perm.
        assert!(cloexec_from_dup_mode(0o1400));
        assert!(!cloexec_from_dup_mode(0o400));
        assert_eq!(access_from_dup_mode(0o1600), Some(2));
        // The append bit rides above the close-on-exec bit,
        // and neither disturbs the access decoding.
        assert!(append_from_dup_mode(0o2600));
        assert!(!append_from_dup_mode(0o1600));
        assert_eq!(access_from_dup_mode(0o2600), Some(2));
    }

    #[test]
    fn ftruncate_requires_proven_writable_non_path_access() {
        // Writable and read-write descriptors may truncate;
        // read-only, path-only (even with a writable native
        // open behind it), and unknown access metadata all
        // refuse EBADF before any fwstat is issued.
        assert_eq!(ftruncate_gate(Some(1), false), Ok(()));
        assert_eq!(ftruncate_gate(Some(2), false), Ok(()));
        assert_eq!(ftruncate_gate(Some(0), false), Err(9));
        assert_eq!(ftruncate_gate(Some(1), true), Err(9));
        assert_eq!(ftruncate_gate(Some(2), true), Err(9));
        assert_eq!(ftruncate_gate(Some(0), true), Err(9));
        assert_eq!(ftruncate_gate(None, false), Err(9));
        assert_eq!(ftruncate_gate(None, true), Err(9));
        // fchmod differs only in the read-only case: any
        // proven-open non-path descriptor may change mode
        // where the tree permits; path-only and unknown
        // metadata refuse EBADF before fwstat.
        assert_eq!(fchmod_gate(Some(0), false), Ok(()));
        assert_eq!(fchmod_gate(Some(1), false), Ok(()));
        assert_eq!(fchmod_gate(Some(2), false), Ok(()));
        assert_eq!(fchmod_gate(Some(0), true), Err(9));
        assert_eq!(fchmod_gate(Some(2), true), Err(9));
        assert_eq!(fchmod_gate(None, false), Err(9));
        assert_eq!(fchmod_gate(None, true), Err(9));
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
