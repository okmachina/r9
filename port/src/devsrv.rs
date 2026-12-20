//! The service device, #s, as Plan 9's devsrv: a registry of named
//! services, each a channel a server posts and a client opens to
//! reach it.  Cleaned up from a c2rust translation of
//! plan9foundation/plan9's sys/src/9/port/devsrv.c (see C2RUST.md):
//! the linked list is a Vec under r9's Lock, the channels are
//! Arc<Chan>, the errors are r9's, and the owner is eve, as r9 has
//! no user model.
//!
//! The one shape that did not survive the translation: Plan 9's
//! srvcreate only registers the name, and the server posts its pipe
//! end later, by writing the fd's number to the service file.
//! r9's Dev::write has no access to the posting process's fd table,
//! so a post by fd number is not expressible: instead srvcreate
//! creates the pipe itself, stores its client end in the service,
//! and returns its server end as the created channel, opened ORDWR,
//! so a create must ask for ORDWR, where Plan 9's asks for OWRITE.
//! A write to a service file is refused.  The client opening
//! #s/<name> gets the stored client end, as Plan 9's srvopen
//! returns the posted channel.
//!
//! Remove-on-close is not supported: r9's Chan records no CRCLOSE,
//! so srvclose's remove cannot run, and a service is removed with
//! remove, as the shell's rm does.

use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;

use sys::DMDIR;

use crate::chan::{Chan, ORCLOSE, ORDWR, OREAD, QTDIR, QTFILE, Qid, openmode};
use crate::dev::{self, Dev, perm_ok};
use crate::devpipe;
use crate::error::{EBADCHAR, EEXIST, ENONEXIST, ENOTDIR, ENOTSUP, EPERM};
use crate::fcall::Stat;
#[cfg(not(test))]
use crate::mcslock::{Lock, LockNode};

/// The service device, reached as #s.
pub struct SrvDev;

pub static SRV: SrvDev = SrvDev;

/// A registered service, as Plan 9's Srv: its name, its owner and
/// permission, the channel a client opening it gets, and its qid
/// path.
struct Srv {
    name: String,
    owner: String,
    perm: u32,
    chan: Arc<Chan>,
    path: u64,
}

/// The registry, as Plan 9's srv list under srvlk: the services, in
/// the order they were created, most recent first, as srvcreate
/// prepends, and the next qid path, from 1, as srvinit sets it.
struct Registry {
    srvs: Vec<Srv>,
    next_path: u64,
}

impl Registry {
    const fn new() -> Self {
        Registry { srvs: Vec::new(), next_path: 1 }
    }
}

/// The owner of the tree, as Plan 9's devsrv gives it: eve, as
/// devproc's and devroot's is.
const USER: &str = "eve";

#[cfg(not(test))]
static REGISTRY: Lock<Registry> = Lock::new("srv", Registry::new());

// Tests run in parallel threads, so each has its own registry, as
// devroot's boot files are per test.
#[cfg(test)]
std::thread_local! {
    static REGISTRY: core::cell::RefCell<Registry> =
        const { core::cell::RefCell::new(Registry::new()) };
}

/// Run `f` on the registry, locked, as the callers of srvlookup do
/// under srvlk.
fn with_registry<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    core::cfg_select! {
        test => REGISTRY.with(|r| f(&mut r.borrow_mut())),
        _ => {
            let node = LockNode::new();
            let mut guard = REGISTRY.ilock(&node);
            f(&mut guard)
        }
    }
}

/// A stat record for a service, as srvgen gives it: its name, its
/// owner and permission, its qid path, no length.
fn stat_for(srv: &Srv) -> Stat {
    Stat {
        qid: Qid { path: srv.path, kind: QTFILE },
        vers: 0,
        mode: srv.perm,
        atime: 0,
        mtime: 0,
        length: 0,
        name: srv.name.clone(),
        uid: srv.owner.clone(),
        gid: srv.owner.clone(),
        muid: srv.owner.clone(),
    }
}

