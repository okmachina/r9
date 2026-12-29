//! The dup device, #d, as Plan 9's devdup: a process's own file
//! descriptors as files, bound on /fd.  Each open descriptor `n`
//! is two files in the device's root, `n` and `nctl`, as dupgen
//! gives them: opening `n` gives the descriptor's own channel, so
//! a name can stand for a descriptor a program already has, and
//! reading `nctl` gives procfdprint's line for it.  Hand-written
//! following devdup.c function by function, in r9's Dev trait
//! structure as devenv is: c2rust could not be run for this
//! slice, as the VM no longer has the libLLVM 18 its binary
//! links against (only clang 23 is installed), so no fresh
//! translation is claimed.
//!
//! The descriptors shown are the current process's, found
//! through the process table as devenv finds the current
//! environment group: a plain #d channel carries no process of
//! its own, so a channel that crosses to another process (a
//! served /fd) shows that process's descriptors, as Plan 9's
//! does, since dupgen reads up->fgrp at each operation.  With
//! no current process there are no descriptors to show: the
//! root still stats, its listing is empty, and a walk to a
//! descriptor fails, as devenv's does without a group.

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use sys::DMDIR;

use crate::chan::{Chan, Fds, OREAD, QTDIR, QTFILE, Qid, fdtochan, openmode};
use crate::dev::{self, Dev};
use crate::error::{EBADFD, EISDIR, ENONEXIST, ENOTDIR, ENOTSUP, EPERM};
use crate::fcall::Stat;

/// The owner of the tree, as Plan 9's dupgen gives it: eve, as
/// devenv's and devproc's is.
const USER: &str = "eve";

/// The dup device, reached as #d.
pub struct DupDev;

pub static DUP: DupDev = DupDev;

/// The current process's descriptors, as Plan 9's up->fgrp, or
/// None if there is no current process.
fn current_fds() -> Option<Arc<Fds>> {
    let pid = crate::proc::current_pid()?;
    crate::proctab::by_pid(pid).map(|info| info.fds())
}

/// The descriptor and whether the file is its ctl, as a qid path
/// names them: Plan 9's qid is (2*fd + ctl) + 1, so the root,
/// path 0, is neither.
fn file_of(path: u64) -> Option<(usize, bool)> {
    let twice = path.checked_sub(1)?;
    Some(((twice / 2) as usize, twice & 1 == 1))
}

/// The qid path of descriptor `fd`'s file, or its ctl's, as
/// dupgen makes it.
fn path_of(fd: usize, ctl: bool) -> u64 {
    2 * fd as u64 + u64::from(ctl) + 1
}

/// A stat record for the root, as dupgen gives it for
/// DEVDOTDOT: DMDIR|0555 and eve, named for the device as
/// devenv names #e, where Plan 9's dupgen names it ".".
fn stat_root() -> Stat {
    Stat {
        qid: Qid { path: 0, kind: QTDIR },
        vers: 0,
        mode: DMDIR | 0o555,
        atime: 0,
        mtime: 0,
        length: 0,
        name: "#d".into(),
        uid: USER.into(),
        gid: USER.into(),
        muid: USER.into(),
    }
}

