//! System calls, with Plan 9's numbers (libc/9syscall/sys.h).  Each
//! architecture's trap handler takes the number and arguments from its
//! registers, and calls syscall.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::time::Duration;

use crate::chan::{
    Chan, NOPEN, OCEXEC, ONONBLOCK, ORDWR, OREAD, OWRITE, QTDIR, fdtochan, freefd, openmode,
};
use crate::dat::{Access, ProcArch};
use crate::dev::{
    Dev, append_dc, create_name, nonblocking_dc, open_name, open_name_nomount, remove_name,
    walk_name, wstat_chan, wstat_name,
};
use crate::devpipe;
use crate::error::{
    EBADARG, EBADFD, EISDIR, ENAMETOOLONG, ENEGOFF, ENOATTACH, ENOTDIR, ENOTSUP, ENOVMEM, ETOOBIG,
    ETOOSMALL, Error,
};
use crate::exec;
use crate::pgrp::Pgrp;
use crate::println;
use crate::proc::{deliver, pexit, pwait, rfork, try_tsleep, tsleep_until, yield_now};
use crate::qio::MAXATOMIC;
use crate::segment::ibrk;
use crate::timer;
use crate::uaccess::{
    bad_address, copy_from_user, copy_str_from_user, copy_to_user, try_copy_str_from_user,
    validate_user_range,
};
use crate::vmregion;

use sys::{
    AWAIT, BIND, BRK_, CHDIR, CLOSE, CREATE, DUP, ERRMAX, ERRSTR, EXEC, EXITS, FDCTL, FDCTL_APPEND,
    FDCTL_CEXEC, FDCTL_NONBLOCK, FSTAT, FWSTAT, MOUNT, OPEN, PIPE, PIPEMODE, PREAD, PWRITE, REMOVE,
    RFORK,
    SEEK, SERVE, SLEEP, STAT, SYSR1, UNMOUNT, VMCOMMIT, VMDECOMMIT, VMRELEASE, VMRESERVE, WAITREAD,
    WORDWAIT, WORDWAKE, WSTAT,
};

/// One tick, as Plan 9's TK2MS(1): the shortest SLEEP can sleep.
const TICK: Duration = Duration::from_nanos(1_000_000_000 / timer::HZ);

/// Run syscall `nr` with `args`, and return its result, or -1 if it failed,
/// with its error string recorded in the current process for errstr, as Plan
/// 9's syscall does.  An unknown number kills the current process with "sys:
/// bad sys call", which is the effect of Plan 9's note.
pub fn syscall<A: ProcArch>(nr: u64, args: [u64; 6]) -> u64 {
    let r = match nr {
        SYSR1 => sysr1(&args),
        BIND => sysbind::<A>(&args),
        CHDIR => syschdir::<A>(&args),
        CLOSE => sysclose::<A>(&args),
        DUP => sysdup::<A>(&args),
        EXEC => sysexec::<A>(&args),
        EXITS => sysexits::<A>(&args),
        OPEN => sysopen::<A>(&args),
        CREATE => syscreate::<A>(&args),
        REMOVE => sysremove::<A>(&args),
        STAT => sysstat::<A>(&args),
        FSTAT => sysfstat::<A>(&args),
        WSTAT => syswstat::<A>(&args),
        FWSTAT => sysfwstat::<A>(&args),
        BRK_ => sysbrk_::<A>(&args),
        UNMOUNT => sysunmount::<A>(&args),
        SEEK => sysseek::<A>(&args),
        ERRSTR => syserrstr::<A>(&args),
        MOUNT => sysmount::<A>(&args),
        AWAIT => sysawait::<A>(&args),
        PREAD => syspread::<A>(&args),
        PWRITE => syspwrite::<A>(&args),
        SERVE => sysserve::<A>(&args),
        SLEEP => syssleep::<A>(&args),
        RFORK => sysrfork::<A>(&args),
        PIPE => syspipe::<A>(&args, 0),
        PIPEMODE => syspipemode::<A>(&args),
        WAITREAD => syswaitread::<A>(&args),
        FDCTL => sysfdctl::<A>(&args),
        WORDWAIT => syswordwait::<A>(&args),
        WORDWAKE => syswordwake::<A>(&args),
        VMRESERVE => vmregion::reserve::<A>(args[0] as usize).map_err(Error::from),
        VMCOMMIT => vmregion::commit::<A>(args[0] as usize, args[1] as usize).map_err(Error::from),
        VMDECOMMIT => {
            vmregion::decommit::<A>(args[0] as usize, args[1] as usize).map_err(Error::from)
        }
        VMRELEASE => {
            vmregion::release::<A>(args[0] as usize, args[1] as usize).map_err(Error::from)
        }
        _ => {
            println!("bad sys call number {nr}");
            pexit::<A>(b"sys: bad sys call")
        }
    };
    // What a debugger, a kill, or a note asked of this process is
    // delivered here, on its syscall return, as Plan 9 delivers a note
    // there: a stop parks it until its debugger starts it, and a kill
    // or a note exits it, so it never returns to user mode.
    deliver::<A>(nr, args);
    r.unwrap_or_else(|err| {
        set_errstr::<A>(&err);
        u64::MAX
    })
}

/// Run `f` on the current process's error string.
fn with_errstr<A: ProcArch, R>(f: impl FnOnce(&mut [u8; ERRMAX]) -> R) -> R {
    let up = A::up();
    assert!(!up.is_null(), "syscall: no current process");
    // SAFETY: up is the running process, and only its own syscalls, one at a
    // time, use its error string.
    f(unsafe { &mut (*up).errstr })
}

/// Record `err` as the current process's error string, truncated to ERRMAX - 1
/// bytes, ending on a character.
fn set_errstr<A: ProcArch>(err: &Error) {
    with_errstr::<A, _>(|errstr| {
        let n = err.text(&mut errstr[..ERRMAX - 1]);
        errstr[n] = 0;
    });
}

/// The current process's name space, as a new reference to it.
fn pgrp<A: ProcArch>() -> Arc<Pgrp> {
    let up = A::up();
    assert!(!up.is_null(), "syscall: no current process");
    // SAFETY: up is the running process, and only its own syscalls, one at a
    // time, use its name space.
    unsafe { (*up).pgrp.clone() }
}

/// The current process's current directory, as a new reference to it.
fn dot<A: ProcArch>() -> Arc<Chan> {
    let up = A::up();
    assert!(!up.is_null(), "syscall: no current process");
    // SAFETY: up is the running process, and only its own syscalls, one at a
    // time, use its current directory.
    unsafe { (*up).dot().clone() }
}

/// Run `f` on the current process's file descriptors.
fn with_fds<A: ProcArch, R>(f: impl FnOnce(&mut [Option<Arc<Chan>>; NOPEN]) -> R) -> R {
    let up = A::up();
    assert!(!up.is_null(), "syscall: no current process");
    // SAFETY: up is the running process, and only its own syscalls, one at a
    // time, replace its table, which f can't reach.
    unsafe { (*up).fds() }.with(f)
}

/// rfork(flags).  A new child runs first, as Plan 9's sysrfork calls sched
/// once it's ready.
fn sysrfork<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let pid = rfork::<A>(args[0] as u32)?;
    if pid != 0 {
        yield_now::<A>();
    }
    Ok(pid)
}

/// errstr(buf, nbuf): swap the current process's error string with the
/// NUL-terminated string in `buf`, as Plan 9's generrstr.  Both are truncated
/// to fit, and NUL-terminated, in min(nbuf, ERRMAX) bytes.
fn syserrstr<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let (buf, nbuf) = (args[0] as usize, args[1] as usize);
    if nbuf == 0 {
        return Err(EBADARG.into());
    }
    validate_user_range::<A>(buf, nbuf, Access::Write);
    let n = nbuf.min(ERRMAX);
    let mut tmp = [0; ERRMAX];
    copy_from_user::<A>(&mut tmp[..n], buf);
    tmp[n - 1] = 0;
    // The whole buffer was checked, so these copies can't kill the process.
    with_errstr::<A, _>(|errstr| {
        copy_to_user::<A>(buf, &errstr[..n - 1]);
        copy_to_user::<A>(buf + n - 1, &[0]);
        errstr[..n].copy_from_slice(&tmp[..n]);
    });
    Ok(0)
}

/// await(buf, n): wait for a child's exit, and write it into `buf` as Plan
/// 9's sysawait does: "pid utime stime rtime msg", the message quoted as %q
/// quotes it, truncated and NUL-terminated in n bytes, as snprint does.
/// Return the length written, or for n of 0, -1 with the error string as it
/// was, as snprint returns -1 for no room, and the exit is still taken.  r9
/// doesn't account for time, so the times are 0.
fn sysawait<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let (buf, n) = (args[0] as usize, args[1] as usize);
    validate_user_range::<A>(buf, n, Access::Write);
    let w = pwait::<A>()?;
    let mut text = alloc::format!("{} 0 0 0 ", w.pid).into_bytes();
    quote(&w.msg, &mut text);
    if n == 0 {
        return Ok(u64::MAX);
    }
    let m = text.len().min(n - 1);
    copy_to_user::<A>(buf, &text[..m]);
    copy_to_user::<A>(buf + m, &[0]);
    Ok(m as u64)
}

/// Append `s` to `out` as Plan 9's %q quotes it: in single quotes, with each
/// quote doubled, if it's empty or holds a quote or a byte at or below a
/// space, else as it is.
pub(crate) fn quote(s: &[u8], out: &mut Vec<u8>) {
    if !s.is_empty() && !s.iter().any(|&b| b <= b' ' || b == b'\'') {
        out.extend_from_slice(s);
        return;
    }
    out.push(b'\'');
    for &b in s {
        out.push(b);
        if b == b'\'' {
            out.push(b);
        }
    }
    out.push(b'\'');
}

fn sysr1(_args: &[u64; 6]) -> Result<u64, Error> {
    Ok(0)
}

fn sysexits<A: ProcArch>(args: &[u64; 6]) -> ! {
    pexit::<A>(&exits_status::<A>(args[0] as usize))
}

fn sysbrk_<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    // Growing or shrinking the bss changes the layout, which is
    // immutable while an RFMEM sibling shares the address space;
    // asking where the bss starts (an address of 0) changes nothing.
    if args[0] != 0 {
        crate::proc::check_layout_mutable::<A>()?;
    }
    let up = A::up();
    assert!(!up.is_null(), "sysbrk_: no current process");
    // SAFETY: up is the running process, and nothing else refers to its bss
    // while it's in a syscall.
    let limit = vmregion::brk_limit::<A>(unsafe { &(*up).vm_regions });
    let r = ibrk::<A>(unsafe { &mut (*up).bss }, args[0] as usize, limit)?;
    // SAFETY: as above.
    unsafe { (*up).info.set_bss((*up).bss) };
    Ok(r)
}

/// The kernel chunk a pwrite copies the user buffer through, as the 256-byte
/// chunk of Plan 9's conswrite: the device sees only kernel memory, so no
/// user access happens while the console is locked.
const CHUNK: usize = 256;

/// The most a pread asks of a device at once, as the kernel buffer it reads
/// through is bounded.  Plan 9 reads a kernel device for the whole count, and
/// limits only a mounted channel's read, to its iounit; this is that
/// iounit's default, devmnt's MAXRPC less IOHDRSZ.
const IOUNIT: usize = 8192;

/// The offset a pread or pwrite uses, and whether it's the channel's, as
/// Plan 9's offp: the -1 sentinel, u64::MAX, resolves to the channel's
/// offset; any other value is the user's.  Offsets are signed, as Plan 9's
/// vlong, so either one past i64::MAX is Enegoff, and a user range's length
/// added to the result can't overflow u64.
fn offset(c: &Chan, off: u64) -> crate::Result<(u64, bool)> {
    let (off, maintain) = if off == u64::MAX { (c.offset(), true) } else { (off, false) };
    if (off as i64) < 0 {
        return Err(ENEGOFF);
    }
    Ok((off, maintain))
}

/// open(name, mode): the mode checked, as openmode, the name copied out of
/// user memory, the #c/... name resolved to an open channel, and the lowest
/// free descriptor, else Enofd.
fn sysopen<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let (name, mode) = (args[0] as usize, args[1] as u32);
    openmode(mode)?;
    let name = user_name::<A>(name)?;
    let c = open_name(&name, mode, &pgrp::<A>(), &dot::<A>())?;
    with_fds::<A, _>(|fds| {
        let fd = freefd(fds)?;
        fds[fd] = Some(c);
        Ok(fd as u64)
    })
}

/// create(name, mode, perm): the mode checked, as openmode, the name
/// copied out of user memory, its parent resolved and the last element
/// created in it, and the lowest free descriptor for the opened file,
/// else Enofd, as Plan 9's syscreate.
fn syscreate<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let (name, mode, perm) = (args[0] as usize, args[1] as u32, args[2] as u32);
    openmode(mode)?;
    let name = user_name::<A>(name)?;
    let c = create_name(&name, mode, perm, &pgrp::<A>(), &dot::<A>())?;
    with_fds::<A, _>(|fds| {
        let fd = freefd(fds)?;
        fds[fd] = Some(c);
        Ok(fd as u64)
    })
}

/// remove(name): the name copied out of user memory, and the file it
/// names removed, as Plan 9's sysremove.
fn sysremove<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let name = user_name::<A>(args[0] as usize)?;
    remove_name(&name, &pgrp::<A>(), &dot::<A>())?;
    Ok(0)
}