/// A stat record for the root, as srvgen gives it for DEVDOTDOT:
/// its name "#s", its owner eve, its mode 0555.
fn stat_root() -> Stat {
    Stat {
        qid: Qid { path: 0, kind: QTDIR },
        vers: 0,
        mode: DMDIR | 0o555,
        atime: 0,
        mtime: 0,
        length: 0,
        name: "#s".into(),
        uid: USER.into(),
        gid: USER.into(),
        muid: USER.into(),
    }
}

/// Read the root directory as 9P stat records, as devproc's read_dir
/// does: the services, most recent first, the whole list sliced by
/// the offset.
fn read_dir(buf: &mut [u8], offset: u64) -> crate::Result<u64> {
    let bytes = with_registry(|r| {
        let mut bytes = Vec::new();
        for srv in &r.srvs {
            bytes.extend_from_slice(&stat_for(srv).encode('s'));
        }
        bytes
    });
    Ok(dev::readstr(offset, buf, &bytes))
}

/// The pipe a service serves on, as srvwrite's posted channel would
/// be: its server end, returned to the creator, and its client end,
/// stored in the service.
fn make_pipe() -> crate::Result<(Arc<Chan>, Arc<Chan>)> {
    let dir = devpipe::PIPE.attach("")?;
    let data = devpipe::PIPE.walk(&dir, &["data"])?;
    let data1 = devpipe::PIPE.walk(&dir, &["data1"])?;
    drop(dir);
    let server = devpipe::PIPE.open(&data, ORDWR)?;
    let client = devpipe::PIPE.open(&data1, ORDWR)?;
    Ok((server, client))
}

impl Dev for SrvDev {
    fn dc(&self) -> char {
        's'
    }

    fn attach(&self, _spec: &str) -> crate::Result<Arc<Chan>> {
        Ok(Chan::new(&SRV, Qid { path: 0, kind: QTDIR }))
    }

    fn walk(&self, c: &Arc<Chan>, elems: &[&str]) -> crate::Result<Arc<Chan>> {
        let mut c = c.clone();
        for elem in elems {
            // .. is the root, from a service and from the root itself,
            // as srvgen gives for DEVDOTDOT.
            if *elem == ".." {
                c = Chan::new(&SRV, Qid { path: 0, kind: QTDIR });
                continue;
            }
            if c.qid().kind != QTDIR || c.qid().path != 0 {
                return Err(ENOTDIR);
            }
            let path = with_registry(|r| r.srvs.iter().find(|s| s.name == *elem).map(|s| s.path))
                .ok_or(ENONEXIST)?;
            c = Chan::new(&SRV, Qid { path, kind: QTFILE });
        }
        Ok(c)
    }

    /// Stat the file on `c`, as srvstat does through srvgen.
    fn stat(&self, c: &Arc<Chan>) -> crate::Result<(char, Stat)> {
        if c.qid().path == 0 {
            return Ok(('s', stat_root()));
        }
        let stat = with_registry(|r| r.srvs.iter().find(|s| s.path == c.qid().path).map(stat_for))
            .ok_or(ENONEXIST)?;
        Ok(('s', stat))
    }

    /// Open as srvopen does: a directory OREAD only, and a service
    /// file returns the posted channel, with the mode and permission
    /// checks, as Plan 9's devpermcheck does.  The posted channel is
    /// ORDWR, so any access passes the mode check.
    fn open(&self, c: &Arc<Chan>, omode: u32) -> crate::Result<Arc<Chan>> {
        if c.qid().kind == QTDIR {
            if omode & ORCLOSE != 0 {
                return Err(EPERM);
            }
            if omode != OREAD {
                return Err(crate::error::EISDIR);
            }
            return Ok(Chan::opened(&SRV, *c.qid(), OREAD, 0));
        }
        let (posted, perm) = with_registry(|r| {
            r.srvs.iter().find(|s| s.path == c.qid().path).map(|s| (s.chan.clone(), s.perm))
        })
        .ok_or(ENONEXIST)?;
        if openmode(omode)? != posted.mode() && posted.mode() != ORDWR {
            return Err(EPERM);
        }
        if !perm_ok(perm, omode) {
            return Err(EPERM);
        }
        Ok(posted)
    }

