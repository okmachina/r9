//! Channels: the open files a process's descriptors refer to, after Plan 9's
//! chan.c.  A channel is shared by every descriptor that refers to it, as
//! Plan 9's Chan is shared by every fd that names it, so a dup'd descriptor
//! shares its offset, and dropping the last reference closes the file.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::dev::Dev;
use crate::devmnt::Mnt;
use crate::error::{EBADARG, EBADFD, EBADUSEFD, ENOFD};
use crate::fcall::NOFID;
use crate::mcslock::{Lock, LockNode};

/// The number of file descriptors a process has.  Plan 9's table grows, as
/// its Fgrp, by DELTAFD at a time, because rfork shares one table between
/// processes; r9 has no rfork and no sharing, so a fixed table the size its
/// programs need is all that's needed.
pub const NOPEN: usize = 16;

pub use sys::{OAPPEND, OCEXEC, OEXEC, ONONBLOCK, OPATH, ORCLOSE, ORDWR, OREAD, OTRUNC, OWRITE};

/// The kinds of file a qid may name, as the type bits of Plan 9's lib.h.
pub const QTDIR: u8 = 0x80;
pub const QTFILE: u8 = 0x00;

/// A file's identity within its device, as in 9P's qid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Qid {
    /// The file's path within the device.
    pub path: u64,
    /// Its kind, a bit of the Qid types.
    pub kind: u8,
}

/// An open file, shared by the descriptors that refer to it, as Plan 9's
/// Chan.  The offset is an atomic, not a plain word: dup'd descriptors share
/// the channel, and its offset is the one thing they must agree on.  It's
/// accessed relaxed, since only the owning process's own syscalls write it,
/// one at a time.
pub struct Chan {
    dev: &'static dyn Dev,
    qid: Qid,
    /// The access the file was opened with: the result of openmode, 0 to 3.
    mode: u32,
    /// The file's length, set by the device on open.
    length: u64,
    offset: AtomicU64,
    /// Whether exec closes it, as Plan 9's CCEXEC: set when it's opened
    /// with OCEXEC, and so shared by the descriptors dup'd from it.
    cexec: AtomicBool,
    /// Whether the device's open has run on this channel, as Plan 9's
    /// COPEN: set by opened, clear by new. A device's close uses it to
    /// tell a channel that was attached and walked, but never opened,
    /// from one that was opened and so has state to tear down, as the
    /// pipe device does with its open ends. An atomic, like cexec:
    /// it's set once, at construction, but it's a primitive shared by
    /// the descriptors dup'd from the channel.
    opened: AtomicBool,
    /// The 9P fid, as Plan 9's Chan.fid: the handle the server knows
    /// this channel by, on a mounted tree, and NOFID on any other
    /// device, which has no server and no fid.
    fid: u32,
    /// The mount this channel is on, as Plan 9's Chan.mchan: the 9P
    /// session, on a mounted tree, and None on any other device.  The
    /// mount holds the connection channel, which is on another device,
    /// so this is not a cycle.
    mnt: Option<Arc<Mnt>>,
    /// The note group id remembered at open, as Plan 9's Chan.pgrpid:
    /// devproc sets it to a process's noteid when its notepg file is
    /// opened, so a write posts to that group.  It is the noteid itself
    /// (Plan 9 keeps it in pgrpid.vers; r9's Qid has no vers), and 0
    /// until a notepg open sets it.
    pgrpid: AtomicU64,
    /// The environment group this channel names, as Plan 9's Chan.aux
    /// for devenv: the configuration group for a #ec attach, and None
    /// for a plain #e, whose group is the current process's, and on
    /// every other device, which has no group.
    egrp: Option<Arc<crate::devenv::Egrp>>,
    /// Whether closing it removes its file, as Plan 9's CRCLOSE: set
    /// when it's opened with ORCLOSE, and so shared by the
    /// descriptors dup'd from it, as cexec is.
    rclose: AtomicBool,
    /// Whether writes append at the file's live end, atomically
    /// with selecting it: set when it's opened with OAPPEND, or
    /// later by fdctl, and so shared by the descriptors dup'd
    /// from it, as cexec is — append is a property of the open
    /// description, not of one descriptor naming it.
    append: AtomicBool,
    /// Whether this channel is path-only, as OPATH asks: set
    /// when it's opened with OPATH, and so shared by the
    /// descriptors dup'd from it, as append is — being not
    /// open for I/O is a property of the open description,
    /// not of one descriptor naming it, and it dies with the
    /// channel, so a reused descriptor number can never
    /// inherit it from a previous occupant (#254).
    path_only: AtomicBool,
    /// Whether this channel is nonblocking, as ONONBLOCK
    /// asks: set when it's opened or created with ONONBLOCK,
    /// or later by fdctl, and so shared by the descriptors
    /// dup'd from it, as append is. Where it is honoured (see
    /// sys::ONONBLOCK) it is either vacuous or, on a pipe,
    /// the device reads it per transfer and answers
    /// EWOULDBLOCK instead of waiting; it also exists so
    /// F_GETFL and every alias agree on the one channel state.
    nonblock: AtomicBool,
}