/// chdir(name): the name copied out of user memory, resolved and
/// walked from the current directory, domounted as an open domounts
/// it, and made the current directory, as Plan 9's syschdir.  A file
/// that isn't a directory is Enotdir, as syschdir checks QTDIR, and
/// an empty name is namec's empty file name.  The old directory is
/// dropped here, in the caller's context, as syschdir ccloses it: a
/// mounted tree's clunk may block.  There is no fchdir: Plan 9 has no
/// such syscall, and its libc fchdir goes through fd2path, which
/// needs a channel's name, and r9's channels hold none.
fn syschdir<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let name = user_name::<A>(args[0] as usize)?;
    let c = walk_name(&name, &pgrp::<A>(), &dot::<A>(), true)?;
    if c.qid().kind != QTDIR {
        return Err(ENOTDIR.into());
    }
    let up = A::up();
    assert!(!up.is_null(), "syschdir: no current process");
    // SAFETY: up is the running process, and only its own syscalls, one at a
    // time, change its current directory.
    let old = unsafe { (*up).dot.replace(c) };
    drop(old);
    Ok(0)
}

/// The file's stat record into the caller's buffer, as Plan 9's
/// sysstat and sysfstat do: the record is the device's stat encoded,
/// and a buffer too small for it is Etoosmall, as a short read or
/// write is.  The count returned is the record's length.
fn copy_stat<A: ProcArch>(
    dc: char,
    stat: crate::fcall::Stat,
    edir: usize,
    nedir: u64,
) -> Result<u64, Error> {
    let buf = stat.encode(dc);
    if buf.len() as u64 > nedir {
        return Err(ETOOSMALL.into());
    }
    copy_to_user::<A>(edir, &buf);
    Ok(buf.len() as u64)
}

/// stat(name, edir, nedir): the name copied out of user memory,
/// resolved to its file and domounted, as an open domounts it, and its
/// stat record copied out, as Plan 9's sysstat.
fn sysstat<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let (name, edir, nedir) = (args[0] as usize, args[1] as usize, args[2]);
    let name = user_name::<A>(name)?;
    let c = walk_name(&name, &pgrp::<A>(), &dot::<A>(), true)?;
    let (dc, stat) = c.dev().stat(&c)?;
    copy_stat::<A>(dc, stat, edir, nedir)
}

/// fstat(fd, edir, nedir): the descriptor's channel, and its stat
/// record copied out, as Plan 9's sysfstat.
fn sysfstat<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let (fd, edir, nedir) = (args[0], args[1] as usize, args[2]);
    let c = with_fds::<A, _>(|fds| fdtochan(fds, fd, None))?;
    let (dc, stat) = c.dev().stat(&c)?;
    copy_stat::<A>(dc, stat, edir, nedir)
}

/// The stat record in the caller's buffer, as Plan 9's validstat
/// checks it before syswstat and sysfwstat hand it to the device:
/// copied in, bounded, and decoded, so its size must be the
/// buffer's and its fields must fit.  A record is small — its
/// strings are names — so a buffer past 8 KiB is refused rather
/// than allocated, as a read or write past the iounit is.
fn user_stat<A: ProcArch>(edir: usize, nedir: u64) -> Result<crate::fcall::Stat, Error> {
    if nedir > 8192 {
        return Err(ETOOBIG.into());
    }
    let mut buf = alloc::vec![0u8; nedir as usize];
    copy_from_user::<A>(&mut buf, edir);
    let (_, stat) = crate::fcall::Stat::decode(&buf)?;
    Ok(stat)
}

/// wstat(name, edir, nedir): the name copied out of user memory,
/// the stat record copied in and checked, and the file it names
/// changed to the record's properties, as Plan 9's syswstat.  The
/// count returned is the record's length, as the device's wstat
/// returns it in Plan 9.
fn syswstat<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let (name, edir, nedir) = (args[0] as usize, args[1] as usize, args[2]);
    let name = user_name::<A>(name)?;
    let stat = user_stat::<A>(edir, nedir)?;
    wstat_name(&name, &stat, &pgrp::<A>(), &dot::<A>())?;
    Ok(nedir)
}

/// fwstat(fd, edir, nedir): the descriptor's channel, and its
/// file changed to the record's properties, as Plan 9's sysfwstat.
/// A path-only channel refuses EBADFD before any change: it
/// names the file but is not open on it, and a metadata change
/// through it (a proc ctl's mode, a mounted tree's length) is
/// exactly what OPATH withholds.
fn sysfwstat<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let (fd, edir, nedir) = (args[0], args[1] as usize, args[2]);
    let stat = user_stat::<A>(edir, nedir)?;
    let c = with_fds::<A, _>(|fds| fdtochan(fds, fd, None))?;
    if c.path_only() {
        return Err(EBADFD.into());
    }
    wstat_chan(&c, &stat, &pgrp::<A>())?;
    Ok(nedir)
}

/// bind(name0, name1, flag): mount the tree `name0` names on the
/// directory `name1` names, as Plan 9's sysbind, and return the new
/// binding's mount id.  The source is resolved as a bind source, so
/// it crosses a mount point to the tree mounted there; the target is
/// resolved without crossing, as it is the mount point itself.
fn sysbind<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let (name0, name1, flag) = (args[0] as usize, args[1] as usize, args[2] as u32);
    let name0 = user_name::<A>(name0)?;
    let name1 = user_name::<A>(name1)?;
    let pgrp = pgrp::<A>();
    let to = open_name(&name0, OREAD, &pgrp, &dot::<A>())?;
    let from = open_name_nomount(&name1, OREAD, &pgrp, &dot::<A>())?;
    Ok(pgrp.bind(&from, to, flag, None)?)
}

/// mount(fd, afd, name, flag, spec): mount the file tree the 9P server
/// on `fd` serves on the directory `name` names, as Plan 9's sysmount,
/// and return the new binding's mount id.  A process that may not attach
/// or mount is refused.  The connection on `fd` must be open read-write,
/// as the 9P is two-way, and so must the auth channel on `afd`, if one
/// is given.  The attach is devmnt's: the version handshake and the
/// attach over the connection, which returns the tree's root, and the
/// mount point is then resolved and the root bound on it.  The
/// descriptors are closed once the attach has taken the connection, as
/// Plan 9's bindmount closes them, the mount holding its own reference
/// to the tree; on a failure of the attach they stay open.
fn sysmount<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let (fd, afd, name, flag, spec) =
        (args[0], args[1] as i64, args[2] as usize, args[3] as u32, args[4] as usize);
    let pgrp = pgrp::<A>();
    if pgrp.noattach() {
        return Err(ENOATTACH.into());
    }
    let name = user_name::<A>(name)?;
    let spec = if spec == 0 { None } else { Some(user_name::<A>(spec)?) };
    let conn = with_fds::<A, crate::Result<_>>(|fds| fdtochan(fds, fd, Some(ORDWR)))?;
    let auth = if afd >= 0 {
        Some(with_fds::<A, crate::Result<_>>(|fds| fdtochan(fds, afd as u64, Some(ORDWR)))?)
    } else {
        None
    };
    let aname = spec.as_deref().unwrap_or("");
    let root = crate::devmnt::mount(conn, auth, aname)?;
    with_fds::<A, _>(|fds| {
        fds[fd as usize] = None;
        if afd >= 0 {
            fds[afd as usize] = None;
        }
    });
    let from = open_name_nomount(&name, OREAD, &pgrp, &dot::<A>())?;
    Ok(pgrp.bind(&from, root, flag, spec)?)
}

/// Serve the tree behind the directory `rootfd` names on the
/// connection `connfd` names, as exportfs's main loop does: read
/// T-messages, dispatch them, write the R-messages back, until the
/// connection closes, when it returns 0.  The connection must be
/// ORDWR, as the server reads and writes it, and the root a
/// directory, as the tree served is one.
fn sysserve<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let (connfd, rootfd) = (args[0], args[1]);
    let conn = with_fds::<A, crate::Result<_>>(|fds| fdtochan(fds, connfd, Some(ORDWR)))?;
    let root = with_fds::<A, crate::Result<_>>(|fds| fdtochan(fds, rootfd, Some(OREAD)))?;
    if root.qid().kind != QTDIR {
        return Err(ENOTDIR.into());
    }
    crate::serve::serve(&conn, root).map_err(Error::from)?;
    Ok(0)
}

/// unmount(name0, name1): remove the binding for the tree `name0`
/// names at the directory `name1` names, or all of them if `name0`
/// is null, as Plan 9's sysunmount.  The mounted tree is resolved as
/// an open, so it crosses a mount point to the tree mounted there,
/// and the mount point is resolved without crossing, as it is the
/// mount point itself.
fn sysunmount<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let (name0, name1) = (args[0] as usize, args[1] as usize);
    let pgrp = pgrp::<A>();
    let mounted = if name0 == 0 {
        None
    } else {
        Some(open_name(&user_name::<A>(name0)?, OREAD, &pgrp, &dot::<A>())?)
    };
    let from = open_name_nomount(&user_name::<A>(name1)?, OREAD, &pgrp, &dot::<A>())?;
    pgrp.unmount(&from, mounted.as_ref())?;
    Ok(0)
}

/// pipemode(fd, mode): pipe(fd) with a creation mode (#364), a
/// subset of OCEXEC|ONONBLOCK. Any other bit is Ebadarg before
/// anything is created or published, touching nothing. A new
/// syscall number, not a second PIPE argument, so the legacy
/// PIPE ABI (one argument, the rest unspecified) is exact.
fn syspipemode<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let mode = u32::try_from(args[1]).map_err(|_| EBADARG)?;
    if mode & !(OCEXEC | ONONBLOCK) != 0 {
        return Err(EBADARG.into());
    }
    syspipe::<A>(args, mode)
}

/// pipe(fd): create a pipe and put its two ends on two
/// descriptors, as Plan 9's syspipe — attach to #| once, so both
/// ends are one pipe, walk to data and data1, open both
/// read-write, install them, and write the two descriptors back
/// to the user's array, as two ints. Legacy PIPE calls this with
/// mode 0; PIPEMODE passes a validated OCEXEC|ONONBLOCK subset,
/// set on both channels before either descriptor is published,
/// so pipe2(O_CLOEXEC|O_NONBLOCK) is atomic at creation. There
/// is no window in which a sibling sharing the fd group (rfork
/// without RFFDG/RFCFDG) could exec with, or a RFFDG copy could
/// inherit, an end not yet carrying its creation flags: exec's
/// close-on-exec sweep and the fd-group copy both take the same
/// Fds lock the install below holds, and by the time either can
/// run, both published ends are already flagged.
fn syspipe<A: ProcArch>(args: &[u64; 6], mode: u32) -> Result<u64, Error> {
    let fds = args[0] as usize;
    // Two ints, as Plan 9's syspipe writes fd[2] to the user's address:
    // checked first, so a bad address kills the process before a pipe
    // is made.
    validate_user_range::<A>(fds, 8, Access::Write);
    let dir = devpipe::PIPE.attach("")?;
    let d0 = devpipe::PIPE.walk(&dir, &["data"])?;
    let d1 = devpipe::PIPE.walk(&dir, &["data1"])?;
    drop(dir);
    let c0 = devpipe::PIPE.open(&d0, ORDWR)?;
    let c1 = devpipe::PIPE.open(&d1, ORDWR)?;
    // The creation flags, on both channels while they are still
    // unpublished: nothing outside this syscall can name either
    // end yet, so no observer can catch one unflagged.
    if mode & OCEXEC != 0 {
        c0.set_cexec(true);
        c1.set_cexec(true);
    }
    if mode & ONONBLOCK != 0 {
        c0.set_nonblock(true);
        c1.set_nonblock(true);
    }
    // Install both, as Plan 9's newfd2, under the one Fgrp lock:
    // two distinct free descriptors are proven first, so a table
    // with one slot left publishes neither end (both channels
    // are then dropped outside the lock and the pipe freed)
    // instead of publishing one and retracting it.
    let mut ends = [Some(c0), Some(c1)];
    let installed = with_fds::<A, _>(|fds| {
        let fd0 = freefd(fds)?;
        let fd1 = fds
            .iter()
            .enumerate()
            .find(|(i, slot)| *i != fd0 && slot.is_none())
            .map(|(i, _)| i)
            .ok_or_else(|| Error::from(crate::error::ENOFD))?;
        fds[fd0] = ends[0].take();
        fds[fd1] = ends[1].take();
        Ok::<_, Error>((fd0, fd1))
    });
    let (fd0, fd1) = installed?;
    let mut buf = [0u8; 8];
    buf[..4].copy_from_slice(&(fd0 as u32).to_le_bytes());
    buf[4..].copy_from_slice(&(fd1 as u32).to_le_bytes());
    copy_to_user::<A>(fds, &buf);
    Ok(0)
}

/// The longest name, with its NUL, as the 64 KiB Plan 9's validname0 scans.
const NAMEMAX: usize = 1 << 16;

/// The name at user address `name`, copied into the kernel, as Plan 9's
/// validnamedup: the NUL found within NAMEMAX bytes, else "name too long",
/// and UTF-8.  It's copied a piece at a time, so the copy is only as long
/// as the name.  An unmapped byte before the NUL kills the process, as
/// validname0's scan of user memory faults, with what was copied freed first.
fn user_name<A: ProcArch>(name: usize) -> Result<String, Error> {
    let mut s = Vec::new();
    loop {
        let mut piece = [0u8; 256];
        let Some(n) = try_copy_str_from_user::<A>(&mut piece, name.saturating_add(s.len())) else {
            drop(s);
            bad_address::<A>()
        };
        s.try_reserve(n).map_err(|_| ENOVMEM)?;
        s.extend_from_slice(&piece[..n]);
        if s.len() >= NAMEMAX {
            return Err(ENAMETOOLONG.into());
        }
        if n < piece.len() {
            return String::from_utf8(s).map_err(|_| EBADARG.into());
        }
    }
}

