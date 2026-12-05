//! The mount device, #M, as Plan 9's port/devmnt.c: it speaks 9P over a
//! connection channel, so a user program can open a 9P connection and
//! mount it, and the MOUNT syscall attaches through it.  A mount is a
//! Mnt, the session over one connection, and every channel on it carries
//! the Mnt and its fid, as Plan 9's Chan carries mchan and fid.
//!
//! The multiplexing is not Plan 9's: Plan 9 has a reader loop, a queue
//! of RPCs and a Rendez per RPC, so many RPCs are in flight at once and
//! their replies are matched by tag.  r9 serializes them instead: one
//! RPC at a time per Mnt, under the Mnt's lock, so the reply is the
//! request's answer and no reader, no Rendez and no flush are needed.
//! A process that wants the lock while another RPC is in flight spins
//! on it, as an MCS lock does, and the scheduler's preemption lets the
//! holder run; that is the cost of the simpler design, and it is why
//! the lock is held only for one RPC, never across a whole file
//! operation.  There is no cache, as Plan 9's is behind MCACHE: a read
//! goes to the server every time, and the version a qid carries is
//! dropped, since the cache is what used it.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering};

use crate::chan::{Chan, OREAD, QTDIR, openmode};
use crate::dev::Dev;
use crate::error::{EHUNGUP, EMOUNT, ENOATTACH, ENONEXIST, ENOTDIR, EPERM, Error};
use crate::fcall::{Fcall, IOHDRSZ, MAXRPC, MAXWELEM, NOFID, NOTAG, VERSION9P};
use crate::mcslock::{Lock, LockNode};

/// The mount device, as Plan 9's mntdevtab, reached as #M.
pub struct MntDev;

pub static MNT: MntDev = MntDev;

/// The user a mount attaches as, as Plan 9's up->user: r9 has no user
/// model, and its processes are the system user, so the attach is as
/// root.
const UNAME: &str = "root";

/// A mounted 9P session, as Plan 9's Mnt: the connection to the server,
/// the negotiated message size, and the state that serializes its RPCs.
pub struct Mnt {
    /// The connection to the 9P server, as Plan 9's Mnt.c.
    conn: Arc<Chan>,
    /// The largest message the server will send, as Plan 9's Mnt.msize,
    /// negotiated by the version handshake.
    msize: u32,
    /// The RPC lock, as Plan 9's Mnt queue and reader loop collapsed to
    /// one lock: an RPC holds it from writing its request to reading its
    /// reply, so the replies cannot be confused.
    rpc: Lock<()>,
    /// The next tag and the next fid, as Plan 9's alloctag and newchan's
    /// fid: both increment, and neither is ever 0, which the protocol
    /// reserves, nor NOTAG, which is Tversion's alone, nor NOFID.
    next_tag: AtomicU32,
    next_fid: AtomicU32,
}

impl Mnt {
    /// The next tag, skipping the reserved ones.
    fn alloc_tag(&self) -> u16 {
        loop {
            let t = (self.next_tag.fetch_add(1, Ordering::Relaxed) & 0xFFFF) as u16;
            if t != 0 && t != NOTAG {
                return t;
            }
        }
    }

    /// The next fid, skipping NOFID.
    fn alloc_fid(&self) -> u32 {
        loop {
            let fid = self.next_fid.fetch_add(1, Ordering::Relaxed);
            if fid != NOFID {
                return fid;
            }
        }
    }
}

/// The version handshake over `conn`, as Plan 9's mntversion: the
/// Tversion, whose reply negotiates the message size, or the server's
/// error.  This runs before there is a Mnt, so before any RPC can be
/// in flight on the connection, and needs no lock.
fn version(conn: &Arc<Chan>) -> Result<u32, Error> {
    let req = Fcall::Tversion { msize: MAXRPC as u32, version: VERSION9P.into() };
    let reply = rpc_raw(conn, &req, NOTAG)?;
    match reply {
        Fcall::Rversion { msize, version } => {
            if version != VERSION9P || msize == 0 || msize > MAXRPC as u32 {
                return Err(EMOUNT.into());
            }
            Ok(msize)
        }
        _ => Err(EMOUNT.into()),
    }
}

