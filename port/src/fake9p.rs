//! A fake 9P server, for host tests of the mount device and the MOUNT
//! syscall: a 9P server over a channel, whose write takes a T-message
//! and queues its R-message, and whose read hands the queued reply
//! back in small pieces.  It serves a fixed tree, and nothing else, and
//! is a test double, not a server: it does not serve directory
//! listings, and its auth accepts anything.  It speaks the same core
//! as the client, so a test that passes here proves the client's
//! frames, not the core's wire format: that is the vendored core's own
//! tests, and the byte-exact frame test in `fcall`.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use jetstream_9p::core as p9;
use jetstream_wireformat::{Data, WireFormat};

use crate::chan::{Chan, OREAD, QTDIR, QTFILE, Qid};
use crate::dev::Dev;
use crate::error::ENOTSUP;
use crate::fcall::{MAXRPC, VERSION9P, qid_to_core};
use crate::mcslock::{Lock, LockNode};
use sys::DMDIR;

/// The most bytes the fake server hands back in one read, so the reply
/// is read in pieces and the read loop is exercised.
const CHUNK: usize = 3;

/// A file in the fake server's tree: its qid, its name, its parent's
/// qid path, its mode, its owner and times, and its contents, which
/// a write or a wstat may change.
struct FakeFile {
    qid: Qid,
    name: String,
    parent: u64,
    mode: u32,
    atime: u32,
    mtime: u32,
    uid: String,
    gid: String,
    muid: String,
    contents: Vec<u8>,
}

/// A file of the tree as it starts: owned by root, its times zero.
fn file(qid: Qid, name: &str, parent: u64, mode: u32, contents: Vec<u8>) -> FakeFile {
    FakeFile {
        qid,
        name: name.into(),
        parent,
        mode,
        atime: 0,
        mtime: 0,
        uid: "root".into(),
        gid: "root".into(),
        muid: "root".into(),
        contents,
    }
}

/// The fake server's tree: a root with a file and a directory, and a
/// file in the directory.
fn tree() -> Vec<FakeFile> {
    vec![
        file(Qid { path: 0, kind: QTDIR }, "", 0, DMDIR | 0o555, vec![]),
        file(Qid { path: 1, kind: QTFILE }, "hello", 0, 0o666, b"hello, 9P\n".to_vec()),
        file(Qid { path: 2, kind: QTDIR }, "sub", 0, DMDIR | 0o555, vec![]),
        file(Qid { path: 3, kind: QTFILE }, "world", 2, 0o666, b"world\n".to_vec()),
    ]
}

/// The fake server's state: its tree, the fids the client has open, the
/// reply bytes waiting for the client to read, and whether it refuses
/// the version handshake, so the client's version error is testable.
/// `next_qid` is the qid path a create hands out, past the tree's.
struct Fake9p {
    files: Vec<FakeFile>,
    fids: Vec<(u32, Qid)>,
    out: Vec<u8>,
    bad_version: bool,
    next_qid: u64,
}

/// The fake server, as a device.  Each test leaks its own, so the tests
/// do not share a server.
pub(crate) struct Fake9pDev {
    state: Lock<Fake9p>,
}

impl Fake9pDev {
    pub(crate) fn new() -> Fake9pDev {
        Fake9pDev {
            state: Lock::new(
                "fake9p",
                Fake9p {
                    files: tree(),
                    fids: Vec::new(),
                    out: Vec::new(),
                    bad_version: false,
                    next_qid: 4,
                },
            ),
        }
    }

    /// A fake server that refuses the version handshake, so a test can
    /// see the client's version error.
    pub(crate) fn new_bad_version() -> Fake9pDev {
        let dev = Self::new();
        let node = LockNode::new();
        dev.state.lock(&node).bad_version = true;
        dev
    }