/// exec(name, argv): as Plan 9's sysexec, with exec::sysexec.  On success,
/// it doesn't return: the new program starts with its FP/SIMD registers
/// zero, as procsetup's FPinit, and every other register but its arguments
/// zero, as the dispatcher's write of the result is replaced.
fn sysexec<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let name = user_name::<A>(args[0] as usize)?;
    let regs = exec::sysexec::<A>(name, args[1] as usize)?;
    A::fp_restore(&A::Fp::default());
    // exec installed the new image's thread pointer (zero without TLS).
    // SAFETY: this is the process's syscall, which holds nothing, and exec
    // mapped the program's text and stack.
    unsafe { A::enter_user(&regs) }
}

/// close(fd): the descriptor's channel, of any mode, taken from the table and
/// dropped, as Plan 9's close.
fn sysclose<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let fd = args[0];
    let c = with_fds::<A, crate::Result<_>>(|fds| {
        fdtochan(fds, fd, None)?;
        Ok(fds[fd as usize].take())
    })?;
    drop(c);
    Ok(0)
}

/// dup(old, new): the channel of `old`, of any mode, copied onto `new`, as
/// Plan 9's sysdup.  A `new` of -1 is the lowest free descriptor, else Enofd;
/// any other must be in range, and whatever it held is dropped after the
/// copy, so a dup over an open fd closes the old occupant.
fn sysdup<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let (old, new) = (args[0], args[1]);
    let (new, oc) = with_fds::<A, crate::Result<_>>(|fds| {
        let c = fdtochan(fds, old, None)?;
        let new = if new == u64::MAX { freefd(fds)? } else { new as usize };
        let slot = fds.get_mut(new).ok_or(EBADFD)?;
        Ok((new, slot.replace(c)))
    })?;
    drop(oc);
    Ok(new as u64)
}

/// pread(fd, buf, len, offset): the buffer checked first, as Plan 9's read,
/// the channel for OREAD, the offset resolved, and one device read of the
/// whole count, as Plan 9's read is, though of IOUNIT at most, as r9's is
/// through a kernel buffer, copied out: a device that waits, such as cons
/// for a line, mustn't be read again in the same call.  On a successful read, the
/// channel's offset advances by the bytes read, at an explicit offset too,
/// as Plan 9's read does, though its read(2) and its write don't.
fn syspread<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let (fd, buf, len) = (args[0], args[1] as usize, args[2] as usize);
    validate_user_range::<A>(buf, len, Access::Write);
    let c = with_fds::<A, _>(|fds| fdtochan(fds, fd, Some(OREAD)))?;
    let (off, _) = offset(&c, args[3])?;
    let n = IOUNIT.min(len);
    let mut kbuf = Vec::new();
    kbuf.try_reserve_exact(n).map_err(|_| ENOVMEM)?;
    kbuf.resize(n, 0);
    let m = c.dev().read(&c, &mut kbuf, off)? as usize;
    copy_to_user::<A>(buf, &kbuf[..m]);
    // At an explicit offset, the channel's offset wasn't checked, so the add
    // wraps, as Plan 9's vlong does, and a later use of it is Enegoff.
    c.set_offset(c.offset().wrapping_add(m as u64));
    Ok(m as u64)
}

/// pwrite(fd, buf, len, offset): the buffer checked first, as Plan 9's write,
/// the channel for OWRITE, a directory refused, the offset resolved, and the
/// bytes copied through the kernel chunk.  At the -1 offset, the channel's
/// offset advances by the bytes requested before the write, and a short write
/// or a device error rewinds it, as Plan 9's write does.  A pipe write goes
/// in units up to MAXATOMIC, one device write each, so a write up to
/// MAXATOMIC is atomic, as Plan 9's qwrite is; a file with a write unit
/// (a udp data file) takes the whole guest write in one device call, up to
/// its bound, and a longer write is refused rather than split across
/// datagrams; other devices keep the 256-byte chunk, so the console lock
/// is never held over user memory. On an OAPPEND channel the offset is
/// ignored, explicit or not, and the device selects the file's live end
/// under its lock in the same operation as the write: an environment
/// append goes in one device call up to the device's declared bound
/// (Maxenvsize), so the whole guest write is the atomic unit, a longer
/// append is refused whole before any kernel buffer is reserved or
/// copied into, and the device leaves the channel's offset at the new
/// end. Console and pipe appends keep their chunking, their writes
/// already ignoring the offset. The append state is read once, here,
/// and that one decision drives the chunking, the device write and
/// the offset update: a concurrent fdctl toggling OAPPEND on the
/// shared channel mid-write cannot make them disagree.
fn syspwrite<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let (fd, buf, len) = (args[0], args[1] as usize, args[2] as usize);
    validate_user_range::<A>(buf, len, Access::Read);
    let c = with_fds::<A, _>(|fds| fdtochan(fds, fd, Some(OWRITE)))?;
    if c.qid().kind == QTDIR {
        return Err(EISDIR.into());
    }
    // The one append decision for this write (see above).
    let append = c.append();
    let (off, maintain) = if append { (0, false) } else { offset(&c, args[3])? };
    // An indivisible write longer than the file's unit is refused
    // whole, before the offset advances or any of it is sent.
    let write_unit = c.dev().write_unit(&c);
    if write_unit.is_some_and(|max| len > max) {
        return Err(ETOOBIG.into());
    }
    // An indivisible append longer than the device's hard bound
    // is refused whole before the heap buffer below is reserved
    // or any user bytes are copied: the bound is what the
    // device could ever accept, so a caller asking for more
    // cannot make the kernel allocate its chosen length first
    // and only then be told no. Bytes and offset are untouched.
    let append_limit = if append { c.dev().append_limit(&c) } else { None };
    if append_limit.is_some_and(|max| len > max) {
        return Err(ETOOBIG.into());
    }
    // A pipe unit can be 64 KiB, too big for the stack, so it's allocated;
    // the console's 256-byte chunk stays on the stack.  An indivisible
    // write is allocated too, and goes in one device call.  The heap
    // buffer is reserved before the offset advances, so an ENOVMEM
    // failure leaves the channel exactly as it was.
    let pipe = c.dev().dc() == '|';
    // An indivisible append is one device call, as above, of
    // at most the bound just checked; the heap buffer is
    // reserved before anything is written, so an ENOVMEM
    // failure appends nothing.
    let append_unit = append_limit.is_some();
    let heap_unit = pipe || write_unit.is_some() || append_unit;
    let unit = if write_unit.is_some() || append_unit {
        len.max(1)
    } else if pipe {
        MAXATOMIC
    } else {
        CHUNK
    };
    let mut heap = Vec::new();
    if heap_unit {
        heap.try_reserve_exact(unit.min(len)).map_err(|_| ENOVMEM)?;
    }
    if maintain {
        c.set_offset(off + len as u64);
    }
    let mut total = 0;
    let mut err = None;
    let mut stack = [0u8; CHUNK];
    for pos in (0..len).step_by(unit) {
        let n = unit.min(len - pos);
        if heap_unit && heap.try_reserve_exact(n).is_err() {
            err = Some(ENOVMEM);
            break;
        }
        let chunk: &mut [u8] = if heap_unit {
            heap.resize(n, 0);
            &mut heap
        } else {
            &mut stack[..n]
        };
        copy_from_user::<A>(chunk, buf + pos);
        match c.dev().write_append(&c, chunk, off + pos as u64, append) {
            Ok(m) => {
                total += m as usize;
                // A short write is where the device stopped, as one call of
                // Plan 9's write.
                if (m as usize) < n {
                    break;
                }
            }
            Err(e) => {
                err = Some(e);
                break;
            }
        }
    }
    if maintain {
        // A device error rewinds the whole advance, a short write the
        // difference: the offset is where the write left it.
        match err {
            Some(e) => {
                c.set_offset(off);
                return Err(e.into());
            }
            None if total < len => c.set_offset(off + total as u64),
            None => {}
        }
    } else if let Some(e) = err {
        return Err(e.into());
    } else if append && !append_unit {
        // A console or pipe append: the device ignored the
        // offset, so advance it by what was written, as a
        // maintained write does. An indivisible (environment)
        // append's offset is already the new end, set by the
        // device under its lock from the same captured
        // decision; overwriting it here with a stale sum
        // would lose exactly what atomicity bought.
        c.set_offset(c.offset().wrapping_add(total as u64));
    }
    Ok(total as u64)
}

/// seek(fd, off, whence): the channel of any mode but path-only
/// (EBADFD: it has no I/O position to move or report), the base 0, the current
/// offset, or the file's length, for whence 0, 1 or 2, plus the offset, as
/// Plan 9's sseek, and the result stored on the channel and returned.
/// Offsets are signed, as Plan 9's vlong, so a result below 0 or past
/// i64::MAX is Enegoff, and the result can't be the -1 of a failed syscall.
/// A directory can only be sought to its start, whence 0 and offset 0, and
/// anything else is Eisdir, as sseek checks before the offset.  A bad whence
/// is Ebadarg.
fn sysseek<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let (fd, off, whence) = (args[0], args[1], args[2]);
    let c = with_fds::<A, _>(|fds| fdtochan(fds, fd, None))?;
    if c.path_only() {
        return Err(EBADFD.into());
    }
    let dir = c.qid().kind == QTDIR;
    let base = match whence {
        0 if dir && off != 0 => return Err(EISDIR.into()),
        1 | 2 if dir => return Err(EISDIR.into()),
        0 => 0,
        1 => c.offset() as i64,
        2 => c.length() as i64,
        _ => return Err(EBADARG.into()),
    };
    let r = base.checked_add(off as i64).filter(|r| *r >= 0).ok_or(ENEGOFF)? as u64;
    c.set_offset(r);
    Ok(r)
}

/// fdctl(fd, cmd, arg): set or clear a flag on the descriptor's
/// channel (r9 extension). The commands are FDCTL_APPEND,
/// FDCTL_NONBLOCK and FDCTL_CEXEC, arg 1 to set OAPPEND, ONONBLOCK or OCEXEC and 0 to
/// clear it, as fcntl F_SETFL toggles O_APPEND and O_NONBLOCK
/// on a POSIX descriptor: the flags are the channel's, so
/// every descriptor naming it — dup aliases, a forked child's
/// copy, a descriptor reopened through another language's
/// boundary — sees the one state, and no spare descriptor is
/// needed to change it. Setting append on a device that
/// cannot append atomically, or nonblock on a device whose
/// I/O may block, is Enotsup, as an OAPPEND or ONONBLOCK open
/// there is, and touches nothing; clearing either always
/// succeeds. A path-only channel refuses Ebadfd before any
/// change, as seek and fwstat do: it names the file but is
/// not open on it, so its status flags are the ones its
/// open chose and no boundary may mutate them afterwards
/// (OPATH|OAPPEND was already refused at open; letting
/// fdctl set append later would reopen that hole). A bad
/// descriptor is Ebadfd, an unknown command or argument
/// Ebadarg.
fn sysfdctl<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let (fd, cmd, arg) = (args[0], args[1], args[2]);
    if !matches!(cmd, FDCTL_APPEND | FDCTL_NONBLOCK | FDCTL_CEXEC) || arg > 1 {
        return Err(EBADARG.into());
    }
    let c = with_fds::<A, _>(|fds| fdtochan(fds, fd, None))?;
    if c.path_only() {
        return Err(EBADFD.into());
    }
    match cmd {
        FDCTL_APPEND => {
            if arg == 1 && !append_dc(c.dev().dc()) {
                return Err(ENOTSUP.into());
            }
            c.set_append(arg == 1);
        }
        FDCTL_NONBLOCK => {
            if arg == 1 && !nonblocking_dc(c.dev().dc()) {
                return Err(ENOTSUP.into());
            }
            c.set_nonblock(arg == 1);
        }
        // OCEXEC is a channel flag like the others, toggled
        // after creation as F_SETFD does (#364) — creation-time
        // close-on-exec is syspipe's mode, applied before
        // publication; dup aliases share it.
        _ => c.set_cexec(arg == 1),
    }
    Ok(0)
}

/// The status for exits(ptr): empty for a null pointer, otherwise the string
/// at `ptr`, truncated to ERRMAX - 1 bytes as Plan 9's sysexits does.
fn exits_status<A: ProcArch>(ptr: usize) -> Vec<u8> {
    if ptr == 0 {
        return Vec::new();
    }
    let mut buf = [0; ERRMAX - 1];
    let n = copy_str_from_user::<A>(&mut buf, ptr);
    buf[..n].to_vec()
}

/// Collect the ready subset and whether any watched native /net fd is
/// backed by the polled external NIC. Validate every channel even if
/// an earlier channel is ready.
fn scan_readiness(chans: &[Option<Arc<Chan>>; NOPEN]) -> Result<(u64, bool), Error> {
    let mut ready = 0;
    let mut polled = false;
    for (fd, chan) in chans.iter().enumerate() {
        if let Some(chan) = chan {
            let state = chan.dev().read_ready(chan)?;
            if state.ready {
                ready |= 1 << fd;
            }
            polled |= state.polled;
        }
    }
    Ok((ready, polled))
}

/// A real polled device may already have packets waiting in its receive
/// ring. Process a bounded batch once per scan without consuming the
/// owner's stream/datagrams or sleeping for absent packets.
fn scan_readiness_with_progress(
    chans: &[Option<Arc<Chan>>; NOPEN],
    watch: Option<&crate::readiness::Watch>,
) -> Result<(u64, bool), Error> {
    let state = scan_readiness(chans)?;
    if state.1 {
        crate::devip::progress_readiness();
        // The progress hook itself may publish unrelated packets. Clear
        // that notification *before* re-scanning every watched state;
        // new changes latch again. Otherwise continuous irrelevant input
        // could make a waiting syscall spin instead of sleeping a tick.
        if let Some(watch) = watch {
            watch.begin_scan();
        }
        scan_readiness(chans)
    } else {
        Ok(state)
    }
}