/// The 9P session over `conn`, as Plan 9's mntversion: the version
/// handshake, then the session, or the server's error.
pub fn connect(conn: Arc<Chan>) -> Result<Arc<Mnt>, Error> {
    let msize = version(&conn)?;
    Ok(Arc::new(Mnt {
        conn,
        msize,
        rpc: Lock::new("mntrpc", ()),
        next_tag: AtomicU32::new(1),
        next_fid: AtomicU32::new(1),
    }))
}

/// The auth fid for `mnt`, as Plan 9's mntauth: the Tauth, which returns
/// the auth fid to pass to the attach.  r9 has no factotum, so this is
/// only the RPC: the auth protocol itself, which factotum runs over an
/// auth channel, is not run, and a mount that needs it is refused.
pub fn auth(mnt: &Arc<Mnt>, aname: &str) -> Result<u32, Error> {
    let afid = mnt.alloc_fid();
    let reply = rpc(mnt, &Fcall::Tauth { afid, uname: UNAME.into(), aname: aname.into() })?;
    match reply {
        Fcall::Rauth { .. } => Ok(afid),
        _ => Err(EMOUNT.into()),
    }
}

/// The root channel of the tree `mnt` serves, as Plan 9's mntattach:
/// the attach, which returns the root's channel, or the server's error.
/// `afid` is the auth fid, or NOFID where there is no auth.
pub fn attach(mnt: &Arc<Mnt>, afid: u32, aname: &str) -> Result<Arc<Chan>, Error> {
    let fid = mnt.alloc_fid();
    let reply = rpc(mnt, &Fcall::Tattach { fid, afid, uname: UNAME.into(), aname: aname.into() })?;
    match reply {
        Fcall::Rattach { qid } => Ok(Chan::new_mnt(&MNT, qid, mnt.clone(), fid)),
        _ => Err(EMOUNT.into()),
    }
}

/// Attach to the 9P server over `conn`, as Plan 9's bindmount does
/// through devmnt's attach: the version handshake and the attach,
/// returning the root channel, or the server's error.  An auth channel
/// is refused: r9 has no factotum to run the auth protocol over it, so
/// an authenticated mount cannot complete, and attaching without the
/// auth would be a lie about what the mount is.
pub fn mount(conn: Arc<Chan>, auth: Option<Arc<Chan>>, aname: &str) -> Result<Arc<Chan>, Error> {
    if auth.is_some() {
        return Err(crate::error::ENOTSUP.into());
    }
    let mnt = connect(conn)?;
    attach(&mnt, NOFID, aname)
}

/// One RPC on `mnt`, as Plan 9's mountrpc and mountio: write the
/// request, read the reply, and check it is the request's answer, or
/// the server's error.  The Mnt's lock is held throughout, so only one
/// RPC is in flight and the reply is this request's.
fn rpc(mnt: &Arc<Mnt>, req: &Fcall) -> Result<Fcall, Error> {
    let node = LockNode::new();
    let _guard = mnt.rpc.lock(&node);
    rpc_raw(&mnt.conn, req, mnt.alloc_tag())
}

/// One RPC over `conn`, without a Mnt: write the request with `tag`,
/// read the reply, and check it is the request's answer, or the
/// server's error.  The version handshake uses this, before there is
/// a Mnt to lock.
fn rpc_raw(conn: &Arc<Chan>, req: &Fcall, tag: u16) -> Result<Fcall, Error> {
    write_all(conn, &req.encode(tag))?;
    let mut head = [0u8; 7];
    read_exact(conn, &mut head)?;
    let size = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
    if !(7..=MAXRPC).contains(&size) {
        return Err(EMOUNT.into());
    }
    let mut msg = alloc::vec![0; size];
    msg[..7].copy_from_slice(&head);
    read_exact(conn, &mut msg[7..])?;
    let (rtag, reply) = Fcall::decode(&msg).map_err(Error::Str)?;
    if rtag != tag {
        return Err(EMOUNT.into());
    }
    match reply {
        Fcall::Rerror { ename } => Err(Error::Msg(ename)),
        _ if reply.mtype() != req.mtype() + 1 => Err(EMOUNT.into()),
        _ => Ok(reply),
    }
}

/// Write all of `buf` to the connection, as Plan 9's mountio writes a
/// request: a device write may take less than asked, so write until it
/// is all gone, or the connection breaks.
fn write_all(conn: &Arc<Chan>, buf: &[u8]) -> Result<(), Error> {
    let mut have = 0;
    while have < buf.len() {
        match conn.dev().write(conn, &buf[have..], 0) {
            Ok(0) => return Err(EHUNGUP.into()),
            Ok(n) => have += n as usize,
            Err(e) => return Err(Error::Str(e)),
        }
    }
    Ok(())
}

