//! Devices, and the resolution of a name to an open channel, as Plan 9's
//! dev.c and namec in chan.c.

use alloc::format;
use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::chan::{
    self, Chan, OAPPEND, OCEXEC, OEXEC, ONONBLOCK, OPATH, ORCLOSE, OREAD, OTRUNC, QTDIR,
};
use crate::error::{EBADARG, EBADSHARP, EEMPTYNAME, EEXECDIR, EISMTPT, ENOTDIR, ENOTSUP, Error};
use crate::fcall::Stat;
use crate::pgrp::{Pgrp, same_dir};
use crate::{devcons, devdup, devenv, devip, devmnt, devmouse, devpipe, devproc, devroot, devsrv};
use sys::{DMDIR, ERRMAX};

/// A nonconsuming read-ready snapshot. A native polled NIC also
/// needs periodic medium progress while an otherwise idle wait sleeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadReady {
    pub ready: bool,
    pub polled: bool,
}

impl ReadReady {
    pub const fn notification(ready: bool) -> Self {
        Self { ready, polled: false }
    }
}

/// A device's operations for the files it holds, as Plan 9's Device, with
/// the nine this kernel needs; Plan 9's other eight have no caller until the
/// plan reaches them.  The read and write slices are kernel-resident: the
/// copy to and from user memory is the syscall layer's, and it's generic over
/// the architecture, so a device never touches user memory.
pub trait Dev: Sync {
    /// The device's letter, the character after # in its files' names.
    fn dc(&self) -> char;

    /// A fresh channel on the device's root directory, unopened, as Plan 9's
    /// attach, given the spec that followed the device's letter in its #
    /// name.  Plan 9's devattach records it in the channel's name, which
    /// r9's channels don't have, so a device that has no use for it ignores
    /// it.
    fn attach(&self, spec: &str) -> crate::Result<Arc<Chan>>;

    /// Descend the name elements and return a fresh channel on the file they
    /// name, unopened, as Plan 9's namec makes a channel at each step of its
    /// walk.  A walk of no elements is a no-op.
    fn walk(&self, c: &Arc<Chan>, elems: &[&str]) -> crate::Result<Arc<Chan>>;

    /// Open the file in `omode`, the mode as given, without OCEXEC, and
    /// return the opened channel, as Plan 9's devopen: the permission check
    /// of the access the mode asks for, OEXEC's included, the offset to
    /// zero, a directory OREAD only, and openmode's reduction of the mode
    /// and the file's length recorded.
    fn open(&self, c: &Arc<Chan>, omode: u32) -> crate::Result<Arc<Chan>>;

    /// Read into `buf` from `offset`, and return the bytes read, as Plan 9's
    /// devread.
    fn read(&self, c: &Arc<Chan>, buf: &mut [u8], offset: u64) -> crate::Result<u64>;

    /// Nonconsuming read readiness (data, EOF or read error). Devices must
    /// opt in and publish changes; generic files/9P have no such contract.
    fn read_ready(&self, c: &Arc<Chan>) -> crate::Result<ReadReady> {
        let _ = c;
        Err(ENOTSUP)
    }

    /// Write `buf` at `offset`, and return the bytes written, as Plan 9's
    /// devwrite.
    fn write(&self, c: &Arc<Chan>, buf: &[u8], offset: u64) -> crate::Result<u64>;

    /// The largest write this file takes as one indivisible unit, if
    /// it has one: a guest write to such a file reaches the device
    /// in a single call of at most this many bytes, and a longer
    /// write is refused whole rather than split, as a datagram
    /// file's boundaries require.  None keeps the syscall layer's
    /// chunking.
    fn write_unit(&self, c: &Arc<Chan>) -> Option<usize> {
        let _ = c;
        None
    }

    /// The largest append this file takes as one indivisible
    /// unit, if appending to it is indivisible at all: the
    /// environment tree, whose append selects the live end and
    /// writes under its lock, so the whole guest write is the
    /// atomic unit and a longer one is refused whole (Etoobig)
    /// rather than split. The bound is the device's hard
    /// limit, declared here so the syscall layer can refuse an
    /// oversized append before it reserves or copies a kernel
    /// buffer of the caller's chosen length — the device
    /// rejecting it after the copy would still have let the
    /// caller pressure the kernel heap. None keeps the
    /// syscall layer's chunking (the offset-ignoring console
    /// and pipe appends).
    fn append_limit(&self, c: &Arc<Chan>) -> Option<usize> {
        let _ = c;
        None
    }

    /// Write with the append decision the caller captured:
    /// `append` is the channel's OAPPEND state as the syscall
    /// layer read it once, before chunking, and the device
    /// must honour that one decision rather than re-read the
    /// channel flag, which a concurrent fdctl on a shared
    /// channel can toggle mid-write. Chunking, the device's
    /// end selection and the offset update then cannot
    /// disagree about whether this write appends. Devices
    /// whose write ignores the offset (console, pipe) or
    /// never appends take the default.
    fn write_append(
        &self,
        c: &Arc<Chan>,
        buf: &[u8],
        offset: u64,
        append: bool,
    ) -> crate::Result<u64> {
        let _ = append;
        self.write(c, buf, offset)
    }

    /// Close the file, as Plan 9's close, when the channel's last reference
    /// is being dropped, from Chan's Drop, as cclose does at a zero count.
    fn close(&self, c: &Chan);

    /// Stat the file, as Plan 9's devstat: the file's stat record, and
    /// its device's letter, as Stat::decode returns them.  A device
    /// with no stat to give refuses, as a directory's read does.
    fn stat(&self, c: &Arc<Chan>) -> crate::Result<(char, Stat)> {
        let _ = c;
        Err(ENOTSUP)
    }

    /// Create the file `name` in the directory `c`, and open it in
    /// `mode` with `perm`, as Plan 9's devcreate: the opened channel,
    /// or the error.  A device that creates nothing refuses.
    fn create(&self, c: &Arc<Chan>, name: &str, mode: u32, perm: u32) -> crate::Result<Arc<Chan>> {
        let _ = (c, name, mode, perm);
        Err(ENOTSUP)
    }

    /// Remove the file, as Plan 9's devremove: nothing, or the error.
    /// A device that removes nothing refuses.
    fn remove(&self, c: &Arc<Chan>) -> crate::Result<()> {
        let _ = c;
        Err(ENOTSUP)
    }

    /// Change the file's properties to `stat`'s, as Plan 9's
    /// devwstat: a field of all ones, or an empty string, leaves
    /// that property as it is, as a wstat record is read, and a
    /// device applies the fields it has and ignores the rest, as
    /// Plan 9's devices do.  A device whose files have no
    /// properties to change refuses.
    fn wstat(&self, c: &Arc<Chan>, stat: &Stat) -> crate::Result<()> {
        let _ = (c, stat);
        Err(ENOTSUP)
    }
}

/// The devices, as Plan 9's devtab: one static each, looked up by dc, as
/// devno does.
static DEVS: &[&dyn Dev] = &[
    &devroot::ROOT,
    &devcons::CONS,
    &devpipe::PIPE,
    &devmnt::MNT,
    &devproc::PROC,
    &devsrv::SRV,
    &devenv::ENV,
    &devdup::DUP,
    &devip::IP,
    &devmouse::MOUSE,
];

/// The device with dc `dc`, as Plan 9's devno scans its table.
fn devno(dc: char) -> Option<&'static dyn Dev> {
    DEVS.iter().find(|d| d.dc() == dc).copied()
}

/// The name space root, unopened, as Plan 9's namec walks an absolute
/// name from the root its name space is built on: #/'s root directory,
/// which holds bin, dev, env, fd and proc for the binds Plan 9's namespace
/// file makes (see devroot).  A caller with no current directory of its
/// own — the kernel opening the console, a test — resolves from here,
/// and a new process starts here.
pub(crate) fn root() -> Arc<Chan> {
    // An attach of #/ has nothing to fail it: its root is in its table.
    devroot::ROOT.attach("").expect("devroot attach")
}

/// Whether a channel on device `dc` can honour ONONBLOCK: the
/// kernel's own seekable regular trees — the boot tree '/' and
/// the environment 'e' — whose reads and writes never block,
/// and the pipe '|', whose queues answer EWOULDBLOCK instead
/// of waiting (#184, qio's nonblocking read/write). Every
/// other device may block (console, proc, net, dup) or is a
/// mounted tree 'M' whose server cannot prove readiness
/// whatever its stat record claims, so an ONONBLOCK open or
/// create there is refused before the device is opened,
/// created in or truncated, and a walk that would cross into
/// a mounted tree is refused before the crossing RPC: the
/// guarantee is the kernel's, not a stat record's.
pub(crate) fn nonblocking_dc(dc: char) -> bool {
    matches!(dc, '/' | 'e' | '|')
}