/// A stat record for descriptor `fd`'s file or its ctl, as
/// dupgen gives it: the ctl is 0400, and the file's permission
/// is the descriptor's access, 0400 read, 0200 write, 0600
/// both.  None if the descriptor isn't open, as dupgen skips a
/// closed one.  The record's device letter, returned beside
/// it, is the descriptor channel's own for the file — not
/// 'd' — so statting #d/<fd> is a kernel-proven, spare-free
/// query of what the descriptor is on (a mounted file is 'M'
/// whatever its server claimed), which the POSIX fd surface
/// rests its O_NONBLOCK proof on.  The file's mode also
/// carries 01000 when the channel is close-on-exec, so the
/// same stat answers F_GETFD honestly and lets a POSIX dup
/// refuse a source whose duplicate would wrongly inherit
/// close-on-exec through the shared channel, 02000 when
/// the channel appends, 04000 when it is path-only and
/// 010000 when it is nonblocking, so F_GETFL reports the
/// kernel's OAPPEND, O_PATH and O_NONBLOCK state rather
/// than a user-space mirror of it — a mirror keyed by
/// descriptor number goes stale when the descriptor is
/// closed and reopened through another boundary (#254),
/// where this record is read from the channel currently
/// on the number, whoever opened it.
/// The ctl and the root keep 'd', as dupgen gives them.
fn stat_for(fds: &Fds, fd: usize, ctl: bool) -> Option<(char, Stat)> {
    let (dc, mode) = fds.with(|table| {
        let chan = table.get(fd)?.as_ref()?;
        Some(if ctl {
            ('d', 0o400)
        } else {
            // dupgen's perm table, by the channel's mode, plus
            // the close-on-exec bit above.
            (
                chan.dev().dc(),
                [0o400, 0o200, 0o600, 0][chan.mode() as usize & 3]
                    | if chan.cexec() { 0o1000 } else { 0 }
                    | if chan.append() { 0o2000 } else { 0 }
                    | if chan.path_only() { 0o4000 } else { 0 }
                    | if chan.nonblock() { 0o10000 } else { 0 },
            )
        })
    })?;
    let name: String = if ctl { format!("{fd}ctl") } else { format!("{fd}") };
    Some((
        dc,
        Stat {
            qid: Qid { path: path_of(fd, ctl), kind: QTFILE },
            vers: 0,
            mode,
            atime: 0,
            mtime: 0,
            length: 0,
            name,
            uid: USER.into(),
            gid: USER.into(),
            muid: USER.into(),
        },
    ))
}

/// Read the root directory as 9P stat records, as devenv's
/// read_dir does: each open descriptor's file and ctl, in
/// descriptor order, the whole list sliced by the offset.
fn read_dir(fds: &Fds, buf: &mut [u8], offset: u64) -> u64 {
    let mut bytes = Vec::new();
    for fd in 0..crate::chan::NOPEN {
        for ctl in [false, true] {
            if let Some((dc, stat)) = stat_for(fds, fd, ctl) {
                bytes.extend_from_slice(&stat.encode(dc));
            }
        }
    }
    dev::readstr(offset, buf, &bytes)
}

impl Dev for DupDev {
    fn dc(&self) -> char {
        'd'
    }

    /// Attach as dupattach does: the root directory, whatever
    /// the spec, as devattach records it in the channel's name
    /// and r9's channels have none.
    fn attach(&self, _spec: &str) -> crate::Result<Arc<Chan>> {
        Ok(Chan::new(&DUP, Qid { path: 0, kind: QTDIR }))
    }

    fn walk(&self, c: &Arc<Chan>, elems: &[&str]) -> crate::Result<Arc<Chan>> {
        let mut c = c.clone();
        for elem in elems {
            // .. is the root, from a descriptor's file and from
            // the root itself, as dupgen gives for DEVDOTDOT.
            if *elem == ".." {
                c = Chan::new(&DUP, Qid { path: 0, kind: QTDIR });
                continue;
            }
            if c.qid().kind != QTDIR || c.qid().path != 0 {
                return Err(ENOTDIR);
            }
            // The name is a descriptor's, or its ctl's, exactly
            // as dupgen spells it, and the descriptor is open:
            // devwalk matches the generated names, so a leading
            // zero or a closed descriptor is no file.
            let fds = current_fds().ok_or(ENONEXIST)?;
            let found = (0..crate::chan::NOPEN).find_map(|fd| {
                [false, true]
                    .into_iter()
                    .find(|&ctl| stat_for(&fds, fd, ctl).is_some_and(|(_, s)| s.name == *elem))
                    .map(|ctl| path_of(fd, ctl))
            });
            let path = found.ok_or(ENONEXIST)?;
            c = Chan::new(&DUP, Qid { path, kind: QTFILE });
        }
        Ok(c)
    }

    /// Stat the file on `c`, as dupstat does through dupgen: a
    /// descriptor closed since the walk is no longer there.
    fn stat(&self, c: &Arc<Chan>) -> crate::Result<(char, Stat)> {
        let Some((fd, ctl)) = file_of(c.qid().path) else {
            return Ok(('d', stat_root()));
        };
        let fds = current_fds().ok_or(ENONEXIST)?;
        stat_for(&fds, fd, ctl).ok_or(ENONEXIST)
    }