/// Read `buf` full from the connection, as Plan 9's mntrpcread reads a
/// reply: a device read may return less than asked, so read until it
/// is full, or the connection breaks.  The read sleeps while the queue
/// is empty, so a blocked RPC yields the CPU and the server can run.
fn read_exact(conn: &Arc<Chan>, buf: &mut [u8]) -> Result<(), Error> {
    let mut have = 0;
    while have < buf.len() {
        match conn.dev().read(conn, &mut buf[have..], 0) {
            Ok(0) => return Err(EHUNGUP.into()),
            Ok(n) => have += n as usize,
            Err(e) => return Err(Error::Str(e)),
        }
    }
    Ok(())
}

/// The static error for a devmnt error, as the Dev trait reports it: a
/// static string is returned as it is, and a server's string is matched
/// to the static string it names, or EMOUNT if it names none.  The
/// attach path keeps the server's string whole, through the syscall's
/// Error, but the Dev trait can only carry a static string.
fn dev_err(e: Error) -> &'static str {
    match e {
        Error::Str(s) => s,
        Error::Name(_, s) => s,
        Error::Msg(s) => match s.as_str() {
            "file does not exist" => ENONEXIST,
            "permission denied" => EPERM,
            "not a directory" => ENOTDIR,
            "file is a directory" => crate::error::EISDIR,
            "i/o on hungup channel" => EHUNGUP,
            _ => EMOUNT,
        },
    }
}

impl Dev for MntDev {
    fn dc(&self) -> char {
        'M'
    }

    /// A bare #M attach has no connection to speak 9P over, so it is
    /// refused: a mount attaches through the MOUNT syscall, which hands
    /// devmnt the connection, as Plan 9's bindmount does.
    fn attach(&self, _spec: &str) -> crate::Result<Arc<Chan>> {
        Err(ENOATTACH)
    }

    /// Walk `elems` from `c`, as Plan 9's mntwalk: a Twalk, in chunks
    /// of MAXWELEM, and a channel on the last qid, with a fresh fid.
    /// A walk of no elements is the channel itself, with no RPC.
    fn walk(&self, c: &Arc<Chan>, elems: &[&str]) -> crate::Result<Arc<Chan>> {
        let Some(mnt) = c.mnt() else {
            return Err(EMOUNT);
        };
        if elems.is_empty() {
            return Ok(c.clone());
        }
        let mut fid = c.fid();
        let mut qid = *c.qid();
        let mut walked: Vec<u32> = Vec::new();
        for chunk in elems.chunks(MAXWELEM) {
            let newfid = mnt.alloc_fid();
            let wnames: Vec<String> = chunk.iter().map(|e| String::from(*e)).collect();
            let reply = rpc(mnt, &Fcall::Twalk { fid, newfid, wnames }).map_err(dev_err)?;
            let qids = match reply {
                Fcall::Rwalk { qids } => qids,
                _ => return Err(EMOUNT),
            };
            if qids.len() != chunk.len() {
                // A short walk: the server walked some elements, then
                // stopped, so the new fid is walked partway and is
                // clunked, and the element does not exist.
                let _ = rpc(mnt, &Fcall::Tclunk { fid: newfid });
                for fid in walked {
                    let _ = rpc(mnt, &Fcall::Tclunk { fid });
                }
                return Err(ENONEXIST);
            }
            // The fid this chunk walked from is spent, unless it is the
            // channel's own, which the caller still owns.
            if fid != c.fid() {
                walked.push(fid);
            }
            fid = newfid;
            qid = *qids.last().expect("a chunk walked at least one");
        }
        for fid in walked {
            let _ = rpc(mnt, &Fcall::Tclunk { fid });
        }
        Ok(Chan::new_mnt(&MNT, qid, mnt.clone(), fid))
    }

