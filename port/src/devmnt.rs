//! The mount device, #M, as Plan 9's port/devmnt.c: it speaks 9P over a
//! connection channel, so a user program can open a 9P connection and
//! mount it, and the MOUNT syscall attaches through it.  A mount is a
//! Mnt, the session over one connection, and every channel on it carries
//! the Mnt and its fid, as Plan 9's Chan carries mchan and fid.
//!
//! The 9P is JetStream's no-std 9P2000 core (`jetstream_9p::core`,
//! vendored in `vendor/jetstream` from the `jetstream-9p-no-std`
//! branch, r9 #32 slice 1), spoken 9P2000 only: the core owns the
//! message types, the framing, the version negotiation and the session
//! state, and r9 keeps only the transport adapter, the mount's lock
//! and the fid bookkeeping around it.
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

use jetstream_9p::core as p9;
use jetstream_wireformat::{
    Data, WireFormat,
    io::{self, Read, Write},
};

use crate::chan::{Chan, OREAD, QTDIR, openmode};
use crate::dev::Dev;
use crate::error::{EEXIST, EHUNGUP, EMOUNT, ENOATTACH, ENONEXIST, ENOTDIR, EPERM, Error};
use crate::fcall::{IOHDRSZ, MAXRPC, MAXWELEM, NOFID, NOTAG, Stat, qid_from_core, stat_from_core};
use crate::mcslock::{Lock, LockNode};
use sys::DMDIR;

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
    /// The RPC lock and the session it guards, as Plan 9's Mnt queue and
    /// reader loop collapsed to one lock: the session is the tag
    /// allocator and the table of live fids, and an RPC holds the lock
    /// from writing its request to reading its reply, so the replies
    /// cannot be confused.
    rpc: Lock<p9::Session>,
    /// The next fid number, as Plan 9's newchan's fid: it increments,
    /// and is never NOFID, which the protocol reserves.  The number is
    /// only the counter; the session's table is the record of which
    /// fids are live.
    next_fid: AtomicU32,
}

impl Mnt {
    /// The next fid, skipping NOFID, and recorded in the session, as
    /// Plan 9's newchan's fid.
    fn alloc_fid(&self) -> u32 {
        let fid = loop {
            let fid = self.next_fid.fetch_add(1, Ordering::Relaxed);
            if fid != NOFID {
                break fid;
            }
        };
        let node = LockNode::new();
        let mut session = self.rpc.lock(&node);
        let recorded = session.alloc_fid(fid);
        debug_assert!(recorded, "a fid is allocated once");
        fid
    }

    /// Forget `fid`, as Plan 9's clunk forgets one: the session's table
    /// drops it, so the fid is no longer live.
    fn free_fid(&self, fid: u32) {
        let node = LockNode::new();
        let mut session = self.rpc.lock(&node);
        session.free_fid(fid);
    }
}

/// The version handshake over `conn`, as Plan 9's mntversion: the
/// Tversion, whose reply negotiates the message size, or the server's
/// error.  This runs before there is a Mnt, so before any RPC can be
/// in flight on the connection, and needs no lock.  A server that
/// answers with an Rerror has its string carried, as the attach path
/// carries one; a server that does not speak 9P2000 is a mount
/// failure, as it was before.
fn version(conn: &Arc<Chan>) -> Result<u32, Error> {
    let req = p9::client_version(MAXRPC as u32);
    let reply = rpc_raw(conn, req, NOTAG)?;
    p9::negotiate_version(MAXRPC as u32, &reply).map(|n| n.msize).map_err(|e| match e {
        p9::VersionError::Server(ename) => Error::Msg(ename),
        p9::VersionError::Protocol(_) => Error::Str(EMOUNT),
    })
}

/// The 9P session over `conn`, as Plan 9's mntversion: the version
/// handshake, then the session, or the server's error.
pub fn connect(conn: Arc<Chan>) -> Result<Arc<Mnt>, Error> {
    let msize = version(&conn)?;
    Ok(Arc::new(Mnt {
        conn,
        msize,
        rpc: Lock::new("mntrpc", p9::Session::new()),
        next_fid: AtomicU32::new(1),
    }))
}