/// Whether a channel on device `dc` can honour OAPPEND: only
/// where selecting the file's live end and writing there is
/// one atomic operation — the environment tree 'e', whose
/// write holds the group lock across both, and the console
/// 'c' and pipe '|', whose writes ignore the offset already,
/// so appending is what they do. Every other device either
/// writes at the offset it is given (proc, srv, dup, net, the
/// read-only boot tree) or is a mounted tree 'M', whose server
/// cannot be made to select-and-write atomically: 9P has no
/// append request, and a user-space seek to the end followed
/// by a write at that offset is exactly the cross-process
/// race OAPPEND exists to remove — two appenders can both
/// select the same end and one overwrites the other while
/// both report success. So an OAPPEND open or create there
/// is refused before the device is opened, created in or
/// truncated, and a walk that would cross into a mounted
/// tree is refused before the crossing RPC, as ONONBLOCK's
/// is: the guarantee is the kernel's, not a stat record's.
pub(crate) fn append_dc(dc: char) -> bool {
    matches!(dc, 'e' | 'c' | '|')
}

/// The device, attach spec and path a # name names, from what follows its
/// #, as the # branch of Plan 9's namec: a device's letter, then the spec,
/// up to the next /, then the path from the device's root after it.  An
/// unknown letter, or none, is EBADSHARP.
fn devpath(name: &str) -> crate::Result<(&'static dyn Dev, &str, &str)> {
    let Some(dc) = name.chars().next() else {
        return Err(EBADSHARP);
    };
    let rest = &name[dc.len_utf8()..];
    let (spec, path) = rest.split_once('/').unwrap_or((rest, ""));
    devno(dc).ok_or(EBADSHARP).map(|d| (d, spec, path))
}

/// The elements of a path, and whether it must name a directory, as Plan 9's
/// parsename: the names between its slashes, skipping empty ones and ., as
/// its skipslash does, so a doubled slash is a single one.  A path that ends
/// after its last element, in / or /., must name a directory.
fn parse(path: &str) -> (Vec<&str>, bool) {
    let elems = path.split('/').filter(|e| !matches!(*e, "" | ".")).collect();
    let mustbedir = matches!(path.rsplit('/').next(), Some("" | "."));
    (elems, mustbedir)
}

/// A name's start, as resolve finds it: the channel to walk from, the
/// elements to walk, whether they must name a directory, and the length, in
/// bytes, of the part of the name walked to reach it.
struct Start<'a> {
    c: Arc<Chan>,
    elems: Vec<&'a str>,
    mustbedir: bool,
    walked: usize,
}

/// Where a name starts, as Plan 9's namec finds it: a # name at its
/// device's root, an absolute name at the name space root, and any
/// other name at `dot`, the current directory, as namec walks a
/// relative name from up->dot.  A name with no elements — /, ., ./ —
/// is the directory it starts at, and its whole length is walked, so
/// an error opening it shows it.
fn resolve<'a>(name: &'a str, dot: &Arc<Chan>) -> Result<Start<'a>, Error> {
    if let Some(rest) = name.strip_prefix('#') {
        let (c, elems, mustbedir) = sharp(rest)?;
        return Ok(Start { c, elems, mustbedir, walked: 0 });
    }
    let (elems, mustbedir) = parse(name);
    let c = if name.starts_with('/') { root() } else { dot.clone() };
    let walked = if elems.is_empty() { name.len() } else { 0 };
    Ok(Start { c, elems, mustbedir, walked })
}

/// The root of the device a # name names, from what follows its #, the
/// elements of its path, and whether they must name a directory.
fn sharp(rest: &str) -> crate::Result<(Arc<Chan>, Vec<&str>, bool)> {
    let (dev, spec, path) = devpath(rest)?;
    let (elems, mustbedir) = parse(path);
    Ok((dev.attach(spec)?, elems, mustbedir))
}

/// The end of `elem`, a slice of `name`, as an offset in `name`, as Plan 9's
/// parsename records each element's.
fn end(name: &str, elem: &str) -> usize {
    let start = elem.as_ptr() as usize - name.as_ptr() as usize;
    debug_assert!(start + elem.len() <= name.len(), "end: {elem:?} isn't a slice of {name:?}");
    start + elem.len()
}

/// The channel `name` opens in `omode`, in the name space `pgrp`,
/// from the current directory `dot` if `name` is relative, as Plan
/// 9's namec: the mode is checked first, as Plan 9's sysopen
/// does with openmode, then an empty name refused, as namec's first
/// check, then the name resolved, the device attached, the path walked
/// an element at a time, and the channel opened in the mode without
/// OCEXEC, which is recorded on the channel.  A directory can't be
/// opened OEXEC.  A # name never crosses a mount point, as Plan 9's
/// namec sets nomount for one.  Any other name crosses one: a
/// directory that is a mount point shows the bindings on it, in
/// order, as Plan 9's walk tries the union, and `..` from a mounted
/// tree's root steps back to the directory it is mounted on, as
/// Plan 9's undomount does.  An error from the walk or after it shows
/// the name as namec's does: up to the element that failed, or for an
/// element that isn't a directory, up to that element; past the walk,
/// the whole name; and none for a # name with no elements.
pub(crate) fn open_name(
    name: &str,
    omode: u32,
    pgrp: &Pgrp,
    dot: &Arc<Chan>,
) -> Result<Arc<Chan>, Error> {
    open_name_cross(name, omode, pgrp, dot, !name.starts_with('#'))
}

/// The channel `name` opens in `omode`, without crossing a mount
/// point, as Plan 9's namec with Amount: for the target of a bind,
/// mount or unmount, which is the mount point itself, not what is
/// mounted on it.
pub(crate) fn open_name_nomount(
    name: &str,
    omode: u32,
    pgrp: &Pgrp,
    dot: &Arc<Chan>,
) -> Result<Arc<Chan>, Error> {
    open_name_cross(name, omode, pgrp, dot, false)
}

fn open_name_cross(
    name: &str,
    omode: u32,
    pgrp: &Pgrp,
    dot: &Arc<Chan>,
    cross: bool,
) -> Result<Arc<Chan>, Error> {
    chan::openmode(omode)?;
    if omode & OPATH != 0 && omode & (OTRUNC | OAPPEND | ORCLOSE) != 0 {
        // A path-only descriptor truncates, appends and
        // removes nothing; a combination asking it to is
        // refused before the name is even resolved, as the
        // mode itself is checked first. ORCLOSE is the
        // quiet one: devenv removes an env file when its
        // rclose channel closes, so OPATH|ORCLOSE would let
        // merely opening and closing a path-only descriptor
        // delete the file it only names.
        return Err(EBADARG.into());
    }
    if name.is_empty() {
        return Err(EEMPTYNAME.into());
    }
    let nonblock = omode & ONONBLOCK != 0;
    let append = omode & OAPPEND != 0;
    let path_only = omode & OPATH != 0;
    let Start { c, elems, mustbedir, walked } = resolve(name, dot)?;
    // Neither guarantee can be proved across a mount, so the
    // walk refuses the crossing itself, before its RPC.
    let (mut c, walked) = walk_elems(name, c, &elems, walked, pgrp, cross, nonblock || append)?;
    // The final channel, as Plan 9's namec domounts it for Aopen:
    // opening a mount point opens what is mounted on it. An
    // ONONBLOCK or OAPPEND open refuses a mounted target here,
    // before the device open that could rendezvous or truncate.
    if cross && let Some(mount) = pgrp.mounts_at(&c).into_iter().next() {
        if (nonblock || append) && mount.target.dev().dc() == 'M' {
            return Err(nameerror(name, name.len(), ENOTSUP));
        }
        c = mount.target;
    }
    if nonblock && !nonblocking_dc(c.dev().dc()) {
        return Err(nameerror(name, name.len(), ENOTSUP));
    }
    if append && !append_dc(c.dev().dc()) {
        return Err(nameerror(name, name.len(), ENOTSUP));
    }
    let whole = if walked == 0 { 0 } else { name.len() };
    if mustbedir && c.qid().kind != QTDIR {
        return Err(nameerror(name, whole, ENOTDIR));
    }
    if omode & 3 == OEXEC && c.qid().kind == QTDIR {
        return Err(nameerror(name, whole, EEXECDIR));
    }
    let dev = c.dev();
    let c = dev
        .open(&c, omode & !(OCEXEC | ONONBLOCK | OAPPEND | OPATH))
        .map_err(|err| nameerror(name, whole, err))?;
    if path_only && Arc::strong_count(&c) > 1 {
        // The device returned a channel other descriptors
        // already hold — #d/<fd> gives the descriptor's own
        // channel, #s a posted service's — and marking it
        // path-only would take I/O away from those
        // descriptors, irreversibly. A path-only open must
        // own its channel; refuse this one whole (dropping
        // it closes only the reference just taken), as
        // ONONBLOCK and OAPPEND refuse the trees they cannot
        // honour. A fresh channel is solely held here, before
        // it is installed on a descriptor, so the count is
        // the proof and no device list has to be kept.
        return Err(nameerror(name, whole, ENOTSUP));
    }
    if omode & OCEXEC != 0 {
        c.set_cexec(true);
    }
    if omode & ORCLOSE != 0 {
        c.set_rclose();
    }
    if append {
        c.set_append(true);
    }
    if nonblock {
        c.set_nonblock(true);
    }
    if path_only {
        c.set_path_only();
    }
    Ok(c)
}

