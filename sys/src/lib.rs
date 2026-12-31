//! What the kernel and user programs must agree on, as Plan 9's
//! libc/9syscall/sys.h: the system call numbers, the longest error or exit
//! string, and, as Plan 9's libc.h, the open modes and rfork's flags.

#![no_std]

pub const SYSR1: u64 = 0;
pub const BIND: u64 = 2;
pub const CHDIR: u64 = 3;
pub const CLOSE: u64 = 4;
pub const DUP: u64 = 5;
pub const EXEC: u64 = 7;
pub const EXITS: u64 = 8;
pub const OPEN: u64 = 14;
pub const CREATE: u64 = 22;
pub const REMOVE: u64 = 25;
pub const STAT: u64 = 42;
pub const FSTAT: u64 = 43;
pub const WSTAT: u64 = 44;
pub const FWSTAT: u64 = 45;
pub const SLEEP: u64 = 17;
pub const RFORK: u64 = 19;
pub const PIPE: u64 = 21;
pub const BRK_: u64 = 24;
pub const UNMOUNT: u64 = 35;
pub const SEEK: u64 = 39;
pub const ERRSTR: u64 = 41;
pub const MOUNT: u64 = 46;
pub const AWAIT: u64 = 47;
pub const PREAD: u64 = 50;
pub const PWRITE: u64 = 51;
/// Serve a 9P tree on a connection: the next number, as Plan 9's
/// sys.h numbers its calls, and r9's are sparse.
pub const SERVE: u64 = 52;
/// Wait for read-ready file descriptors (r9 extension, not Plan 9 ABI).
pub const WAITREAD: u64 = 53;
/// Private page-aligned virtual memory operations (r9 extension).
pub const VMRESERVE: u64 = 54;
pub const VMCOMMIT: u64 = 55;
pub const VMDECOMMIT: u64 = 56;
pub const VMRELEASE: u64 = 57;
/// Set or clear a channel flag on a descriptor (r9 extension, not
/// Plan 9 ABI): fdctl(fd, FDCTL_APPEND, 0|1) toggles OAPPEND,
/// fdctl(fd, FDCTL_NONBLOCK, 0|1) toggles ONONBLOCK and
/// fdctl(fd, FDCTL_CEXEC, 0|1) toggles OCEXEC on the
/// descriptor's channel, as fcntl F_SETFL does for a POSIX
/// descriptor. It exists because the flags live on the channel,
/// shared by every descriptor naming it, and toggling them must
/// not need a spare descriptor to open a ctl file with.
pub const FDCTL: u64 = 58;
/// The fdctl command that sets (arg 1) or clears (arg 0) the
/// channel's OAPPEND flag. Setting it on a device that cannot
/// append atomically is refused, as an OAPPEND open there is.
pub const FDCTL_APPEND: u64 = 1;
/// The fdctl command that sets (arg 1) or clears (arg 0) the
/// channel's ONONBLOCK flag. Setting it on a device whose I/O
/// may block is refused, as an ONONBLOCK open there is.
pub const FDCTL_NONBLOCK: u64 = 2;
/// The fdctl command that sets (arg 1) or clears (arg 0) the
/// channel's OCEXEC flag, as fcntl F_SETFD toggles FD_CLOEXEC
/// after creation; creation-time close-on-exec is PIPEMODE,
/// applied before publication, never this. The
/// flag is the channel's, so dup aliases share it, as
/// OAPPEND/ONONBLOCK do.
pub const FDCTL_CEXEC: u64 = 3;
/// Wait on a user word (r9 extension, not Plan 9 ABI; #309): the
/// rendezvous/futex-like primitive threads block on.
/// wordwait(addr, expected, timeout_ms) sleeps only if the aligned
/// u32 at `addr` still equals `expected`, checked under the kernel
/// wait-queue lock so a wake between the check and the sleep cannot
/// be lost. It returns 0 when woken by wordwake or when the word no
/// longer equals `expected` (including on entry), and 1 when the
/// timeout expires with the word still equal. timeout_ms -1 waits
/// indefinitely, 0 only checks, below -1 is a bad argument. Waiters
/// are keyed by (address space, addr): a wake in one RFMEM space
/// never wakes a waiter in another space reusing the same virtual
/// address, and RFMEM siblings, sharing one space, do wake each
/// other. There is no cancellation: a kill/note is delivered on
/// wake, as for every kernel sleep.
pub const WORDWAIT: u64 = 59;
/// Wake wordwait sleepers (r9 extension; #309):
/// wordwake(addr, n) wakes at most `n` waiters on `addr` in the
/// caller's address space, oldest first, and returns how many it
/// woke. n of u32::MAX wakes all of them (condvar broadcast).
pub const WORDWAKE: u64 = 60;
/// Create a pipe with a creation mode (r9 extension, not Plan 9
/// ABI; #364): pipemode(fd, mode) is pipe(fd) with mode a subset
/// of OCEXEC|ONONBLOCK, applied to both end channels before
/// either descriptor is published in the caller's fd group, so
/// a sibling sharing that group can never observe — or exec
/// with — an end that does not yet carry the flags it was
/// created with, which is the atomicity pipe2(O_CLOEXEC) exists
/// for. It is a new number, not a second PIPE argument, so the
/// legacy PIPE ABI — one argument, the rest unspecified, as raw
/// callers leave it — is preserved exactly. Any other mode bit
/// is Ebadarg and publishes nothing.
pub const PIPEMODE: u64 = 61;