    /// Open `c`, as Plan 9's mntopen: a Topen, and the opened channel.
    /// The length is 0, as the pipe's is: the length comes from a stat,
    /// and r9 has no stat.  The server checks the permission, as there
    /// is no local mode to check against, but a directory opened for
    /// anything but read is refused here, as the other devices refuse
    /// it.  The Ropen's qid is the walked qid, already known, and its
    /// iounit is the connection's, so neither is kept: the reads and
    /// writes below chunk by the Mnt's msize, and a server that offers
    /// less per file answers short, which the loops below ride out.
    /// The opened channel has a fid of its own, cloned from `c`'s by a
    /// Twalk with no names: the walked channel is dropped after the
    /// open, and its close clunks its fid, so sharing the fid would
    /// clunk the opened channel's out from under it.  If the Topen
    /// fails, the clone is clunked, so it does not leak on the server.
    fn open(&self, c: &Arc<Chan>, omode: u32) -> crate::Result<Arc<Chan>> {
        let Some(mnt) = c.mnt() else {
            return Err(EMOUNT);
        };
        let mode = openmode(omode)?;
        if c.qid().kind == QTDIR && mode != OREAD {
            return Err(EPERM);
        }
        let fid = mnt.alloc_fid();
        let reply = rpc(mnt, &Fcall::Twalk { fid: c.fid(), newfid: fid, wnames: Vec::new() })
            .map_err(dev_err)?;
        match reply {
            Fcall::Rwalk { qids } if qids.is_empty() => {}
            _ => return Err(EMOUNT),
        }
        let reply = rpc(mnt, &Fcall::Topen { fid, mode: mode as u8 }).map_err(|e| {
            let err = dev_err(e);
            let _ = rpc(mnt, &Fcall::Tclunk { fid });
            err
        })?;
        match reply {
            Fcall::Ropen { .. } => {}
            _ => {
                let _ = rpc(mnt, &Fcall::Tclunk { fid });
                return Err(EMOUNT);
            }
        }
        Ok(Chan::opened_mnt(&MNT, *c.qid(), mode, 0, mnt.clone(), fid))
    }

    /// Read from `c`, as Plan 9's mntread through mntrdwr: Treads at the
    /// offset, in iounit pieces, until the buffer is full or a read
    /// comes back empty, which is the end of the file.  A short read is
    /// not the end: the server may offer less per file than the
    /// connection carries, so the loop goes on for the rest.  A
    /// directory's read returns the server's stat entries as they
    /// stand, since r9 has no stat to read them with, and no mntdirfix
    /// to rewrite them.
    fn read(&self, c: &Arc<Chan>, buf: &mut [u8], offset: u64) -> crate::Result<u64> {
        let Some(mnt) = c.mnt() else {
            return Err(EMOUNT);
        };
        let iounit = iounit(mnt);
        let mut have = 0;
        while have < buf.len() {
            let count = (buf.len() - have).min(iounit) as u32;
            let reply =
                rpc(mnt, &Fcall::Tread { fid: c.fid(), offset: offset + have as u64, count })
                    .map_err(dev_err)?;
            let data = match reply {
                Fcall::Rread { data } => data,
                _ => return Err(EMOUNT),
            };
            let n = data.len();
            if n == 0 {
                break;
            }
            buf[have..have + n].copy_from_slice(&data);
            have += n;
        }
        Ok(have as u64)
    }

    /// Write to `c`, as Plan 9's mntwrite through mntrdwr: Twrites at
    /// the offset, in iounit pieces, until it is all gone, or a write
    /// takes nothing.  A short write is not the end: the server may take
    /// less per file than the connection carries, so the loop goes on
    /// with the rest.
    fn write(&self, c: &Arc<Chan>, buf: &[u8], offset: u64) -> crate::Result<u64> {
        let Some(mnt) = c.mnt() else {
            return Err(EMOUNT);
        };
        let iounit = iounit(mnt);
        let mut have = 0;
        while have < buf.len() {
            let n = (buf.len() - have).min(iounit);
            let reply = rpc(
                mnt,
                &Fcall::Twrite {
                    fid: c.fid(),
                    offset: offset + have as u64,
                    data: buf[have..have + n].to_vec(),
                },
            )
            .map_err(dev_err)?;
            let count = match reply {
                Fcall::Rwrite { count } => count as usize,
                _ => return Err(EMOUNT),
            };
            if count == 0 {
                break;
            }
            have += count;
        }
        Ok(have as u64)
    }

    /// Close `c`, as Plan 9's mntclose: a Tclunk for its fid, so the
    /// server lets the fid go.  The error is dropped, as the channel is
    /// going away anyway, and the connection may already be gone.
    fn close(&self, c: &Chan) {
        if let Some(mnt) = c.mnt()
            && c.fid() != NOFID
        {
            let _ = rpc(mnt, &Fcall::Tclunk { fid: c.fid() });
        }
    }
}