impl Chan {
    /// A new channel on `dev`'s file `qid`, unopened: its mode and length are
    /// 0, and its offset at the start, until the device's open returns the
    /// opened channel.  It is on no mount, and has no fid.
    pub(crate) fn new(dev: &'static dyn Dev, qid: Qid) -> Arc<Self> {
        let (offset, cexec, opened) =
            (AtomicU64::new(0), AtomicBool::new(false), AtomicBool::new(false));
        Arc::new(Chan {
            dev,
            qid,
            mode: 0,
            length: 0,
            offset,
            cexec,
            opened,
            fid: NOFID,
            mnt: None,
            pgrpid: AtomicU64::new(0),
            egrp: None,
            rclose: AtomicBool::new(false),
            append: AtomicBool::new(false),
            path_only: AtomicBool::new(false),
            nonblock: AtomicBool::new(false),
        })
    }

    /// A new channel on a mounted tree, unopened: on `mnt`'s file `qid`,
    /// with the fid the server knows it by, as Plan 9's mntchan gives a
    /// channel its fid.
    pub(crate) fn new_mnt(dev: &'static dyn Dev, qid: Qid, mnt: Arc<Mnt>, fid: u32) -> Arc<Self> {
        let (offset, cexec, opened) =
            (AtomicU64::new(0), AtomicBool::new(false), AtomicBool::new(false));
        Arc::new(Chan {
            dev,
            qid,
            mode: 0,
            length: 0,
            offset,
            cexec,
            opened,
            fid,
            mnt: Some(mnt),
            pgrpid: AtomicU64::new(0),
            egrp: None,
            rclose: AtomicBool::new(false),
            append: AtomicBool::new(false),
            path_only: AtomicBool::new(false),
            nonblock: AtomicBool::new(false),
        })
    }

    /// The opened channel on `dev`'s file `qid`: the device's open has
    /// recorded the access, and the file's length, on it, as Plan 9's
    /// devopen does on the channel it opens.  It is on no mount, and has
    /// no fid.
    pub(crate) fn opened(dev: &'static dyn Dev, qid: Qid, mode: u32, length: u64) -> Arc<Self> {
        let (offset, cexec, opened) =
            (AtomicU64::new(0), AtomicBool::new(false), AtomicBool::new(true));
        Arc::new(Chan {
            dev,
            qid,
            mode,
            length,
            offset,
            cexec,
            opened,
            fid: NOFID,
            mnt: None,
            pgrpid: AtomicU64::new(0),
            egrp: None,
            rclose: AtomicBool::new(false),
            append: AtomicBool::new(false),
            path_only: AtomicBool::new(false),
            nonblock: AtomicBool::new(false),
        })
    }