    /// Open as dupopen does: the root OREAD only, a ctl as
    /// itself, and a descriptor's file as the descriptor's own
    /// channel, checked against the access asked for, as
    /// fdtochan checks it.  The channel returned for a
    /// descriptor is the very channel the descriptor names, so
    /// its offset and close-on-exec are shared, as Plan 9's
    /// are; OCEXEC on the open is recorded on it by name
    /// resolution, as dupopen sets CCEXEC.
    fn open(&self, c: &Arc<Chan>, omode: u32) -> crate::Result<Arc<Chan>> {
        if c.qid().kind == QTDIR {
            if omode != OREAD {
                return Err(EISDIR);
            }
            return Ok(Chan::opened(&DUP, *c.qid(), OREAD, 0));
        }
        let (fd, ctl) = file_of(c.qid().path).ok_or(ENONEXIST)?;
        if ctl {
            return Ok(Chan::opened(&DUP, *c.qid(), openmode(omode)?, 0));
        }
        let fds = current_fds().ok_or(ENONEXIST)?;
        fds.with(|table| fdtochan(table, fd as u64, Some(openmode(omode)?)))
    }

    /// Read as dupread does: the root as stat records, and a
    /// ctl as procfdprint's line for its descriptor, which
    /// must still be open.  A descriptor's file is never read
    /// through this device, as its open gave the descriptor's
    /// own channel; Plan 9 panics there, and r9 refuses.
    fn read(&self, c: &Arc<Chan>, buf: &mut [u8], offset: u64) -> crate::Result<u64> {
        if c.qid().kind == QTDIR {
            let Some(fds) = current_fds() else {
                return Ok(0);
            };
            return Ok(read_dir(&fds, buf, offset));
        }
        let (fd, ctl) = file_of(c.qid().path).ok_or(ENONEXIST)?;
        if !ctl {
            return Err(ENOTSUP);
        }
        let fds = current_fds().ok_or(EBADFD)?;
        let chan = fds.with(|table| fdtochan(table, fd as u64, None))?;
        let line = crate::devproc::fdprint(fd, &chan);
        Ok(dev::readstr(offset, buf, line.as_bytes()))
    }

    /// Write as dupwrite does: always Eperm.
    fn write(&self, _c: &Arc<Chan>, _buf: &[u8], _offset: u64) -> crate::Result<u64> {
        Err(EPERM)
    }

    /// Close as dupclose does: nothing.
    fn close(&self, _c: &Chan) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chan::{Fds, ORDWR, OWRITE};
    use crate::dat::WaitQueue;
    use crate::dev::open_name;
    use crate::error::EBADUSEFD;
    use crate::pgrp::Pgrp;
    use crate::proctab::{self, ProcInfo};
    use alloc::vec;
    use std::sync::atomic::{AtomicU64, Ordering};

    /// A pid no other test uses, so parallel tests don't share
    /// a process table entry.
    static NEXT_PID: AtomicU64 = AtomicU64::new(20000);

    /// The names in a directory read, decoded one record at a
    /// time, as devenv's tests read them.
    fn names(buf: &[u8]) -> Vec<String> {
        let mut names = Vec::new();
        let mut rest = buf;
        while !rest.is_empty() {
            let size = u16::from_le_bytes([rest[0], rest[1]]) as usize + 2;
            let (_, s) = Stat::decode(&rest[..size]).expect("a record");
            names.push(s.name);
            rest = &rest[size..];
        }
        names
    }

    /// Read `c` at `offset` into a buffer of `n` bytes.
    fn read(c: &Arc<Chan>, offset: u64, n: usize) -> crate::Result<Vec<u8>> {
        let mut buf = vec![0u8; n];
        let m = c.dev().read(c, &mut buf, offset)?;
        buf.truncate(m as usize);
        Ok(buf)
    }

