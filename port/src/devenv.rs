//! The environment device, #e, as Plan 9's devenv: a process's
//! environment group, a set of named values, each a file in the
//! device's root, bound on /env.  Cleaned up from a c2rust
//! translation of plan9foundation/plan9's sys/src/9/port/devenv.c
//! (see C2RUST.md): the entries are a Vec under r9's Lock, the
//! group is shared through an Arc as Plan 9 refcounts it, the
//! errors are r9's, and the owner is eve, as r9 has no user model.
//!
//! A channel's group is Plan 9's aux: the configuration group for
//! a #ec attach, and none for a plain #e, whose group is the
//! current process's, as envgrp gives it.  So a bound /env shows
//! each process its own group, and a channel that crosses to
//! another process (a served /env) shows that process's, as
//! Plan 9's does.  The configuration group is writable by
//! everyone, where Plan 9's envwriteable allows only eve: r9's
//! processes are the system user, as dev::perm_ok has it, so
//! there is no one else to refuse.  ksetenv and getconfenv have
//! no caller yet: nothing in the kernel sets a configuration
//! variable, and no boot code reads one back.

use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;

use sys::DMDIR;

use crate::chan::{Chan, OREAD, OTRUNC, QTDIR, QTFILE, Qid, openmode};
use crate::dev::{self, Dev};
use crate::error::{EBADARG, EEXIST, ENAMETOOLONG, ENONEXIST, ENOTDIR, EPERM, ETOOBIG};
use crate::fcall::Stat;
use crate::mcslock::{Lock, LockNode};

/// The longest an environment value is, as Plan 9's Maxenvsize.
const MAXENVSIZE: u64 = 16300;

/// The longest a variable's name is, with room for its NUL, as
/// Plan 9's envcreate bounds it by up->genbuf, which is 128
/// bytes (portdat.h).
const MAXNAME: usize = 128;

/// A variable, as Plan 9's Evalue: its name, its value, and its
/// qid path and version.
struct Evalue {
    name: String,
    value: Vec<u8>,
    path: u64,
    vers: u32,
}

/// An environment group, as Plan 9's Egrp: its variables, in the
/// order they were created, the next qid path, from 1, and a
/// version that moves whenever a variable is created, removed
/// or written, as the root's qid version reports it.  Processes
/// share one through an Arc, as Plan 9 refcounts it: rfork
/// without RFENVG or RFCENVG shares the parent's, RFENVG copies
/// it (envcpy), and RFCENVG starts an empty one.
pub struct Egrp {
    state: Lock<EnvState>,
}

struct EnvState {
    ent: Vec<Evalue>,
    path: u64,
    vers: u32,
}

impl Egrp {
    /// An empty group, as a new process's, or RFCENVG's.
    pub fn new() -> Egrp {
        Egrp { state: Lock::new("egrp", EnvState { ent: Vec::new(), path: 0, vers: 0 }) }
    }

    /// A copy of this group, as Plan 9's envcpy: the same
    /// variables and values, with fresh qid paths in order, and
    /// versions at zero, so writing the copy doesn't write the
    /// original.
    pub fn copy(&self) -> Egrp {
        let node = LockNode::new();
        let from = self.state.lock(&node);
        let mut ent = Vec::with_capacity(from.ent.len());
        for (i, e) in from.ent.iter().enumerate() {
            ent.push(Evalue {
                name: e.name.clone(),
                value: e.value.clone(),
                path: i as u64 + 1,
                vers: 0,
            });
        }
        let path = ent.len() as u64;
        Egrp { state: Lock::new("egrp", EnvState { ent, path, vers: 0 }) }
    }

    /// The value of `name`, or none if it isn't set.  For tests
    /// and the kernel's own reading of a group; a process reads
    /// its variables through the device.
    #[cfg(test)]
    pub(crate) fn get(&self, name: &str) -> Option<Vec<u8>> {
        let node = LockNode::new();
        self.state.lock(&node).ent.iter().find(|e| e.name == name).map(|e| e.value.clone())
    }
}

impl Default for Egrp {
    fn default() -> Self {
        Self::new()
    }
}