    /// The opened channel on a mounted tree: on `mnt`'s file `qid`, with
    /// the access and the length the device's open recorded, and the fid
    /// the server knows it by.
    pub(crate) fn opened_mnt(
        dev: &'static dyn Dev,
        qid: Qid,
        mode: u32,
        length: u64,
        mnt: Arc<Mnt>,
        fid: u32,
    ) -> Arc<Self> {
        let (offset, cexec, opened) =
            (AtomicU64::new(0), AtomicBool::new(false), AtomicBool::new(true));
        Arc::new(Chan {
            dev,
            qid,
            mode,
            length,
            offset,
            cexec,
            opened,
            fid,
            mnt: Some(mnt),
            pgrpid: AtomicU64::new(0),
            egrp: None,
            rclose: AtomicBool::new(false),
            append: AtomicBool::new(false),
            path_only: AtomicBool::new(false),
            nonblock: AtomicBool::new(false),
        })
    }

    /// The file's device.
    pub(crate) fn dev(&self) -> &'static dyn Dev {
        self.dev
    }

    /// The file's identity within its device.
    pub(crate) fn qid(&self) -> &Qid {
        &self.qid
    }

    /// The 9P fid the server knows this channel by, as Plan 9's
    /// Chan.fid: a fid on a mounted tree, NOFID on any other device.
    pub(crate) fn fid(&self) -> u32 {
        self.fid
    }

    /// The mount this channel is on, as Plan 9's Chan.mchan: Some on a
    /// mounted tree, None on any other device.
    pub(crate) fn mnt(&self) -> Option<&Arc<Mnt>> {
        self.mnt.as_ref()
    }

    /// The note group id remembered at open, as Plan 9's Chan.pgrpid.
    pub(crate) fn pgrpid(&self) -> u64 {
        self.pgrpid.load(Ordering::Relaxed)
    }

    /// Remember a note group id on this channel, as a notepg open does.
    pub(crate) fn set_pgrpid(&self, id: u64) {
        self.pgrpid.store(id, Ordering::Relaxed)
    }

    /// The access the file was opened with.
    pub(crate) fn mode(&self) -> u32 {
        self.mode
    }

    /// The file's length, as the device set it on open.
    pub(crate) fn length(&self) -> u64 {
        self.length
    }

    pub(crate) fn offset(&self) -> u64 {
        self.offset.load(Ordering::Relaxed)
    }

    pub(crate) fn set_offset(&self, off: u64) {
        self.offset.store(off, Ordering::Relaxed)
    }

    /// Whether the device's open has run on this channel, as Plan 9's COPEN.
    pub(crate) fn is_open(&self) -> bool {
        self.opened.load(Ordering::Relaxed)
    }

    /// Whether exec closes the channel.
    pub(crate) fn cexec(&self) -> bool {
        self.cexec.load(Ordering::Relaxed)
    }

    pub(crate) fn set_cexec(&self, cexec: bool) {
        self.cexec.store(cexec, Ordering::Relaxed)
    }

    /// Whether closing it removes its file, as Plan 9's CRCLOSE.
    pub(crate) fn rclose(&self) -> bool {
        self.rclose.load(Ordering::Relaxed)
    }

    pub(crate) fn set_rclose(&self) {
        self.rclose.store(true, Ordering::Relaxed)
    }

    /// Whether writes on this channel append at the file's
    /// live end, as OAPPEND asks.
    pub(crate) fn append(&self) -> bool {
        self.append.load(Ordering::Relaxed)
    }

    pub(crate) fn set_append(&self, append: bool) {
        self.append.store(append, Ordering::Relaxed)
    }

    /// Whether this channel is path-only, as OPATH asks.
    pub(crate) fn path_only(&self) -> bool {
        self.path_only.load(Ordering::Relaxed)
    }

    pub(crate) fn set_path_only(&self) {
        self.path_only.store(true, Ordering::Relaxed)
    }

    /// Whether this channel is nonblocking, as ONONBLOCK asks.
    pub(crate) fn nonblock(&self) -> bool {
        self.nonblock.load(Ordering::Relaxed)
    }

    pub(crate) fn set_nonblock(&self, nonblock: bool) {
        self.nonblock.store(nonblock, Ordering::Relaxed)
    }

    /// The environment group this channel names, as Plan 9's
    /// Chan.aux for devenv: Some for a #ec attach, None for a
    /// plain #e and every other device.
    pub(crate) fn egrp(&self) -> Option<&Arc<crate::devenv::Egrp>> {
        self.egrp.as_ref()
    }

    /// This fresh channel, naming `egrp` as its environment
    /// group, as envattach sets c->aux.  The channel must be
    /// fresh: nothing else holds it yet.
    pub(crate) fn with_egrp(mut self: Arc<Self>, egrp: Arc<crate::devenv::Egrp>) -> Arc<Self> {
        Arc::get_mut(&mut self).expect("with_egrp: a fresh channel").egrp = Some(egrp);
        self
    }

    /// This fresh channel, naming the environment group `other`
    /// names, as a walk or open of an env channel keeps its aux.
    pub(crate) fn inherit_egrp(self: Arc<Self>, other: &Chan) -> Arc<Self> {
        match &other.egrp {
            Some(egrp) => self.with_egrp(egrp.clone()),
            None => self,
        }
    }
}