    /// Create a service, as srvcreate does: the name must not exist,
    /// and the mode must be ORDWR, as the created channel is the
    /// pipe's server end, which the creator reads and writes.  The
    /// permission is masked to 0777, as srvcreate masks it.
    fn create(&self, c: &Arc<Chan>, name: &str, mode: u32, perm: u32) -> crate::Result<Arc<Chan>> {
        if c.qid().kind != QTDIR {
            return Err(ENOTDIR);
        }
        if openmode(mode)? != ORDWR {
            return Err(EPERM);
        }
        let (server, client) = make_pipe()?;
        with_registry(|r| {
            if r.srvs.iter().any(|s| s.name == name) {
                return Err(EEXIST);
            }
            let path = r.next_path;
            r.next_path += 1;
            r.srvs.insert(
                0,
                Srv {
                    name: name.to_string(),
                    owner: USER.into(),
                    perm: perm & 0o777,
                    chan: client,
                    path,
                },
            );
            Ok(())
        })?;
        Ok(server)
    }

    /// Remove a service, as srvremove does, without its user checks:
    /// r9 has no user model, and there is no boot service to protect.
    /// Dropping the service drops its client end, which hangs up the
    /// pipe, as closing the posted channel does.
    fn remove(&self, c: &Arc<Chan>) -> crate::Result<()> {
        if c.qid().kind == QTDIR {
            return Err(EPERM);
        }
        with_registry(|r| {
            let Some(pos) = r.srvs.iter().position(|s| s.path == c.qid().path) else {
                return Err(ENONEXIST);
            };
            r.srvs.remove(pos);
            Ok(())
        })
    }

    /// Change a service's properties, as Plan 9's srvwstat: the
    /// directory is refused, and for a service the mode masked to
    /// 0777 becomes its permission, a new user its owner, and a new
    /// name renames it, a slash in the name refused.  Plan 9 lets
    /// only the owner or eve wstat; r9's caller is eve, as it has
    /// no user model.  A rename onto a service that is already
    /// there is refused, as a create of it is, so the registry's
    /// names stay unique; and the rename is checked before
    /// anything is applied, where Plan 9 applies the mode and
    /// owner first, so a refused wstat changes nothing.  The rest
    /// of the record is ignored, as Plan 9 ignores it.
    fn wstat(&self, c: &Arc<Chan>, stat: &Stat) -> crate::Result<()> {
        if c.qid().kind == QTDIR {
            return Err(EPERM);
        }
        with_registry(|r| {
            let Some(pos) = r.srvs.iter().position(|s| s.path == c.qid().path) else {
                return Err(ENONEXIST);
            };
            if !stat.name.is_empty() && stat.name != r.srvs[pos].name {
                if stat.name.contains('/') {
                    return Err(EBADCHAR);
                }
                if r.srvs.iter().any(|s| s.name == stat.name) {
                    return Err(EEXIST);
                }
            }
            let srv = &mut r.srvs[pos];
            if stat.mode != u32::MAX {
                srv.perm = stat.mode & 0o777;
            }
            if !stat.uid.is_empty() {
                srv.owner = stat.uid.clone();
            }
            if !stat.name.is_empty() {
                srv.name = stat.name.clone();
            }
            Ok(())
        })
    }

    /// Read the root directory, as srvread does: a service file has
    /// no read of its own, as its open returns the pipe's channel.
    fn read(&self, c: &Arc<Chan>, buf: &mut [u8], offset: u64) -> crate::Result<u64> {
        if c.qid().kind != QTDIR {
            return Err(ENOTDIR);
        }
        read_dir(buf, offset)
    }