    #[test]
    fn descriptors_are_files() {
        // A process with fd 0 read, fd 1 write, fd 2 closed
        // and fd 3 both, registered and made current.
        let pid = NEXT_PID.fetch_add(1, Ordering::Relaxed);
        let cons =
            |mode| Chan::opened(&crate::devcons::CONS, Qid { path: 1, kind: QTFILE }, mode, 0);
        let (c0, c1, c3) = (cons(OREAD), cons(OWRITE), cons(ORDWR));
        let mut table = [const { None }; crate::chan::NOPEN];
        table[0] = Some(c0.clone());
        table[1] = Some(c1.clone());
        table[3] = Some(c3.clone());
        let fds = Arc::new(Fds::new(table));
        let info = ProcInfo::new(
            pid,
            fds.clone(),
            Arc::new(Pgrp::new()),
            Arc::new(crate::devenv::Egrp::new()),
            Arc::new(WaitQueue::new()),
        );
        proctab::register(info);
        // The pid is this test's, read through a static the
        // closure can name: CURRENT is thread-local in tests.
        static PID: AtomicU64 = AtomicU64::new(0);
        PID.store(pid, Ordering::Relaxed);
        static CURRENT: crate::proc::Current = crate::proc::Current {
            pid: || Some(PID.load(Ordering::Relaxed)),
            ..crate::proc::Current::of::<crate::fake::Fake>()
        };
        crate::proc::init_current(&CURRENT);

        let root = DUP.attach("").expect("attach #d");
        // The listing is each open descriptor and its ctl, in
        // order, the closed fd 2 skipped.
        let listing = read(&root, 0, 4096).expect("a dir read");
        assert_eq!(names(&listing), ["0", "0ctl", "1", "1ctl", "3", "3ctl"]);
        // The root stats as dupgen gives it, and a descriptor's
        // file carries its access as its permission.
        let (dc, s) = DUP.stat(&root).expect("stat #d");
        assert_eq!((dc, s.name.as_str(), s.mode), ('d', "#d", DMDIR | 0o555));
        // A descriptor's file stats with its channel's device
        // letter ('c' here), the kernel-proven capability a
        // #d/<fd> stat query rests on; its ctl keeps 'd'.
        for (name, dc_want, mode) in
            [("0", 'c', 0o400), ("0ctl", 'd', 0o400), ("1", 'c', 0o200), ("3", 'c', 0o600)]
        {
            let c = DUP.walk(&root, &[name]).expect("walk");
            let (dc, s) = DUP.stat(&c).expect("stat");
            assert_eq!((dc, s.name.as_str(), s.mode, s.uid.as_str()), (dc_want, name, mode, "eve"));
        }
        // A closed descriptor, a leading zero and a name that
        // isn't a descriptor are no file; past a file is
        // Enotdir; .. is the root.
        for name in ["2", "2ctl", "01", "x", "16", ""] {
            assert_eq!(DUP.walk(&root, &[name]).err(), Some(ENONEXIST), "{name:?}");
        }
        let one = DUP.walk(&root, &["1"]).expect("walk to 1");
        assert_eq!(DUP.walk(&one, &["x"]).err(), Some(ENOTDIR), "past a file");
        let up = DUP.walk(&one, &[".."]).expect(".. from 1");
        assert_eq!((up.qid().path, up.qid().kind), (0, QTDIR), "the root");

        // Opening a descriptor gives its own channel, checked
        // against the access: fd 1 write only, fd 3 either.
        let opened = DUP.open(&one, OWRITE).expect("open 1 OWRITE");
        assert!(Arc::ptr_eq(&opened, &c1), "the descriptor's own channel");
        assert_eq!(DUP.open(&one, OREAD).err(), Some(EBADUSEFD), "fd 1 read");
        let three = DUP.walk(&root, &["3"]).expect("walk to 3");
        assert!(Arc::ptr_eq(&DUP.open(&three, OREAD).expect("open 3 OREAD"), &c3));
        // The root opens OREAD only, and Eisdir otherwise.
        assert!(DUP.open(&root, OREAD).is_ok(), "a root read");
        assert_eq!(DUP.open(&root, OWRITE).err(), Some(EISDIR), "a root write");

        // A ctl reads as procfdprint's line for the descriptor,
        // and a write anywhere on the device is Eperm.
        let ctl = DUP.walk(&root, &["1ctl"]).expect("walk to 1ctl");
        let ctl = DUP.open(&ctl, OREAD).expect("open 1ctl");
        let line = read(&ctl, 0, 256).expect("a ctl read");
        let line = String::from_utf8(line).expect("utf8");
        assert!(line.starts_with("  1  w c "), "the fd line: {line:?}");
        assert_eq!(DUP.write(&ctl, b"x", 0), Err(EPERM), "a ctl write");
        assert_eq!(DUP.write(&root, b"x", 0), Err(EPERM), "a root write");
        // A descriptor's file read through the device itself
        // is refused: its open gave the channel away.
        assert_eq!(read(&one, 0, 16).err(), Some(ENOTSUP), "a file read");

        // Through the name space: /fd is the root's entry for
        // #d, and opening /fd/1 is opening fd 1.
        let opened = open_name("/fd/1", OWRITE, &Pgrp::new(), &crate::dev::root()).expect("/fd/1");
        assert!(Arc::ptr_eq(&opened, &c1), "/fd/1 is fd 1");
        let ctl0 = open_name("#d/0ctl", OREAD, &Pgrp::new(), &crate::dev::root()).expect("#d/0ctl");
        assert!(read(&ctl0, 0, 256).expect("a ctl read").starts_with(b"  0 r  c "));

        // Closing fd 1 takes it out of the listing, and its
        // ctl, still open, reads Ebadfd.
        let taken = fds.with(|table| table[1].take());
        drop(taken);
        assert_eq!(names(&read(&root, 0, 4096).expect("a dir read")), ["0", "0ctl", "3", "3ctl"]);
        assert_eq!(DUP.walk(&root, &["1"]).err(), Some(ENONEXIST), "closed");
        assert_eq!(read(&ctl, 0, 256).err(), Some(EBADFD), "a closed ctl read");
        // No create, remove or wstat, as the trait's defaults.
        assert_eq!(DUP.create(&root, "x", OWRITE, 0o666).err(), Some(ENOTSUP));
        assert_eq!(DUP.remove(&one).err(), Some(ENOTSUP));
        assert_eq!(DUP.wstat(&root, &Stat::unchanged()).err(), Some(ENOTSUP));

        // A path-only open of a descriptor's file refuses
        // rather than marking the descriptor's own channel
        // path-only under it (#254): #d/3's open returns
        // c3 itself, which fd 3 still holds. The refusal
        // leaves c3 exactly as it was.
        assert_eq!(
            open_name("#d/3", ORDWR | crate::chan::OPATH, &Pgrp::new(), &crate::dev::root()).err(),
            Some(crate::error::Error::Name("#d/3".into(), ENOTSUP)),
            "path-only open of a descriptor refused"
        );
        assert!(!c3.path_only(), "the descriptor's channel unmarked");
        // And once a channel is path-only, opening its
        // descriptor file for I/O refuses EBADFD: /fd cannot
        // launder a path-only descriptor into a readable one.
        c3.set_path_only();
        assert_eq!(DUP.open(&three, OREAD).err(), Some(EBADFD), "path-only descriptor open");

        proctab::unregister(pid);
    }

    #[test]
    fn descriptors_report_channel_flags() {
        // The #d record carries the channel's append,
        // path-only and nonblock state above its access
        // permission, read from the channel on the number
        // now — the metadata the POSIX fd surface derives
        // F_GETFL from instead of a per-number table (#254).
        let chan = Chan::opened(&crate::devcons::CONS, Qid { path: 1, kind: QTFILE }, ORDWR, 0);
        chan.set_append(true);
        chan.set_path_only();
        chan.set_nonblock(true);
        let mut table = [const { None }; crate::chan::NOPEN];
        table[5] = Some(chan);
        let fds = Fds::new(table);
        let (dc, s) = stat_for(&fds, 5, false).expect("stat #d/5");
        assert_eq!((dc, s.mode), ('c', 0o600 | 0o2000 | 0o4000 | 0o10000));
        // A plain channel reports its access alone.
        let plain = Chan::opened(&crate::devcons::CONS, Qid { path: 1, kind: QTFILE }, OREAD, 0);
        let mut table = [const { None }; crate::chan::NOPEN];
        table[5] = Some(plain);
        let (_, s) = stat_for(&Fds::new(table), 5, false).expect("stat #d/5 plain");
        assert_eq!(s.mode, 0o400);
    }
}