/// The configuration group, as Plan 9's confegrp: the group a
/// #ec attach names, holding the kernel configuration.  It is
/// made on first attach and kept for the kernel's life, as the
/// static it replaces.
static CONF: Lock<Option<Arc<Egrp>>> = Lock::new("confegrp", None);

fn confegrp() -> Arc<Egrp> {
    let node = LockNode::new();
    CONF.lock(&node).get_or_insert_with(|| Arc::new(Egrp::new())).clone()
}

/// The owner of the tree, as Plan 9's devenv gives it: eve, as
/// devsrv's and devproc's is.
const USER: &str = "eve";

/// The environment device, reached as #e.
pub struct EnvDev;

pub static ENV: EnvDev = EnvDev;

/// The group a channel names, as Plan 9's envgrp: the channel's
/// own, from a #ec attach, or the current process's.  None if
/// there is no current process, as a device read from the
/// scheduler has no environment to show.
fn envgrp(c: &Chan) -> Option<Arc<Egrp>> {
    if let Some(eg) = c.egrp() {
        return Some(eg.clone());
    }
    let pid = crate::proc::current_pid()?;
    crate::proctab::by_pid(pid).map(|info| info.egrp())
}

/// A stat record for a variable, as envgen gives it: its name,
/// its length, eve, 0666, and its qid.
fn stat_for(e: &Evalue) -> Stat {
    Stat {
        qid: Qid { path: e.path, kind: QTFILE },
        vers: e.vers,
        mode: 0o666,
        atime: 0,
        mtime: 0,
        length: e.value.len() as u64,
        name: e.name.clone(),
        uid: USER.into(),
        gid: USER.into(),
        muid: USER.into(),
    }
}

/// A stat record for the root, as envgen gives it for DEVDOTDOT:
/// its name "#e", eve, DMDIR|0775, and the group's version, as
/// envstat sets the root's qid version from the group's.
fn stat_root(vers: u32) -> Stat {
    Stat {
        qid: Qid { path: 0, kind: QTDIR },
        vers,
        mode: DMDIR | 0o775,
        atime: 0,
        mtime: 0,
        length: 0,
        name: "#e".into(),
        uid: USER.into(),
        gid: USER.into(),
        muid: USER.into(),
    }
}

/// Read the root directory as 9P stat records, as devsrv's
/// read_dir does: the variables, in creation order, the whole
/// list sliced by the offset.
fn read_dir(eg: &Egrp, buf: &mut [u8], offset: u64) -> u64 {
    let node = LockNode::new();
    let state = eg.state.lock(&node);
    let mut bytes = Vec::new();
    for e in &state.ent {
        bytes.extend_from_slice(&stat_for(e).encode('e'));
    }
    dev::readstr(offset, buf, &bytes)
}

impl Dev for EnvDev {
    fn dc(&self) -> char {
        'e'
    }

    /// Attach as envattach does: no spec is the current
    /// process's group, "c" is the configuration group, and
    /// any other spec is Ebadarg.
    fn attach(&self, spec: &str) -> crate::Result<Arc<Chan>> {
        let c = Chan::new(&ENV, Qid { path: 0, kind: QTDIR });
        match spec {
            "" => Ok(c),
            "c" => Ok(c.with_egrp(confegrp())),
            _ => Err(EBADARG),
        }
    }

    fn walk(&self, c: &Arc<Chan>, elems: &[&str]) -> crate::Result<Arc<Chan>> {
        let mut c = c.clone();
        for elem in elems {
            // .. is the root, from a variable and from the root
            // itself, as envgen gives for DEVDOTDOT.
            if *elem == ".." {
                c = Chan::new(&ENV, Qid { path: 0, kind: QTDIR }).inherit_egrp(&c);
                continue;
            }
            if c.qid().kind != QTDIR || c.qid().path != 0 {
                return Err(ENOTDIR);
            }
            let eg = envgrp(&c).ok_or(ENONEXIST)?;
            let node = LockNode::new();
            let path = eg
                .state
                .lock(&node)
                .ent
                .iter()
                .find(|e| e.name == *elem)
                .map(|e| e.path)
                .ok_or(ENONEXIST)?;
            c = Chan::new(&ENV, Qid { path, kind: QTFILE }).inherit_egrp(&c);
        }
        Ok(c)
    }

