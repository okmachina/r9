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
//! honours it where it is vacuous (its own seekable regular
//! trees, boot and environment, whose reads and writes never
//! block — as POSIX says O_NONBLOCK has no effect on regular
//! files) and on pipes, whose queues answer EAGAIN instead
//! of waiting (#184), and refuses it before any device open,
//! create or truncation, and before crossing into a mounted
//! tree, everywhere else. That ordering is the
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
//! to diverge. O_PATH and O_NONBLOCK are kernel channel
//! flags for the same reason, and a sharper one (#254): in
//! a mixed native Rust/C process a descriptor can be closed
//! and its number reused through the native boundary, behind
//! this adapter's back, so any per-number table here would
//! describe the previous occupant — a reopened readable file
//! refusing EBADF from a stale O_PATH, a native dup alias
//! missing the flag its source had, F_SETFL updating one
//! alias and not another. So O_PATH becomes the kernel's
//! OPATH (the channel itself refuses
//! read/write/seek/fwstat/fdctl, whoever asks, so F_SETFL
//! cannot mutate its status flags after open), O_NONBLOCK
//! is recorded on the channel and
//! toggled by fdctl like O_APPEND, and every query — F_GETFL,
//! the path-only gates — derives access, append, nonblock
//! and path-only fresh from #d metadata on the channel
//! currently on the number. The one narrowing: an O_PATH
//! open whose device returns a channel other descriptors
//! already hold (#d/<fd>, a posted #s service) is ENOSYS,
//! because marking that channel would take I/O from those
//! descriptors; and opening #d/<fd> for a path-only
//! descriptor is EBADF, so /fd cannot launder it readable.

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
/// host-testable: the Plan 9 mode for open (OREAD/OWRITE/ORDWR
/// with OTRUNC/OCEXEC/ONONBLOCK/OAPPEND/OPATH, the kernel
/// channel flags), the mode for create if the file is missing
/// (access with OCEXEC and the channel flags create can carry;
/// create makes a new empty file, so OTRUNC has nothing to
/// truncate, but OCEXEC must survive or the descriptor leaks
/// across exec), and whether a missing file may be created.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct OpenPlan {
    pub plan9_mode: u32,
    pub create_mode: u32,
    pub create_if_missing: bool,
    pub want_directory: bool,
    pub append: bool,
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
    const ONONBLOCK: u32 = 256;
    const OAPPEND: u32 = 512;
    const OPATH: u32 = 1024;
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
    if flags & O_PATH != 0 && flags & (O_CREAT | O_TRUNC | O_APPEND) != 0 {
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
    if flags & O_PATH != 0 {
        // The kernel's OPATH: the channel records path-only
        // and refuses I/O itself, so the flag survives dup,
        // fork and exec, and dies with the channel when the
        // descriptor is closed through any boundary (#254).
        // It never reaches create_mode: O_CREAT|O_PATH was
        // refused above.
        plan9_mode |= OPATH;
    }
    Ok(OpenPlan {
        plan9_mode,
        create_mode: plan9_mode & (3 | OCEXEC | ONONBLOCK | OAPPEND),
        create_if_missing: flags & O_CREAT != 0,
        want_directory: flags & O_DIRECTORY != 0,
        append: flags & O_APPEND != 0,
        nonblocking: flags & O_NONBLOCK != 0,
    })
}