    /// The reply to `req`, and the fid it leaves open, if any.
    fn reply(req: &p9::Tmessage, state: &mut Fake9p) -> p9::Rmessage {
        match req {
            p9::Tmessage::Version { msize, version } => {
                if state.bad_version || version != VERSION9P {
                    return p9::Rmessage::Error { ename: "unknown version".into() };
                }
                p9::Rmessage::Version {
                    msize: (*msize).min(MAXRPC as u32),
                    version: VERSION9P.into(),
                }
            }
            p9::Tmessage::Auth { afid, .. } => {
                state.fids.push((*afid, Qid { path: 0, kind: QTDIR }));
                p9::Rmessage::Auth { aqid: qid_to_core(&Qid { path: 0, kind: QTDIR }) }
            }
            p9::Tmessage::Attach { fid, .. } => {
                state.fids.push((*fid, Qid { path: 0, kind: QTDIR }));
                p9::Rmessage::Attach { qid: qid_to_core(&Qid { path: 0, kind: QTDIR }) }
            }
            p9::Tmessage::Walk { fid, newfid, wname } => {
                let Some((_, mut qid)) = state.fids.iter().find(|(f, _)| f == fid).copied() else {
                    return p9::Rmessage::Error { ename: "unknown fid".into() };
                };
                let mut qids = Vec::new();
                for name in wname {
                    let Some(file) =
                        state.files.iter().find(|f| f.parent == qid.path && f.name == *name)
                    else {
                        return p9::Rmessage::Error { ename: "file does not exist".into() };
                    };
                    qid = file.qid;
                    qids.push(qid_to_core(&qid));
                }
                state.fids.push((*newfid, qid));
                p9::Rmessage::Walk { qid: qids }
            }
            p9::Tmessage::Open { fid, mode } => {
                let Some((_, qid)) = state.fids.iter().find(|(f, _)| f == fid).copied() else {
                    return p9::Rmessage::Error { ename: "unknown fid".into() };
                };
                if qid.kind == QTDIR && *mode != OREAD as u8 {
                    return p9::Rmessage::Error { ename: "file is a directory".into() };
                }
                p9::Rmessage::Open { qid: qid_to_core(&qid), iounit: 8192 }
            }
            p9::Tmessage::Read { fid, offset, count } => {
                let Some((_, qid)) = state.fids.iter().find(|(f, _)| f == fid).copied() else {
                    return p9::Rmessage::Error { ename: "unknown fid".into() };
                };
                if qid.kind == QTDIR {
                    return p9::Rmessage::Read { data: Data(Vec::new()) };
                }
                let Some(file) = state.files.iter().find(|f| f.qid == qid) else {
                    return p9::Rmessage::Error { ename: "file does not exist".into() };
                };
                let off = (*offset as usize).min(file.contents.len());
                let end = (off + *count as usize).min(file.contents.len());
                p9::Rmessage::Read { data: Data(file.contents[off..end].to_vec()) }
            }
            p9::Tmessage::Write { fid, offset, data } => {
                let Some((_, qid)) = state.fids.iter().find(|(f, _)| f == fid).copied() else {
                    return p9::Rmessage::Error { ename: "unknown fid".into() };
                };
                if qid.kind == QTDIR {
                    return p9::Rmessage::Error { ename: "file is a directory".into() };
                }
                let Some(file) = state.files.iter_mut().find(|f| f.qid == qid) else {
                    return p9::Rmessage::Error { ename: "file does not exist".into() };
                };
                let off = *offset as usize;
                if file.contents.len() < off {
                    file.contents.resize(off, 0);
                }
                let end = off + data.len();
                if file.contents.len() < end {
                    file.contents.resize(end, 0);
                }
                file.contents[off..end].copy_from_slice(&data[..]);
                p9::Rmessage::Write { count: data.len() as u32 }
            }
            p9::Tmessage::Clunk { fid } => {
                state.fids.retain(|(f, _)| f != fid);
                p9::Rmessage::Clunk
            }
            p9::Tmessage::Stat { fid } => {
                let Some((_, qid)) = state.fids.iter().find(|(f, _)| f == fid).copied() else {
                    return p9::Rmessage::Error { ename: "unknown fid".into() };
                };
                let Some(file) = state.files.iter().find(|f| f.qid == qid) else {
                    return p9::Rmessage::Error { ename: "file does not exist".into() };
                };
                p9::Rmessage::Stat {
                    stat: p9::Stat {
                        ty: b'M' as u16,
                        dev: 0,
                        qid: qid_to_core(&file.qid),
                        mode: file.mode,
                        atime: file.atime,
                        mtime: file.mtime,
                        length: file.contents.len() as u64,
                        name: file.name.clone(),
                        uid: file.uid.clone(),
                        gid: file.gid.clone(),
                        muid: file.muid.clone(),
                    },
                }
            }
            p9::Tmessage::Create { fid, name, perm, mode } => {
                let Some((_, qid)) = state.fids.iter().find(|(f, _)| f == fid).copied() else {
                    return p9::Rmessage::Error { ename: "unknown fid".into() };
                };
                if qid.kind != QTDIR {
                    return p9::Rmessage::Error { ename: "not a directory".into() };
                }
                if state.files.iter().any(|f| f.parent == qid.path && f.name == *name) {
                    return p9::Rmessage::Error { ename: "file exists".into() };
                }
                // A create leaves the fid on the created file, opened
                // in the mode, as 9P has it.  The mode is not checked:
                // the client already refused a directory for write.
                let _ = mode;
                let kind = if perm & DMDIR != 0 { QTDIR } else { QTFILE };
                let new_qid = Qid { path: state.next_qid, kind };
                state.next_qid += 1;
                let parent = qid.path;
                state.files.push(file(new_qid, name, parent, *perm, Vec::new()));
                let Some(entry) = state.fids.iter_mut().find(|(f, _)| f == fid) else {
                    return p9::Rmessage::Error { ename: "unknown fid".into() };
                };
                entry.1 = new_qid;
                p9::Rmessage::Create { qid: qid_to_core(&new_qid), iounit: 8192 }
            }
            p9::Tmessage::Remove { fid } => {
                let Some((_, qid)) = state.fids.iter().find(|(f, _)| f == fid).copied() else {
                    return p9::Rmessage::Error { ename: "unknown fid".into() };
                };
                if qid.kind == QTDIR && state.files.iter().any(|f| f.parent == qid.path) {
                    return p9::Rmessage::Error { ename: "directory not empty".into() };
                }
                state.files.retain(|f| f.qid != qid);
                // A remove clunks the fid, as 9P has it.
                state.fids.retain(|(f, _)| f != fid);
                p9::Rmessage::Remove
            }
            p9::Tmessage::Wstat { fid, stat } => {
                let Some((_, qid)) = state.fids.iter().find(|(f, _)| f == fid).copied() else {
                    return p9::Rmessage::Error { ename: "unknown fid".into() };
                };
                let Some(pos) = state.files.iter().position(|f| f.qid == qid) else {
                    return p9::Rmessage::Error { ename: "file does not exist".into() };
                };
                // A rename onto a sibling, or to a name with a slash,
                // is refused before anything is applied, as a real
                // server's dirwstat refuses it.
                if !stat.name.is_empty() && stat.name != state.files[pos].name {
                    if stat.name.contains('/') {
                        return p9::Rmessage::Error { ename: "bad character in file name".into() };
                    }
                    let parent = state.files[pos].parent;
                    if state.files.iter().any(|f| f.parent == parent && f.name == stat.name) {
                        return p9::Rmessage::Error { ename: "file exists".into() };
                    }
                }
                let file = &mut state.files[pos];
                if stat.mode != u32::MAX {
                    // The directory bit is the file's kind, not a
                    // permission a wstat changes.
                    file.mode = (file.mode & DMDIR) | (stat.mode & 0o777);
                }
                if stat.atime != u32::MAX {
                    file.atime = stat.atime;
                }
                if stat.mtime != u32::MAX {
                    file.mtime = stat.mtime;
                }
                if stat.length != u64::MAX && file.qid.kind != QTDIR {
                    file.contents.resize(stat.length as usize, 0);
                }
                if !stat.name.is_empty() {
                    file.name = stat.name.clone();
                }
                if !stat.uid.is_empty() {
                    file.uid = stat.uid.clone();
                }
                if !stat.gid.is_empty() {
                    file.gid = stat.gid.clone();
                }
                if !stat.muid.is_empty() {
                    file.muid = stat.muid.clone();
                }
                p9::Rmessage::Wstat
            }
            _ => p9::Rmessage::Error { ename: "not supported".into() },
        }
    }