/// waitread(mask, timeout_ms): bit n names descriptor n, including a
/// caller-owned cancellation pipe if desired. Return the ready subset,
/// zero on timeout, -1 on error. A negative timeout means indefinite
/// (-1 only); zero takes a snapshot. Readiness is advisory, never a
/// reservation of bytes against another reader. Capture channel references
/// once, so descriptor recycling cannot silently substitute a new file.
fn syswaitread<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let mask = args[0];
    let timeout = args[1] as i64;
    if mask == 0 || mask >> NOPEN != 0 || !(-1..=i64::from(u32::MAX)).contains(&timeout) {
        return Err(EBADARG.into());
    }
    let chans = with_fds::<A, _>(|fds| {
        let mut chans = [const { None }; NOPEN];
        for (fd, chan) in chans.iter_mut().enumerate() {
            if mask & (1 << fd) != 0 {
                *chan = Some(fdtochan(fds, fd as u64, Some(OREAD))?);
            }
        }
        Ok::<_, Error>(chans)
    })?;
    let deadline = if timeout > 0 {
        let hz = crate::clock::frequency().ok_or(crate::error::ENOTSUP)?;
        let now = crate::clock::now().ok_or(crate::error::ENOTSUP)?;
        Some(
            crate::clock::checked_deadline(now, Duration::from_millis(timeout as u64), hz)
                .ok_or(EBADARG)?,
        )
    } else {
        None
    };
    // Snapshots and already-ready waits do not need a registration
    // (and must not fail just because all sleep registrations are in use).
    let (ready, _) = scan_readiness_with_progress(&chans, None)?;
    if ready != 0 || timeout == 0 {
        return Ok(ready);
    }
    if let Some(end) = deadline
        && crate::clock::now().ok_or(crate::error::ENOTSUP)? >= end
    {
        return Ok(0);
    }

    let watch = crate::readiness::Watch::new()?;
    loop {
        // Register before re-scanning: changes between the initial
        // snapshot, registration and sleep are either observed in
        // this scan or latched by Watch.
        watch.begin_scan();
        let (ready, polled) = scan_readiness_with_progress(&chans, Some(&watch))?;
        if ready != 0 {
            return Ok(ready);
        }
        let wake_at = if deadline.is_some() || polled {
            let now = crate::clock::now().ok_or(crate::error::ENOTSUP)?;
            if deadline.is_some_and(|end| now >= end) {
                return Ok(0);
            }
            if polled {
                // The current GENET driver exposes a polled receive ring;
                // only a wait watching that medium needs a periodic wake.
                // Use the original absolute user deadline as an upper bound.
                let hz = crate::clock::frequency().ok_or(crate::error::ENOTSUP)?;
                let poll_at = crate::clock::checked_deadline(now, Duration::from_millis(1), hz);
                Some(match (poll_at, deadline) {
                    (Some(poll), Some(end)) => poll.min(end),
                    (Some(poll), None) => poll,
                    (None, Some(end)) => end,
                    (None, None) => return Err(EBADARG.into()),
                })
            } else {
                deadline
            }
        } else {
            None
        };
        if let Some(wake_at) = wake_at {
            tsleep_until::<A>(watch.rendez(), || watch.changed(), wake_at)?;
        } else {
            crate::proc::sleep::<A>(watch.rendez(), || watch.changed());
        }
    }
}

/// wordwait(addr, expected, timeout_ms): sleep while the aligned
/// u32 at `addr` equals `expected` (#309; sys::WORDWAIT). A
/// misaligned address is a bad argument; an unreadable one kills
/// the process, as validaddr does for every syscall.
fn syswordwait<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let addr = args[0] as usize;
    if !addr.is_multiple_of(4) {
        return Err(EBADARG.into());
    }
    validate_user_range::<A>(addr, 4, Access::Read);
    Ok(crate::wordwait::word_wait::<A>(addr, args[1] as u32, args[2] as i64)?)
}

/// wordwake(addr, n): wake at most `n` wordwait sleepers on `addr`
/// in this address space, oldest first (#309; sys::WORDWAKE).
fn syswordwake<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let addr = args[0] as usize;
    if !addr.is_multiple_of(4) {
        return Err(EBADARG.into());
    }
    validate_user_range::<A>(addr, 4, Access::Read);
    Ok(crate::wordwait::word_wake::<A>(addr, args[1] as u32))
}