/// Walk `elems` from `c`, one element at a time, as open_name_cross
/// does: `..` steps back out of a crossed mount, and any other element
/// walks in, crossing into a mount that has it.  A failure shows the
/// name up to the element that failed, or up to the file walked past,
/// and the walk returns the channel walked to and the bytes walked.
/// The mount points crossed into are kept, as Plan 9's namec keeps a
/// Path: each entry is the directory mounted on, and the tree mounted
/// there, so `..` can step back out of a mounted tree.  Only a
/// crossing into a different tree is kept: mounting a directory on
/// itself is no step at all.
fn walk_elems(
    name: &str,
    mut c: Arc<Chan>,
    elems: &[&str],
    walked: usize,
    pgrp: &Pgrp,
    cross: bool,
    no_mount: bool,
) -> Result<(Arc<Chan>, usize), Error> {
    let mut crossed: Vec<(Arc<Chan>, Arc<Chan>)> = Vec::new();
    let mut walked = walked;
    for elem in elems {
        // A walk that must not cross into a mounted tree
        // (ONONBLOCK or OAPPEND) starting inside one — a
        // relative name from a mounted dot — refuses before
        // any RPC to its server.
        if no_mount && c.dev().dc() == 'M' {
            return Err(nameerror(name, end(name, elem), ENOTSUP));
        }
        if c.qid().kind != QTDIR {
            return Err(nameerror(name, walked, ENOTDIR));
        }
        walked = end(name, elem);
        if *elem == ".." {
            // `..` is never domounted, as Plan 9's walk skips it: from
            // a mounted tree's root it steps back to the directory it
            // is mounted on, and from anywhere else it walks in the
            // device.
            if let Some((from, to)) = crossed.last()
                && same_dir(&c, to)
            {
                c = from.clone();
                crossed.pop();
                continue;
            }
            c = c.dev().walk(&c, &[elem]).map_err(|err| nameerror(name, walked, err))?;
            continue;
        }
        c = walk_in(&c, elem, pgrp, cross, no_mount, &mut crossed)
            .map_err(|err| nameerror(name, walked, err))?;
    }
    Ok((c, walked))
}

/// The channel `name` names, walked but not opened, from the current
/// directory `dot` if `name` is relative, as Plan 9's namec with
/// Aaccess — and with Achdir, whose channel syschdir makes the new
/// dot: the name resolved and walked, crossing into a mount
/// that has an element, and the final channel domounted when `domount`
/// is set, as an open domounts it, and not when it isn't, as a remove
/// removes a mount point itself rather than what is mounted on it.  A
/// name that isn't there, or past a file, fails as an open's walk does.
pub(crate) fn walk_name(
    name: &str,
    pgrp: &Pgrp,
    dot: &Arc<Chan>,
    domount: bool,
) -> Result<Arc<Chan>, Error> {
    if name.is_empty() {
        return Err(EEMPTYNAME.into());
    }
    let Start { c, elems, mustbedir, walked } = resolve(name, dot)?;
    let (mut c, walked) = walk_elems(name, c, &elems, walked, pgrp, true, false)?;
    if domount && let Some(mount) = pgrp.mounts_at(&c).into_iter().next() {
        c = mount.target;
    }
    let whole = if walked == 0 { 0 } else { name.len() };
    if mustbedir && c.qid().kind != QTDIR {
        return Err(nameerror(name, whole, ENOTDIR));
    }
    Ok(c)
}

/// Create the file `name` names in `mode` with `perm`, and open it,
/// from the current directory `dot` if `name` is relative, as Plan
/// 9's syscreate through namec with Acreate: the parent walked as
/// an open walks it, domounted as an open domounts it, and the last
/// element created in it, or the error the walk or the create gives.  A
/// failure past the walk shows the whole name, as an open's does.  A
/// trailing slash must name a directory, so its perm must carry DMDIR,
/// and `..` is no file to create.
pub(crate) fn create_name(
    name: &str,
    mode: u32,
    perm: u32,
    pgrp: &Pgrp,
    dot: &Arc<Chan>,
) -> Result<Arc<Chan>, Error> {
    if mode & OPATH != 0 {
        // Creating is opening for I/O on a file just made; a
        // path-only create would create (and truncate) what
        // it then refuses to touch. Refuse before resolving.
        return Err(EBADARG.into());
    }
    if name.is_empty() {
        return Err(EEMPTYNAME.into());
    }
    let Start { c, elems, mustbedir, walked } = resolve(name, dot)?;
    let Some(&last) = elems.last() else {
        return Err(ENOTDIR.into());
    };
    if last == ".." {
        return Err(EBADARG.into());
    }
    let nonblock = mode & ONONBLOCK != 0;
    let append = mode & OAPPEND != 0;
    let (mut c, _) =
        walk_elems(name, c, &elems[..elems.len() - 1], walked, pgrp, true, nonblock || append)?;
    if let Some(mount) = pgrp.mounts_at(&c).into_iter().next() {
        if (nonblock || append) && mount.target.dev().dc() == 'M' {
            return Err(nameerror(name, name.len(), ENOTSUP));
        }
        c = mount.target;
    }
    // An ONONBLOCK create refuses a parent tree that may block
    // before creating anything in it, and an OAPPEND create a
    // parent tree whose writes cannot append atomically —
    // of the append trees only the environment creates files,
    // so its parent must be #e itself.
    if nonblock && !nonblocking_dc(c.dev().dc()) {
        return Err(nameerror(name, name.len(), ENOTSUP));
    }
    if append && c.dev().dc() != 'e' {
        return Err(nameerror(name, name.len(), ENOTSUP));
    }
    if mustbedir && perm & DMDIR == 0 {
        return Err(nameerror(name, name.len(), ENOTDIR));
    }
    let dev = c.dev();
    let c = dev
        .create(&c, last, mode & !(ONONBLOCK | OAPPEND), perm)
        .map_err(|err| nameerror(name, name.len(), err))?;
    if mode & OCEXEC != 0 {
        c.set_cexec(true);
    }
    if mode & ORCLOSE != 0 {
        c.set_rclose();
    }
    if append {
        c.set_append(true);
    }
    if nonblock {
        c.set_nonblock(true);
    }
    Ok(c)
}

/// Remove the file `name` names, from the current directory `dot` if
/// `name` is relative, as Plan 9's sysremove through namec with
/// Aremove: the name resolved to its file without domounting it,
/// and the file removed, or the error the walk or the remove gives.  A
/// failure past the walk shows the whole name, as an open's does, and a
/// mount point is removed itself, not what is mounted on it.
pub(crate) fn remove_name(name: &str, pgrp: &Pgrp, dot: &Arc<Chan>) -> Result<(), Error> {
    let c = walk_name(name, pgrp, dot, false)?;
    c.dev().remove(&c).map_err(|err| nameerror(name, name.len(), err))
}