    /// Whether `fid` is still open on this server.
    pub(crate) fn has_fid(&self, fid: u32) -> bool {
        let node = LockNode::new();
        let state = self.state.lock(&node);
        state.fids.iter().any(|(f, _)| *f == fid)
    }
}

impl Dev for Fake9pDev {
    fn dc(&self) -> char {
        'F'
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

    /// Hand the queued reply back in small pieces, so the reply is read
    /// in pieces and the read loop is exercised.
    fn read(&self, _c: &Arc<Chan>, buf: &mut [u8], _offset: u64) -> crate::Result<u64> {
        let node = LockNode::new();
        let mut state = self.state.lock(&node);
        let n = buf.len().min(CHUNK).min(state.out.len());
        buf[..n].copy_from_slice(&state.out[..n]);
        state.out.drain(..n);
        Ok(n as u64)
    }

    /// Take a T-message, and queue its R-message for the read.
    fn write(&self, _c: &Arc<Chan>, buf: &[u8], _offset: u64) -> crate::Result<u64> {
        let node = LockNode::new();
        let mut state = self.state.lock(&node);
        let (frame, _) = p9::decode_tframe(buf).map_err(|_| "bad 9P message")?;
        let reply = Self::reply(&frame.msg, &mut state);
        let rframe = p9::Rframe { tag: frame.tag, msg: reply };
        let mut out = alloc::vec![0u8; rframe.byte_size() as usize];
        p9::encode_rframe(&rframe, &mut out).map_err(|_| "bad 9P message")?;
        state.out.extend_from_slice(&out);
        Ok(buf.len() as u64)
    }

    fn close(&self, _c: &Chan) {}
}

/// A fresh fake server, leaked, so a connection's device outlives the
/// test that made it.
pub(crate) fn server() -> &'static Fake9pDev {
    Box::leak(Box::new(Fake9pDev::new()))
}

/// A fresh fake server that refuses the version handshake, leaked, so
/// a connection's device outlives the test that made it.
pub(crate) fn server_bad_version() -> &'static Fake9pDev {
    Box::leak(Box::new(Fake9pDev::new_bad_version()))
}

/// A connection to `server`: a channel on it, opened read-write, as
/// the MOUNT syscall's connection must be.
pub(crate) fn conn_on(server: &'static Fake9pDev) -> Arc<Chan> {
    Chan::opened(server, Qid { path: 0, kind: QTFILE }, crate::chan::ORDWR, 0)
}

/// A connection to a fresh fake server: a channel on it, opened
/// read-write, as the MOUNT syscall's connection must be.
pub(crate) fn conn() -> Arc<Chan> {
    conn_on(server())
}