/// The auth fid for `mnt`, as Plan 9's mntauth: the Tauth, which returns
/// the auth fid to pass to the attach.  r9 has no factotum, so this is
/// only the RPC: the auth protocol itself, which factotum runs over an
/// auth channel, is not run, and a mount that needs it is refused.
pub fn auth(mnt: &Arc<Mnt>, aname: &str) -> Result<u32, Error> {
    let afid = mnt.alloc_fid();
    let reply = rpc(mnt, p9::Tmessage::Auth { afid, uname: UNAME.into(), aname: aname.into() })?;
    match reply {
        p9::Rmessage::Auth { .. } => Ok(afid),
        _ => {
            mnt.free_fid(afid);
            Err(EMOUNT.into())
        }
    }
}

/// The root channel of the tree `mnt` serves, as Plan 9's mntattach:
/// the attach, which returns the root's channel, or the server's error.
/// `afid` is the auth fid, or NOFID where there is no auth.
pub fn attach(mnt: &Arc<Mnt>, afid: u32, aname: &str) -> Result<Arc<Chan>, Error> {
    let fid = mnt.alloc_fid();
    let reply =
        rpc(mnt, p9::Tmessage::Attach { fid, afid, uname: UNAME.into(), aname: aname.into() })?;
    match reply {
        p9::Rmessage::Attach { qid } => {
            Ok(Chan::new_mnt(&MNT, qid_from_core(qid), mnt.clone(), fid))
        }
        _ => {
            mnt.free_fid(fid);
            Err(EMOUNT.into())
        }
    }
}

/// Stat the file `c` is on, as Plan 9's mntstat: a Tstat, and the
/// server's stat record with its device's letter, or the server's
/// error.
pub fn stat(c: &Arc<Chan>) -> Result<(char, Stat), Error> {
    let Some(mnt) = c.mnt() else {
        return Err(EMOUNT.into());
    };
    let reply = rpc(mnt, p9::Tmessage::Stat { fid: c.fid() })?;
    match reply {
        p9::Rmessage::Stat { stat } => stat_from_core(stat).map_err(|_| EMOUNT.into()),
        _ => Err(EMOUNT.into()),
    }
}

/// Create `name` in the directory `dir`, and open it in `mode` with
/// `perm`, as Plan 9's mntcreate: a Twalk with no names clones the
/// directory's fid, and a Tcreate on the clone creates and opens the
/// file, or the server's error.  The clone is clunked on a failure,
/// so it does not leak on the server.  A created file is empty, so
/// its length is 0, as a new file's is.
pub fn create(dir: &Arc<Chan>, name: &str, mode: u32, perm: u32) -> Result<Arc<Chan>, Error> {
    let Some(mnt) = dir.mnt() else {
        return Err(EMOUNT.into());
    };
    // The mode as openmode reduces it, as open sends the server: the
    // access, without the flags the channel records separately.
    let mode = openmode(mode)?;
    let fid = mnt.alloc_fid();
    let reply = rpc(mnt, p9::Tmessage::Walk { fid: dir.fid(), newfid: fid, wname: Vec::new() })
        .inspect_err(|_| {
            mnt.free_fid(fid);
        })?;
    match reply {
        p9::Rmessage::Walk { qid } if qid.is_empty() => {}
        _ => {
            mnt.free_fid(fid);
            return Err(EMOUNT.into());
        }
    }
    let reply = rpc(mnt, p9::Tmessage::Create { fid, name: name.into(), perm, mode: mode as u8 })
        .inspect_err(|_| {
        let _ = rpc(mnt, p9::Tmessage::Clunk { fid });
        mnt.free_fid(fid);
    })?;
    match reply {
        p9::Rmessage::Create { qid, .. } => {
            Ok(Chan::opened_mnt(&MNT, qid_from_core(qid), mode, 0, mnt.clone(), fid))
        }
        _ => {
            let _ = rpc(mnt, p9::Tmessage::Clunk { fid });
            mnt.free_fid(fid);
            Err(EMOUNT.into())
        }
    }
}

/// Remove the file `c` is on, as Plan 9's mntremove: a Tremove, or the
/// server's error.  A Tremove clunks the fid on the server, so it is
/// no longer live here either: a later close must not clunk it again.
pub fn remove(c: &Arc<Chan>) -> Result<(), Error> {
    let Some(mnt) = c.mnt() else {
        return Err(EMOUNT.into());
    };
    let reply = rpc(mnt, p9::Tmessage::Remove { fid: c.fid() })?;
    match reply {
        p9::Rmessage::Remove => {
            mnt.free_fid(c.fid());
            Ok(())
        }
        _ => Err(EMOUNT.into()),
    }
}