/// Whether O_NONBLOCK can be honoured on a channel whose
/// kernel device letter is `dev`: the seekable regular trees
/// (the boot tree '/' and the environment 'e') never block on
/// read or write, so nonblocking is already true of them,
/// directories included, and a pipe ('|') answers EAGAIN
/// instead of waiting (#184: an empty read, a full write).
/// Every other device (console, proc, net, a mount 'M', …)
/// may block, and r9 has no nonblocking mode or write
/// readiness to offer instead, so those opens refuse with
/// ENOSYS.
///
/// The letter must be the kernel's, read from #p/<pid>/fd,
/// never a stat record's type field: a 9P server supplies
/// that field and can claim '/' or DMDIR for a file whose
/// reads rendezvous. For opens the kernel itself enforces
/// this during name resolution (ONONBLOCK); this predicate
/// is for F_SETFL on an already-open descriptor. Decided
/// purely so it is host-testable.
pub(super) fn nonblocking_supported(dev: u16) -> bool {
    dev == b'/' as u16 || dev == b'e' as u16 || dev == b'|' as u16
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

/// Whether a #d/<fd> stat record's mode carries the
/// path-only bit devdup sets from the channel's OPATH flag,
/// so the path-only gates and F_GETFL report the kernel's
/// state for the channel currently on the number (#254).
pub(super) fn path_only_from_dup_mode(mode: u32) -> bool {
    mode & 0o4000 != 0
}

/// Whether a #d/<fd> stat record's mode carries the
/// nonblock bit devdup sets from the channel's ONONBLOCK
/// flag, so F_GETFL reports the kernel's nonblock state.
pub(super) fn nonblock_from_dup_mode(mode: u32) -> bool {
    mode & 0o10000 != 0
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

/// Whether F_SETFL may mutate a descriptor's status flags:
/// never on a path-only descriptor, whose flags are the
/// ones its open chose — O_PATH|O_APPEND was refused at
/// open, so letting F_SETFL set append (or toggle nonblock)
/// afterwards would reopen that hole through the back door.
/// The kernel's fdctl refuses path-only channels itself;
/// this gate keeps the errno EBADF and the no-touch
/// ordering exact before either toggle is attempted, so a
/// refused F_SETFL leaves the #d flags exactly as they
/// were. Pure, host-testable.
pub(super) fn setfl_gate(path_only: bool) -> Result<(), i32> {
    if path_only { Err(9) } else { Ok(()) } // EBADF
}

// The Plan 9 error-string to errno mapping is stdio's
// (stdio::errno_from_errstr), shared so the fd surface and
// fopen report the same refusal the same way.
pub(super) use crate::stdio::errno_from_errstr;

#[cfg(any(target_os = "none", target_os = "r9"))]
mod native {
    use super::{
        EACCES, EISDIR, FdInfo, access_from_dup_mode, append_from_dup_mode, errno_from_errstr,
        fchmod_gate, fd_listing_info, ftruncate_gate, nonblock_from_dup_mode,
        nonblocking_supported, path_only_from_dup_mode, plan_open, setfl_gate,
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

    // There is deliberately no per-descriptor table here.
    // O_PATH, O_NONBLOCK and O_APPEND are kernel channel
    // flags (OPATH, ONONBLOCK, OAPPEND), set at open/create,
    // toggled by fdctl at F_SETFL, shared by dup aliases
    // because they share the channel, and read back from #d
    // metadata. A table keyed by descriptor number cannot
    // stay true in a mixed native Rust/C process, where the
    // native boundary closes and reopens descriptors behind
    // this adapter's back and the number's next occupant
    // would inherit the previous one's flags (#254); the
    // channel on the number now is the only state there is.

    /// What the kernel proves about the channel currently on
    /// a descriptor, from its #d metadata: access, device
    /// letter, close-on-exec, append, nonblock and path-only.
    #[derive(Clone, Copy)]
    struct DupInfo {
        access: i32,
        dev: u16,
        cloexec: bool,
        append: bool,
        nonblock: bool,
        path_only: bool,
    }

    /// The path-only state of the channel currently on `fd`,
    /// proven fresh from #d metadata: a path-only descriptor
    /// is not open for I/O, so every transfer or position
    /// operation on it refuses EBADF — read/write and lseek
    /// here, fread/fwrite/fseek/ftell in stdio, which
    /// consults this before any native transfer, because
    /// dup2 (through either boundary) can put a path-only
    /// descriptor under a live FILE, and a native close/open
    /// can just as well take one away. The kernel channel
    /// refuses the transfer itself too; this check keeps the
    /// errno and the no-touch ordering exact. fstat, fcntl,
    /// dup and close remain available, as on Linux. A closed
    /// descriptor is not path-only here: the native call
    /// after this check refuses it EBADF itself.
    pub fn path_only_flag(fd: c_int) -> bool {
        dup_info(fd).is_some_and(|info| info.path_only)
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

    /// The access mode, kernel device letter, close-on-exec,
    /// append, nonblock and path-only state of the channel
    /// currently on descriptor `fd`, proven by statting
    /// #d/<fd>: that allocates no descriptor, so it works
    /// with a full table, a closed low descriptor cannot be
    /// confused with the lookup's own, and the letter is the
    /// channel's own (a mounted file is 'M'), never a
    /// server's claim and never a cached stat. None if `fd`
    /// is not open.
    fn dup_info(fd: c_int) -> Option<DupInfo> {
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
        Some(DupInfo {
            access: access_from_dup_mode(fields.mode)?,
            dev: fields.dev,
            cloexec: super::cloexec_from_dup_mode(fields.mode),
            append: append_from_dup_mode(fields.mode),
            nonblock: nonblock_from_dup_mode(fields.mode),
            path_only: path_only_from_dup_mode(fields.mode),
        })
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

    /// The check every successful open/create passes before
    /// the fd is the caller's: O_DIRECTORY enforced on the
    /// opened channel itself (its qid kind from the kernel
    /// listing, or its stat mode where it has one — a device
    /// with no stat, like the console tree, is not a
    /// directory the caller can have). The status flags need
    /// no recording here: they are the kernel channel's,
    /// set by the open itself. O_NONBLOCK needs no re-check
    /// either: the kernel refused it during name resolution,
    /// before any side effect, or the channel is a seekable
    /// tree. A failed check closes the fd and reports the
    /// error; nothing was truncated, because a writing
    /// O_DIRECTORY open is refused in the plan before any
    /// open.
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
        fd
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
        // O_NONBLOCK, O_APPEND and O_PATH are the kernel's
        // ONONBLOCK, OAPPEND and OPATH in plan9_mode: name
        // resolution refuses a blocking, mounted or
        // non-appending target before opening, creating or
        // truncating anything, and the channel records the
        // flags itself. O_DIRECTORY on a directory: Plan 9
        // opens a directory OREAD; finish_open enforces the
        // directory part honestly.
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
        // Nothing to forget: the flags were the channel's
        // and die with it, so the next occupant of this
        // number starts clean whoever opens it (#254).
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

    #[unsafe(no_mangle)]
    extern "C" fn dup(fd: c_int) -> c_int {
        // Fail closed: a failed metadata lookup is not proof
        // of absent close-on-exec. No #d entry means the
        // descriptor is not open.
        let Some(info) = dup_info(fd) else {
            return fail(EBADF, -1);
        };
        if info.cloexec {
            // The kernel dup shares the channel, close-on-exec
            // included, so the duplicate would close on exec
            // where POSIX dup must clear FD_CLOEXEC. There is
            // no per-descriptor flag state to clear it in yet,
            // so refuse honestly rather than report a success
            // with the wrong exec semantics.
            return fail(ENOSYS, -1);
        }
        // The duplicate shares the channel, status flags
        // included: path-only and nonblock aliases need no
        // carrying, whichever boundary made the dup (#254).
        let result = libc::dup(fd, -1);
        if result < 0 { fail_from_errstr(-1) } else { result }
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
        let Some(info) = dup_info(old) else {
            return fail(EBADF, -1);
        };
        if info.cloexec {
            // As dup: the duplicate would inherit close-on-exec
            // through the shared channel. Refuse before
            // replacing `new`, which stays exactly as it was.
            // (dup2 to itself above is a no-op and keeps the
            // flag, as POSIX requires.)
            return fail(ENOSYS, -1);
        }
        // As dup: the target takes the source's channel
        // whole, and whatever description it held is closed
        // with its flags — nothing is left behind on the
        // number for the new file to inherit.
        let result = libc::dup(old, new);
        if result < 0 { fail_from_errstr(-1) } else { result }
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
        let info = dup_info(fd);
        if let Err(error) =
            ftruncate_gate(info.map(|i| i.access), info.is_some_and(|i| i.path_only))
        {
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
        let info = dup_info(fd);
        if let Err(error) = fchmod_gate(info.map(|i| i.access), info.is_some_and(|i| i.path_only)) {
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

    /// Yield the CPU (#184, for AK::Singleton's spin): Plan 9
    /// sleep(0) yields instead of sleeping. Always succeeds;
    /// there is no scheduling policy to honour or refuse.
    #[unsafe(no_mangle)]
    extern "C" fn sched_yield() -> c_int {
        libc::sleep(0);
        0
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

    /// Native read readiness for the LibCore EventLoop shim
    /// (#184): the WAITREAD syscall itself, not a POSIX poll
    /// emulation. Bit n of `mask` names descriptor n (the table
    /// has 16 entries); `timeout_ms` 0 snapshots, -1 waits
    /// indefinitely, a positive value is a monotonic deadline
    /// that many milliseconds out. Returns the ready subset, 0
    /// on timeout, or -1 with errno set (an unsupported device
    /// in the mask is ENOSYS, a closed descriptor EBADF).
    /// Readiness consumes nothing and includes EOF/error, which
    /// the caller tells from data by reading.
    #[unsafe(no_mangle)]
    extern "C" fn r9_waitread(mask: u64, timeout_ms: i64) -> i64 {
        let ready = libc::waitread(mask, timeout_ms);
        if ready < 0 { fail_from_errstr(-1) } else { ready }
    }

    /// A native pipe for the LibCore EventLoop shim (#184):
    /// Plan 9's pipe, both ends bidirectional channels, the
    /// read end first. No POSIX pipe()/pipe2() is exported —
    /// the shim's Core::System::pipe2 states which POSIX flags
    /// r9 cannot honour — this is the native primitive under
    /// it, as r9_secure_random is under AK::fill_with_random.
    /// `flags` is the POSIX pipe2 flag word: O_CLOEXEC and
    /// O_NONBLOCK become the kernel pipe creation mode, so
    /// both ends carry OCEXEC/ONONBLOCK before either
    /// descriptor is published (#364) — never pipe-then-fcntl,
    /// whose window would let a sibling sharing the fd group
    /// exec with an unflagged end. Any other flag is EINVAL
    /// touching nothing. Writes both descriptors through the
    /// out pointers, 0 on success, -1 with errno set.
    ///
    /// # Safety
    /// Both pointers are writable ints.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn r9_pipe_mode(
        read_fd: *mut c_int,
        write_fd: *mut c_int,
        flags: c_int,
    ) -> c_int {
        if read_fd.is_null()
            || write_fd.is_null()
            || flags & !(super::O_CLOEXEC | super::O_NONBLOCK) != 0
        {
            return fail(EINVAL, -1);
        }
        let mut mode = 0;
        if flags & super::O_CLOEXEC != 0 {
            mode |= libc::OCEXEC;
        }
        if flags & super::O_NONBLOCK != 0 {
            mode |= libc::ONONBLOCK;
        }
        let mut fds = [-1; 2];
        if libc::pipe_mode(&mut fds, mode) < 0 {
            return fail_from_errstr(-1);
        }
        // SAFETY: caller contract above.
        unsafe {
            read_fd.write(fds[0]);
            write_fd.write(fds[1]);
        }
        0
    }

    /// fcntl subset: F_GETFL reports the access mode plus
    /// O_APPEND, O_NONBLOCK and O_PATH, all from the kernel
    /// channel's #d metadata, so it describes the description
    /// currently on the number whoever opened it (#254);
    /// F_SETFL sets or clears append and nonblock on the
    /// kernel channel itself, through fdctl, so every alias
    /// of the open description shares them because they share
    /// the channel — except on a path-only descriptor, where
    /// it refuses EBADF before touching anything: its flags
    /// are the ones its open chose, and O_PATH|O_APPEND was
    /// refused there. (Setting either where the device cannot
    /// honour it is ENOSYS and touches nothing: nonblock is
    /// proven by the kernel device letter in the same #d
    /// metadata before append is touched, and append is
    /// toggled before nonblock, so a failed F_SETFL changes
    /// nothing at all). F_GETFD reports the kernel-proven
    /// close-on-exec bit from #d metadata; F_SETFD toggles
    /// the channel's OCEXEC through fdctl after creation
    /// (#364; creation-time close-on-exec is the pipe mode
    /// above, applied before publication) — dup aliases
    /// share the flag, as they
    /// share append/nonblock, where POSIX FD_CLOEXEC is per
    /// descriptor; unknown F_SETFD bits are EINVAL touching
    /// nothing, and a path-only descriptor refuses EBADF.
    /// Descriptor validity and
    /// access come from statting #d/<fd>, which allocates
    /// nothing: a closed low descriptor is EBADF even though
    /// an opened listing would reuse its number, a valid
    /// descriptor answers even with the table full, and a
    /// console descriptor with no stat of its own is still
    /// told from a bad one.
    #[unsafe(no_mangle)]
    unsafe extern "C" fn fcntl(fd: c_int, command: c_int, mut args: ...) -> c_int {
        const F_GETFD: c_int = 1;
        const F_SETFD: c_int = 2;
        const F_GETFL: c_int = 3;
        const F_SETFL: c_int = 4;
        let Some(info) = dup_info(fd) else {
            return fail(EBADF, -1);
        };
        match command {
            F_GETFL => {
                let mut flags = info.access;
                if info.append {
                    flags |= super::O_APPEND;
                }
                if info.nonblock {
                    flags |= super::O_NONBLOCK;
                }
                if info.path_only {
                    flags |= super::O_PATH;
                }
                flags
            }
            // F_GETFD answers from the kernel's #d metadata;
            // F_SETFD toggles the channel's OCEXEC via fdctl.
            F_GETFD => c_int::from(info.cloexec),
            F_SETFD => {
                // SAFETY: F_SETFD caller passes the flags argument.
                let flags: c_int = unsafe { args.next_arg() };
                const FD_CLOEXEC: c_int = 1;
                if flags & !FD_CLOEXEC != 0 {
                    return fail(EINVAL, -1);
                }
                if info.path_only {
                    return fail(EBADF, -1);
                }
                if libc::fdctl_cexec(fd, flags & FD_CLOEXEC != 0) < 0 {
                    return fail_from_errstr(-1);
                }
                0
            }
            F_SETFL => {
                // SAFETY: F_SETFL caller passes the flags argument.
                let flags: c_int = unsafe { args.next_arg() };
                if let Err(error) = setfl_gate(info.path_only) {
                    // Path-only: refuse before either toggle,
                    // so the #d flags stay exactly as the open
                    // left them. The kernel fdctl refuses too;
                    // this keeps the errno and ordering exact.
                    return fail(error, -1);
                }
                let want_nonblock = flags & super::O_NONBLOCK != 0;
                if want_nonblock && !nonblocking_supported(info.dev) {
                    // Proven by the kernel device letter read
                    // fresh above: no cached userspace proof,
                    // no ordinary fstat a remote server can
                    // answer for, and no spare descriptor
                    // needed. A mounted or blocking device
                    // refuses — ENOSYS, never a guess — before
                    // append below is touched.
                    return fail(ENOSYS, -1);
                }
                // Append first, on the kernel channel: if the
                // device cannot append atomically, fdctl
                // refuses and the nonblock state is left
                // exactly as it was, so a failed F_SETFL
                // changes nothing at all. The nonblock toggle
                // after it was proven above on the same
                // channel, so it cannot then refuse. No spare
                // descriptor is needed, so this works with a
                // full table too.
                let want_append = flags & super::O_APPEND != 0;
                if want_append != info.append && libc::fdctl_append(fd, want_append) < 0 {
                    return fail_from_errstr(-1);
                }
                if want_nonblock != info.nonblock && libc::fdctl_nonblock(fd, want_nonblock) < 0 {
                    return fail_from_errstr(-1);
                }
                0
            }
            _ => fail(EINVAL, -1),
        }
    }
}
#[cfg(any(target_os = "none", target_os = "r9"))]
pub(super) use native::path_only_flag;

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
        assert_eq!(plan_open(2).unwrap().plan9_mode, 2);
        // O_PATH carries the kernel's OPATH (1024) into the
        // open mode, with the access behind it preserved, so
        // the channel itself records path-only (#254); the
        // upstream directory opener's combination plans too.
        let plan = plan_open(2 | O_PATH | O_CLOEXEC).unwrap();
        assert_eq!(plan.plan9_mode, 2 | 32 | 1024);
        assert_eq!(plan.create_mode, 2 | 32);
        let plan = plan_open(O_DIRECTORY | O_PATH | O_CLOEXEC).unwrap();
        assert_eq!(plan.plan9_mode, 32 | 1024);
        // The kernel's seekable trees and pipes accept it;
        // every other device — console and a mount, whatever
        // directory mode or type its server claimed — refuses.
        assert!(nonblocking_supported(b'/' as u16));
        assert!(nonblocking_supported(b'e' as u16));
        assert!(nonblocking_supported(b'|' as u16));
        assert!(!nonblocking_supported(b'c' as u16));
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
        // The path-only and nonblock bits ride above those,
        // likewise without disturbing the access decoding:
        // together they are how F_GETFL and the path-only
        // gates read the channel currently on a number.
        assert!(path_only_from_dup_mode(0o4600));
        assert!(!path_only_from_dup_mode(0o2600));
        assert!(nonblock_from_dup_mode(0o10600));
        assert!(!nonblock_from_dup_mode(0o4600));
        assert_eq!(access_from_dup_mode(0o17600), Some(2));
        assert!(append_from_dup_mode(0o17600));
        assert!(path_only_from_dup_mode(0o17600));
        assert!(nonblock_from_dup_mode(0o17600));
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
        // F_SETFL likewise never mutates a path-only
        // descriptor's status flags; a plain descriptor's
        // append/nonblock toggles proceed to fdctl.
        assert_eq!(setfl_gate(false), Ok(()));
        assert_eq!(setfl_gate(true), Err(9));
    }

    #[test]
    fn errno_mapping_reads_r9_name_errors() {
        assert_eq!(errno_from_errstr(b"'/nope' file does not exist"), ENOENT);
        assert_eq!(errno_from_errstr(b"permission denied"), EACCES);
        assert_eq!(errno_from_errstr(b"'/env/x' not supported"), 38);
        assert_eq!(errno_from_errstr(b"i/o would block"), 11);
        assert_eq!(errno_from_errstr(b"fd out of range or not open"), 9);
        assert_eq!(errno_from_errstr(b"something else"), 5);
    }
}