/// sleep(ms): yield if zero or negative, else sleep at least one tick, as
/// Plan 9's syssleep. Only its timeout wakes it, and it returns 0.
/// A delay outside the monotonic counter's range is a bad argument.
fn syssleep<A: ProcArch>(args: &[u64; 6]) -> Result<u64, Error> {
    let up = A::up();
    assert!(!up.is_null(), "syssleep: no current process");
    let n = args[0] as i64;
    if n <= 0 {
        yield_now::<A>();
    } else {
        // SAFETY: up is the running process, set by schedule, which resumes
        // it here.  Its sleep Rendez is its own, and its syscalls run one at
        // a time.
        let r = unsafe { &(*up).sleep };
        try_tsleep::<A>(r, || false, Duration::from_millis(n as u64).max(TICK))?;
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chan::{ORCLOSE, ORDWR};
    use crate::dat::ProcArch;
    use crate::error::{
        EBADARG, EBADFD, EBADUSEFD, EHUNGUP, ENOATTACH, ENOFD, ENONEXIST, ENOTSUP, ETOOSMALL,
        EUNION, EUNMOUNT,
    };
    use crate::fake::{Fake, Mem, cons_output, fake_cons, user_mem};
    use crate::mcslock::LockNode;
    use crate::mem::PAGE_SIZE_4K;
    use crate::proc::{newproc, reap};
    use alloc::string::String;
    use alloc::sync::Arc;

    /// Run `f` as a new process, which is then reaped.
    fn as_proc<R>(f: impl FnOnce() -> R) -> R {
        let mut p = newproc::<Fake>(|| {}).expect("newproc failed");
        Fake::set_up(&mut *p);
        let r = f();
        Fake::set_up(core::ptr::null_mut());
        // SAFETY: nothing runs in the fake process.
        unsafe { reap(*p) };
        r
    }

    /// The current process's error string, up to its NUL.
    fn current_errstr() -> Vec<u8> {
        // SAFETY: as_proc set up the current process.
        let e = unsafe { (*Fake::up()).errstr };
        e[..e.iter().position(|&b| b == 0).unwrap()].to_vec()
    }

    /// The ELF loader's test program, built by xtask (user/elftest).
    static ELFTEST: &[u8] = include_bytes!(concat!(env!("R9_USER_BIN"), "/elftest"));

    static BOOT: &[crate::devroot::BootFile] = &[
        crate::devroot::BootFile { name: "elftest", data: ELFTEST },
        crate::devroot::BootFile { name: "bad", data: b"not an image" },
    ];

    #[test]
    fn exec_failures_return() {
        as_proc(|| {
            crate::devroot::init(&BOOT);
            let mut mem = user_mem();
            let base = mem.base();
            // A name at the start of the page, and argv's array, then its
            // strings, from 256 on.
            let exec = |mem: &mut crate::fake::Mem, name: &str| {
                mem.0[..name.len()].copy_from_slice(name.as_bytes());
                mem.0[name.len()] = 0;
                let r = syscall::<Fake>(EXEC, [base as u64, (base + 256) as u64, 0, 0, 0, 0]);
                (r, String::from_utf8(current_errstr()).unwrap())
            };
            let failed = |e: &str| (u64::MAX, String::from(e));
            mem.0[256..264].copy_from_slice(&((base + 512) as u64).to_le_bytes());
            mem.0[512..517].copy_from_slice(b"name\0");

            assert_eq!(exec(&mut mem, "/bin/nosuch"), failed("'/bin/nosuch' file does not exist"));
            assert_eq!(exec(&mut mem, "/bin"), failed("'/bin' cannot exec directory"));
            assert_eq!(exec(&mut mem, "#c/cons"), failed("'#c/cons' permission denied"), "0660");
            assert_eq!(exec(&mut mem, "/bin/bad"), failed("exec header invalid"));

            // Arguments past a quarter of the stack: the same string, at
            // most a page, three times over.
            let s = vec![b'a'; PAGE_SIZE_4K - 513];
            mem.0[512..PAGE_SIZE_4K - 1].copy_from_slice(&s);
            mem.0[PAGE_SIZE_4K - 1] = 0;
            let n = <Fake as crate::dat::MMU>::USTKSIZE / 4 / s.len() + 1;
            for i in 0..n {
                let at = 256 + 8 * i;
                mem.0[at..at + 8].copy_from_slice(&((base + 512) as u64).to_le_bytes());
            }
            mem.0[256 + 8 * n..264 + 8 * n].fill(0);
            assert_eq!(exec(&mut mem, "/bin/elftest"), failed("virtual memory allocation failed"));

            // The process is as it was, its descriptors included.
            // SAFETY: as_proc set up the current process.
            let open = unsafe { (*Fake::up()).fds().with(|fds| fds.iter().flatten().count()) };
            assert_eq!(open, 3, "the console's three");
        });
    }

    #[test]
    fn wordwait_checks_the_word_before_sleeping() {
        // The fake cannot switch, so only the non-sleeping paths
        // run here; the sleeping paths are the guest proof's.
        as_proc(|| {
            let mut mem = user_mem();
            let base = mem.base();
            mem.0[0..4].copy_from_slice(&7u32.to_ne_bytes());
            let wait = |expected: u64, timeout: u64| {
                syscall::<Fake>(WORDWAIT, [base as u64, expected, timeout, 0, 0, 0])
            };
            assert_eq!(wait(6, u64::MAX), 0, "value already changed: no sleep");
            assert_eq!(wait(7, 0), 1, "poll on an equal word: timeout");
            assert_eq!(wait(7, u64::MAX - 1), u64::MAX, "timeout below -1 refused");
            assert_eq!(
                syscall::<Fake>(WORDWAIT, [base as u64 + 2, 7, 0, 0, 0, 0]),
                u64::MAX,
                "misaligned word refused"
            );
            assert_eq!(
                syscall::<Fake>(WORDWAKE, [base as u64, u32::MAX as u64, 0, 0, 0, 0]),
                0,
                "wake with no waiters wakes none"
            );
            assert_eq!(
                syscall::<Fake>(WORDWAKE, [base as u64 + 1, 1, 0, 0, 0, 0]),
                u64::MAX,
                "misaligned wake refused"
            );
        });
    }

    #[test]
    fn sysr1_returns_0() {
        assert_eq!(syscall::<Fake>(SYSR1, [41, 0, 0, 0, 0, 0]), 0);
    }

    #[test]
    fn chdir_moves_where_relative_names_resolve() {
        as_proc(|| {
            let mut mem = user_mem();
            let base = mem.base();
            // A name at the start of the page, for chdir and open alike.
            let call = |mem: &mut crate::fake::Mem, nr: u64, name: &str| {
                mem.0[..name.len()].copy_from_slice(name.as_bytes());
                mem.0[name.len()] = 0;
                let r = syscall::<Fake>(nr, [base as u64, OREAD as u64, 0, 0, 0, 0]);
                (r, String::from_utf8(current_errstr()).unwrap())
            };
            let chdir = |mem: &mut crate::fake::Mem, name: &str| call(mem, CHDIR, name);
            let open = |mem: &mut crate::fake::Mem, name: &str| call(mem, OPEN, name);

            // From the root, dev/time; in /dev, time by its own name.
            assert_eq!(open(&mut mem, "dev/time").0, 3, "relative, from the root");
            assert_eq!(syscall::<Fake>(CLOSE, [3, 0, 0, 0, 0, 0]), 0);
            assert_eq!(chdir(&mut mem, "/dev").0, 0, "chdir /dev");
            assert_eq!(open(&mut mem, "time").0, 3, "relative, from /dev");
            assert_eq!(syscall::<Fake>(CLOSE, [3, 0, 0, 0, 0, 0]), 0);

            // A file is no directory to chdir to, and no name is no
            // name, as syschdir and namec refuse them; dot is unmoved.
            assert_eq!(chdir(&mut mem, "time"), (u64::MAX, String::from("not a directory")));
            assert_eq!(chdir(&mut mem, ""), (u64::MAX, String::from("empty file name")));
            assert_eq!(open(&mut mem, "time").0, 3, "still in /dev");
            assert_eq!(syscall::<Fake>(CLOSE, [3, 0, 0, 0, 0, 0]), 0);

            // .. from /dev stays in #c, and / is the way back.
            assert_eq!(chdir(&mut mem, "..").0, 0, "chdir ..");
            assert_eq!(open(&mut mem, "time").0, 3, ".. stayed in /dev");
            assert_eq!(syscall::<Fake>(CLOSE, [3, 0, 0, 0, 0, 0]), 0);
            assert_eq!(chdir(&mut mem, "/").0, 0, "chdir /");
            assert_eq!(open(&mut mem, "dev/time").0, 3, "from the root again");
            assert_eq!(syscall::<Fake>(CLOSE, [3, 0, 0, 0, 0, 0]), 0);
        });
    }

    #[test]
    fn pwrite_to_the_console() {
        as_proc(pwrite_to_the_console_as_proc);
    }

    fn pwrite_to_the_console_as_proc() {
        let mut mem = user_mem();
        let base = mem.base();
        fake_cons();
        let pwrite = |fd, buf, len| syscall::<Fake>(PWRITE, [fd, buf as u64, len, u64::MAX, 0, 0]);

        mem.0[..6].copy_from_slice(b"hello\n");
        assert_eq!(pwrite(1, base, 6), 6);
        assert_eq!(pwrite(2, base, 5), 5);
        assert_eq!(cons_output(), b"hello\r\nhello");

        assert_eq!(pwrite(1, base, 0), 0, "empty");
        assert_eq!(pwrite(3, base, 6), u64::MAX, "bad fd");
        assert_eq!(cons_output(), b"");

        // Longer than one chunk, and into the read-only page.
        let at = PAGE_SIZE_4K - 10;
        let text: Vec<u8> = (0..300).map(|i| b'a' + (i % 26) as u8).collect();
        mem.0[at..at + text.len()].copy_from_slice(&text);
        assert_eq!(pwrite(1, base + at, 300), 300);
        assert_eq!(cons_output(), text);
    }

    #[test]
    fn a_duped_fd_shares_its_offset() {
        as_proc(|| {
            let mut mem = user_mem();
            let base = mem.base();
            fake_cons();
            let pwrite = |fd, len| syscall::<Fake>(PWRITE, [fd, base as u64, len, u64::MAX, 0, 0]);

            mem.0[..6].copy_from_slice(b"hello\n");
            assert_eq!(pwrite(1, 6), 6);
            assert_eq!(syscall::<Fake>(DUP, [1, 3, 0, 0, 0, 0]), 3, "a dup onto a closed fd");
            assert_eq!(pwrite(3, 6), 6);
            // The write through fd 3 left fd 1's offset at 12: the dup shares
            // its channel, and the channel's offset is where both writes left
            // it.
            assert_eq!(syscall::<Fake>(SEEK, [1, 0, 1, 0, 0, 0]), 12);
            assert_eq!(cons_output(), b"hello\r\nhello\r\n");
        });
    }

    #[test]
    fn a_dup_over_an_open_fd_closes_the_old_occupant() {
        as_proc(|| {
            let mut mem = user_mem();
            let base = mem.base();
            fake_cons();
            mem.0[..8].copy_from_slice(b"#c/cons\0");
            let fd = syscall::<Fake>(OPEN, [base as u64, OWRITE as u64, 0, 0, 0, 0]);
            assert_eq!(fd, 3, "the first free fd");
            // The channel's two references: fd 3's slot, and the one kept
            // here to watch its count.
            let keep = {
                // SAFETY: as_proc set up the current process.
                let c = unsafe { (*Fake::up()).fds().with(|fds| fds[3].clone()) }.expect("fd 3");
                assert_eq!(Arc::strong_count(&c), 2, "the slot and the keep");
                c
            };
            // A dup of fd 1 onto fd 3 copies fd 1's channel in, and drops
            // whatever fd 3 held.
            assert_eq!(syscall::<Fake>(DUP, [1, 3, 0, 0, 0, 0]), 3, "a dup over an open fd");
            assert_eq!(Arc::strong_count(&keep), 1, "the old occupant's");
            // fd 3 is fd 1's channel now, and a write through it moves the
            // shared offset.
            mem.0[8..14].copy_from_slice(b"hello\n");
            assert_eq!(syscall::<Fake>(PWRITE, [3, (base + 8) as u64, 6, u64::MAX, 0, 0]), 6);
            assert_eq!(syscall::<Fake>(SEEK, [1, 0, 1, 0, 0, 0]), 6, "the shared offset");
            assert_eq!(cons_output(), b"hello\r\n");
        });
    }

    #[test]
    fn names_are_up_to_64k() {
        as_proc(|| {
            let mut pages = crate::fake::user_pages(NAMEMAX / PAGE_SIZE_4K + 1);
            let base = pages.as_ptr().addr();
            // SAFETY: the pages are contiguous, and nothing else refers to
            // them while this slice lives.
            let len = pages.len() * PAGE_SIZE_4K;
            let mem =
                unsafe { core::slice::from_raw_parts_mut(pages.as_mut_ptr().cast::<u8>(), len) };
            let open = || syscall::<Fake>(OPEN, [base as u64, OWRITE as u64, 0, 0, 0, 0]);
            mem[..3].copy_from_slice(b"#c/");

            // "#c/" and a's, up to NAMEMAX - 1 bytes, then the terminator:
            // it copies whole and resolves to the walk, whose own error the
            // open reports, showing the end of the name, as Plan 9's
            // namelenerror shortens an element too long to show.
            let shown = alloc::format!("'...{}' {ENONEXIST}", "a".repeat(ERRMAX / 4));
            for len in [300, NAMEMAX - 1] {
                mem[3..len].fill(b'a');
                mem[len] = 0;
                assert_eq!(open(), u64::MAX, "{len} bytes");
                assert_eq!(current_errstr(), shown.as_bytes(), "{len} bytes");
            }

            // No terminator within NAMEMAX bytes: Plan 9's "name too long",
            // not a truncated open.
            mem[NAMEMAX - 1] = b'a';
            assert_eq!(open(), u64::MAX, "NAMEMAX bytes");
            assert_eq!(current_errstr(), ENAMETOOLONG.as_bytes());
        });
    }

    #[test]
    fn bind_mount_and_unmount() {
        use sys::MBEFORE;
        as_proc(|| {
            let mut mem = user_mem();
            let base = mem.base();
            // The names, NUL-terminated, at fixed offsets in user memory.
            let put = |mem: &mut Mem, off: usize, s: &[u8]| {
                mem.0[off..off + s.len()].copy_from_slice(s);
                mem.0[off + s.len()] = 0;
            };
            put(&mut mem, 0, b"#/");
            put(&mut mem, 16, b"/dev");
            put(&mut mem, 32, b"/dev/boot");
            put(&mut mem, 48, b"/dev/cons");
            put(&mut mem, 64, b"#//boot");
            let at = |off: usize| base as u64 + off as u64;
            let bind = |n0, n1, flag| syscall::<Fake>(BIND, [n0, n1, flag, 0, 0, 0]);
            let open = |name, mode| syscall::<Fake>(OPEN, [name, mode, 0, 0, 0, 0]);
            let unmount = |n0, n1| syscall::<Fake>(UNMOUNT, [n0, n1, 0, 0, 0, 0]);

            // Bind #/ over /dev: the mount id comes back, and /dev/boot
            // is the root device's boot, while /dev/cons is still the
            // console, from the old node in the union.
            assert_ne!(bind(at(0), at(16), MBEFORE as u64), u64::MAX, "bind");
            assert_ne!(open(at(32), OREAD as u64), u64::MAX, "/dev/boot");
            assert_ne!(open(at(48), OREAD as u64), u64::MAX, "/dev/cons");
            // A bad flag, and an unmount of a tree that is not mounted
            // there, fail.
            assert_eq!(bind(at(0), at(16), 0x20), u64::MAX, "a bad flag");
            assert_eq!(current_errstr(), EBADARG.as_bytes(), "a bad flag");
            assert_eq!(unmount(at(64), at(16)), u64::MAX, "a tree not mounted there");
            assert_eq!(current_errstr(), EUNION.as_bytes(), "a tree not mounted there");
            // Unmounting all of /dev takes boot away and leaves cons.
            assert_eq!(unmount(0, at(16)), 0, "unmount");
            assert_eq!(open(at(32), OREAD as u64), u64::MAX, "boot, gone");
            assert_eq!(current_errstr(), b"'/dev/boot' file does not exist", "boot, gone");
            assert_ne!(open(at(48), OREAD as u64), u64::MAX, "cons, back");
            assert_eq!(unmount(0, at(16)), u64::MAX, "nothing mounted");
            assert_eq!(current_errstr(), EUNMOUNT.as_bytes(), "nothing mounted");
        });
    }

    #[test]
    fn read_time_through_a_bind_mount() {
        // What the aarch64 smoke test does (CI run 47438885972): bind /dev
        // over /bin, then open and read /bin/time through the mount,
        // entirely through syscalls, as the shell's cat does. The read must
        // return the time and then EOF. The guest hang turned out to be the
        // smoke harness's prompt count, not this, but this pins the
        // syscall side down.
        use sys::MBEFORE;
        as_proc(|| {
            static CLOCK: crate::clock::Ops =
                crate::clock::Ops { now: || 1000, frequency: || 1000, set_timer: |_| {} };
            crate::clock::init(&CLOCK);
            crate::devroot::init(&BOOT);
            let mut mem = user_mem();
            let base = mem.base();
            let put = |mem: &mut Mem, off: usize, s: &[u8]| {
                mem.0[off..off + s.len()].copy_from_slice(s);
                mem.0[off + s.len()] = 0;
            };
            put(&mut mem, 0, b"/dev");
            put(&mut mem, 16, b"/bin");
            put(&mut mem, 32, b"/bin/time");
            let at = |off: usize| base as u64 + off as u64;
            let bind = |n0, n1, flag| syscall::<Fake>(BIND, [n0, n1, flag, 0, 0, 0]);
            let open = |name, mode| syscall::<Fake>(OPEN, [name, mode, 0, 0, 0, 0]);
            let pread = |fd, len, off| syscall::<Fake>(PREAD, [fd, base as u64, len, off, 0, 0]);

            assert_ne!(bind(at(0), at(16), MBEFORE as u64), u64::MAX, "bind /dev over /bin");
            let fd = open(at(32), OREAD as u64);
            assert_ne!(fd, u64::MAX, "/bin/time");
            // As cat reads it: all of it, then nothing, its end.
            assert_eq!(pread(fd, 600, u64::MAX), 78, "the whole time text");
            assert_eq!(pread(fd, 600, u64::MAX), 0, "the end");
            let fields: Vec<&str> =
                core::str::from_utf8(&mem.0[..78]).unwrap().split_whitespace().collect();
            assert_eq!(fields, ["1", "1000000000", "1000", "1000"], "the time, through the mount");
        });
    }

    #[test]
    fn mount_mounts_the_tree_on_a_descriptor() {
        use sys::MBEFORE;
        as_proc(|| {
            let mut mem = user_mem();
            let base = mem.base();
            let put = |mem: &mut Mem, off: usize, s: &[u8]| {
                mem.0[off..off + s.len()].copy_from_slice(s);
                mem.0[off + s.len()] = 0;
            };
            put(&mut mem, 0, b"/dev");
            put(&mut mem, 16, b"/dev/hello");
            put(&mut mem, 32, b"/dev/cons");
            let at = |off: usize| base as u64 + off as u64;
            let open = |name, mode| syscall::<Fake>(OPEN, [name, mode, 0, 0, 0, 0]);
            // The read buffer is in the first page, clear of the names
            // above, so the file's contents do not overwrite them.
            let pread =
                |fd, len, off| syscall::<Fake>(PREAD, [fd, base as u64 + 1024, len, off, 0, 0]);
            let close = |fd| syscall::<Fake>(CLOSE, [fd, 0, 0, 0, 0, 0]);
            // A 9P connection, on a descriptor, mounted over /dev: the
            // fake server's tree, so /dev/hello is the server's file.
            let conn = crate::fake9p::conn();
            // SAFETY: as_proc set up the current process.
            unsafe {
                (*Fake::up()).fds().with(|fds| fds[3] = Some(conn));
            }
            let mount = syscall::<Fake>(MOUNT, [3, u64::MAX, at(0), MBEFORE as u64, 0, 0]);
            assert_ne!(mount, u64::MAX, "mount");
            // The descriptor is closed by the mount, and the tree shows.
            assert_eq!(close(3), u64::MAX, "the descriptor, closed");
            assert_eq!(current_errstr(), EBADFD.as_bytes(), "the descriptor, closed");
            // The server's file, through the mount.
            let fd = open(at(16), OREAD as u64);
            assert_ne!(fd, u64::MAX, "/dev/hello");
            assert_eq!(pread(fd, 600, u64::MAX), 10, "the file's length");
            assert_eq!(&mem.0[1024..1034], b"hello, 9P\n", "the file's contents");
            assert_eq!(pread(fd, 600, u64::MAX), 0, "the end");
            // And the console, through the union, is still there.
            assert_ne!(open(at(32), OREAD as u64), u64::MAX, "/dev/cons");
            assert_eq!(syscall::<Fake>(UNMOUNT, [0, at(0), 0, 0, 0, 0]), 0, "unmount");
        });
    }

    #[test]
    fn create_stat_remove_through_a_mount() {
        use sys::{DMDIR, MBEFORE};
        as_proc(|| {
            let mut mem = user_mem();
            let base = mem.base();
            let put = |mem: &mut Mem, off: usize, s: &[u8]| {
                mem.0[off..off + s.len()].copy_from_slice(s);
                mem.0[off + s.len()] = 0;
            };
            put(&mut mem, 0, b"/dev");
            put(&mut mem, 16, b"/dev/hello");
            put(&mut mem, 32, b"/dev/new");
            put(&mut mem, 48, b"/dev/newdir");
            put(&mut mem, 2048, b"hi\n");
            let at = |off: usize| base as u64 + off as u64;
            let close = |fd| syscall::<Fake>(CLOSE, [fd, 0, 0, 0, 0, 0]);
            // The stat buffer is in the first page, clear of the names.
            let stat = |name| syscall::<Fake>(STAT, [name, base as u64 + 1024, 512, 0, 0, 0]);
            let fstat = |fd| syscall::<Fake>(FSTAT, [fd, base as u64 + 1024, 512, 0, 0, 0]);
            let create = |name, mode: u32, perm: u32| {
                syscall::<Fake>(CREATE, [name, mode as u64, perm as u64, 0, 0, 0])
            };
            let remove = |name| syscall::<Fake>(REMOVE, [name, 0, 0, 0, 0, 0]);
            let pwrite =
                |fd, len, off| syscall::<Fake>(PWRITE, [fd, base as u64 + 2048, len, off, 0, 0]);
            let record = |n: u64| {
                crate::fcall::Stat::decode(&mem.0[1024..1024 + n as usize]).expect("a stat record")
            };

            // A 9P connection, on a descriptor, mounted over /dev.
            let conn = crate::fake9p::conn();
            // SAFETY: as_proc set up the current process.
            unsafe {
                (*Fake::up()).fds().with(|fds| fds[3] = Some(conn));
            }
            assert_ne!(
                syscall::<Fake>(MOUNT, [3, u64::MAX, at(0), MBEFORE as u64, 0, 0]),
                u64::MAX,
                "mount"
            );
            // Stat of the server's file, by name.
            let n = stat(at(16));
            assert_ne!(n, u64::MAX, "stat");
            assert_eq!(
                record(n),
                (
                    'M',
                    crate::fcall::Stat {
                        qid: crate::chan::Qid { path: 1, kind: crate::chan::QTFILE },
                        vers: 0,
                        mode: 0o666,
                        atime: 0,
                        mtime: 0,
                        length: 10,
                        name: "hello".into(),
                        uid: "root".into(),
                        gid: "root".into(),
                        muid: "root".into(),
                    }
                )
            );
            // A buffer too small for the record is refused.
            assert_eq!(
                syscall::<Fake>(STAT, [at(16), base as u64 + 1024, 10, 0, 0, 0]),
                u64::MAX,
                "a small buffer"
            );
            assert_eq!(current_errstr(), ETOOSMALL.as_bytes(), "a small buffer");
            // Create a file, write to it, and stat it by descriptor: the
            // length follows the write.
            let fd = create(at(32), ORDWR, 0o666);
            assert_ne!(fd, u64::MAX, "create");
            assert_eq!(pwrite(fd, 3, 0), 3, "the write");
            let n = fstat(fd);
            assert_ne!(n, u64::MAX, "fstat");
            assert_eq!(record(n).1.length, 3, "the length, after the write");
            assert_eq!(record(n).1.name, "new", "its name");
            assert_eq!(close(fd), 0, "close");
            // Creating it again fails, and the error names the collision.
            assert_eq!(create(at(32), ORDWR, 0o666), u64::MAX, "a file that is already there");
            assert_eq!(current_errstr(), b"'/dev/new' file exists", "a file that is already there");
            // Remove it, and it is gone, by name and by a second remove.
            assert_eq!(remove(at(32)), 0, "remove");
            assert_eq!(stat(at(32)), u64::MAX, "stat, after the remove");
            assert_eq!(
                current_errstr(),
                b"'/dev/new' file does not exist",
                "stat, after the remove"
            );
            assert_eq!(remove(at(32)), u64::MAX, "a second remove");
            // A directory, created and removed the same way.
            let fd = create(at(48), OREAD, DMDIR | 0o555);
            assert_ne!(fd, u64::MAX, "create a directory");
            let n = fstat(fd);
            assert_ne!(n, u64::MAX, "fstat the directory");
            assert_ne!(record(n).1.mode & DMDIR, 0, "its mode carries DMDIR");
            assert_eq!(close(fd), 0, "close the directory");
            assert_eq!(remove(at(48)), 0, "remove the directory");
            // Off the mount, a device that creates nothing refuses.
            assert_eq!(syscall::<Fake>(UNMOUNT, [0, at(0), 0, 0, 0, 0]), 0, "unmount");
            assert_eq!(create(at(32), ORDWR, 0o666), u64::MAX, "create, off the mount");
            assert_eq!(current_errstr(), b"'/dev/new' not supported", "create, off the mount");
            assert_eq!(
                syscall::<Fake>(REMOVE, [at(0), 0, 0, 0, 0, 0]),
                u64::MAX,
                "remove, off the mount"
            );
            assert_eq!(current_errstr(), b"'/dev' not supported", "remove, off the mount");
        });
    }

    #[test]
    fn wstat_and_fwstat_through_a_mount() {
        use sys::MBEFORE;
        as_proc(|| {
            let mut mem = user_mem();
            let base = mem.base();
            let put = |mem: &mut Mem, off: usize, s: &[u8]| {
                mem.0[off..off + s.len()].copy_from_slice(s);
                mem.0[off + s.len()] = 0;
            };
            put(&mut mem, 0, b"/dev");
            put(&mut mem, 16, b"/dev/hello");
            put(&mut mem, 32, b"/dev/greeting");
            put(&mut mem, 64, b"/dev/cons");
            let at = |off: usize| base as u64 + off as u64;
            // The stat record is in the first page, clear of the
            // names, as the stat buffer is in the create test.
            let record = |mem: &mut Mem, stat: &crate::fcall::Stat| {
                let buf = stat.encode('M');
                mem.0[1024..1024 + buf.len()].copy_from_slice(&buf);
                buf.len() as u64
            };
            let wstat =
                |name, nedir| syscall::<Fake>(WSTAT, [name, base as u64 + 1024, nedir, 0, 0, 0]);
            let stat = |name| syscall::<Fake>(STAT, [name, base as u64 + 2048, 512, 0, 0, 0]);
            let record_at = |mem: &Mem, n: u64| {
                crate::fcall::Stat::decode(&mem.0[2048..2048 + n as usize])
                    .expect("a stat record")
                    .1
            };

            // A 9P connection, on a descriptor, mounted over /dev.
            let conn = crate::fake9p::conn();
            // SAFETY: as_proc set up the current process.
            unsafe {
                (*Fake::up()).fds().with(|fds| fds[3] = Some(conn));
            }
            assert_ne!(
                syscall::<Fake>(MOUNT, [3, u64::MAX, at(0), MBEFORE as u64, 0, 0]),
                u64::MAX,
                "mount"
            );
            // Wstat by name: the mode and owner change, and the
            // count returned is the record's length.
            let mut change = crate::fcall::Stat::unchanged();
            change.mode = 0o600;
            change.uid = "sevki".into();
            let nedir = record(&mut mem, &change);
            assert_eq!(wstat(at(16), nedir), nedir, "wstat, by name");
            let n = stat(at(16));
            assert_ne!(n, u64::MAX, "stat");
            assert_eq!(record_at(&mem, n).mode, 0o600, "the mode, after");
            assert_eq!(record_at(&mem, n).uid, "sevki", "the owner, after");
            // Fwstat by descriptor: a rename, and the file is at
            // its new name.
            let fd = syscall::<Fake>(OPEN, [at(16), OREAD as u64, 0, 0, 0, 0]);
            assert_ne!(fd, u64::MAX, "open");
            let mut change = crate::fcall::Stat::unchanged();
            change.name = "greeting".into();
            let nedir = record(&mut mem, &change);
            assert_eq!(
                syscall::<Fake>(FWSTAT, [fd, base as u64 + 1024, nedir, 0, 0, 0]),
                nedir,
                "fwstat, by descriptor"
            );
            assert_eq!(stat(at(16)), u64::MAX, "the old name is gone");
            let n = stat(at(32));
            assert_ne!(n, u64::MAX, "stat the new name");
            assert_eq!(record_at(&mem, n).name, "greeting", "renamed");
            assert_eq!(syscall::<Fake>(CLOSE, [fd, 0, 0, 0, 0, 0]), 0, "close");
            // Renaming the mount point is refused, as Plan 9
            // refuses it; any other change to it lands on the
            // mounted tree's root.
            let mut change = crate::fcall::Stat::unchanged();
            change.name = "elsewhere".into();
            let nedir = record(&mut mem, &change);
            assert_eq!(wstat(at(0), nedir), u64::MAX, "renaming a mount point");
            assert_eq!(current_errstr(), b"'/dev' is a mount point", "renaming a mount point");
            let mut change = crate::fcall::Stat::unchanged();
            change.mode = 0o700;
            let nedir = record(&mut mem, &change);
            assert_eq!(wstat(at(0), nedir), nedir, "wstat the mount point's mode");
            let n = stat(at(0));
            assert_eq!(record_at(&mem, n).mode, sys::DMDIR | 0o700, "the mounted root's mode");
            // A record that is not one, and one too large to be
            // one, are refused before any device sees them.
            mem.0[1024..1034].copy_from_slice(b"0123456789");
            assert_eq!(wstat(at(32), 10), u64::MAX, "not a record");
            assert_eq!(current_errstr(), b"bad 9P stat size", "not a record");
            assert_eq!(wstat(at(32), 8193), u64::MAX, "too large");
            assert_eq!(current_errstr(), crate::error::ETOOBIG.as_bytes(), "too large");
            // Off the mount, a device that changes nothing refuses.
            assert_eq!(syscall::<Fake>(UNMOUNT, [0, at(0), 0, 0, 0, 0]), 0, "unmount");
            let mut change = crate::fcall::Stat::unchanged();
            change.mode = 0o600;
            let nedir = record(&mut mem, &change);
            assert_eq!(wstat(at(64), nedir), u64::MAX, "wstat, off the mount");
            assert_eq!(current_errstr(), b"'/dev/cons' not supported", "wstat, off the mount");
        });
    }

    #[test]
    fn noattach_refuses_mount_but_not_bind() {
        use sys::{MBEFORE, RFNOMNT};
        as_proc(|| {
            let mut mem = user_mem();
            let base = mem.base();
            let put = |mem: &mut Mem, off: usize, s: &[u8]| {
                mem.0[off..off + s.len()].copy_from_slice(s);
                mem.0[off + s.len()] = 0;
            };
            put(&mut mem, 0, b"#c");
            put(&mut mem, 16, b"/dev");
            let at = |off: usize| base as u64 + off as u64;
            let open = |name, mode| syscall::<Fake>(OPEN, [name, mode, 0, 0, 0, 0]);
            // No mounts may be attached from here on.
            assert_eq!(syscall::<Fake>(RFORK, [RFNOMNT as u64, 0, 0, 0, 0, 0]), 0, "rfork");
            let fd = open(at(0), OREAD as u64);
            assert_ne!(fd, u64::MAX, "#c");
            let mount = syscall::<Fake>(MOUNT, [fd, u64::MAX, at(16), MBEFORE as u64, 0, 0]);
            assert_eq!(mount, u64::MAX, "mount, refused");
            assert_eq!(current_errstr(), ENOATTACH.as_bytes(), "mount, refused");
            // A bind of a local name is still allowed.
            assert_ne!(
                syscall::<Fake>(BIND, [at(0), at(16), MBEFORE as u64, 0, 0, 0]),
                u64::MAX,
                "bind, allowed"
            );
            assert_eq!(syscall::<Fake>(UNMOUNT, [0, at(16), 0, 0, 0, 0]), 0, "unmount");
        });
    }

    #[test]
    fn seek_from_its_three_whences() {
        as_proc(|| {
            let _mem = user_mem();
            let seek = |fd, off, whence| syscall::<Fake>(SEEK, [fd, off, whence, 0, 0, 0]);

            // The three bases: 0, the current offset, and the file's length,
            // which cons reports as 0.
            assert_eq!(seek(1, 5, 0), 5, "from 0");
            assert_eq!(seek(1, 2, 1), 7, "from the offset");
            assert_eq!(seek(1, 0, 2), 0, "from the length");

            // A closed fd, a fourth whence, and a result below 0, from each
            // base.
            assert_eq!(seek(3, 0, 0), u64::MAX, "a closed fd");
            assert_eq!(current_errstr(), EBADFD.as_bytes());
            assert_eq!(seek(1, 0, 3), u64::MAX, "a fourth whence");
            assert_eq!(current_errstr(), EBADARG.as_bytes());
            assert_eq!(seek(1, u64::MAX, 0), u64::MAX, "below 0, from 0");
            assert_eq!(current_errstr(), ENEGOFF.as_bytes());
            assert_eq!(seek(1, u64::MAX, 1), u64::MAX, "below 0, from the offset");
            assert_eq!(current_errstr(), ENEGOFF.as_bytes());

            // Past i64::MAX, which Plan 9's vlong can't hold, and the
            // offset where the last good seek left it.
            assert_eq!(seek(1, i64::MAX as u64, 0), i64::MAX as u64, "to i64::MAX");
            assert_eq!(seek(1, 1, 1), u64::MAX, "past i64::MAX");
            assert_eq!(current_errstr(), ENEGOFF.as_bytes());
            assert_eq!(seek(1, 0, 1), i64::MAX as u64, "an unchanged offset");
        });
    }

    #[test]
    fn an_offset_past_i64_max_is_negative() {
        as_proc(|| {
            let mut mem = user_mem();
            let base = mem.base();
            fake_cons();
            let seek = |fd, off, whence| syscall::<Fake>(SEEK, [fd, off, whence, 0, 0, 0]);
            let pwrite = |off| syscall::<Fake>(PWRITE, [1, base as u64, 6, off, 0, 0]);
            mem.0[..6].copy_from_slice(b"hello\n");

            // A -1-offset write at i64::MAX succeeds, and leaves the channel's
            // offset past it, as Plan 9's vlong would go negative.
            assert_eq!(seek(1, i64::MAX as u64, 0), i64::MAX as u64);
            assert_eq!(pwrite(u64::MAX), 6, "a write at i64::MAX");

            // From there, every use of the offset is Enegoff.
            assert_eq!(pwrite(u64::MAX), u64::MAX, "a write past i64::MAX");
            assert_eq!(current_errstr(), ENEGOFF.as_bytes());
            assert_eq!(seek(1, 0, 1), u64::MAX, "a seek from past i64::MAX");
            assert_eq!(current_errstr(), ENEGOFF.as_bytes());

            // An explicit offset is unaffected, and a seek from 0 recovers.
            assert_eq!(pwrite(0), 6, "an explicit offset");
            assert_eq!(seek(1, 0, 0), 0, "a seek from 0");
            assert_eq!(cons_output(), b"hello\r\nhello\r\n");
        });
    }

    /// A device whose every read and write transfers at most SHORT bytes, as
    /// a console line or a file's end would.
    struct ShortDev;

    const SHORT: usize = 5;

    impl crate::dev::Dev for ShortDev {
        fn dc(&self) -> char {
            's'
        }
        fn attach(&self, _spec: &str) -> crate::Result<Arc<Chan>> {
            Err(ENOTSUP)
        }
        fn walk(&self, _c: &Arc<Chan>, _elems: &[&str]) -> crate::Result<Arc<Chan>> {
            Err(ENOTSUP)
        }
        fn open(&self, _c: &Arc<Chan>, _omode: u32) -> crate::Result<Arc<Chan>> {
            Err(ENOTSUP)
        }
        fn read(&self, _c: &Arc<Chan>, buf: &mut [u8], _offset: u64) -> crate::Result<u64> {
            let n = buf.len().min(SHORT);
            buf[..n].fill(b's');
            Ok(n as u64)
        }
        fn write(&self, _c: &Arc<Chan>, buf: &[u8], _offset: u64) -> crate::Result<u64> {
            Ok(buf.len().min(SHORT) as u64)
        }
        fn close(&self, _c: &Chan) {}
    }

    #[test]
    fn a_short_transfer_ends_the_call() {
        as_proc(|| {
            let mut mem = user_mem();
            let base = mem.base();
            let qid = crate::chan::Qid { path: 0, kind: crate::chan::QTFILE };
            // SAFETY: as_proc set up the current process, and its syscalls
            // run one at a time.
            unsafe {
                (*Fake::up())
                    .fds()
                    .with(|fds| fds[3] = Some(Chan::opened(&ShortDev, qid, ORDWR, 0)))
            };
            let seek = |off, whence| syscall::<Fake>(SEEK, [3, off, whence, 0, 0, 0]);

            // A read gets what the device's one short read gave, and nothing
            // after it is touched.
            mem.0[..600].fill(0);
            assert_eq!(syscall::<Fake>(PREAD, [3, base as u64, 600, u64::MAX, 0, 0]), 5);
            assert_eq!(&mem.0[..5], b"sssss");
            assert!(mem.0[5..600].iter().all(|&b| b == 0), "the rest of the buffer");
            assert_eq!(seek(0, 1), 5, "the offset, by the bytes read");

            // A write the same: the offset is where the short write left it.
            assert_eq!(syscall::<Fake>(PWRITE, [3, base as u64, 600, u64::MAX, 0, 0]), 5);
            assert_eq!(seek(0, 1), 10, "the offset, by the bytes written");
        });
    }

    /// A device whose file is all 'w', recording how much each read asked.
    struct WideDev;

    thread_local! {
        static ASKED: core::cell::RefCell<Vec<usize>> =
            const { core::cell::RefCell::new(Vec::new()) };
    }

    impl crate::dev::Dev for WideDev {
        fn dc(&self) -> char {
            'w'
        }
        fn attach(&self, _spec: &str) -> crate::Result<Arc<Chan>> {
            Err(ENOTSUP)
        }
        fn walk(&self, _c: &Arc<Chan>, _elems: &[&str]) -> crate::Result<Arc<Chan>> {
            Err(ENOTSUP)
        }
        fn open(&self, _c: &Arc<Chan>, _omode: u32) -> crate::Result<Arc<Chan>> {
            Err(ENOTSUP)
        }
        fn read(&self, _c: &Arc<Chan>, buf: &mut [u8], _offset: u64) -> crate::Result<u64> {
            ASKED.with(|a| a.borrow_mut().push(buf.len()));
            buf.fill(b'w');
            Ok(buf.len() as u64)
        }
        fn write(&self, _c: &Arc<Chan>, _buf: &[u8], _offset: u64) -> crate::Result<u64> {
            Err(ENOTSUP)
        }
        fn close(&self, _c: &Chan) {}
    }

    #[test]
    fn a_pread_is_one_device_read_of_the_whole_count() {
        as_proc(|| {
            let mem = user_mem();
            let base = mem.base();
            let qid = crate::chan::Qid { path: 0, kind: crate::chan::QTFILE };
            let c = Chan::opened(&WideDev, qid, OREAD, 0);
            // SAFETY: as_proc set up the current process, and its syscalls
            // run one at a time.
            unsafe { (*Fake::up()).fds().with(|fds| fds[3] = Some(c)) };
            let n = PAGE_SIZE_4K as u64;
            assert_eq!(syscall::<Fake>(PREAD, [3, base as u64, n, u64::MAX, 0, 0]), n);
            assert_eq!(ASKED.with(|a| a.take()), [PAGE_SIZE_4K], "one read, of all of it");
            assert!(mem.0[..PAGE_SIZE_4K].iter().all(|&b| b == b'w'));
        });
    }

    #[test]
    fn a_directory_is_sought_only_to_its_start() {
        as_proc(|| {
            let mut mem = user_mem();
            let base = mem.base();
            mem.0[..3].copy_from_slice(b"#c\0");
            let fd = syscall::<Fake>(OPEN, [base as u64, OREAD as u64, 0, 0, 0, 0]);
            assert_eq!(fd, 3, "#c, the console's root");
            let seek = |off: i64, whence| syscall::<Fake>(SEEK, [fd, off as u64, whence, 0, 0, 0]);
            assert_eq!(seek(0, 0), 0, "to its start");
            for (off, whence) in [(5, 0), (-1, 0), (0, 1), (0, 2)] {
                assert_eq!(seek(off, whence), u64::MAX, "whence {whence} to {off}");
                assert_eq!(current_errstr(), EISDIR.as_bytes(), "whence {whence} to {off}");
            }
            assert_eq!(seek(0, 3), u64::MAX, "a bad whence");
            assert_eq!(current_errstr(), EBADARG.as_bytes());
        });
    }

    #[test]
    fn a_dup_onto_minus_1_takes_the_lowest_free_fd() {
        as_proc(|| {
            let dup = |old, new| syscall::<Fake>(DUP, [old, new, 0, 0, 0, 0]);
            assert_eq!(dup(1, u64::MAX), 3, "the first free fd");
            assert_eq!(dup(1, 5), 5);
            assert_eq!(dup(1, u64::MAX), 4, "below the one just taken");
            for fd in 6..NOPEN as u64 {
                assert_eq!(dup(1, u64::MAX), fd);
            }
            assert_eq!(dup(1, u64::MAX), u64::MAX, "a full table");
            assert_eq!(current_errstr(), ENOFD.as_bytes());
            assert_eq!(dup(1, NOPEN as u64), u64::MAX, "out of range");
            assert_eq!(current_errstr(), EBADFD.as_bytes());
        });
    }

    #[test]
    fn a_pread_of_a_write_only_fd() {
        as_proc(|| {
            let mut mem = user_mem();
            let base = mem.base();
            let pread = |fd, len| syscall::<Fake>(PREAD, [fd, base as u64, len, u64::MAX, 0, 0]);

            // cons is write-only in this task: a read of its fd is an
            // inappropriate use, and the offset stays where the read left it.
            assert_eq!(pread(1, 6), u64::MAX, "a cons read");
            assert_eq!(current_errstr(), EBADUSEFD.as_bytes());
            assert_eq!(syscall::<Fake>(SEEK, [1, 0, 1, 0, 0, 0]), 0, "an unchanged offset");

            // A directory's read isn't supported yet: #c's root, opened
            // OREAD, and its ENOTSUP leaves the offset at the start, too.
            mem.0[..3].copy_from_slice(b"#c\0");
            let fd = syscall::<Fake>(OPEN, [base as u64, OREAD as u64, 0, 0, 0, 0]);
            assert_eq!(fd, 3, "the first free fd");
            assert_eq!(pread(3, 6), u64::MAX, "a directory read");
            assert_eq!(current_errstr(), ENOTSUP.as_bytes());
            // SAFETY: as_proc set up the current process.
            let c = unsafe { (*Fake::up()).fds().with(|fds| fds[3].clone()) }.expect("fd 3");
            assert_eq!(c.offset(), 0, "an unchanged offset");
        });
    }

    #[test]
    fn reads_of_time_and_pid() {
        as_proc(|| {
            let mut mem = user_mem();
            let base = mem.base();
            static CLOCK: crate::clock::Ops =
                crate::clock::Ops { now: || 1000, frequency: || 1000, set_timer: |_| {} };
            crate::clock::init(&CLOCK);
            static CURRENT: crate::proc::Current = crate::proc::Current::of::<Fake>();
            crate::proc::init_current(&CURRENT);
            let mut open = |name: &[u8]| {
                mem.0[..name.len()].copy_from_slice(name);
                syscall::<Fake>(OPEN, [base as u64, OREAD as u64, 0, 0, 0, 0])
            };
            assert_eq!(open(b"/dev/time\0"), 3);
            assert_eq!(open(b"/dev/pid\0"), 4);
            let pread = |fd, len, off| syscall::<Fake>(PREAD, [fd, base as u64, len, off, 0, 0]);
            let seek = |fd, off, whence| syscall::<Fake>(SEEK, [fd, off, whence, 0, 0, 0]);

            // As cat reads it: all of it, then nothing, its end.
            assert_eq!(pread(3, 600, u64::MAX), 78, "the whole text");
            assert_eq!(pread(3, 600, u64::MAX), 0, "the end");

            // A read at an explicit offset advances the channel's offset by
            // the bytes read, as Plan 9's read does.
            assert_eq!(seek(3, 0, 0), 0);
            assert_eq!(pread(3, 600, 70), 8, "the tail");
            assert_eq!(seek(3, 0, 1), 8, "advanced from 0, not from 70");

            // The reading process's pid.
            // SAFETY: as_proc set up the current process.
            let pid = unsafe { (*Fake::up()).pid };
            assert_eq!(pread(4, 600, 0), 12);
            assert_eq!(&mem.0[..12], format!("{pid:>11} ").as_bytes());
        });
    }

    #[test]
    fn quotes_as_percent_q() {
        let q = |s: &[u8]| {
            let mut out = Vec::new();
            quote(s, &mut out);
            out
        };
        assert_eq!(q(b"plain"), b"plain");
        assert_eq!(q(b""), b"''", "empty");
        assert_eq!(q(b"two words"), b"'two words'");
        assert_eq!(q(b"it's"), b"'it''s'", "a quote doubled");
        assert_eq!(q(b"tab\there"), b"'tab\there'", "a byte below a space");
    }

    #[test]
    fn await_writes_plan_9s_text() {
        as_proc(|| {
            let mem = user_mem();
            let base = mem.base();
            let queue = |pid, msg: &[u8]| {
                // SAFETY: as_proc set up the current process.
                let q = unsafe { (*Fake::up()).waitq.clone() };
                let node = LockNode::new();
                q.state
                    .ilock(&node)
                    .exits
                    .push_front(crate::dat::Waitmsg { pid, msg: msg.to_vec() });
            };
            let await_ = |n| syscall::<Fake>(AWAIT, [base as u64, n, 0, 0, 0, 0]);

            queue(7, b"");
            assert_eq!(await_(64), 10, "a success");
            assert_eq!(&mem.0[..11], b"7 0 0 0 ''\0");

            queue(8, b"factor 8: no factors");
            let text = b"8 0 0 0 'factor 8: no factors'";
            assert_eq!(await_(64), text.len() as u64, "a failure, quoted");
            assert_eq!(&mem.0[..=text.len()], [&text[..], b"\0"].concat());

            // Truncated to fit, and NUL-terminated, as snprint does.
            queue(9, b"");
            assert_eq!(await_(4), 3);
            assert_eq!(&mem.0[..4], b"9 0\0");

            // No room is -1, as snprint's, with the error string as it was,
            // and the exit taken.
            queue(10, b"");
            assert_eq!(await_(0), u64::MAX, "no room");
            assert_eq!(current_errstr(), b"", "the error string as it was");

            assert_eq!(await_(64), u64::MAX, "nothing left");
            assert_eq!(current_errstr(), crate::error::ENOCHILD.as_bytes());
        });
    }

    #[test]
    fn errstr_swaps() {
        as_proc(|| {
            let mut mem = user_mem();
            let base = mem.0.as_mut_ptr() as usize;
            let errstr = |buf: usize, n: u64| syscall::<Fake>(ERRSTR, [buf as u64, n, 0, 0, 0, 0]);
            assert_eq!(current_errstr(), b"", "a new process's");

            // A failed syscall records its error, and a successful one keeps it.
            assert_eq!(syscall::<Fake>(PWRITE, [3, base as u64, 0, u64::MAX, 0, 0]), u64::MAX);
            assert_eq!(syscall::<Fake>(SYSR1, [0; 6]), 0);
            assert_eq!(current_errstr(), EBADFD.as_bytes());

            // errstr swaps it with the buffer's string.
            mem.0[..4].copy_from_slice(b"old\0");
            assert_eq!(errstr(base, ERRMAX as u64), 0);
            let n = EBADFD.len();
            assert_eq!(&mem.0[..=n], [EBADFD.as_bytes(), b"\0"].concat());
            assert_eq!(current_errstr(), b"old");

            // A short buffer truncates both, and NUL-terminates them.
            mem.0[..6].copy_from_slice(b"abcdef");
            assert_eq!(errstr(base, 3), 0);
            assert_eq!(&mem.0[..3], b"ol\0");
            assert_eq!(current_errstr(), b"ab");

            // A zero-length buffer is a bad argument.
            assert_eq!(errstr(base, 0), u64::MAX);
            assert_eq!(current_errstr(), EBADARG.as_bytes());
        });
    }

    #[test]
    fn exits_statuses() {
        let mut mem = user_mem();
        let base = mem.base();
        assert_eq!(exits_status::<Fake>(0), b"", "null");

        mem.0[..4].copy_from_slice(b"bye\0");
        assert_eq!(exits_status::<Fake>(base), b"bye");

        mem.0[..ERRMAX + 1].fill(b'a');
        assert_eq!(exits_status::<Fake>(base), [b'a'; ERRMAX - 1], "truncated");
    }

    #[test]
    fn pipe_makes_a_pair() {
        as_proc(|| {
            let mut mem = user_mem();
            let base = mem.base();
            // The fd array at base, a Write page; the write buffer at
            // base + 4K, a Read page; the read buffer at base + 16.
            let fd_array = base;
            let wbuf = base + 4096;
            let rbuf = base + 16;
            assert_eq!(syscall::<Fake>(PIPE, [fd_array as u64, 0, 0, 0, 0, 0]), 0);
            let fd0 = u32::from_le_bytes(mem.0[..4].try_into().unwrap()) as u64;
            let fd1 = u32::from_le_bytes(mem.0[4..8].try_into().unwrap()) as u64;
            assert_eq!((fd0, fd1), (3, 4), "the first free fds");
            // Write to one end, read from the other, both ways.
            mem.0[4096..4101].copy_from_slice(b"hello");
            assert_eq!(syscall::<Fake>(PWRITE, [fd0, wbuf as u64, 5, u64::MAX, 0, 0]), 5);
            assert_eq!(syscall::<Fake>(PREAD, [fd1, rbuf as u64, 8, u64::MAX, 0, 0]), 5);
            assert_eq!(&mem.0[16..21], b"hello");
            mem.0[4096..4100].copy_from_slice(b"back");
            assert_eq!(syscall::<Fake>(PWRITE, [fd1, wbuf as u64, 4, u64::MAX, 0, 0]), 4);
            assert_eq!(syscall::<Fake>(PREAD, [fd0, rbuf as u64, 8, u64::MAX, 0, 0]), 4);
            assert_eq!(&mem.0[16..20], b"back");
            // Closing one end hangs up the other: a write errors, and a
            // read is EOF.
            assert_eq!(syscall::<Fake>(CLOSE, [fd1, 0, 0, 0, 0, 0]), 0);
            assert_eq!(syscall::<Fake>(PWRITE, [fd0, wbuf as u64, 1, u64::MAX, 0, 0]), u64::MAX);
            assert_eq!(current_errstr(), EHUNGUP.as_bytes());
            assert_eq!(syscall::<Fake>(PREAD, [fd0, rbuf as u64, 8, u64::MAX, 0, 0]), 0, "EOF");
        });
    }

    #[test]
    fn pipe_creation_mode_flags_both_ends_before_publication() {
        as_proc(|| {
            let mem = user_mem();
            let base = mem.base();
            // An unknown mode bit is refused before anything is
            // published: the next pipe still gets the first free
            // descriptors, so the refusal installed neither end.
            assert_eq!(
                syscall::<Fake>(PIPEMODE, [base as u64, u64::from(ORCLOSE), 0, 0, 0, 0]),
                u64::MAX
            );
            assert_eq!(current_errstr(), EBADARG.as_bytes());
            assert_eq!(
                syscall::<Fake>(PIPEMODE, [base as u64, u64::MAX, 0, 0, 0, 0]),
                u64::MAX,
                "a mode past u32 is Ebadarg, not truncated"
            );
            // OCEXEC|ONONBLOCK at creation: both channels carry
            // both flags at the first moment either descriptor
            // can be observed, because syspipe sets them before
            // installing either end in the fd group (#364).
            let mode = u64::from(OCEXEC | ONONBLOCK);
            assert_eq!(syscall::<Fake>(PIPEMODE, [base as u64, mode, 0, 0, 0, 0]), 0);
            let fd0 = u32::from_le_bytes(mem.0[..4].try_into().unwrap()) as usize;
            let fd1 = u32::from_le_bytes(mem.0[4..8].try_into().unwrap()) as usize;
            assert_eq!((fd0, fd1), (3, 4), "the refusal published nothing");
            // SAFETY: as_proc set up the current process, and its
            // syscalls run one at a time.
            let flags = unsafe {
                (*Fake::up()).fds().with(|fds| {
                    [fd0, fd1].map(|fd| {
                        let c = fds[fd].as_ref().expect("a published pipe end");
                        (c.cexec(), c.nonblock())
                    })
                })
            };
            assert_eq!(flags, [(true, true), (true, true)], "both ends, both flags");
            // The legacy PIPE is unchanged: neither flag, and
            // its second argument is not a mode — old raw
            // callers leave it unspecified, so even u64::MAX
            // there is ignored, never read as creation flags
            // (Dot's explicit old-ABI regression, #365).
            assert_eq!(syscall::<Fake>(PIPE, [base as u64, u64::MAX, 0, 0, 0, 0]), 0);
            let fd0 = u32::from_le_bytes(mem.0[..4].try_into().unwrap()) as usize;
            let fd1 = u32::from_le_bytes(mem.0[4..8].try_into().unwrap()) as usize;
            // SAFETY: as above.
            let flags = unsafe {
                (*Fake::up()).fds().with(|fds| {
                    [fd0, fd1].map(|fd| {
                        let c = fds[fd].as_ref().expect("a published pipe end");
                        (c.cexec(), c.nonblock())
                    })
                })
            };
            assert_eq!(flags, [(false, false), (false, false)], "legacy pipe unflagged");
            // With one slot left, PIPEMODE fails Enofd and
            // publishes neither end: the slot is still free for
            // a dup afterwards, not held by a retracted first end.
            while with_fds::<Fake, _>(|fds| fds.iter().filter(|s| s.is_some()).count()) < NOPEN - 1
            {
                assert_eq!(syscall::<Fake>(PIPE, [base as u64, 0, 0, 0, 0, 0]), 0);
            }
            assert_eq!(syscall::<Fake>(PIPEMODE, [base as u64, mode, 0, 0, 0, 0]), u64::MAX);
            assert_eq!(current_errstr(), ENOFD.as_bytes());
            assert_eq!(
                with_fds::<Fake, _>(|fds| fds.iter().filter(|s| s.is_some()).count()),
                NOPEN - 1,
                "neither end published on failure"
            );
            assert_ne!(syscall::<Fake>(DUP, [0, u64::MAX, 0, 0, 0, 0]), u64::MAX, "slot usable");
        });
    }

    #[test]
    fn waitread_ready_and_snapshot_do_not_require_registration_slots() {
        as_proc(|| {
            let mut watchers = Vec::new();
            while let Ok(watch) = crate::readiness::Watch::new() {
                watchers.push(watch);
            }
            assert!(!watchers.is_empty());
            let mut mem = user_mem();
            let base = mem.base();
            assert_eq!(syscall::<Fake>(PIPE, [base as u64, 0, 0, 0, 0, 0]), 0);
            let a = u32::from_le_bytes(mem.0[..4].try_into().unwrap()) as u64;
            let b = u32::from_le_bytes(mem.0[4..8].try_into().unwrap()) as u64;
            assert_eq!(syscall::<Fake>(WAITREAD, [1 << b, 0, 0, 0, 0, 0]), 0);
            // A real indefinite wait needs a slot and fails before switching.
            assert_eq!(syscall::<Fake>(WAITREAD, [1 << b, u64::MAX, 0, 0, 0, 0]), u64::MAX);
            mem.0[4096] = b'x';
            assert_eq!(syscall::<Fake>(PWRITE, [a, (base + 4096) as u64, 1, u64::MAX, 0, 0]), 1);
            assert_eq!(syscall::<Fake>(WAITREAD, [1 << b, 0, 0, 0, 0, 0]), 1 << b);
            assert_eq!(syscall::<Fake>(WAITREAD, [1 << b, u64::MAX, 0, 0, 0, 0]), 1 << b);
            assert_eq!(syscall::<Fake>(PREAD, [b, (base + 16) as u64, 1, u64::MAX, 0, 0]), 1);
            assert_eq!(mem.0[16], b'x');
        });
    }

    #[test]
    fn pipe_wired_to_stdio() {
        // The shell's pipeline wiring, as run_pipeline does it: the write
        // end duped onto fd 1 for the writing stage, the read end onto fd
        // 0 for the reading stage, and the pipe's own descriptors closed.
        // A write to fd 1 is read from fd 0.
        as_proc(|| {
            let mut mem = user_mem();
            let base = mem.base();
            // The fd array at base, a Write page; the write buffer at
            // base + 4K, a Read page; the read buffer at base + 16.
            let fd_array = base;
            let wbuf = base + 4096;
            let rbuf = base + 16;
            assert_eq!(syscall::<Fake>(PIPE, [fd_array as u64, 0, 0, 0, 0, 0]), 0);
            let fd0 = u32::from_le_bytes(mem.0[..4].try_into().unwrap()) as u64;
            let fd1 = u32::from_le_bytes(mem.0[4..8].try_into().unwrap()) as u64;
            assert_eq!((fd0, fd1), (3, 4), "the first free fds");
            // The write end onto fd 1, the read end onto fd 0, as the
            // shell dups them in the pipeline's children.
            assert_eq!(syscall::<Fake>(DUP, [fd1, 1, 0, 0, 0, 0]), 1);
            assert_eq!(syscall::<Fake>(DUP, [fd0, 0, 0, 0, 0, 0]), 0);
            // The pipe's own descriptors closed, as the children close them.
            assert_eq!(syscall::<Fake>(CLOSE, [fd1, 0, 0, 0, 0, 0]), 0);
            assert_eq!(syscall::<Fake>(CLOSE, [fd0, 0, 0, 0, 0, 0]), 0);
            // Write to fd 1, read from fd 0.
            mem.0[4096..4101].copy_from_slice(b"hello");
            assert_eq!(syscall::<Fake>(PWRITE, [1, wbuf as u64, 5, u64::MAX, 0, 0]), 5);
            assert_eq!(syscall::<Fake>(PREAD, [0, rbuf as u64, 8, u64::MAX, 0, 0]), 5);
            assert_eq!(&mem.0[16..21], b"hello");
        });
    }

    // A Current for a writer thread that may briefly contend on a queue's
    // writer lock: its qlock spins until the lock is free. Its sleep
    // polls, and its wakeup is a no-op; a pipe write that fits the queue
    // never sleeps on a Rendez.
    fn test_sleep(_r: &crate::dat::Rendez, cond: &dyn Fn() -> bool) {
        while !cond() {
            std::thread::yield_now();
        }
    }

    fn test_wakeup(_r: &crate::dat::Rendez) -> bool {
        true
    }

    fn test_qlock(q: &crate::dat::QLock) {
        while !q.canqlock() {
            std::thread::yield_now();
        }
    }

    fn test_qunlock(q: &crate::dat::QLock) {
        q.qunlock();
    }

    #[test]
    fn pipe_writes_are_atomic() {
        use crate::proc::{Current, init_current};
        use std::sync::{Arc, Barrier};

        // Two writers race on one pipe: each writes a distinct byte, and
        // the reader must see whole writes, not interleaved chunks. Each
        // write is 2048 bytes, 8 chunks of 256 in the old syspwrite, so
        // without the fix the two writers' chunks interleave.
        const N: usize = 2048;
        const ITERS: usize = 10;

        fake_cons();
        for _ in 0..ITERS {
            let dir = devpipe::PIPE.attach("").expect("attach");
            let d0 = devpipe::PIPE.walk(&dir, &["data"]).expect("data");
            let d1 = devpipe::PIPE.walk(&dir, &["data1"]).expect("data1");
            drop(dir);
            let write_end = devpipe::PIPE.open(&d0, ORDWR).expect("open data");
            let read_end = devpipe::PIPE.open(&d1, ORDWR).expect("open data1");

            let barrier = Arc::new(Barrier::new(2));
            let write = |byte: u8, barrier: Arc<Barrier>| {
                let we = write_end.clone();
                std::thread::spawn(move || {
                    as_proc(|| {
                        static CURRENT: Current = Current {
                            pid: || Some(1),
                            sleep: test_sleep,
                            wakeup: test_wakeup,
                            qlock: test_qlock,
                            qunlock: test_qunlock,
                        };
                        init_current(&CURRENT);
                        with_fds::<Fake, _>(|fds| {
                            fds[3] = Some(we);
                        });
                        let mut mem = user_mem();
                        let base = mem.base();
                        mem.0[..N].fill(byte);
                        // Start both writers together, so their writes race.
                        barrier.wait();
                        let n = syscall::<Fake>(PWRITE, [3, base as u64, N as u64, u64::MAX, 0, 0]);
                        assert_eq!(n, N as u64, "wrote all");
                    })
                })
            };

            let w1 = write(b'A', barrier.clone());
            let w2 = write(b'B', barrier.clone());
            w1.join().unwrap();
            w2.join().unwrap();

            // Read all 2*N bytes and count the runs: whole writes give
            // two runs, interleaved chunks give more.
            let mut out = Vec::new();
            let mut buf = [0u8; 4096];
            while out.len() < 2 * N {
                let n = devpipe::PIPE.read(&read_end, &mut buf, 0).expect("read");
                assert!(n > 0, "read some");
                out.extend_from_slice(&buf[..n as usize]);
            }
            assert_eq!(out.len(), 2 * N);
            let mut runs = 1;
            for w in out.windows(2) {
                if w[0] != w[1] {
                    runs += 1;
                }
            }
            assert_eq!(runs, 2, "writes interleaved: {runs} runs");
            drop(read_end);
            drop(write_end);
        }
    }
}