/// Change the properties of the file `name` names to `stat`'s, from
/// the current directory `dot` if `name` is relative, as Plan 9's
/// syswstat through namec with Aaccess, and its wstat: the name
/// resolved without domounting it, so a mount point is seen as
/// one, and renaming it refused, as Plan 9 refuses, since which of
/// the mount point and what is mounted on it would be renamed is
/// ambiguous.  Any other change domounts, as an open does, so it
/// lands on the mounted tree's root.  A failure past the walk shows
/// the whole name, as a remove's does.
pub(crate) fn wstat_name(
    name: &str,
    stat: &Stat,
    pgrp: &Pgrp,
    dot: &Arc<Chan>,
) -> Result<(), Error> {
    let mut c = walk_name(name, pgrp, dot, false)?;
    if let Some(mount) = pgrp.mounts_at(&c).into_iter().next() {
        if !stat.name.is_empty() {
            return Err(nameerror(name, name.len(), EISMTPT));
        }
        c = mount.target;
    }
    c.dev().wstat(&c, stat).map_err(|err| nameerror(name, name.len(), err))
}

/// Change the properties of the file `c` is on to `stat`'s, as Plan
/// 9's sysfwstat and its wstat: renaming a mount point is refused,
/// as wstat_name refuses it.
pub(crate) fn wstat_chan(c: &Arc<Chan>, stat: &Stat, pgrp: &Pgrp) -> Result<(), Error> {
    if !stat.name.is_empty() && !pgrp.mounts_at(c).is_empty() {
        return Err(EISMTPT.into());
    }
    c.dev().wstat(c, stat).map_err(Error::from)
}

/// Walk `elem` in `c`, as Plan 9's walk: if `c` is a mount point, try
/// each binding in order, as Plan 9's walk tries the union, and step
/// into the one that has the element.  The crossing is recorded in
/// `crossed`, as Plan 9's namec keeps a Path, so `..` can step back
/// out.  Without crossing, walk in `c` itself, as Plan 9's walk with
/// nomount.  If no binding has the element, the first binding's
/// error is the one reported.
fn walk_in(
    c: &Arc<Chan>,
    elem: &str,
    pgrp: &Pgrp,
    cross: bool,
    no_mount: bool,
    crossed: &mut Vec<(Arc<Chan>, Arc<Chan>)>,
) -> crate::Result<Arc<Chan>> {
    if !cross {
        return c.dev().walk(c, &[elem]);
    }
    let mounts = pgrp.mounts_at(c);
    if mounts.is_empty() {
        return c.dev().walk(c, &[elem]);
    }
    let mut err = None;
    for mount in &mounts {
        let to = &mount.target;
        // A no-mount walk (ONONBLOCK or OAPPEND) never crosses
        // into a mounted tree: the crossing walk is an RPC a
        // dishonest or busy server can rendezvous, whatever
        // directory metadata it claimed, and neither readiness
        // nor atomic append can be proved of what is behind
        // it. It stops at the first such binding, in union
        // order: an earlier kernel binding that has the
        // element has already succeeded above, and trying a
        // later kernel binding past a shadowing mount would
        // change namespace precedence — a truncating open
        // could truncate the hidden underlying file instead of
        // refusing the unresolved earlier binding.
        if no_mount && to.dev().dc() == 'M' {
            return Err(ENOTSUP);
        }
        match to.dev().walk(to, &[elem]) {
            Ok(next) => {
                if !same_dir(c, to) {
                    crossed.push((c.clone(), to.clone()));
                }
                return Ok(next);
            }
            Err(e) => {
                if err.is_none() {
                    err = Some(e);
                }
            }
        }
    }
    Err(err.expect("a mount point has a binding"))
}

/// The error `err` from resolving `name`, showing its first `len` bytes, as
/// Plan 9's namelenerror: all of them if they're short enough beside `err`;
/// else ... and as many of their last elements as are; else, for a last
/// element too long by itself, its last ERRMAX/4 bytes.  None is shown for
/// a `len` of 0.
fn nameerror(name: &str, len: usize, err: &'static str) -> Error {
    if len == 0 {
        return Error::Str(err);
    }
    let short = |n: usize| n < ERRMAX / 3 || n + err.len() < 2 * ERRMAX / 3;
    let name = &name[..len];
    if short(len) {
        return Error::Name(name.into(), err);
    }
    // Move back a slash at a time while what follows it is short enough,
    // and show what followed the last slash that was.
    let mut next = len;
    let mut start;
    loop {
        start = next;
        next = name[..start].rfind('/').unwrap_or(0);
        if !short(len - next) {
            break;
        }
    }
    if start == len {
        start = name.ceil_char_boundary(len - ERRMAX / 4);
    }
    Error::Name(format!("...{}", &name[start..]), err)
}

/// Copy the part of `s` from `off` that fits into `buf`, and return its
/// length, as Plan 9's readstr: nothing at or past its end.
pub(crate) fn readstr(off: u64, buf: &mut [u8], s: &[u8]) -> u64 {
    let rest = usize::try_from(off).ok().and_then(|o| s.get(o..)).unwrap_or_default();
    let n = rest.len().min(buf.len());
    buf[..n].copy_from_slice(&rest[..n]);
    n as u64
}

/// The group slot of a file mode, as the bits of it the permission check
/// uses: r9's processes are Plan 9's system user, so there is no owner or
/// other slot to pick.
fn group(mode: u32) -> u32 {
    (mode >> 3) & 7
}

/// The access an open mode asks for, as the bits of Plan 9's access[] in
/// devpermcheck: read, write, both, or execute.
fn access(omode: u32) -> u32 {
    match omode & 3 {
        OREAD => 4,
        1 => 2,
        2 => 6,
        _ => 1,
    }
}