    /// A service file takes no write: the channel is posted by the
    /// create, as the module's comment says, not by writing a fd's
    /// number here.
    fn write(&self, _c: &Arc<Chan>, _buf: &[u8], _offset: u64) -> crate::Result<u64> {
        Err(ENOTSUP)
    }

    fn close(&self, _c: &Chan) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chan::OWRITE;
    use crate::dev::open_name;
    use crate::error::Error;
    use crate::pgrp::Pgrp;

    /// The names in a directory read, decoded one record at a time.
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

    #[test]
    fn create_open_remove_a_service() {
        let pgrp = Pgrp::new();
        let root = SRV.attach("").expect("attach #s");
        // A create must ask for ORDWR, as the created channel is the
        // pipe's server end.
        assert_eq!(SRV.create(&root, "boot", OWRITE, 0o666).err(), Some(EPERM));
        let server = SRV.create(&root, "boot", ORDWR, 0o666).expect("create boot");
        assert_eq!(server.mode(), ORDWR, "the server end is ORDWR");
        assert_eq!(SRV.create(&root, "boot", ORDWR, 0o666).err(), Some(EEXIST), "twice");

        // The service is in the root's listing, and stats as the
        // create gave it.
        let c = open_name("#s", OREAD, &pgrp, &crate::dev::root()).expect("#s");
        let c = SRV.open(&c, OREAD).expect("open #s");
        assert_eq!(names(&read(&c, 0, 4096).expect("a dir read")), ["boot"]);
        let walked = SRV.walk(&root, &["boot"]).expect("walk to boot");
        let (dc, s) = SRV.stat(&walked).expect("stat boot");
        assert_eq!(dc, 's', "the device's letter");
        assert_eq!(s.name, "boot", "the service's name");
        assert_eq!(s.mode, 0o666, "the service's permission");
        assert_eq!(s.uid, "eve", "the service's owner");
        let (dc, s) = SRV.stat(&root).expect("stat #s");
        assert_eq!(dc, 's');
        assert_eq!(s.name, "#s", "the root's name");
        assert_eq!(s.mode, DMDIR | 0o555, "the root's mode");

        // Opening the service gives the pipe's client end: what the
        // server writes, the client reads, and back.
        let client = SRV.open(&walked, OREAD).expect("open boot");
        assert_eq!(client.dev().dc(), '|', "the client end is a pipe");
        assert_eq!(client.mode(), ORDWR, "the client end is ORDWR");
        assert_eq!(server.dev().write(&server, b"ping", 0).expect("a write"), 4);
        let mut buf = [0u8; 4];
        assert_eq!(client.dev().read(&client, &mut buf, 0).expect("a read"), 4);
        assert_eq!(&buf, b"ping", "through the pipe");
        assert_eq!(client.dev().write(&client, b"pong", 0).expect("a write"), 4);
        assert_eq!(server.dev().read(&server, &mut buf, 0).expect("a read"), 4);
        assert_eq!(&buf, b"pong", "and back");

        // A write to the service file itself is refused: the channel
        // is posted by the create, not by writing a fd's number.
        assert_eq!(SRV.write(&walked, b"3", 0), Err(ENOTSUP));
        // A read of a service file is refused: its open returns the
        // pipe's channel.
        assert_eq!(SRV.read(&walked, &mut buf, 0), Err(ENOTDIR));

        // Removing the service drops its client end, which hangs up
        // the pipe: the server's next read is the hangup.  The
        // client's own channel must be dropped first, as the registry
        // holds the same channel, not a second open of it.
        drop(client);
        SRV.remove(&walked).expect("remove boot");
        assert_eq!(SRV.walk(&root, &["boot"]).err(), Some(ENONEXIST), "gone");
        assert_eq!(names(&read(&c, 0, 4096).expect("a dir read")), Vec::<String>::new(), "empty");
        assert_eq!(server.dev().read(&server, &mut buf, 0), Ok(0), "the hung-up pipe reads EOF");
        assert_eq!(SRV.remove(&walked).err(), Some(ENONEXIST), "twice");
    }