/// Change the properties of the file `c` is on to `stat`'s, as Plan
/// 9's mntwstat: a Twstat carrying the record, or the server's
/// error.  The record goes as it stands, its type the mount's
/// letter, as mntwstat sends the caller's bytes unchanged: the
/// fields a wstat does not apply are the server's to ignore.
pub fn wstat(c: &Arc<Chan>, stat: &Stat) -> Result<(), Error> {
    let Some(mnt) = c.mnt() else {
        return Err(EMOUNT.into());
    };
    let reply = rpc(mnt, p9::Tmessage::Wstat { fid: c.fid(), stat: stat.to_core('M') })?;
    match reply {
        p9::Rmessage::Wstat => Ok(()),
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
/// RPC is in flight and the reply is this request's, and the tag comes
/// from the session the lock guards.
fn rpc(mnt: &Arc<Mnt>, req: p9::Tmessage) -> Result<p9::Rmessage, Error> {
    let node = LockNode::new();
    let mut session = mnt.rpc.lock(&node);
    let tag = session.next_tag();
    rpc_raw(&mnt.conn, req, tag)
}

/// One RPC over `conn`, without a Mnt: write the request with `tag`,
/// read the reply, and check it is the request's answer, or the
/// server's error.  The version handshake uses this, before there is
/// a Mnt to lock.
fn rpc_raw(conn: &Arc<Chan>, req: p9::Tmessage, tag: u16) -> Result<p9::Rmessage, Error> {
    let mtype = req.msg_type();
    let frame = p9::Tframe { tag, msg: req };
    let mut buf = alloc::vec![0u8; frame.byte_size() as usize];
    p9::encode_tframe(&frame, &mut buf).map_err(|_| Error::Str(EMOUNT))?;
    let mut conn = Conn(conn);
    conn.write_all(&buf).map_err(io_to_error)?;
    let mut head = [0u8; 7];
    conn.read_exact(&mut head).map_err(io_to_error)?;
    let size = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
    if !(7..=MAXRPC).contains(&size) {
        return Err(EMOUNT.into());
    }
    let mut msg = alloc::vec![0; size];
    msg[..7].copy_from_slice(&head);
    conn.read_exact(&mut msg[7..]).map_err(io_to_error)?;
    let (frame, _) = p9::decode_rframe(&msg).map_err(|_| Error::Str(EMOUNT))?;
    if frame.tag != tag {
        return Err(EMOUNT.into());
    }
    match frame.msg {
        p9::Rmessage::Error { ename } => Err(Error::Msg(ename)),
        _ if frame.msg.msg_type() != mtype + 1 => Err(EMOUNT.into()),
        _ => Ok(frame.msg),
    }
}

/// A transport error as the RPC's error: a closed connection is a
/// hangup, as the old read and write loops reported one, and anything
/// else is a mount failure.  The device's own error string does not
/// survive the core's I/O error, which carries only its kind.
fn io_to_error(e: io::Error) -> Error {
    match e.kind() {
        io::ErrorKind::UnexpectedEof => Error::Str(EHUNGUP),
        _ => Error::Str(EMOUNT),
    }
}

/// The 9P connection as the core's transport: a channel that the core's
/// `io::{Read, Write}` read and write whole buffers from, as Plan 9's
/// mountio reads and writes a request and its reply.  A device read or
/// write may take less than asked, so each loops until the buffer is
/// full or gone, or the connection breaks.  The read sleeps while the
/// queue is empty, so a blocked RPC yields the CPU and the server can
/// run.
struct Conn<'a>(&'a Arc<Chan>);

impl io::Read for Conn<'_> {
    fn read_exact(&mut self, buf: &mut [u8]) -> io::Result<()> {
        let mut have = 0;
        while have < buf.len() {
            match self.0.dev().read(self.0, &mut buf[have..], 0) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "9P connection closed",
                    ));
                }
                Ok(n) => have += n as usize,
                Err(e) => return Err(io::Error::new(io::ErrorKind::Other, e)),
            }
        }
        Ok(())
    }
}