/// Whether the group slot of `mode` grants `omode`, as Plan 9's
/// devpermcheck, which uses the owner, group, or other slot by the caller's
/// identity, but r9 has no user model, so the group slot for everyone.
pub(crate) fn perm_ok(mode: u32, omode: u32) -> bool {
    let want = access(omode);
    (want & group(mode)) == want
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;

    use crate::chan::{ORDWR, OTRUNC, OWRITE, QTDIR, QTFILE};
    use crate::error::{ENONEXIST, ENOTSUP};
    use crate::fake::{cons_output, fake_cons};

    /// The device and path what follows a # names, as devpath does.
    fn path_of(name: &str) -> Result<(char, &str, &str), &'static str> {
        devpath(name).map(|(d, s, p)| (d.dc(), s, p))
    }

    /// Open `name` in an empty name space, as the tests that cross
    /// no mount do.
    fn open(name: &str, omode: u32) -> Result<Arc<Chan>, Error> {
        open_name(name, omode, &Pgrp::new(), &root())
    }

    /// The text of the error a name's open fails with.
    fn err(name: &str, omode: u32) -> String {
        text(&open(name, omode).err().expect("the open to fail"))
    }

    /// An error's text, as the error string would hold it.
    fn text(err: &Error) -> String {
        let mut buf = [0u8; ERRMAX - 1];
        let n = err.text(&mut buf);
        String::from_utf8(buf[..n].to_vec()).expect("UTF-8")
    }

    #[test]
    fn devpaths() {
        assert_eq!(path_of("c"), Ok(('c', "", "")), "bare");
        assert_eq!(path_of("c/cons"), Ok(('c', "", "cons")));
        assert_eq!(path_of("c/cons/"), Ok(('c', "", "cons/")));
        assert_eq!(path_of("c//cons"), Ok(('c', "", "/cons")));
        assert_eq!(path_of("c/"), Ok(('c', "", "")));
        assert_eq!(path_of("/"), Ok(('/', "", "")), "the root device");
        assert_eq!(path_of("//boot"), Ok(('/', "", "boot")));
        // What follows the letter, up to a /, is the attach spec.
        assert_eq!(path_of("ccons"), Ok(('c', "cons", "")), "a spec");
        assert_eq!(path_of("cspec/time"), Ok(('c', "spec", "time")), "a spec and a path");
        assert_eq!(path_of("/boot"), Ok(('/', "boot", "")), "#/'s spec");
        assert_eq!(path_of("x"), Err(EBADSHARP), "an unknown device");
        assert_eq!(path_of(""), Err(EBADSHARP), "no letter");
    }

    #[test]
    fn parses() {
        assert_eq!(parse(""), (vec![], true), "an empty path is the root");
        assert_eq!(parse("cons"), (vec!["cons"], false));
        assert_eq!(parse("cons/"), (vec!["cons"], true), "a trailing slash");
        assert_eq!(parse("cons/."), (vec!["cons"], true), "a trailing .");
        assert_eq!(parse("/cons"), (vec!["cons"], false), "a doubled slash");
        assert_eq!(parse("./cons"), (vec!["cons"], false), "a .");
        assert_eq!(parse("a//./b"), (vec!["a", "b"], false));
        assert_eq!(parse("../cons"), (vec!["..", "cons"], false), "a .. is kept");
        assert_eq!(parse("//./"), (vec![], true));
    }

    #[test]
    fn permissions() {
        // The root is 0555: its group slot is read and execute only.
        assert!(perm_ok(0o555, OREAD), "a root read");
        assert!(!perm_ok(0o555, OWRITE), "a root write");
        assert!(!perm_ok(0o555, ORDWR), "a root read and write");
        // pid is 0444: only the read.
        assert!(perm_ok(0o444, OREAD), "a pid read");
        assert!(!perm_ok(0o444, OWRITE), "a pid write");
        assert!(!perm_ok(0o444, ORDWR), "a pid read and write");
        // cons is 0660: both.
        assert!(perm_ok(0o660, OREAD), "a cons read");
        assert!(perm_ok(0o660, OWRITE), "a cons write");
        assert!(perm_ok(0o660, ORDWR), "a cons read and write");
        // A mode without the group slot grants nothing.
        assert!(!perm_ok(0o500, OREAD), "owner bits only");
        assert!(!perm_ok(0o005, OREAD), "other bits only");
        assert!(!perm_ok(0o000, OREAD), "no bits");
    }

    #[test]
    fn opens() {
        // A bare #c opens the root channel.
        let c = open("#c", OREAD).expect("a bare #c");
        assert_eq!(c.qid().path, 0);
        assert_eq!(c.qid().kind, QTDIR);
        assert_eq!(c.mode(), OREAD);
        assert_eq!(c.length(), 0, "the root's length");
        assert_eq!(c.offset(), 0, "an opened channel's offset");

        // #c/cons, in the access its 0220 grants, and the flags strip.
        let c = open("#c/cons", OWRITE | OTRUNC).expect("#c/cons");
        assert_eq!(c.qid().path, 1);
        assert_eq!(c.qid().kind, QTFILE);
        assert_eq!(c.mode(), OWRITE, "the flags strip");
        assert_eq!(c.length(), 0, "cons's length");

        // The permissions that fail, as the modes say: a write of a
        // directory fails the group check, as Plan 9's devopen orders it,
        // before its directory arm.
        // An error past the walk shows the whole name, and #c alone has no
        // elements to show.
        assert_eq!(err("#c/pid", OWRITE), "'#c/pid' permission denied", "a pid write");
        assert_eq!(err("#c/pid", ORDWR), "'#c/pid' permission denied", "a pid read and write");
        assert_eq!(err("#c", OWRITE), "permission denied", "a directory write");
        assert_eq!(err("#c", ORDWR), "permission denied", "a directory read and write");

        // OEXEC asks the device for execute permission, which cons's 0660
        // doesn't grant, and a directory can't be opened OEXEC, as namec
        // checks after the walk.  A directory's open in any mode but OREAD
        // is Eperm, flags included, as devopen checks the mode as given.
        assert_eq!(err("#c/cons", OEXEC), "'#c/cons' permission denied", "OEXEC");
        assert_eq!(err("/dev", OEXEC), "'/dev' cannot exec directory", "a directory");
        assert_eq!(err("#c", OREAD | OTRUNC), "permission denied", "a directory truncated");

        // OCEXEC is recorded on the channel, and doesn't reach the device.
        assert!(open("#c/cons", OWRITE | OCEXEC).expect("OCEXEC").cexec(), "OCEXEC");
        assert!(!open("#c/cons", OWRITE).expect("cons").cexec(), "no OCEXEC");

        // An empty name, after the mode, as sysopen's openmode comes
        // before namec's first check.
        assert_eq!(err("", OREAD), "empty file name", "an empty name");
        assert_eq!(err("", OWRITE | 0x800), "bad arg in system call", "the mode first");

        // A mode openmode can't reduce, before the name is resolved.
        assert_eq!(err("#c/cons", OWRITE | 0x800), "bad arg in system call", "above OEXEC");
    }

    #[test]
    fn nonblocking_opens() {
        // ONONBLOCK is honoured on the kernel's seekable
        // regular trees and on pipes (whose queues answer
        // EWOULDBLOCK, #184), and refused before the device
        // open everywhere else: the console may block, and a
        // mounted tree's server cannot prove readiness.
        let c = open("/", OREAD | ONONBLOCK).expect("/");
        assert_eq!(c.dev().dc(), '/');
        assert!(c.nonblock(), "ONONBLOCK recorded on the channel");
        assert!(!open("/", OREAD).expect("/").nonblock(), "no ONONBLOCK");
        assert_eq!(open("/env", OREAD | ONONBLOCK).expect("/env").dev().dc(), 'e');
        let pipe = open("#|/data", ORDWR | ONONBLOCK).expect("#|/data");
        assert_eq!(pipe.dev().dc(), '|');
        assert!(pipe.nonblock(), "pipe ONONBLOCK recorded on the channel");
        assert_eq!(
            err("#c/cons", OREAD | ONONBLOCK),
            "'#c/cons' not supported",
            "console ONONBLOCK refused"
        );
        assert_eq!(
            err("/dev/cons", OREAD | ONONBLOCK),
            "'/dev/cons' not supported",
            "cons through /dev refused"
        );
        // A create in a tree that may block refuses before
        // creating anything there.
        let create_err =
            create_name("/dev/r9-nonblock", OWRITE | ONONBLOCK, 0o666, &Pgrp::new(), &root())
                .err()
                .expect("create to fail");
        assert_eq!(text(&create_err), "'/dev/r9-nonblock' not supported", "create refused");
    }

    #[test]
    fn append_opens() {
        // OAPPEND is honoured only where selecting the live
        // end and writing there is one atomic operation: the
        // environment tree, and the offset-ignoring console
        // and pipe. The boot tree writes at the offset given
        // (and refuses the write), so it refuses the open
        // before anything is truncated or created.
        let c = open("#c/cons", OWRITE | OAPPEND).expect("cons append");
        assert!(c.append(), "OAPPEND recorded on the channel");
        assert!(!open("#c/cons", OWRITE).expect("cons").append(), "no OAPPEND");
        assert_eq!(err("/", OREAD | OAPPEND), "'/' not supported", "boot tree append refused");
        // A create outside #e refuses before creating
        // anything there.
        let create_err =
            create_name("/dev/r9-append", OWRITE | OAPPEND, 0o666, &Pgrp::new(), &root())
                .err()
                .expect("create to fail");
        assert_eq!(text(&create_err), "'/dev/r9-append' not supported", "create refused");
        assert_eq!(
            err("/dev/r9-append", OREAD),
            "'/dev/r9-append' file does not exist",
            "append refusal created nothing"
        );
        // Two append channels on one environment variable,
        // each writing at a stale offset of 0: the second
        // write lands after the first, not over it, because
        // devenv selects the end under the group lock. This
        // is the cross-process race a user-space seek to the
        // end cannot close.
        let name = "#ec/r9-append-opens-test";
        let _ = remove_name(name, &Pgrp::new(), &root());
        let first = create_name(name, ORDWR | OAPPEND, 0o666, &Pgrp::new(), &root())
            .expect("create append");
        assert!(first.append(), "create records OAPPEND");
        assert_eq!(first.dev().write(&first, b"abc", 0).expect("first write"), 3);
        let second = open(name, ORDWR | OAPPEND).expect("second append open");
        assert_eq!(second.dev().write(&second, b"de", 0).expect("second write"), 2);
        let mut buf = [0u8; 16];
        let n = first.dev().read(&first, &mut buf, 0).expect("read back");
        assert_eq!(&buf[..n as usize], b"abcde", "both appends survive whole");
        assert_eq!(second.offset(), 5, "append leaves the offset at the new end");
        remove_name(name, &Pgrp::new(), &root()).expect("cleanup");
    }

    #[test]
    fn path_only_opens() {
        // OPATH is recorded on the channel, with the access
        // it was opened with, and a plain open of the same
        // name is a different channel with no flag: the flag
        // belongs to the description, not the name or a
        // descriptor number (#254).
        let c = open("/env", OREAD | OPATH).expect("/env path-only");
        assert!(c.path_only(), "OPATH recorded on the channel");
        assert_eq!(c.mode(), OREAD);
        assert!(!open("/env", OREAD).expect("/env").path_only(), "no OPATH");
        let c = open("#c/cons", OWRITE | OPATH).expect("cons path-only");
        assert!(c.path_only() && c.mode() == OWRITE, "write access behind OPATH");
        // Destructive combinations refuse before anything is
        // touched, as a create with OPATH does.
        assert_eq!(err("/env", ORDWR | OPATH | OTRUNC), "bad arg in system call", "OPATH|OTRUNC");
        assert_eq!(
            err("/env", OWRITE | OPATH | OAPPEND),
            "bad arg in system call",
            "OPATH|OAPPEND"
        );
        let create_err =
            create_name("/env/r9-path-only-create", ORDWR | OPATH, 0o666, &Pgrp::new(), &root())
                .err()
                .expect("create to fail");
        assert_eq!(text(&create_err), "bad arg in system call", "create OPATH refused");
        assert_eq!(
            err("/env/r9-path-only-create", OREAD),
            "'/env/r9-path-only-create' file does not exist",
            "path-only create created nothing"
        );
        // OPATH|ORCLOSE refuses too, before resolution, and
        // the existing env file it names survives whole:
        // devenv removes a variable when its rclose channel
        // closes, so honouring the combination would let a
        // path-only open/close delete what it only names.
        let name = "#ec/r9-path-only-rclose";
        let _ = remove_name(name, &Pgrp::new(), &root());
        let made = create_name(name, ORDWR, 0o666, &Pgrp::new(), &root()).expect("create env");
        assert_eq!(made.dev().write(&made, b"keep", 0).expect("write env"), 4);
        drop(made);
        assert_eq!(err(name, ORDWR | OPATH | ORCLOSE), "bad arg in system call", "OPATH|ORCLOSE");
        let kept = open(name, OREAD).expect("env file preserved");
        let mut buf = [0u8; 16];
        let n = kept.dev().read(&kept, &mut buf, 0).expect("read back");
        assert_eq!(&buf[..n as usize], b"keep", "refused OPATH|ORCLOSE preserved the file");
        remove_name(name, &Pgrp::new(), &root()).expect("cleanup");
    }

    #[test]
    fn nonblocking_union_order() {
        use crate::chan::Qid;
        use crate::devroot::{BootFile, init as root_init};
        use sys::{MAFTER, MBEFORE, OTRUNC};
        static FILES: &[BootFile] = &[BootFile { name: "echo", data: b"echo's image" }];
        root_init(&FILES);
        // A mounted tree (a bare 'M' channel: any walk into it
        // would be an RPC) bound before /bin shadows echo.
        // ONONBLOCK must refuse at that binding, in union
        // order, not skip past it and truncate the hidden
        // underlying file.
        let pgrp = Pgrp::new();
        let from = open_name("/bin", OREAD, &pgrp, &root()).expect("/bin");
        let mounted = Chan::new(&crate::devmnt::MNT, Qid { path: 0, kind: QTDIR });
        pgrp.bind(&from, mounted, MBEFORE, None).expect("bind mount before /bin");
        let err = open_name("/bin/echo", OREAD | ONONBLOCK, &pgrp, &root())
            .err()
            .expect("shadowed nonblock open to fail");
        assert_eq!(text(&err), "'/bin/echo' not supported", "MBEFORE mount refuses");
        let err = open_name("/bin/echo", OWRITE | OTRUNC | ONONBLOCK, &pgrp, &root())
            .err()
            .expect("shadowed truncating open to fail");
        assert_eq!(text(&err), "'/bin/echo' not supported", "MBEFORE trunc refuses");
        // The hidden sentinel is unmutated: a plain # name,
        // which never crosses the mount, still reads it whole.
        let c = open("#//boot/echo", OREAD).expect("echo directly");
        let mut buf = [0u8; 32];
        let n = c.dev().read(&c, &mut buf, 0).expect("read echo");
        assert_eq!(&buf[..n as usize], b"echo's image", "hidden file unmutated");
        // Bound after /bin instead, the earlier kernel binding
        // has echo and ONONBLOCK succeeds there; a name only
        // the mount could have refuses ENOTSUP, not ENOENT.
        let pgrp = Pgrp::new();
        let from = open_name("/bin", OREAD, &pgrp, &root()).expect("/bin");
        let mounted = Chan::new(&crate::devmnt::MNT, Qid { path: 0, kind: QTDIR });
        pgrp.bind(&from, mounted, MAFTER, None).expect("bind mount after /bin");
        let c = open_name("/bin/echo", OREAD | ONONBLOCK, &pgrp, &root())
            .expect("earlier kernel binding");
        assert_eq!(c.dev().dc(), '/', "echo from the kernel binding");
        let err = open_name("/bin/nope", OREAD | ONONBLOCK, &pgrp, &root())
            .err()
            .expect("mount-only name to fail");
        assert_eq!(text(&err), "'/bin/nope' not supported", "MAFTER mount-only refuses");
    }

    #[test]
    fn walks() {
        // The walk's error ordering, as Plan 9's devwalk has it, showing
        // the name up to the element that failed, or up to the file walked
        // past, as namec does.
        assert_eq!(err("#c/nope", OREAD), "'#c/nope' file does not exist", "a missing name");
        assert_eq!(err("#c/cons/extra", OREAD), "'#c/cons' not a directory", "past the file");

        // A trailing slash or . must name a directory, as Plan 9's namec
        // checks after the walk, showing the whole name; a doubled slash or
        // a . is skipped.
        assert_eq!(err("#c/cons/", OWRITE), "'#c/cons/' not a directory", "a trailing slash");
        assert_eq!(err("#c/cons/.", OWRITE), "'#c/cons/.' not a directory", "a trailing .");
        open("#c//cons", OWRITE).expect("a doubled slash");
        open("#c/./cons", OWRITE).expect("a .");
        open("#c/", OREAD).expect("the root, with a trailing slash");

        // A bad # prefix, before there's a name to show.
        assert_eq!(err("#x/cons", OWRITE), "unknown device in # filename", "an unknown device");
    }

    /// The device and elements a name resolves to from the root, as
    /// resolve does, or its error's text.
    fn resolved(name: &str) -> Result<(char, Vec<&str>), String> {
        resolve(name, &root()).map(|s| (s.c.dev().dc(), s.elems)).map_err(|e| text(&e))
    }

    #[test]
    fn resolves() {
        assert_eq!(resolved("#c/cons"), Ok(('c', vec!["cons"])), "a # name");
        let badsharp = || Err(EBADSHARP.into());
        assert_eq!(resolved("#x/cons"), badsharp(), "an unknown device");
        assert_eq!(resolved("#"), badsharp(), "no letter");
        // An absolute name walks from the root, whose entries are
        // walked like any other element; a relative one from dot,
        // here the root too.
        assert_eq!(resolved("/dev"), Ok(('/', vec!["dev"])), "from the root");
        assert_eq!(resolved("/dev/"), Ok(('/', vec!["dev"])));
        assert_eq!(resolved("/dev/cons"), Ok(('/', vec!["dev", "cons"])));
        assert_eq!(resolved("//dev//cons"), Ok(('/', vec!["dev", "cons"])), "doubled slashes");
        assert_eq!(resolved("/./dev/./cons"), Ok(('/', vec!["dev", "cons"])), "dots");
        assert_eq!(resolved("/bin/echo"), Ok(('/', vec!["bin", "echo"])));
        assert_eq!(resolved("dev/cons"), Ok(('/', vec!["dev", "cons"])), "relative, from dot");
        assert_eq!(resolved("#//boot/echo"), Ok(('/', vec!["boot", "echo"])), "the root device");
        assert_eq!(resolved("#//dev/cons"), Ok(('/', vec!["dev", "cons"])), "#/dev, as r9's root");
        // namec takes what follows #/ up to the next slash as an attach
        // spec, which #/ ignores, as Plan 9's rootattach: #/boot is #/.
        assert_eq!(resolved("#/boot"), Ok(('/', vec![])), "a spec");
        assert_eq!(resolved("#ccons/time"), Ok(('c', vec!["time"])), "#c's");
        // A name with no elements is the directory it starts at.
        assert_eq!(resolved("/"), Ok(('/', vec![])), "the root");
        assert_eq!(resolved("."), Ok(('/', vec![])), "dot");
        assert_eq!(resolved(".."), Ok(('/', vec![".."])), "dot's parent, walked");
        // A name that isn't there resolves all the same, and fails in
        // the walk, at the element that isn't there.  /env is a root
        // entry like /dev, walked through to #e in the walk.
        assert_eq!(resolved("/devcons"), Ok(('/', vec!["devcons"])), "not below /dev");
        assert_eq!(resolved("/env/x"), Ok(('/', vec!["env", "x"])), "the env entry");
    }

    #[test]
    fn root_entries_are_the_bound_directories() {
        // Walking a root entry gives the directory Plan 9's binds put
        // there, with its identity, so a mount on /dev keys on #c's
        // root and one on /bin on the boot directory, as before.
        for (name, target) in [("bin", "#//boot"), ("dev", "#c"), ("env", "#e"), ("proc", "#p")] {
            let path = alloc::format!("/{name}");
            let walked = walk_name(&path, &Pgrp::new(), &root(), false).expect("a root entry");
            let c = open(target, OREAD).expect("its directory");
            assert_eq!(walked.dev().dc(), c.dev().dc(), "{name}'s device");
            assert_eq!(walked.qid(), c.qid(), "{name}'s directory");
        }
        let boot = walk_name("/boot", &Pgrp::new(), &root(), false).expect("/boot");
        let bin = walk_name("/bin", &Pgrp::new(), &root(), false).expect("/bin");
        assert_eq!(boot.qid(), bin.qid(), "boot and bin are one directory");
    }

    #[test]
    fn relative_names_walk_from_dot() {
        use crate::devroot::{BootFile, init as root_init};
        fake_cons();
        static FILES: &[BootFile] = &[BootFile { name: "echo", data: b"echo's image" }];
        root_init(&FILES);
        let pgrp = Pgrp::new();
        let open_from =
            |name: &str, omode: u32, dot: &Arc<Chan>| open_name(name, omode, &pgrp, dot);
        let err_from = |name: &str, omode: u32, dot: &Arc<Chan>| {
            text(&open_from(name, omode, dot).err().expect("the open to fail"))
        };

        // From the root: the entries, and . and .. the root itself.
        let dot = root();
        assert_eq!(open_from("dev/cons", OWRITE, &dot).expect("dev/cons").qid().path, 1);
        assert_eq!(open_from("bin/echo", OREAD, &dot).expect("bin/echo").dev().dc(), '/');
        for name in [".", "..", "./", "../"] {
            let c = open_from(name, OREAD, &dot).expect(name);
            assert_eq!((c.dev().dc(), c.qid().path, c.qid().kind), ('/', 0, QTDIR), "{name}");
        }
        assert_eq!(
            err_from("cons", OWRITE, &dot),
            "'cons' file does not exist",
            "no cons in the root"
        );
        assert_eq!(
            err_from("/devcons", OREAD, &dot),
            "'/devcons' file does not exist",
            "not below /dev"
        );
        // /env is there, as #e's root; a variable in it is not, with
        // no current process whose group it would be in.
        let c = open_from("/env", OREAD, &dot).expect("/env");
        assert_eq!((c.dev().dc(), c.qid().path, c.qid().kind), ('e', 0, QTDIR), "/env");
        assert_eq!(
            err_from("/env/x", OREAD, &dot),
            "'/env/x' file does not exist",
            "no current process, no x"
        );

        // From /dev, as a chdir there leaves dot: its files by their
        // names, . itself, and an absolute name still from the root.
        let dev = walk_name("/dev", &pgrp, &dot, true).expect("/dev");
        assert_eq!(open_from("cons", OWRITE, &dev).expect("cons").qid().path, 1);
        assert_eq!(open_from("./time", OREAD, &dev).expect("./time").qid().path, 2);
        let c = open_from(".", OREAD, &dev).expect(".");
        assert_eq!((c.dev().dc(), c.qid().path), ('c', 0), "dot itself");
        assert_eq!(open_from("/bin/echo", OREAD, &dev).expect("/bin/echo").dev().dc(), '/');
        // .. from #c's root is #c's root, as a device's walk gives:
        // channels hold no name, so there is no path back to the name
        // space root, and ../bin is not there.  That was true of
        // /dev/../bin before dot existed, and chdir inherits it.
        assert_eq!(open_from("../time", OREAD, &dev).expect("../time").qid().path, 2);
        assert_eq!(
            err_from("../bin/echo", OREAD, &dev),
            "'../bin' file does not exist",
            ".. stays in #c"
        );

        // From /bin, .. is the root, as boot's walk gives, and back
        // down the other side works.
        let bin = walk_name("/bin", &pgrp, &dot, true).expect("/bin");
        assert_eq!(open_from("echo", OREAD, &bin).expect("echo").dev().dc(), '/');
        let c = open_from("..", OREAD, &bin).expect("..");
        assert_eq!((c.dev().dc(), c.qid().path), ('/', 0), "the root");
        assert_eq!(open_from("../dev/cons", OWRITE, &bin).expect("../dev/cons").qid().path, 1);

        // From /env, as a chdir there leaves dot: . itself, and ..
        // #e's root, as a device's walk gives, so ../bin is a
        // variable's name to look up, not the boot directory — the
        // same staying-in-the-tree .. has from /dev.  A variable by
        // its relative name needs a current process, and there is
        // none here, so it is not there.
        let env = walk_name("/env", &pgrp, &dot, true).expect("/env");
        assert_eq!((env.dev().dc(), env.qid().kind), ('e', QTDIR), "a directory to chdir to");
        let c = open_from(".", OREAD, &env).expect(".");
        assert_eq!((c.dev().dc(), c.qid().path), ('e', 0), "dot itself");
        let c = open_from("..", OREAD, &env).expect("..");
        assert_eq!((c.dev().dc(), c.qid().path), ('e', 0), ".. stays in #e");
        assert_eq!(err_from("x", OREAD, &env), "'x' file does not exist", "no current process");
        assert_eq!(
            err_from("../bin/echo", OREAD, &env),
            "'../bin' file does not exist",
            ".. stays in #e"
        );
        // A wstat of /env, and of . standing in it, is devenv's to
        // refuse: #e has no wstat, so it is not supported, as it was
        // before dot existed.
        let err = wstat_name("/env", &Stat::unchanged(), &pgrp, &dot)
            .err()
            .expect("a wstat of /env to fail");
        assert_eq!(text(&err), "'/env' not supported", "wstat, /env");
        let err = wstat_name(".", &Stat::unchanged(), &pgrp, &env)
            .err()
            .expect("a wstat of . in /env to fail");
        assert_eq!(text(&err), "'.' not supported", "wstat, from dot in /env");

        // What syschdir walks: a directory to stand in, a file it
        // refuses for not being one, and no name at all.
        let c = walk_name("dev", &pgrp, &dot, true).expect("dev");
        assert_eq!(c.qid().kind, QTDIR, "a directory to chdir to");
        let c = walk_name("cons", &pgrp, &dev, true).expect("cons");
        assert_eq!(c.qid().kind, QTFILE, "a file, which syschdir refuses");
        let err = walk_name("", &pgrp, &dot, true).err().expect("an empty name");
        assert_eq!(text(&err), "empty file name", "chdir of nothing");

        // A create and a remove resolve from dot too, and fail in the
        // device they land in, showing the relative name.
        let err = create_name("new", OWRITE, 0o644, &pgrp, &dev).err().expect("a create in #c");
        assert_eq!(text(&err), "'new' not supported", "create, from dot");
        let err = remove_name("cons", &pgrp, &dev).err().expect("a remove in #c");
        assert_eq!(text(&err), "'cons' not supported", "remove, from dot");
    }

    #[test]
    fn opens_through_dev() {
        fake_cons();
        let c = open("/dev/cons", OWRITE).expect("/dev/cons");
        assert_eq!(c.qid().path, 1, "the same file as #c/cons");
        assert_eq!(c.dev().write(&c, b"dev\n", 0).expect("a write"), 4);
        assert_eq!(cons_output(), b"dev\r\n", "through the console");

        let root = open("/dev", OREAD).expect("/dev");
        assert_eq!(root.qid().kind, QTDIR, "the console's root");

        assert_eq!(err("/dev/pid", OWRITE), "'/dev/pid' permission denied", "pid's permissions");
        assert_eq!(err("/dev", OWRITE), "'/dev' permission denied", "the root entry");
        assert_eq!(err("/dev/nope", OWRITE), "'/dev/nope' file does not exist", "a missing name");
        assert_eq!(
            err("/dev/nope/x", OWRITE),
            "'/dev/nope' file does not exist",
            "up to the element"
        );
        assert_eq!(err("/dev/cons/x", OWRITE), "'/dev/cons' not a directory", "past the file");
        assert_eq!(err("cons", OWRITE), "'cons' file does not exist", "no cons in the root");
    }

    #[test]
    fn dotdot_walks_up_a_devices_table() {
        // .. is a no-op at a device's root, as Plan 9's devgen gives it.
        assert_eq!(open("#c/..", OREAD).expect("#c/..").qid().path, 0, "the root");
        let c = open("#c/../cons", OWRITE).expect("#c/../cons");
        assert_eq!(c.qid().path, 1, "cons, from the root's ..");
        assert_eq!(open("/dev/../time", OREAD).expect("/dev/../time").qid().path, 2);
        // From #/'s boot, it's #/'s root, and from there, the root again.
        for name in ["#//boot/..", "#//boot/../..", "/bin/.."] {
            let c = open(name, OREAD).expect(name);
            assert_eq!((c.dev().dc(), c.qid().path, c.qid().kind), ('/', 0, QTDIR), "{name}");
        }
        assert!(open("#//boot/../boot", OREAD).is_ok(), "boot, back down");
    }

    #[test]
    fn binds_show_through() {
        use crate::devroot::{BootFile, init as root_init};
        use sys::MBEFORE;
        // /bin has echo, so the union shows both trees.
        static FILES: &[BootFile] = &[BootFile { name: "echo", data: b"echo's image" }];
        root_init(&FILES);
        let pgrp = Pgrp::new();
        // Bind #c over /bin: /bin/cons is the console, and /bin/echo
        // is still there, from the old node in the union.
        let from = open_name("/bin", OREAD, &pgrp, &root()).expect("/bin");
        let to = open_name("#c", OREAD, &pgrp, &root()).expect("#c");
        pgrp.bind(&from, to, MBEFORE, None).expect("bind");
        let c = open_name("/bin/cons", OREAD, &pgrp, &root()).expect("/bin/cons");
        assert_eq!((c.dev().dc(), c.qid().path), ('c', 1), "the console, through /bin");
        let c = open_name("/bin/echo", OREAD, &pgrp, &root()).expect("/bin/echo");
        assert_eq!(c.dev().dc(), '/', "the old node, through the union");
        // A # name never crosses a mount point.
        let c = open_name("#//boot/echo", OREAD, &pgrp, &root()).expect("#//boot/echo");
        assert_eq!(c.dev().dc(), '/', "the root device, directly");
        // Opening the mount point opens what is mounted on it.
        let c = open_name("/bin", OREAD, &pgrp, &root()).expect("/bin");
        assert_eq!((c.dev().dc(), c.qid().path), ('c', 0), "the mounted tree's root");
        // Unmounting shows the old tree again.
        pgrp.unmount(&from, None).expect("unmount");
        assert!(open_name("/bin/cons", OREAD, &pgrp, &root()).is_err(), "cons, gone again");
        assert!(open_name("/bin/echo", OREAD, &pgrp, &root()).is_ok(), "echo, back");
    }

    #[test]
    fn dotdot_steps_out_of_a_mount() {
        use sys::MBEFORE;
        let pgrp = Pgrp::new();
        // Bind #/ over /dev: /dev/boot is the root device's boot, and
        // .. from it is the root device's root.
        let from = open_name("/dev", OREAD, &pgrp, &root()).expect("/dev");
        let to = open_name("#/", OREAD, &pgrp, &root()).expect("#/");
        pgrp.bind(&from, to, MBEFORE, None).expect("bind");
        let c = open_name("/dev/boot/..", OREAD, &pgrp, &root()).expect("/dev/boot/..");
        assert_eq!((c.dev().dc(), c.qid().path), ('/', 0), "the mounted tree's root");
        // .. from there steps back out of the mount to /dev, and the
        // final open crosses /dev to what is mounted on it again.
        let c = open_name("/dev/boot/../..", OREAD, &pgrp, &root()).expect("/dev/boot/../..");
        assert_eq!((c.dev().dc(), c.qid().path), ('/', 0), "back out, and crossed again");
    }

    #[test]
    fn read_time_through_a_bind_mount() {
        // What the aarch64 smoke test does (CI run 47438885972): bind /dev
        // over /bin, then read /bin/time through the mount. The read must
        // return the time and then EOF, so cat exits; a hang here would be
        // a kernel hang in the mount walk or the time read. The guest hang
        // turned out to be the smoke harness's prompt count, not this, but
        // this pins the kernel side down.
        use crate::clock;
        use crate::devroot::{BootFile, init as root_init};
        use std::cell::Cell;
        use sys::MBEFORE;

        thread_local! {
            static NOW: Cell<u64> = const { Cell::new(0) };
        }
        static CLOCK: clock::Ops =
            clock::Ops { now: || NOW.get(), frequency: || 1000, set_timer: |_| {} };
        clock::init(&CLOCK);
        NOW.set(2500);

        static FILES: &[BootFile] = &[BootFile { name: "echo", data: b"echo's image" }];
        root_init(&FILES);

        let pgrp = Pgrp::new();
        let from = open_name("/bin", OREAD, &pgrp, &root()).expect("/bin");
        let to = open_name("/dev", OREAD, &pgrp, &root()).expect("/dev");
        pgrp.bind(&from, to, MBEFORE, None).expect("bind /dev over /bin");

        let c = open_name("/bin/time", OREAD, &pgrp, &root()).expect("/bin/time");
        assert_eq!((c.dev().dc(), c.qid().path), ('c', 2), "the console's time, through /bin");
        // Read it the way cat does: until a read returns 0.
        let mut buf = [0u8; 128];
        let mut got = Vec::new();
        loop {
            let n = c.dev().read(&c, &mut buf, got.len() as u64).expect("a read");
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buf[..n as usize]);
            assert!(got.len() <= 78, "the time text is 78 bytes");
        }
        let text = String::from_utf8(got).expect("UTF-8");
        let fields: Vec<&str> = text.split_whitespace().collect();
        assert_eq!(fields, ["2", "2500000000", "2500", "1000"], "the time, through the mount");
    }

    #[test]
    fn long_names_are_shortened() {
        // A name short enough beside its error is shown whole.
        let short = nameerror("/dev/nope", 9, ENONEXIST);
        assert_eq!(short, Error::Name("/dev/nope".into(), ENONEXIST));

        // A long one shows ... and as many of its last elements as fit:
        // twenty elements of ten bytes show their last six, sixty bytes,
        // the most beside the error's nineteen within 2*ERRMAX/3.
        let name: String = (0..20).map(|i| alloc::format!("/element{i:02}")).collect();
        let shown = nameerror(&name, name.len(), ENONEXIST);
        assert_eq!(shown, Error::Name(alloc::format!("...{}", &name[140..]), ENONEXIST));

        // A last element too long by itself shows its last ERRMAX/4 bytes.
        let name = alloc::format!("/dev/{}", "x".repeat(100));
        let chopped = alloc::format!("...{}", "x".repeat(ERRMAX / 4));
        assert_eq!(nameerror(&name, name.len(), ENONEXIST), Error::Name(chopped, ENONEXIST));
        assert_eq!(
            err(&name, OREAD),
            alloc::format!("'...{}' file does not exist", "x".repeat(ERRMAX / 4)),
            "through open"
        );

        // A shortened name falls back a character at a time to a boundary.
        let name = alloc::format!("/dev/{}", "é".repeat(50));
        let Error::Name(shown, _) = nameerror(&name, name.len(), ENONEXIST) else {
            panic!("a name error");
        };
        assert!(shown.len() <= ERRMAX / 4 + 3 && shown.ends_with('é'));
    }

    #[test]
    fn writes() {
        fake_cons();
        let c = open("#c/cons", OWRITE).expect("cons");
        assert_eq!(c.dev().write(&c, b"hi\n", 0).expect("a write"), 3);
        assert_eq!(cons_output(), b"hi\r\n", "through the console");

        // A directory's read isn't supported yet.
        let mut buf = [0u8; 4];
        let root = open("#c", OREAD).expect("the root");
        assert_eq!(root.dev().read(&root, &mut buf, 0), Err(ENOTSUP), "a directory read");
    }
}