    /// Stat the file on `c`, as envstat does through envgen.
    fn stat(&self, c: &Arc<Chan>) -> crate::Result<(char, Stat)> {
        let eg = envgrp(c).ok_or(ENONEXIST)?;
        let node = LockNode::new();
        let state = eg.state.lock(&node);
        if c.qid().path == 0 {
            return Ok(('e', stat_root(state.vers)));
        }
        let stat =
            state.ent.iter().find(|e| e.path == c.qid().path).map(stat_for).ok_or(ENONEXIST)?;
        Ok(('e', stat))
    }

    /// Open as envopen does: the root OREAD only, a variable
    /// that must still exist, and OTRUNC clearing its value.
    /// Plan 9's envwriteable refuses a write of the
    /// configuration group by anyone but eve; r9 has no user
    /// model, so no write is refused here.
    fn open(&self, c: &Arc<Chan>, omode: u32) -> crate::Result<Arc<Chan>> {
        if c.qid().kind == QTDIR {
            if omode != OREAD {
                return Err(EPERM);
            }
            return Ok(Chan::opened(&ENV, *c.qid(), OREAD, 0).inherit_egrp(c));
        }
        let eg = envgrp(c).ok_or(ENONEXIST)?;
        let node = LockNode::new();
        let mut state = eg.state.lock(&node);
        let e = state.ent.iter_mut().find(|e| e.path == c.qid().path).ok_or(ENONEXIST)?;
        if omode & OTRUNC != 0 && !e.value.is_empty() {
            e.vers += 1;
            e.value.clear();
        }
        let length = e.value.len() as u64;
        Ok(Chan::opened(&ENV, *c.qid(), openmode(omode)?, length).inherit_egrp(c))
    }

    /// Create a variable, as envcreate does: in the root only,
    /// a name that isn't there and isn't too long, opened in
    /// the mode asked for.  The permission is ignored, as
    /// envcreate ignores it: a variable is 0666.
    fn create(&self, c: &Arc<Chan>, name: &str, mode: u32, _perm: u32) -> crate::Result<Arc<Chan>> {
        if c.qid().kind != QTDIR {
            return Err(EPERM);
        }
        // Plan 9 bounds the name by up->genbuf, so envgen can
        // copy it there; r9's envgen copies nothing, but the
        // bound is the interface a name that long meets.
        if name.len() >= MAXNAME {
            return Err(ENAMETOOLONG);
        }
        let mode = openmode(mode)?;
        let eg = envgrp(c).ok_or(ENONEXIST)?;
        let node = LockNode::new();
        let mut state = eg.state.lock(&node);
        if state.ent.iter().any(|e| e.name == name) {
            return Err(EEXIST);
        }
        state.path += 1;
        state.vers += 1;
        let path = state.path;
        state.ent.push(Evalue { name: name.to_string(), value: Vec::new(), path, vers: 0 });
        Ok(Chan::opened(&ENV, Qid { path, kind: QTFILE }, mode, 0).inherit_egrp(c))
    }

    /// Remove a variable, as envremove does: the root may not
    /// be removed, and the last variable takes the removed
    /// one's place, as envremove swaps it in, so the order a
    /// directory read shows is Plan 9's.
    fn remove(&self, c: &Arc<Chan>) -> crate::Result<()> {
        if c.qid().kind == QTDIR {
            return Err(EPERM);
        }
        let eg = envgrp(c).ok_or(ENONEXIST)?;
        let node = LockNode::new();
        let mut state = eg.state.lock(&node);
        let pos = state.ent.iter().position(|e| e.path == c.qid().path).ok_or(ENONEXIST)?;
        state.ent.swap_remove(pos);
        state.vers += 1;
        Ok(())
    }