impl Drop for Chan {
    /// Call the device's close, as Plan 9's cclose does when a channel's
    /// reference count reaches zero.
    fn drop(&mut self) {
        self.dev.close(self);
    }
}

/// A process's file descriptors, as Plan 9's Fgrp: the channel of each open
/// descriptor, or None where it's closed.  Processes share one, through an
/// Arc, when one rforks without RFFDG or RFCFDG, and the last to let it go
/// closes its files, as Plan 9's closefgrp.
pub struct Fds(Lock<[Option<Arc<Chan>>; NOPEN]>);

impl Fds {
    pub(crate) fn new(fds: [Option<Arc<Chan>>; NOPEN]) -> Fds {
        Fds(Lock::new("fds", fds))
    }

    /// A table with every descriptor closed, as Plan 9's dupfgrp(nil).
    pub(crate) fn empty() -> Fds {
        Fds::new([const { None }; NOPEN])
    }

    /// A copy, whose descriptors share the same channels, as Plan 9's
    /// dupfgrp, so their offsets are shared too.
    pub(crate) fn copy(&self) -> Fds {
        Fds::new(self.with(|fds| fds.clone()))
    }

    /// Run `f` with the table locked.  A channel `f` takes out of it should
    /// be dropped after, so a device's close doesn't run with the table
    /// locked.
    pub(crate) fn with<R>(&self, f: impl FnOnce(&mut [Option<Arc<Chan>>; NOPEN]) -> R) -> R {
        let node = LockNode::new();
        f(&mut self.0.lock(&node))
    }

    /// Close every descriptor, as Plan 9's closefgrp does for the last
    /// holder of an fd group: take the channels out of the table, then
    /// drop them, so a device's close doesn't run with the table locked.
    pub(crate) fn close(&self) {
        let chans = self.with(|table| table.iter_mut().map(|slot| slot.take()).collect::<Vec<_>>());
        drop(chans);
    }
}

/// Reduce an open mode to the access it names, as Plan 9's openmode: strip
/// the flags, refuse anything that isn't an access, and fold OEXEC into
/// OREAD.
pub(crate) fn openmode(o: u32) -> crate::Result<u32> {
    let o = o & !(OTRUNC | OCEXEC | ORCLOSE | ONONBLOCK | OAPPEND | OPATH);
    if o > OEXEC {
        return Err(EBADARG);
    }
    Ok(if o == OEXEC { OREAD } else { o })
}