impl io::Write for Conn<'_> {
    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        let mut have = 0;
        while have < buf.len() {
            match self.0.dev().write(self.0, &buf[have..], 0) {
                Ok(0) => {
                    return Err(io::Error::new(io::ErrorKind::WriteZero, "9P connection closed"));
                }
                Ok(n) => have += n as usize,
                Err(e) => return Err(io::Error::new(io::ErrorKind::Other, e)),
            }
        }
        Ok(())
    }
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
            "file exists" => EEXIST,
            "permission denied" => EPERM,
            "not a directory" => ENOTDIR,
            "file is a directory" => crate::error::EISDIR,
            "i/o on hungup channel" => EHUNGUP,
            "not supported" => crate::error::ENOTSUP,
            "bad character in file name" => crate::error::EBADCHAR,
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
            let wname: Vec<String> = chunk.iter().map(|e| String::from(*e)).collect();
            let reply = rpc(mnt, p9::Tmessage::Walk { fid, newfid, wname }).map_err(dev_err)?;
            let qids = match reply {
                p9::Rmessage::Walk { qid } => qid,
                _ => return Err(EMOUNT),
            };
            if qids.len() != chunk.len() {
                // A short walk: the server walked some elements, then
                // stopped, so the new fid is walked partway and is
                // clunked, and the element does not exist.
                let _ = rpc(mnt, p9::Tmessage::Clunk { fid: newfid });
                mnt.free_fid(newfid);
                for fid in walked {
                    let _ = rpc(mnt, p9::Tmessage::Clunk { fid });
                    mnt.free_fid(fid);
                }
                return Err(ENONEXIST);
            }
            // The fid this chunk walked from is spent, unless it is the
            // channel's own, which the caller still owns.
            if fid != c.fid() {
                walked.push(fid);
            }
            fid = newfid;
            qid = qid_from_core(*qids.last().expect("a chunk walked at least one"));
        }
        for fid in walked {
            let _ = rpc(mnt, p9::Tmessage::Clunk { fid });
            mnt.free_fid(fid);
        }
        Ok(Chan::new_mnt(&MNT, qid, mnt.clone(), fid))
    }

    /// Open `c`, as Plan 9's mntopen: a Topen, and the opened channel.
    /// The length comes from a stat of the opened file, so a seek to
    /// its end lands where its bytes end, and a `>>` redirect appends
    /// after them.  A stat that fails leaves the length 0, as it was:
    /// the open already succeeded, and a missing length is not a
    /// failed open.  The server checks the permission, as there is no
    /// local mode to check against, but a directory opened for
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
        let reply = rpc(mnt, p9::Tmessage::Walk { fid: c.fid(), newfid: fid, wname: Vec::new() })
            .map_err(dev_err)?;
        match reply {
            p9::Rmessage::Walk { qid } if qid.is_empty() => {}
            _ => {
                mnt.free_fid(fid);
                return Err(EMOUNT);
            }
        }
        let reply = rpc(mnt, p9::Tmessage::Open { fid, mode: mode as u8 }).map_err(|e| {
            let err = dev_err(e);
            let _ = rpc(mnt, p9::Tmessage::Clunk { fid });
            mnt.free_fid(fid);
            err
        })?;
        match reply {
            p9::Rmessage::Open { .. } => {}
            _ => {
                let _ = rpc(mnt, p9::Tmessage::Clunk { fid });
                mnt.free_fid(fid);
                return Err(EMOUNT);
            }
        }
        let length = match rpc(mnt, p9::Tmessage::Stat { fid }) {
            Ok(p9::Rmessage::Stat { stat }) => {
                stat_from_core(stat).map(|(_, s)| s.length).unwrap_or(0)
            }
            _ => 0,
        };
        Ok(Chan::opened_mnt(&MNT, *c.qid(), mode, length, mnt.clone(), fid))
    }

    /// Stat the file `c` is on, as Plan 9's mntstat, and create `name`
    /// in the directory `c` and remove the file `c` is on, as Plan 9's
    /// mntcreate and mntremove: the client ops above, with the server's
    /// error carried as the device's.  A directory is created only for
    /// read, as an open of one is.
    fn stat(&self, c: &Arc<Chan>) -> crate::Result<(char, Stat)> {
        stat(c).map_err(dev_err)
    }

    fn create(&self, c: &Arc<Chan>, name: &str, mode: u32, perm: u32) -> crate::Result<Arc<Chan>> {
        if c.qid().kind != QTDIR {
            return Err(ENOTDIR);
        }
        if perm & DMDIR != 0 && openmode(mode)? != OREAD {
            return Err(EPERM);
        }
        create(c, name, mode, perm).map_err(dev_err)
    }

    fn remove(&self, c: &Arc<Chan>) -> crate::Result<()> {
        remove(c).map_err(dev_err)
    }

    fn wstat(&self, c: &Arc<Chan>, stat: &Stat) -> crate::Result<()> {
        wstat(c, stat).map_err(dev_err)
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
                rpc(mnt, p9::Tmessage::Read { fid: c.fid(), offset: offset + have as u64, count })
                    .map_err(dev_err)?;
            let data = match reply {
                p9::Rmessage::Read { data } => data,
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
                p9::Tmessage::Write {
                    fid: c.fid(),
                    offset: offset + have as u64,
                    data: Data(buf[have..have + n].to_vec()),
                },
            )
            .map_err(dev_err)?;
            let count = match reply {
                p9::Rmessage::Write { count } => count as usize,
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
    /// going away anyway, and the connection may already be gone.  Only
    /// a fid the session still holds is clunked: a remove clunks its
    /// fid on the server and drops it from the session, so a channel
    /// dropped after its file was removed has nothing left to clunk.
    fn close(&self, c: &Chan) {
        if let Some(mnt) = c.mnt()
            && c.fid() != NOFID
        {
            let node = LockNode::new();
            if !mnt.rpc.lock(&node).has_fid(c.fid()) {
                return;
            }
            let _ = rpc(mnt, p9::Tmessage::Clunk { fid: c.fid() });
            mnt.free_fid(c.fid());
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
    use crate::fake9p::{conn, conn_on, server, server_bad_version};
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
    fn stat_a_file_and_a_directory() {
        let (_server, root) = mounted();
        let (dc, stat) = MNT.stat(&root).expect("stat the root");
        assert_eq!(dc, 'M', "the mount's device");
        assert_eq!(stat.qid.kind, QTDIR, "the root is a directory");
        assert_eq!(stat.name, "", "the root's name");
        assert_eq!(stat.length, 0, "a directory's length");
        let hello = MNT.walk(&root, &["hello"]).expect("walk");
        let (dc, stat) = MNT.stat(&hello).expect("stat the file");
        assert_eq!(dc, 'M', "the mount's device");
        assert_eq!(stat.qid.path, 1, "the file");
        assert_eq!(stat.name, "hello", "its name");
        assert_eq!(stat.length, 10, "its length");
        assert_eq!(stat.mode, 0o666, "its mode");
        assert_eq!(stat.uid, "root", "its owner");
    }

    #[test]
    fn open_records_the_length() {
        let (_server, root) = mounted();
        let hello = open_file(&root, "hello", OREAD);
        assert_eq!(hello.length(), 10, "the file's length, from its stat");
        let sub = open_file(&root, "sub", OREAD);
        assert_eq!(sub.length(), 0, "a directory's length");
    }

    #[test]
    fn create_write_read_and_stat() {
        let (_server, root) = mounted();
        let new = MNT.create(&root, "new", ORDWR, 0o666).expect("create");
        assert_eq!(new.length(), 0, "a new file is empty");
        assert_eq!(MNT.write(&new, b"hi\n", 0).expect("write"), 3, "the write");
        let mut buf = [0u8; 32];
        assert_eq!(MNT.read(&new, &mut buf, 0).expect("read back"), 3, "the new length");
        assert_eq!(&buf[..3], b"hi\n", "the written bytes");
        let (dc, stat) = MNT.stat(&new).expect("stat the created file");
        assert_eq!((dc, stat.length), ('M', 3), "the stat follows the write");
        // Creating it again fails, and the error names the collision.
        assert_eq!(
            MNT.create(&root, "new", ORDWR, 0o666).err(),
            Some(EEXIST),
            "a file that is already there"
        );
    }

    #[test]
    fn create_a_directory_and_a_file_in_it() {
        let (_server, root) = mounted();
        let dir = MNT.create(&root, "newdir", OREAD, DMDIR | 0o555).expect("create a directory");
        assert_eq!(dir.qid().kind, QTDIR, "a directory");
        let (_dc, stat) = MNT.stat(&dir).expect("stat the directory");
        assert_ne!(stat.mode & DMDIR, 0, "its mode carries DMDIR");
        // A directory opened for write is refused, as an open of one is.
        assert_eq!(
            MNT.create(&root, "otherdir", OWRITE, DMDIR | 0o555).err(),
            Some(EPERM),
            "a directory for write"
        );
        // A file in the new directory, through the created channel.
        let inner = MNT.create(&dir, "inner", OREAD, 0o666).expect("create inside");
        assert_eq!(inner.qid().kind, QTFILE, "a file");
        assert!(MNT.walk(&root, &["newdir", "inner"]).is_ok(), "the file, by walk");
    }

    #[test]
    fn remove_a_file() {
        let (server, root) = mounted();
        let new = MNT.create(&root, "gone", ORDWR, 0o666).expect("create");
        let gone = MNT.walk(&root, &["gone"]).expect("walk");
        let fid = gone.fid();
        assert!(server.has_fid(fid), "the fid is open");
        MNT.remove(&gone).expect("remove");
        assert!(!server.has_fid(fid), "the fid is gone with the file");
        assert_eq!(MNT.walk(&root, &["gone"]).err(), Some(ENONEXIST), "the file is gone");
        assert!(MNT.stat(&gone).is_err(), "no stat of a removed file");
        // Dropping the removed channel does not clunk anything: the
        // remove already took its fid.
        drop(gone);
        drop(new);
        // A directory with a file in it is not removed.
        let sub = MNT.walk(&root, &["sub"]).expect("walk");
        assert!(MNT.remove(&sub).is_err(), "a directory that is not empty");
    }

    #[test]
    fn wstat_a_file() {
        let (_server, root) = mounted();
        let hello = MNT.walk(&root, &["hello"]).expect("walk");
        // Mode, owner, times and length apply, and stat shows them.
        let mut stat = Stat::unchanged();
        stat.mode = 0o600;
        stat.uid = "sevki".into();
        stat.mtime = 42;
        stat.length = 5;
        MNT.wstat(&hello, &stat).expect("a wstat");
        let (_, s) = MNT.stat(&hello).expect("stat, after");
        assert_eq!(s.mode, 0o600, "the mode");
        assert_eq!(s.uid, "sevki", "the owner");
        assert_eq!(s.mtime, 42, "the mtime");
        assert_eq!(s.length, 5, "truncated");
        assert_eq!(s.name, "hello", "the name, unchanged");
        // A rename moves it: the old name is gone, the new walks,
        // and the fid is on the renamed file.
        let mut stat = Stat::unchanged();
        stat.name = "greeting".into();
        MNT.wstat(&hello, &stat).expect("a rename");
        assert_eq!(MNT.walk(&root, &["hello"]).err(), Some(ENONEXIST), "the old name");
        MNT.walk(&root, &["greeting"]).expect("the new name");
        let (_, s) = MNT.stat(&hello).expect("stat, renamed");
        assert_eq!(s.name, "greeting", "the fid follows the rename");
        // A rename onto a sibling, or to a name with a slash, is
        // the server's error, read back as its static string.
        let mut stat = Stat::unchanged();
        stat.name = "sub".into();
        assert_eq!(MNT.wstat(&hello, &stat).err(), Some(EEXIST), "onto a sibling");
        stat.name = "a/b".into();
        assert_eq!(
            MNT.wstat(&hello, &stat).err(),
            Some(crate::error::EBADCHAR),
            "a slash in the name"
        );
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
        assert!(
            open_name("#M", OREAD, &Pgrp::new(), &crate::dev::root()).is_err(),
            "no #M in the namespace"
        );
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

    #[test]
    fn session_tracks_live_fids() {
        let (_server, root) = mounted();
        let mnt = root.mnt().expect("a mount");
        let node = LockNode::new();
        assert!(mnt.rpc.lock(&node).has_fid(root.fid()), "the root fid is live");
        let hello = MNT.walk(&root, &["hello"]).expect("walk");
        assert!(mnt.rpc.lock(&node).has_fid(hello.fid()), "the walked fid is live");
        let fid = hello.fid();
        drop(hello);
        assert!(!mnt.rpc.lock(&node).has_fid(fid), "the clunked fid is gone");
    }

    #[test]
    fn version_refused_by_server() {
        let c = conn_on(server_bad_version());
        assert_eq!(
            connect(c).err(),
            Some(Error::Msg("unknown version".into())),
            "the server's refusal reaches the caller"
        );
    }
}