    /// Read as envread does: the root as stat records, a
    /// variable's value from the offset, and Enonexist for a
    /// variable removed since it was opened.
    fn read(&self, c: &Arc<Chan>, buf: &mut [u8], offset: u64) -> crate::Result<u64> {
        let eg = envgrp(c).ok_or(ENONEXIST)?;
        if c.qid().kind == QTDIR {
            return Ok(read_dir(&eg, buf, offset));
        }
        let node = LockNode::new();
        let state = eg.state.lock(&node);
        let e = state.ent.iter().find(|e| e.path == c.qid().path).ok_or(ENONEXIST)?;
        Ok(dev::readstr(offset, buf, &e.value))
    }

    /// Write as envwrite does: nothing for an empty write,
    /// Etoobig past Maxenvsize, Enonexist for a variable
    /// removed since it was opened, and the value grown to
    /// the write's end, zero-filled past its old end where
    /// Plan 9's smalloc left it uninitialised. On an OAPPEND
    /// channel the offset is ignored and the value's live
    /// length is the offset, selected under the group lock
    /// in the same operation as the write: two processes
    /// appending to one variable each land whole, in some
    /// order, and neither overwrites the other — the
    /// atomicity a user-space seek to the end first cannot
    /// give, since both seekers can read the same length
    /// before either writes. The channel's offset is left
    /// at the new end, where the write left it.
    fn write(&self, c: &Arc<Chan>, buf: &[u8], offset: u64) -> crate::Result<u64> {
        // A direct caller captures the channel's append state
        // once, here; the syscall layer passes its own capture
        // to write_append. Either way the write below reads
        // the flag no second time, so a concurrent fdctl on a
        // shared channel cannot split the end selection from
        // the offset update.
        self.write_append(c, buf, offset, c.append())
    }

    /// An environment append is indivisible up to Maxenvsize:
    /// no append longer than that can ever land (the value
    /// itself is at most Maxenvsize), so the syscall layer
    /// refuses it before reserving a buffer of that length.
    fn append_limit(&self, _c: &Arc<Chan>) -> Option<usize> {
        Some(MAXENVSIZE as usize)
    }

    fn write_append(
        &self,
        c: &Arc<Chan>,
        buf: &[u8],
        offset: u64,
        append: bool,
    ) -> crate::Result<u64> {
        if buf.is_empty() {
            return Ok(0);
        }
        if !append && (offset > MAXENVSIZE || buf.len() as u64 > MAXENVSIZE - offset) {
            return Err(ETOOBIG);
        }
        let eg = envgrp(c).ok_or(ENONEXIST)?;
        let node = LockNode::new();
        let mut state = eg.state.lock(&node);
        let e = state.ent.iter_mut().find(|e| e.path == c.qid().path).ok_or(ENONEXIST)?;
        let offset = if append { e.value.len() as u64 } else { offset };
        if buf.len() as u64 > MAXENVSIZE - offset.min(MAXENVSIZE) {
            return Err(ETOOBIG);
        }
        let end = offset as usize + buf.len();
        if end > e.value.len() {
            e.value.resize(end, 0);
        }
        e.value[offset as usize..end].copy_from_slice(buf);
        e.vers += 1;
        state.vers += 1;
        if append {
            c.set_offset(end as u64);
        }
        Ok(buf.len() as u64)
    }