/// The largest read or write on `mnt`, as Plan 9's Mnt.msize less
/// IOHDRSZ: the connection's own iounit, since the open's is not kept.
fn iounit(mnt: &Mnt) -> usize {
    (mnt.msize as usize).saturating_sub(IOHDRSZ).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chan::{ORDWR, OWRITE, QTFILE};
    use crate::dev::open_name;
    use crate::error::ENOTSUP;
    use crate::fake9p::{conn, conn_on, server};
    use crate::pgrp::Pgrp;

    /// A connection to a fresh fake server, and the mount over it.
    fn mounted() -> (&'static crate::fake9p::Fake9pDev, Arc<Chan>) {
        let srv = server();
        let c = conn_on(srv);
        let root = mount(c, None, "").expect("mount");
        (srv, root)
    }

    /// The file `name` under `root`, opened in `mode`.
    fn open_file(root: &Arc<Chan>, name: &str, mode: u32) -> Arc<Chan> {
        let c = MNT.walk(root, &[name]).expect("walk");
        MNT.open(&c, mode).expect("open")
    }

    #[test]
    fn attach_and_read() {
        let (_server, root) = mounted();
        assert_eq!(root.qid().kind, QTDIR, "the root is a directory");
        let hello = open_file(&root, "hello", OREAD);
        let mut buf = [0u8; 32];
        assert_eq!(MNT.read(&hello, &mut buf, 0).expect("read"), 10, "the file's length");
        assert_eq!(&buf[..10], b"hello, 9P\n");
        // A read past the end is EOF.
        assert_eq!(MNT.read(&hello, &mut buf, 10).expect("read at the end"), 0, "EOF");
    }

    #[test]
    fn walk_nested_and_missing() {
        let (_server, root) = mounted();
        let world = MNT.walk(&root, &["sub", "world"]).expect("a nested walk");
        assert_eq!(world.qid().path, 3, "the file in the subdirectory");
        assert_eq!(world.qid().kind, QTFILE, "a file");
        let err = MNT.walk(&root, &["nope"]).err().expect("a missing file");
        assert_eq!(err, ENONEXIST, "a missing file");
        let err = MNT.walk(&root, &["hello", "nope"]).err().expect("past a file");
        assert_eq!(err, ENONEXIST, "past a file");
    }

    #[test]
    fn write_and_read_back() {
        let (_server, root) = mounted();
        let hello = open_file(&root, "hello", ORDWR);
        assert_eq!(MNT.write(&hello, b"goodbye\n", 0).expect("write"), 8, "the write");
        let mut buf = [0u8; 32];
        assert_eq!(MNT.read(&hello, &mut buf, 0).expect("read back"), 10, "the new length");
        assert_eq!(&buf[..10], b"goodbye\nP\n", "the overwritten head");
    }

    #[test]
    fn open_a_directory_for_write_is_refused() {
        let (_server, root) = mounted();
        let sub = MNT.walk(&root, &["sub"]).expect("walk");
        assert_eq!(MNT.open(&sub, OWRITE).err(), Some(EPERM), "a directory for write");
    }

    #[test]
    fn auth_then_attach() {
        let c = conn();
        let mnt = connect(c).expect("connect");
        let afid = auth(&mnt, "").expect("auth");
        assert_ne!(afid, NOFID, "an auth fid");
        let root = attach(&mnt, afid, "").expect("attach with the auth fid");
        assert_eq!(root.qid().kind, QTDIR, "the root");
    }

    #[test]
    fn auth_is_refused_by_mount() {
        let c = conn();
        assert_eq!(
            mount(c, Some(conn()), "").err(),
            Some(Error::Str(ENOTSUP)),
            "an authenticated mount"
        );
    }

    #[test]
    fn bare_attach_is_refused() {
        assert_eq!(MNT.attach("").err(), Some(ENOATTACH), "a bare #M attach");
        assert!(open_name("#M", OREAD, &Pgrp::new()).is_err(), "no #M in the namespace");
    }

    #[test]
    fn close_clunks_the_fid() {
        let (server, root) = mounted();
        let hello = MNT.walk(&root, &["hello"]).expect("walk");
        let fid = hello.fid();
        assert!(server.has_fid(fid), "the fid is open");
        drop(hello);
        assert!(!server.has_fid(fid), "the fid is clunked");
    }
}