/// The longest error or exit string, with its NUL, as Plan 9's ERRMAX.
pub const ERRMAX: usize = 128;

/// The open modes, as Plan 9's libc.h: an access, and the flags or'ed in.
pub const OREAD: u32 = 0;
pub const OWRITE: u32 = 1;
pub const ORDWR: u32 = 2;
pub const OEXEC: u32 = 3;
pub const OTRUNC: u32 = 16;
pub const OCEXEC: u32 = 32;
pub const ORCLOSE: u32 = 64;
/// Plan 9's ONONBLOCK: the open must not block, and the channel's
/// I/O must not either. r9 honours it where that is already
/// true (the boot and environment trees, whose reads and writes
/// never block) and on pipes, whose queues answer "i/o would
/// block" instead of waiting (#184), and refuses it, before any
/// device open, create or truncation and before crossing into a
/// mounted tree, everywhere else: a 9P server's stat record
/// cannot prove readiness, and the other devices that may block
/// have no nonblocking mode yet. Refusing is the honest answer;
/// pretending would hang the caller. The
/// flag is recorded on the channel, shared by every descriptor
/// naming it, toggled by fdctl and reported in #d metadata, so
/// no user-space mirror of it can go stale when a descriptor is
/// closed and its number reused through another language's
/// boundary (#254).
pub const ONONBLOCK: u32 = 256;
/// Append mode (r9 extension; Plan 9 has no O_APPEND, and its
/// DMAPPEND is a property of a file, not of an open): every
/// write on the channel lands at the file's live end, with the
/// end selected and the bytes written as one operation under
/// the device's lock, so two processes appending to one file
/// cannot overwrite each other however they interleave. The
/// write's offset is ignored, as Linux ignores pwrite's offset
/// on an O_APPEND descriptor; reads and seeks still use the
/// channel's offset. r9 honours it only where that atomicity
/// is the device's to give — the environment tree, whose
/// writes hold the group lock, and the console and pipe,
/// whose writes ignore the offset already — and refuses it,
/// before any device open, create or truncation and before
/// crossing into a mounted tree, everywhere else: a mounted
/// tree's server cannot be made to select-and-write atomically
/// by a stat record or an offset convention, and pretending
/// with a user-space seek to the end first is the race this
/// flag exists to remove. Refusing is the honest answer.
pub const OAPPEND: u32 = 512;
/// Path-only mode (r9 extension, as Linux's O_PATH): the
/// descriptor names the file but is not open for I/O, so
/// pread, pwrite, seek, fwstat and fdctl on its channel refuse
/// EBADFD, while fstat, dup and close remain. The flag
/// lives on the channel, as OAPPEND and ONONBLOCK do, shared
/// by dup aliases and reported in #d metadata: a descriptor
/// closed and reopened through any boundary (native Rust,
/// the C ABI adapter) is a new channel with no flag to inherit,
/// which a per-number user-space table cannot promise (#254).
/// OPATH with OTRUNC, OAPPEND or ORCLOSE, and a create with
/// OPATH, are refused before anything is touched: a path-only
/// descriptor truncates, appends, removes and creates nothing,
/// and fdctl cannot mutate its status flags after open either.
/// An open whose device returns a channel other descriptors
/// already hold —
/// #d/<fd>, a posted #s service — is refused rather than
/// marking their channel path-only under them.
pub const OPATH: u32 = 1024;

/// The rfork flags, as Plan 9's libc.h.
pub const RFNAMEG: u32 = 1 << 0;
pub const RFENVG: u32 = 1 << 1;
pub const RFFDG: u32 = 1 << 2;
pub const RFNOTEG: u32 = 1 << 3;
pub const RFPROC: u32 = 1 << 4;
pub const RFMEM: u32 = 1 << 5;
pub const RFNOWAIT: u32 = 1 << 6;
pub const RFCNAMEG: u32 = 1 << 10;
pub const RFCENVG: u32 = 1 << 11;
pub const RFCFDG: u32 = 1 << 12;
pub const RFREND: u32 = 1 << 13;
pub const RFNOMNT: u32 = 1 << 14;

/// The mount flags, as Plan 9's libc.h: the order (MREPL, MBEFORE,
/// MAFTER), or'ed with MCREATE and MCACHE.
pub const MORDER: u32 = 0x0003;
pub const MREPL: u32 = 0x0000;
pub const MBEFORE: u32 = 0x0001;
pub const MAFTER: u32 = 0x0002;
pub const MCREATE: u32 = 0x0004;
pub const MCACHE: u32 = 0x0010;
pub const MMASK: u32 = 0x0017;

/// The directory bit of a file mode, as Plan 9's DMDIR: set on a
/// directory's mode in a stat record, as its qid's type is QTDIR.
pub const DMDIR: u32 = 0x8000_0000;