    #[test]
    fn wstat_changes_a_service() {
        let root = SRV.attach("").expect("attach #s");
        let _boot = SRV.create(&root, "boot", ORDWR, 0o666).expect("create boot");
        let _other = SRV.create(&root, "other", ORDWR, 0o666).expect("create other");
        let walked = SRV.walk(&root, &["boot"]).expect("walk to boot");
        // The directory is refused, as Plan 9 refuses it.
        assert_eq!(SRV.wstat(&root, &Stat::unchanged()).err(), Some(EPERM), "the directory");
        // Mode, owner and name apply together.
        let mut stat = Stat::unchanged();
        stat.mode = DMDIR | 0o600;
        stat.uid = "sevki".into();
        stat.name = "root".into();
        SRV.wstat(&walked, &stat).expect("a wstat");
        let (_, s) = SRV.stat(&walked).expect("stat, after");
        assert_eq!(s.name, "root", "renamed");
        assert_eq!(s.mode, 0o600, "the permission, masked");
        assert_eq!(s.uid, "sevki", "the owner");
        assert_eq!(SRV.walk(&root, &["boot"]).err(), Some(ENONEXIST), "the old name is gone");
        SRV.walk(&root, &["root"]).expect("the new name walks");
        // An unchanged record changes nothing.
        SRV.wstat(&walked, &Stat::unchanged()).expect("an unchanged wstat");
        let (_, s) = SRV.stat(&walked).expect("stat, unchanged");
        assert_eq!((s.name.as_str(), s.mode), ("root", 0o600), "unchanged");
        // A rename with a slash, or onto a service that is there,
        // is refused and changes nothing, the mode included.
        let mut stat = Stat::unchanged();
        stat.mode = 0o777;
        stat.name = "a/b".into();
        assert_eq!(SRV.wstat(&walked, &stat).err(), Some(EBADCHAR), "a slash");
        stat.name = "other".into();
        assert_eq!(SRV.wstat(&walked, &stat).err(), Some(EEXIST), "onto another service");
        let (_, s) = SRV.stat(&walked).expect("stat, refused");
        assert_eq!((s.name.as_str(), s.mode), ("root", 0o600), "a refused wstat changes nothing");
        // A service that has gone is not found.
        SRV.remove(&walked).expect("remove root");
        assert_eq!(SRV.wstat(&walked, &Stat::unchanged()).err(), Some(ENONEXIST), "gone");
    }

    #[test]
    fn the_root_is_as_plan9s() {
        let pgrp = Pgrp::new();
        let root = open_name("#s", OREAD, &pgrp, &crate::dev::root()).expect("#s");
        assert_eq!(root.qid().kind, QTDIR);
        // A directory opens OREAD only.
        assert_eq!(
            open_name("#s", OWRITE, &pgrp, &crate::dev::root()).err(),
            Some(Error::Str(crate::error::EISDIR))
        );
        // .. from a service is the root.
        let server = SRV.create(&root, "x", ORDWR, 0o666).expect("create x");
        let _ = server;
        let walked = SRV.walk(&root, &["x"]).expect("walk to x");
        let up = SRV.walk(&walked, &[".."]).expect(".. from x");
        assert_eq!(up.qid().path, 0, "the root");
        assert_eq!(up.qid().kind, QTDIR);
        // A missing service, and a walk past a file.
        assert_eq!(SRV.walk(&root, &["nosuch"]).err(), Some(ENONEXIST));
        assert_eq!(SRV.walk(&walked, &["y"]).err(), Some(ENOTDIR));
        // The root cannot be removed.
        assert_eq!(SRV.remove(&root).err(), Some(EPERM));
        SRV.remove(&walked).expect("remove x");
    }
}
