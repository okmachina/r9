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
/// I/O must not either. r9 honours it only where that is already
/// true (the boot and environment trees, whose reads and writes
/// never block) and refuses it, before any device open, create or
/// truncation and before crossing into a mounted tree, everywhere
/// else: a 9P server's stat record cannot prove readiness, and
/// devices that may block have no nonblocking mode yet. Refusing
/// is the honest answer; pretending would hang the caller.
pub const ONONBLOCK: u32 = 256;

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