/// The channel at descriptor `fd` for an access of `want`, as Plan 9's
/// fdtochan, which takes a -1 mode that accepts any channel and an access
/// that doesn't, and OREAD is 0: r9's unsigned arguments can't carry the -1,
/// so `want` is an Option, None for the -1 that dup, close and seek pass.
/// An out-of-range fd or an empty slot is EBADFD; otherwise the channel must
/// be open ORDWR or exactly `want`, and OTRUNC asked of a read-only channel
/// is EBADUSEFD, as Plan 9's check is. A path-only channel asked for any
/// access is EBADFD, as a descriptor not open for I/O is: pread, pwrite,
/// mount, serve and waitread all reach their channel through here, and
/// opening #d/<fd> for a path-only descriptor refuses here too, so no
/// boundary can launder it into an I/O descriptor. The None callers —
/// dup, close, seek, fstat, fwstat, fdctl — decide for themselves: seek,
/// fwstat and fdctl refuse path-only in the syscall layer, the rest allow it.
pub(crate) fn fdtochan(
    fds: &[Option<Arc<Chan>>],
    fd: u64,
    want: Option<u32>,
) -> crate::Result<Arc<Chan>> {
    let c = fds.get(fd as usize).and_then(Option::as_ref).ok_or(EBADFD)?;
    if want.is_some() && c.path_only() {
        return Err(EBADFD);
    }
    let want = match want {
        Some(want) if c.mode() != ORDWR => want,
        _ => return Ok(c.clone()),
    };
    if want & OTRUNC != 0 && c.mode() == OREAD {
        return Err(EBADUSEFD);
    }
    if want & !OTRUNC != c.mode() {
        return Err(EBADUSEFD);
    }
    Ok(c.clone())
}