    /// Close as envclose does: a channel opened ORCLOSE
    /// removes its variable, and the error, if it was already
    /// removed, is ignored, as cclose can't fail.
    fn close(&self, c: &Chan) {
        if c.is_open() && c.rclose() {
            let _ = self.remove(&Chan::new(&ENV, *c.qid()).inherit_egrp(c));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chan::{ORCLOSE, ORDWR, OWRITE};
    use crate::dev::open_name;
    use crate::error::Error;
    use crate::pgrp::Pgrp;

    /// The names in a directory read, decoded one record at a
    /// time, as devsrv's tests read them.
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
        let mut buf = alloc::vec![0u8; n];
        let m = c.dev().read(c, &mut buf, offset)?;
        buf.truncate(m as usize);
        Ok(buf)
    }

    /// A root channel on a fresh group of its own, as a #ec
    /// attach names the configuration group: the tests drive
    /// the device on it directly, without a current process.
    fn root() -> (Arc<Egrp>, Arc<Chan>) {
        let eg = Arc::new(Egrp::new());
        let c = Chan::new(&ENV, Qid { path: 0, kind: QTDIR }).with_egrp(eg.clone());
        (eg, c)
    }

    #[test]
    fn create_write_read_remove_a_variable() {
        let (eg, root) = root();
        // A create in a file, and a name too long, are refused
        // before anything is made.
        let x = ENV.create(&root, "x", OWRITE, 0o666).expect("create x");
        assert_eq!(ENV.create(&x, "y", OWRITE, 0o666).err(), Some(EPERM), "in a file");
        assert_eq!(
            ENV.create(&root, &"n".repeat(MAXNAME), OWRITE, 0o666).err(),
            Some(ENAMETOOLONG),
            "too long"
        );
        assert_eq!(ENV.create(&root, "x", OWRITE, 0o666).err(), Some(EEXIST), "twice");

        // The variable is in the root's listing, and stats as
        // envgen gives it.
        assert_eq!(names(&read(&root, 0, 4096).expect("a dir read")), ["x"]);
        let walked = ENV.walk(&root, &["x"]).expect("walk to x");
        let (dc, s) = ENV.stat(&walked).expect("stat x");
        assert_eq!(dc, 'e', "the device's letter");
        assert_eq!(s.name, "x");
        assert_eq!(s.mode, 0o666, "a variable's mode, whatever the create asked");
        assert_eq!(s.uid, "eve");
        assert_eq!(s.length, 0, "nothing written yet");
        let (dc, s) = ENV.stat(&root).expect("stat #e");
        assert_eq!(dc, 'e');
        assert_eq!(s.name, "#e");
        assert_eq!(s.mode, DMDIR | 0o775, "the root's mode");
        let vers = s.vers;

        // Write and read it back, at offsets, as envwrite and
        // envread do.
        assert_eq!(ENV.write(&x, b"hello", 0).expect("a write"), 5);
        assert_eq!(eg.get("x").as_deref(), Some(b"hello".as_slice()));
        assert_eq!(read(&x, 0, 16).expect("a read"), b"hello");
        assert_eq!(read(&x, 3, 16).expect("a read at an offset"), b"lo");
        assert_eq!(read(&x, 5, 16).expect("a read at the end"), b"");
        assert_eq!(read(&x, 99, 16).expect("a read past the end"), b"");
        // A write past the end grows it, zero-filled.
        assert_eq!(ENV.write(&x, b"!", 7).expect("a write past the end"), 1);
        assert_eq!(eg.get("x").as_deref(), Some(b"hello\0\0!".as_slice()));
        // The root's version moved with the writes.
        assert!(ENV.stat(&root).expect("stat #e").1.vers > vers, "the version moved");

        // An empty write is nothing, and a write past
        // Maxenvsize is Etoobig, at the boundary too.
        assert_eq!(ENV.write(&x, b"", MAXENVSIZE + 1), Ok(0), "an empty write");
        assert_eq!(ENV.write(&x, b"y", MAXENVSIZE), Err(ETOOBIG), "at the bound");
        assert_eq!(
            ENV.write(&x, &alloc::vec![b'y'; MAXENVSIZE as usize + 1], 0),
            Err(ETOOBIG),
            "past it"
        );

        // Opening OTRUNC clears it; opening it plainly doesn't.
        let opened = ENV.open(&walked, OWRITE | OTRUNC).expect("open OTRUNC");
        assert_eq!(opened.length(), 0, "truncated");
        assert_eq!(eg.get("x").as_deref(), Some(b"".as_slice()));
        ENV.write(&opened, b"again", 0).expect("a write");
        let opened = ENV.open(&walked, ORDWR).expect("open ORDWR");
        assert_eq!(opened.length(), 5, "its length on open");

        // Removing it takes it out of the listing, and the
        // channel left open reads and writes Enonexist.
        ENV.remove(&walked).expect("remove x");
        assert_eq!(names(&read(&root, 0, 4096).expect("a dir read")), Vec::<String>::new());
        assert_eq!(ENV.walk(&root, &["x"]).err(), Some(ENONEXIST), "gone");
        assert_eq!(read(&opened, 0, 16).err(), Some(ENONEXIST), "a removed read");
        assert_eq!(ENV.write(&opened, b"z", 0), Err(ENONEXIST), "a removed write");
        assert_eq!(ENV.open(&walked, OREAD).err(), Some(ENONEXIST), "a removed open");
        assert_eq!(ENV.remove(&walked).err(), Some(ENONEXIST), "twice");
        assert_eq!(ENV.remove(&root).err(), Some(EPERM), "the root");
    }

    #[test]
    fn the_root_and_attach_are_as_plan9s() {
        // A plain #e attach is the current process's group:
        // with no current process, its root lists nothing it
        // can name, and a walk fails.
        let c = ENV.attach("").expect("attach #e");
        assert_eq!(c.qid().kind, QTDIR);
        assert!(c.egrp().is_none(), "no group of its own");
        assert_eq!(ENV.walk(&c, &["x"]).err(), Some(ENONEXIST), "no current process");
        // #ec is the configuration group, and any other spec
        // is Ebadarg.
        let conf = ENV.attach("c").expect("attach #ec");
        assert!(conf.egrp().is_some(), "the configuration group");
        assert_eq!(ENV.attach("x").err(), Some(EBADARG), "a bad spec");
        // #e has no wstat: a variable's properties are its value,
        // written, not stat fields changed.
        assert_eq!(
            ENV.wstat(&c, &Stat::unchanged()).err(),
            Some(crate::error::ENOTSUP),
            "no wstat"
        );
        // The root opens OREAD only.
        let (_, root) = root();
        assert_eq!(ENV.open(&root, OWRITE).err(), Some(EPERM), "a root write");
        assert!(ENV.open(&root, OREAD).is_ok(), "a root read");
        // .. from a variable is the root, keeping the group.
        let x = ENV.create(&root, "x", OWRITE, 0o666).expect("create x");
        let up = ENV.walk(&x, &[".."]).expect(".. from x");
        assert_eq!((up.qid().path, up.qid().kind), (0, QTDIR), "the root");
        assert!(up.egrp().is_some(), "the group kept");
        assert_eq!(ENV.walk(&x, &["y"]).err(), Some(ENOTDIR), "past a file");
    }

    #[test]
    fn a_copy_is_independent() {
        let (eg, root) = root();
        let x = ENV.create(&root, "x", OWRITE, 0o666).expect("create x");
        ENV.write(&x, b"one", 0).expect("a write");
        let copy = eg.copy();
        assert_eq!(copy.get("x").as_deref(), Some(b"one".as_slice()), "the copy has it");
        // Writing the original doesn't write the copy, and a
        // variable created in one isn't in the other.
        ENV.write(&x, b"two", 0).expect("a write");
        assert_eq!(copy.get("x").as_deref(), Some(b"one".as_slice()), "the copy is its own");
        let copy_root = Chan::new(&ENV, Qid { path: 0, kind: QTDIR }).with_egrp(Arc::new(copy));
        ENV.create(&copy_root, "y", OWRITE, 0o666).expect("create y in the copy");
        assert_eq!(eg.get("y"), None, "not in the original");
    }

    #[test]
    fn remove_swaps_the_last_in() {
        let (_, root) = root();
        for name in ["a", "b", "c"] {
            ENV.create(&root, name, OWRITE, 0o666).expect("create");
        }
        let b = ENV.walk(&root, &["b"]).expect("walk to b");
        ENV.remove(&b).expect("remove b");
        assert_eq!(
            names(&read(&root, 0, 4096).expect("a dir read")),
            ["a", "c"],
            "c took b's place, as envremove swaps it in"
        );
    }

    #[test]
    fn orclose_removes_on_close() {
        let (eg, root) = root();
        // A channel opened ORCLOSE removes its variable when
        // its last reference drops, as envclose does.
        let x = ENV.create(&root, "x", OWRITE | ORCLOSE, 0o666).expect("create x");
        x.set_rclose();
        ENV.write(&x, b"gone soon", 0).expect("a write");
        drop(x);
        assert_eq!(eg.get("x"), None, "removed on close");
        // Without ORCLOSE, closing leaves it.
        let y = ENV.create(&root, "y", OWRITE, 0o666).expect("create y");
        drop(y);
        assert_eq!(eg.get("y").as_deref(), Some(b"".as_slice()), "still there");
    }

    #[test]
    fn append_is_bounded_and_one_decision() {
        let (eg, root) = root();
        let x = ENV.create(&root, "x", OWRITE, 0o666).expect("create x");
        ENV.write(&x, b"base", 0).expect("a write");
        // The declared bound is Maxenvsize, so the syscall
        // layer refuses a longer append before reserving or
        // copying a buffer of the caller's chosen length.
        assert_eq!(ENV.append_limit(&x), Some(MAXENVSIZE as usize), "the append bound");
        // The captured decision governs, not the channel flag
        // re-read: a write the syscall layer decided appends
        // lands at the live end and leaves the offset there,
        // even if a concurrent fdctl has since cleared the
        // flag on the shared channel.
        x.set_offset(0);
        assert!(!x.append(), "flag clear");
        assert_eq!(ENV.write_append(&x, b"+more", 0, true), Ok(5), "captured append");
        assert_eq!(eg.get("x").as_deref(), Some(b"base+more".as_slice()), "at the live end");
        assert_eq!(x.offset(), 9, "offset at the new end");
        // And a write decided non-append writes at its offset
        // and leaves the channel offset alone, flag or not.
        x.set_append(true);
        assert_eq!(ENV.write_append(&x, b"BASE", 0, false), Ok(4), "captured non-append");
        assert_eq!(eg.get("x").as_deref(), Some(b"BASE+more".as_slice()), "at the offset");
        assert_eq!(x.offset(), 9, "offset untouched");
        x.set_append(false);
        // An oversized append is Etoobig whole: bytes and
        // offset exactly as they were, nothing partially
        // appended. (The syscall layer refuses past the bound
        // before copying; the device refuses past the live
        // end's room the same way.)
        assert_eq!(
            ENV.write_append(&x, &alloc::vec![b'y'; MAXENVSIZE as usize + 1], 0, true),
            Err(ETOOBIG),
            "past the bound"
        );
        assert_eq!(
            ENV.write_append(&x, &alloc::vec![b'y'; MAXENVSIZE as usize], 0, true),
            Err(ETOOBIG),
            "past the live end's room"
        );
        assert_eq!(eg.get("x").as_deref(), Some(b"BASE+more".as_slice()), "bytes intact");
        assert_eq!(x.offset(), 9, "offset intact");
        // A valid append past the old 256-byte chunk lands
        // whole in the one device call.
        let big = alloc::vec![b'z'; 1000];
        assert_eq!(ENV.write_append(&x, &big, 0, true), Ok(1000), "a >256-byte append");
        let value = eg.get("x").expect("x");
        assert_eq!(value.len(), 1009, "grown by the whole append");
        assert!(value[9..].iter().all(|&b| b == b'z'), "appended whole");
        assert_eq!(x.offset(), 1009, "offset at the new end");
    }

    #[test]
    fn env_is_bound_on_env() {
        // /env resolves to #e, as /dev resolves to #c: with no
        // current process the root opens, and a variable in it
        // is not there to walk to.
        let pgrp = Pgrp::new();
        let c = open_name("/env", OREAD, &pgrp, &crate::dev::root()).expect("/env");
        assert_eq!((c.dev().dc(), c.qid().kind), ('e', QTDIR), "the env root");
        assert_eq!(
            open_name("/env/x", OREAD, &pgrp, &crate::dev::root()).err(),
            Some(Error::Name("/env/x".into(), ENONEXIST)),
            "no current process, no x"
        );
        assert_eq!(
            open_name("#e", OWRITE, &pgrp, &crate::dev::root()).err(),
            Some(Error::Str(EPERM)),
            "the root opens OREAD only"
        );
    }
}