/// The lowest empty descriptor of a process's table, as Plan 9's newfd, or
/// ENOFD if the table is full.
pub(crate) fn freefd(fds: &mut [Option<Arc<Chan>>; NOPEN]) -> crate::Result<usize> {
    for (i, slot) in fds.iter_mut().enumerate() {
        if slot.is_none() {
            return Ok(i);
        }
    }
    Err(ENOFD)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ENOTSUP;

    /// A device for the descriptor helpers' tests: nothing on it succeeds.
    struct NoneDev;

    impl Dev for NoneDev {
        fn dc(&self) -> char {
            'n'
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
        fn read(&self, _c: &Arc<Chan>, _buf: &mut [u8], _offset: u64) -> crate::Result<u64> {
            Err(ENOTSUP)
        }
        fn write(&self, _c: &Arc<Chan>, _buf: &[u8], _offset: u64) -> crate::Result<u64> {
            Err(ENOTSUP)
        }
        fn close(&self, _c: &Chan) {}
    }

    /// A channel on the none device's file 1, opened for the access `mode`.
    fn chan(mode: u32) -> Arc<Chan> {
        Chan::opened(&NoneDev, Qid { path: 1, kind: QTFILE }, mode, 0)
    }

    /// An empty table, with `chans` in its first slots.
    fn table(chans: &[Option<Arc<Chan>>]) -> [Option<Arc<Chan>>; NOPEN] {
        let mut fds = [const { None }; NOPEN];
        for (slot, c) in fds.iter_mut().zip(chans) {
            *slot = c.clone();
        }
        fds
    }

    #[test]
    fn openmodes() {
        assert_eq!(openmode(OREAD), Ok(OREAD));
        assert_eq!(openmode(OWRITE), Ok(OWRITE));
        assert_eq!(openmode(ORDWR), Ok(ORDWR));
        assert_eq!(openmode(OEXEC), Ok(OREAD), "OEXEC folds to OREAD");
        assert_eq!(openmode(OWRITE | OTRUNC | OCEXEC | ORCLOSE), Ok(OWRITE), "the flags strip");
        assert_eq!(openmode(OREAD | ONONBLOCK), Ok(OREAD), "ONONBLOCK strips");
        assert_eq!(openmode(OWRITE | OAPPEND), Ok(OWRITE), "OAPPEND strips");
        assert_eq!(openmode(ORDWR | OPATH), Ok(ORDWR), "OPATH strips");
        assert_eq!(openmode(4), Err(EBADARG));
        assert_eq!(openmode(u32::MAX), Err(EBADARG), "above OEXEC");
    }

    #[test]
    fn fdtochan_checks() {
        let read = chan(OREAD);
        let write = chan(OWRITE);
        let r = || table(&[Some(read.clone()), Some(write.clone())]);

        assert_eq!(fdtochan(&r(), 0, None).map(|c| c.mode()), Ok(OREAD), "None accepts a read");
        assert_eq!(fdtochan(&r(), 1, None).map(|c| c.mode()), Ok(OWRITE), "None accepts a write");
        assert_eq!(
            fdtochan(&r(), 0, Some(OREAD)).map(|c| c.mode()),
            Ok(OREAD),
            "a read for a read"
        );
        assert_eq!(
            fdtochan(&r(), 0, Some(OWRITE)).map(|c| c.mode()),
            Err(EBADUSEFD),
            "a write for a read"
        );
        assert_eq!(
            fdtochan(&r(), 1, Some(OREAD)).map(|c| c.mode()),
            Err(EBADUSEFD),
            "a read for a write"
        );
        assert_eq!(
            fdtochan(&r(), 1, Some(OWRITE)).map(|c| c.mode()),
            Ok(OWRITE),
            "a write for a write"
        );
        assert_eq!(
            fdtochan(&r(), 0, Some(OWRITE | OTRUNC)).map(|c| c.mode()),
            Err(EBADUSEFD),
            "truncating a read"
        );

        // Plan 9's fdtochan, in all the cases that reach this task.
        let c = chan(ORDWR);
        let fds = table(&[Some(c.clone())]);
        assert_eq!(
            fdtochan(&fds, 0, Some(OREAD)).map(|c| c.mode()),
            Ok(ORDWR),
            "an ordwr for a read"
        );
        assert_eq!(
            fdtochan(&fds, 0, Some(OWRITE)).map(|c| c.mode()),
            Ok(ORDWR),
            "an ordwr for a write"
        );
        assert_eq!(
            fdtochan(&fds, 0, Some(OWRITE | OTRUNC)).map(|c| c.mode()),
            Ok(ORDWR),
            "an ordwr, truncating"
        );

        assert_eq!(fdtochan(&r(), 2, None).map(|c| c.mode()), Err(EBADFD), "an empty slot");
        assert_eq!(
            fdtochan(&r(), NOPEN as u64, None).map(|c| c.mode()),
            Err(EBADFD),
            "out of range"
        );
        assert_eq!(
            fdtochan(&r(), u64::MAX, None).map(|c| c.mode()),
            Err(EBADFD),
            "the -1 of an unsigned fd"
        );

        // A path-only channel is not open for I/O, whatever
        // access it was opened with: any access asked of it is
        // EBADFD, while the None callers (dup, close, fstat)
        // still reach it.
        let path = chan(ORDWR);
        path.set_path_only();
        let fds = table(&[Some(path.clone())]);
        assert_eq!(fdtochan(&fds, 0, None).map(|c| c.mode()), Ok(ORDWR), "path-only, None");
        for want in [OREAD, OWRITE, ORDWR] {
            assert_eq!(
                fdtochan(&fds, 0, Some(want)).map(|c| c.mode()),
                Err(EBADFD),
                "path-only asked for {want}"
            );
        }
    }

    #[test]
    fn freefds() {
        let write = chan(OWRITE);
        let mut fds = table(&[Some(write.clone()), None, Some(write.clone())]);
        assert_eq!(freefd(&mut fds), Ok(1), "the lowest empty");

        let mut full = [const { None }; NOPEN];
        for slot in &mut full {
            *slot = Some(write.clone());
        }
        assert_eq!(freefd(&mut full), Err(ENOFD), "a full table");
    }
}
