//! The 9P server, as Plan 9's exportfs (sys/src/cmd/exportfs): read
//! T-messages from a connection channel, dispatch them on the file
//! tree behind the channel, and write the R-messages back.  The
//! dispatch follows exportfs's X* functions, and the fids map to
//! r9's channels, as the client's mount does in reverse.
//!
//! The loop is single-threaded: the client serialises one RPC at a
//! time, as devmnt's lock does, so there is never a request in flight
//! to flush, and Tflush is answered at once.  The connection is
//! usually a pipe, whose other end the client holds; when it closes,
//! the loop ends cleanly.
//!
//! Authentication: there is none, as exportfs's Xauth says
//! "authentication not required": a Tauth is refused with that
//! string, and an attach carries NOFID, as devmnt's mount does.
//! A Twstat is applied to the served tree through its device's
//! wstat, as exportfs's Xwstat applies it with dirwstat; a tree
//! whose device changes nothing, as the boot tree's does, refuses
//! it with that device's error.

use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;

use jetstream_9p::core as p9;
use jetstream_wireformat::Data;

use crate::chan::{Chan, QTDIR, openmode};
use crate::error::{EHUNGUP, ENOTDIR};
use crate::fcall::{IOHDRSZ, MAXRPC, MAXWELEM, qid_to_core, stat_from_core};

/// The errors the server raises itself, as exportfs's own strings
/// give them: Ebadfid, Edupfid, Eopen, Eversion, and "Too many path
/// elements" from its Xwalk.  The rest are r9's, so the client's
/// error mapping reads them back.
const EBADFID: &str = "Bad fid";
const EDUPFID: &str = "Fid already in use";
const EOPEN: &str = "Fid already opened";
const EVERSION: &str = "Bad 9P2000 version";
const EBADMSIZE: &str = "bad msize";
const EWALK: &str = "Too many path elements";
const ENOTOPEN: &str = "fid not open";
const ENOAUTH: &str = "exportfs: authentication not required";

/// An Rerror carrying `err`.
fn err(err: &str) -> p9::Rmessage {
    p9::Rmessage::Error { ename: err.to_string() }
}

/// An Rmessage for a result, or the Rerror carrying its error.
fn result(r: crate::Result<p9::Rmessage>) -> p9::Rmessage {
    r.unwrap_or_else(err)
}

/// The state of one served connection: the root channel the fids
/// walk from, the negotiated message size, and the fids, as
/// exportfs's Fid table is.  A fid's channel is unopened until a
/// Topen or Tcreate, as the client's mount keeps one.
struct Serve {
    root: Arc<Chan>,
    msize: u32,
    fids: Vec<(u32, Arc<Chan>)>,
}

impl Serve {
    /// The channel for `fid`, or the bad fid.
    fn fid(&self, fid: u32) -> crate::Result<&Arc<Chan>> {
        self.fids.iter().find(|(f, _)| *f == fid).map(|(_, c)| c).ok_or(EBADFID)
    }

    /// The iounit of this connection, as exportfs's is: the
    /// negotiated message size less the header.
    fn iounit(&self) -> u32 {
        self.msize - IOHDRSZ as u32
    }

    /// Dispatch one T-message, as exportfs's fcalls table does.
    fn dispatch(&mut self, msg: p9::Tmessage) -> p9::Rmessage {
        match msg {
            p9::Tmessage::Version { msize, version } => self.version(msize, version),
            p9::Tmessage::Auth { .. } => err(ENOAUTH),
            p9::Tmessage::Attach { fid, .. } => result(self.attach(fid)),
            p9::Tmessage::Flush { .. } => p9::Rmessage::Flush,
            p9::Tmessage::Walk { fid, newfid, wname } => result(self.walk(fid, newfid, &wname)),
            p9::Tmessage::Open { fid, mode } => result(self.open(fid, mode)),
            p9::Tmessage::Create { fid, name, perm, mode } => {
                result(self.create(fid, name, perm, mode))
            }
            p9::Tmessage::Read { fid, offset, count } => result(self.read(fid, offset, count)),
            p9::Tmessage::Write { fid, offset, data } => result(self.write(fid, offset, &data)),
            p9::Tmessage::Clunk { fid } => result(self.clunk(fid)),
            p9::Tmessage::Remove { fid } => result(self.remove(fid)),
            p9::Tmessage::Stat { fid } => result(self.stat(fid)),
            p9::Tmessage::Wstat { fid, stat } => result(self.wstat(fid, stat)),
        }
    }

    /// Negotiate the version, as exportfs's Xversion does: the
    /// message size is clamped to the server's, and anything but
    /// 9P2000 is refused.  A size too small for a header is refused
    /// too, as the iounit would be nothing.
    fn version(&mut self, msize: u32, version: String) -> p9::Rmessage {
        if version != p9::VERSION_9P2000 {
            return err(EVERSION);
        }
        if msize < IOHDRSZ as u32 {
            return err(EBADMSIZE);
        }
        self.msize = msize.min(MAXRPC as u32);
        p9::Rmessage::Version { msize: self.msize, version: p9::VERSION_9P2000.to_string() }
    }

    /// Attach `fid` to the root, as exportfs's Xattach does.  The
    /// auth fid is ignored, as exportfs ignores it: there is no auth
    /// to present, and the client attaches with NOFID.
    fn attach(&mut self, fid: u32) -> crate::Result<p9::Rmessage> {
        if self.fid(fid).is_ok() {
            return Err(EDUPFID);
        }
        let c = Chan::new(self.root.dev(), *self.root.qid());
        let qid = qid_to_core(c.qid());
        self.fids.push((fid, c));
        Ok(p9::Rmessage::Attach { qid })
    }

    /// Walk `fid` through `wname`, as exportfs's Xwalk does: one
    /// element at a time, so a short walk returns the qids walked so
    /// far with no error, as the 9P walk is.  A walk of no names
    /// clones the fid.  A short walk frees the new fid, as exportfs
    /// does, so the client must not use it; a walk of no elements
    /// from the fid itself leaves it where it is.
    fn walk(&mut self, fid: u32, newfid: u32, wname: &[String]) -> crate::Result<p9::Rmessage> {
        let mut c = self.fid(fid)?.clone();
        if newfid != fid && self.fid(newfid).is_ok() {
            return Err(EDUPFID);
        }
        if wname.is_empty() {
            // A walk of no names clones the fid.
            if newfid != fid {
                self.fids.push((newfid, c));
            }
            return Ok(p9::Rmessage::Walk { qid: Vec::new() });
        }
        let mut qids = Vec::new();
        let mut walk_err = None;
        for (i, elem) in wname.iter().enumerate() {
            if i == MAXWELEM {
                walk_err = Some(EWALK);
                break;
            }
            match c.dev().walk(&c, &[elem.as_str()]) {
                Ok(next) => {
                    c = next;
                    qids.push(qid_to_core(c.qid()));
                }
                Err(e) => {
                    walk_err = Some(e);
                    break;
                }
            }
        }
        if qids.is_empty() {
            // Nothing walked: the first element's error, which a
            // non-empty walk always sets.
            return Err(walk_err.expect("a walk that walked nothing has an error"));
        }
        if newfid != fid {
            // A short walk frees the new fid, as exportfs's does: the
            // qids are still returned, with no error.
            if walk_err.is_none() && qids.len() == wname.len() {
                self.fids.push((newfid, c));
            }
        } else if let Some((_, slot)) = self.fids.iter_mut().find(|(f, _)| *f == fid) {
            *slot = c;
        }
        Ok(p9::Rmessage::Walk { qid: qids })
    }

    /// Open `fid` in `mode`, as exportfs's Xopen does through its
    /// slave: the mode reduced to its access, as the client reduces
    /// it before sending, and a fid opened twice refused.
    fn open(&mut self, fid: u32, mode: u8) -> crate::Result<p9::Rmessage> {
        let c = self.fid(fid)?;
        if c.is_open() {
            return Err(EOPEN);
        }
        let opened = c.dev().open(c, openmode(mode as u32)?)?;
        let qid = qid_to_core(opened.qid());
        let iounit = self.iounit();
        if let Some((_, slot)) = self.fids.iter_mut().find(|(f, _)| *f == fid) {
            *slot = opened;
        }
        Ok(p9::Rmessage::Open { qid, iounit })
    }

    /// Create `name` in the directory `fid` is on, as exportfs's
    /// Xcreate does: the created channel replaces the fid's, opened
    /// in `mode` with `perm`.
    fn create(
        &mut self,
        fid: u32,
        name: String,
        perm: u32,
        mode: u8,
    ) -> crate::Result<p9::Rmessage> {
        let c = self.fid(fid)?;
        if c.qid().kind != QTDIR {
            return Err(ENOTDIR);
        }
        let created = c.dev().create(c, &name, openmode(mode as u32)?, perm)?;
        let qid = qid_to_core(created.qid());
        let iounit = self.iounit();
        if let Some((_, slot)) = self.fids.iter_mut().find(|(f, _)| *f == fid) {
            *slot = created;
        }
        Ok(p9::Rmessage::Create { qid, iounit })
    }

    /// Read `count` bytes from `fid` at `offset`, as exportfs's
    /// Xread does: no more than the iounit, from an opened fid.  A
    /// directory's read is its stat records, as the device gives
    /// them.
    fn read(&mut self, fid: u32, offset: u64, count: u32) -> crate::Result<p9::Rmessage> {
        let c = self.fid(fid)?;
        if !c.is_open() {
            return Err(ENOTOPEN);
        }
        let count = count.min(self.iounit()) as usize;
        let mut buf = alloc::vec![0u8; count];
        let n = c.dev().read(c, &mut buf, offset)? as usize;
        buf.truncate(n);
        Ok(p9::Rmessage::Read { data: Data(buf) })
    }

    /// Write `data` to `fid` at `offset`, as exportfs's Xwrite does,
    /// from an opened fid.
    fn write(&mut self, fid: u32, offset: u64, data: &Data) -> crate::Result<p9::Rmessage> {
        let c = self.fid(fid)?;
        if !c.is_open() {
            return Err(ENOTOPEN);
        }
        let n = c.dev().write(c, data, offset)? as u32;
        Ok(p9::Rmessage::Write { count: n })
    }

    /// Forget `fid`, as exportfs's Xclunk does: dropping its channel
    /// closes it.
    fn clunk(&mut self, fid: u32) -> crate::Result<p9::Rmessage> {
        let Some(pos) = self.fids.iter().position(|(f, _)| *f == fid) else {
            return Err(EBADFID);
        };
        self.fids.remove(pos);
        Ok(p9::Rmessage::Clunk)
    }

    /// Remove the file `fid` is on, as exportfs's Xremove does: the
    /// fid is forgotten with it, on success only, as the client's
    /// remove expects.
    fn remove(&mut self, fid: u32) -> crate::Result<p9::Rmessage> {
        let c = self.fid(fid)?.clone();
        c.dev().remove(&c)?;
        let pos = self.fids.iter().position(|(f, _)| *f == fid).expect("the fid is known");
        self.fids.remove(pos);
        Ok(p9::Rmessage::Remove)
    }

    /// Stat the file `fid` is on, as exportfs's Xstat does.
    fn stat(&mut self, fid: u32) -> crate::Result<p9::Rmessage> {
        let c = self.fid(fid)?;
        let (dc, stat) = c.dev().stat(c)?;
        Ok(p9::Rmessage::Stat { stat: stat.to_core(dc) })
    }

    /// Change the properties of the file `fid` is on, as exportfs's
    /// Xwstat does through dirwstat: the record applied by the
    /// served tree's device, or its error.  A rename needs no
    /// cached name updated, as exportfs updates its fid's: a
    /// channel here carries no name, so the fid is on the renamed
    /// file already.
    fn wstat(&mut self, fid: u32, stat: p9::Stat) -> crate::Result<p9::Rmessage> {
        let c = self.fid(fid)?.clone();
        let (_, stat) = stat_from_core(stat)?;
        c.dev().wstat(&c, &stat)?;
        Ok(p9::Rmessage::Wstat)
    }
}

/// Read exactly `buf.len()` bytes from `c`, as devmnt's Conn reads:
/// false at EOF, when the other end closed, and a hangup is the same
/// clean end, as the connection is gone.
fn read_exact(c: &Arc<Chan>, mut buf: &mut [u8]) -> crate::Result<bool> {
    while !buf.is_empty() {
        match c.dev().read(c, buf, 0) {
            Ok(0) => return Ok(false),
            Ok(n) => {
                let n = n as usize;
                buf = &mut buf[n..];
            }
            Err(EHUNGUP) => return Ok(false),
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

/// Write all of `buf` to `c`, as devmnt's Conn writes.
fn write_all(c: &Arc<Chan>, mut buf: &[u8]) -> crate::Result<()> {
    while !buf.is_empty() {
        let n = c.dev().write(c, buf, 0)?;
        if n == 0 {
            return Err("short 9P write");
        }
        buf = &buf[n as usize..];
    }
    Ok(())
}

/// Read one T-message from `conn`, as devmnt's rpc_raw reads an
/// R-message: the 7-byte header first, then the rest of the frame.
/// Ok(None) at EOF, when the other end closed.
fn read_tframe(conn: &Arc<Chan>, buf: &mut [u8; MAXRPC]) -> crate::Result<Option<p9::Tframe>> {
    if !read_exact(conn, &mut buf[..7])? {
        return Ok(None);
    }
    let size = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    if !(7..=MAXRPC).contains(&size) {
        return Err("bad 9P message size");
    }
    if !read_exact(conn, &mut buf[7..size])? {
        return Err("short 9P message");
    }
    let (frame, _) = p9::decode_tframe(&buf[..size]).map_err(|_| "bad 9P message")?;
    Ok(Some(frame))
}

/// Serve the tree behind `root` on the connection `conn`, as
/// exportfs's main loop does: read a T-message, dispatch it, write
/// the R-message back, until the connection closes.  The loop ends
/// cleanly at EOF, and with an error on a bad message or a failed
/// write.
pub fn serve(conn: &Arc<Chan>, root: Arc<Chan>) -> crate::Result<()> {
    let mut state = Serve { root, msize: MAXRPC as u32, fids: Vec::new() };
    let mut buf = [0u8; MAXRPC];
    loop {
        let Some(frame) = read_tframe(conn, &mut buf)? else {
            return Ok(());
        };
        let reply = state.dispatch(frame.msg);
        let frame = p9::Rframe { tag: frame.tag, msg: reply };
        let n = p9::encode_rframe(&frame, &mut buf).map_err(|_| "bad 9P message")?;
        write_all(conn, &buf[..n])?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chan::OREAD;
    use crate::dev::{Dev, open_name};
    use crate::devmnt;
    use crate::devpipe;
    use crate::devroot::{BootFile, init};
    use crate::fcall::NOFID;
    use crate::pgrp::Pgrp;

    static FILES: &[BootFile] =
        &[BootFile { name: "echo", data: b"echo's image" }, BootFile { name: "cat", data: b"cat" }];

    /// A server on the boot tree, with the root attached and fid 0
    /// attached to it.
    fn server() -> Serve {
        init(&FILES);
        let root = devroot_root();
        let mut s = Serve { root, msize: MAXRPC as u32, fids: Vec::new() };
        assert!(matches!(
            s.dispatch(p9::Tmessage::Version { msize: MAXRPC as u32, version: "9P2000".into() }),
            p9::Rmessage::Version { msize, .. } if msize == MAXRPC as u32
        ));
        assert!(matches!(
            s.dispatch(p9::Tmessage::Attach {
                fid: 0,
                afid: NOFID,
                uname: "eve".into(),
                aname: "".into(),
            }),
            p9::Rmessage::Attach { .. }
        ));
        s
    }

    /// The root channel of the boot tree.
    fn devroot_root() -> Arc<Chan> {
        crate::devroot::ROOT.attach("").expect("attach #/")
    }

    /// The error string of an Rerror, or the reply itself.
    fn ename(reply: p9::Rmessage) -> String {
        match reply {
            p9::Rmessage::Error { ename } => ename,
            other => panic!("not an error: {other:?}"),
        }
    }

    /// Walk fid 0 to `names`, on a fresh fid.
    fn walk(s: &mut Serve, newfid: u32, names: &[&str]) -> p9::Rmessage {
        s.dispatch(p9::Tmessage::Walk {
            fid: 0,
            newfid,
            wname: names.iter().map(|n| n.to_string()).collect(),
        })
    }

    #[test]
    fn version_negotiates_and_refuses() {
        let mut s = Serve { root: devroot_root(), msize: MAXRPC as u32, fids: Vec::new() };
        let reply = s.dispatch(p9::Tmessage::Version { msize: 1024, version: "9P2000".into() });
        assert_eq!(
            reply,
            p9::Rmessage::Version { msize: 1024, version: "9P2000".into() },
            "the client's size is kept"
        );
        let reply = s
            .dispatch(p9::Tmessage::Version { msize: MAXRPC as u32 + 1, version: "9P2000".into() });
        assert_eq!(
            reply,
            p9::Rmessage::Version { msize: MAXRPC as u32, version: "9P2000".into() },
            "the size is clamped to the server's"
        );
        assert_eq!(
            ename(s.dispatch(p9::Tmessage::Version { msize: 1024, version: "9P2000.L".into() })),
            "Bad 9P2000 version",
            "anything but 9P2000 is refused"
        );
        assert_eq!(
            ename(s.dispatch(p9::Tmessage::Version { msize: 4, version: "9P2000".into() })),
            "bad msize",
            "a size too small for a header is refused"
        );
    }

    #[test]
    fn auth_is_refused_as_exportfs_refuses_it() {
        let mut s = server();
        assert_eq!(
            ename(s.dispatch(p9::Tmessage::Auth {
                afid: 1,
                uname: "eve".into(),
                aname: "".into(),
            })),
            "exportfs: authentication not required"
        );
    }

    #[test]
    fn attach_refuses_a_fid_in_use() {
        let mut s = server();
        assert_eq!(
            ename(s.dispatch(p9::Tmessage::Attach {
                fid: 0,
                afid: NOFID,
                uname: "eve".into(),
                aname: "".into(),
            })),
            "Fid already in use"
        );
    }

    #[test]
    fn walk_follows_the_tree_and_a_short_walk() {
        let mut s = server();
        let p9::Rmessage::Walk { qid } = walk(&mut s, 1, &["boot"]) else {
            panic!("a walk to boot");
        };
        assert_eq!(qid.len(), 1, "one qid walked");
        assert_eq!(qid[0].path, 0x1000, "boot's qid path");
        let p9::Rmessage::Walk { qid } = walk(&mut s, 2, &["boot", "echo"]) else {
            panic!("a walk to echo");
        };
        assert_eq!(qid.len(), 2, "both elements walked");
        // A walk of no names clones the fid.
        let p9::Rmessage::Walk { qid } = walk(&mut s, 3, &[]) else {
            panic!("a walk of no names");
        };
        assert!(qid.is_empty(), "a clone walks no qids");
        // A short walk returns the qids walked so far, with no error,
        // and frees the new fid, as exportfs's does.
        let p9::Rmessage::Walk { qid } = walk(&mut s, 4, &["boot", "nosuch"]) else {
            panic!("a short walk");
        };
        assert_eq!(qid.len(), 1, "the first element walked");
        assert_eq!(
            ename(s.dispatch(p9::Tmessage::Stat { fid: 4 })),
            "Bad fid",
            "the short walk's fid is freed"
        );
        // A walk that walks nothing is the error.
        assert_eq!(
            ename(walk(&mut s, 5, &["nosuch"])),
            "file does not exist",
            "the backend's error"
        );
        // A walk from an unknown fid, and to a fid in use.
        assert_eq!(
            ename(s.dispatch(p9::Tmessage::Walk { fid: 9, newfid: 6, wname: Vec::new() })),
            "Bad fid"
        );
        assert_eq!(ename(walk(&mut s, 1, &["boot"])), "Fid already in use");
        // A walk of more than sixteen elements stops at sixteen, as
        // exportfs's does: the qids walked so far, with no error, and
        // the new fid is not registered.
        let many: Vec<String> =
            (0..17).map(|i| if i % 2 == 0 { "boot".into() } else { "..".into() }).collect();
        let p9::Rmessage::Walk { qid } =
            s.dispatch(p9::Tmessage::Walk { fid: 0, newfid: 7, wname: many })
        else {
            panic!("a long walk");
        };
        assert_eq!(qid.len(), 16, "sixteen qids at most");
        assert_eq!(
            ename(s.dispatch(p9::Tmessage::Stat { fid: 7 })),
            "Bad fid",
            "the long walk's fid is freed"
        );
    }

    #[test]
    fn open_read_and_stat_a_file() {
        let mut s = server();
        let p9::Rmessage::Walk { .. } = walk(&mut s, 1, &["boot", "echo"]) else {
            panic!("a walk to echo");
        };
        let p9::Rmessage::Open { qid, iounit } = s.dispatch(p9::Tmessage::Open { fid: 1, mode: 0 })
        else {
            panic!("an open");
        };
        assert_eq!(qid.path, 0x1002, "echo's qid path");
        assert_eq!(iounit, MAXRPC as u32 - IOHDRSZ as u32, "the iounit");
        assert_eq!(ename(s.dispatch(p9::Tmessage::Open { fid: 1, mode: 0 })), "Fid already opened");
        let p9::Rmessage::Read { data } =
            s.dispatch(p9::Tmessage::Read { fid: 1, offset: 0, count: 8192 })
        else {
            panic!("a read");
        };
        assert_eq!(data.0, b"echo's image", "the file's bytes");
        let p9::Rmessage::Read { data } =
            s.dispatch(p9::Tmessage::Read { fid: 1, offset: 7, count: 3 })
        else {
            panic!("a read from an offset");
        };
        assert_eq!(data.0, b"ima", "the offset's bytes");
        let p9::Rmessage::Stat { stat } = s.dispatch(p9::Tmessage::Stat { fid: 1 }) else {
            panic!("a stat");
        };
        assert_eq!(stat.name, "echo", "the file's name");
        assert_eq!(stat.mode, 0o555, "a boot file is executable");
        assert_eq!(stat.length, 12, "the file's length");
    }

    #[test]
    fn directory_reads_return_stat_records() {
        let mut s = server();
        let p9::Rmessage::Walk { .. } = walk(&mut s, 1, &["boot"]) else {
            panic!("a walk to boot");
        };
        assert!(matches!(
            s.dispatch(p9::Tmessage::Open { fid: 1, mode: 0 }),
            p9::Rmessage::Open { .. }
        ));
        let p9::Rmessage::Read { data } =
            s.dispatch(p9::Tmessage::Read { fid: 1, offset: 0, count: 8192 })
        else {
            panic!("a directory read");
        };
        let mut names = Vec::new();
        let mut rest = data.0.as_slice();
        while !rest.is_empty() {
            let size = u16::from_le_bytes([rest[0], rest[1]]) as usize + 2;
            let (_, stat) = crate::fcall::Stat::decode(&rest[..size]).expect("a stat record");
            names.push(stat.name);
            rest = &rest[size..];
        }
        assert_eq!(names, ["echo", "cat"], "boot's files, in order");
    }

    #[test]
    fn reads_and_writes_need_an_open_fid() {
        let mut s = server();
        let p9::Rmessage::Walk { .. } = walk(&mut s, 1, &["boot", "echo"]) else {
            panic!("a walk to echo");
        };
        assert_eq!(
            ename(s.dispatch(p9::Tmessage::Read { fid: 1, offset: 0, count: 10 })),
            "fid not open"
        );
        assert_eq!(
            ename(s.dispatch(p9::Tmessage::Write { fid: 1, offset: 0, data: Data(b"x".to_vec()) })),
            "fid not open"
        );
        // A write to a boot file is the backend's error.
        assert!(matches!(
            s.dispatch(p9::Tmessage::Open { fid: 1, mode: 1 }),
            p9::Rmessage::Open { .. }
        ));
        assert_eq!(
            ename(s.dispatch(p9::Tmessage::Write { fid: 1, offset: 0, data: Data(b"x".to_vec()) })),
            "jmk added reentrancy for threads",
            "devroot refuses a write"
        );
    }

    #[test]
    fn create_remove_wstat_and_flush() {
        let mut s = server();
        // devroot creates nothing, so the create is the backend's
        // error; the fid stays, as a failed create leaves it.
        assert_eq!(
            ename(s.dispatch(p9::Tmessage::Create {
                fid: 0,
                name: "new".into(),
                perm: 0o644,
                mode: 2,
            })),
            "not supported"
        );
        let p9::Rmessage::Walk { .. } = walk(&mut s, 1, &["boot", "echo"]) else {
            panic!("a walk to echo");
        };
        assert_eq!(
            ename(s.dispatch(p9::Tmessage::Remove { fid: 1 })),
            "not supported",
            "devroot removes nothing"
        );
        let p9::Rmessage::Stat { stat } = s.dispatch(p9::Tmessage::Stat { fid: 1 }) else {
            panic!("a failed remove leaves the fid");
        };
        assert_eq!(stat.name, "echo", "the fid is still there");
        assert_eq!(
            ename(s.dispatch(p9::Tmessage::Wstat {
                fid: 0,
                stat: p9::Stat {
                    ty: 0,
                    dev: 0,
                    qid: p9::Qid { ty: 0, version: 0, path: 0 },
                    mode: 0,
                    atime: 0,
                    mtime: 0,
                    length: 0,
                    name: String::new(),
                    uid: String::new(),
                    gid: String::new(),
                    muid: String::new(),
                },
            })),
            "not supported",
            "devroot changes nothing"
        );
        assert_eq!(
            ename(s.dispatch(p9::Tmessage::Wstat {
                fid: 9,
                stat: crate::fcall::Stat::unchanged().to_core('M'),
            })),
            "Bad fid",
            "a wstat of no fid"
        );
        assert_eq!(
            s.dispatch(p9::Tmessage::Flush { oldtag: 7 }),
            p9::Rmessage::Flush,
            "nothing is ever in flight to flush"
        );
    }

    #[test]
    fn clunk_forgets_the_fid() {
        let mut s = server();
        assert_eq!(s.dispatch(p9::Tmessage::Clunk { fid: 0 }), p9::Rmessage::Clunk, "a clunk");
        assert_eq!(
            ename(s.dispatch(p9::Tmessage::Stat { fid: 0 })),
            "Bad fid",
            "the fid is forgotten"
        );
        assert_eq!(
            ename(s.dispatch(p9::Tmessage::Clunk { fid: 0 })),
            "Bad fid",
            "a clunk of a forgotten fid"
        );
    }

    /// A pipe's two ends, opened ORDWR, as syspipe makes them.
    fn pipe() -> (Arc<Chan>, Arc<Chan>) {
        let dir = devpipe::PIPE.attach("").expect("attach #|");
        let d0 = devpipe::PIPE.walk(&dir, &["data"]).expect("data");
        let d1 = devpipe::PIPE.walk(&dir, &["data1"]).expect("data1");
        let c0 = devpipe::PIPE.open(&d0, 2).expect("open data");
        let c1 = devpipe::PIPE.open(&d1, 2).expect("open data1");
        (c0, c1)
    }

    #[test]
    fn client_and_server_talk_over_a_pipe() {
        use crate::fake::TEST_CURRENT;
        use crate::proc::init_current;
        // Both threads block in the pipe's queues, so both register a
        // Current to sleep through, as the qio tests do.
        init_current(&TEST_CURRENT);
        init(&FILES);
        let (server_conn, client_conn) = pipe();
        let root = open_name("/bin", OREAD, &Pgrp::new(), &crate::dev::root()).expect("/bin");
        let server_thread = std::thread::spawn(move || {
            init_current(&TEST_CURRENT);
            // The boot files are per test thread, as devroot's are.
            init(&FILES);
            serve(&server_conn, root).expect("the server")
        });
        let mounted = devmnt::mount(client_conn, None, "").expect("a mount");
        // The mounted root is /bin: walk to echo, open it, read it.
        // The walked channel is dropped once the open has its own fid:
        // it holds the mount, so leaving it alive would keep the
        // connection open after the mount's channels are dropped.
        let echo_walked = devmnt::MNT.walk(&mounted, &["echo"]).expect("walk to echo");
        let echo = devmnt::MNT.open(&echo_walked, OREAD).expect("open echo");
        drop(echo_walked);
        let mut buf = [0u8; 100];
        let n = devmnt::MNT.read(&echo, &mut buf, 0).expect("read echo");
        assert_eq!(&buf[..n as usize], b"echo's image", "the file's bytes through the mount");
        // Stat through the mount.
        let (dc, stat) = devmnt::stat(&echo).expect("stat echo");
        assert_eq!(dc, '/', "the device's letter");
        assert_eq!(stat.name, "echo", "the file's name");
        assert_eq!(stat.length, 12, "the file's length");
        // A directory read through the mount.
        let bin = devmnt::MNT.open(&mounted, OREAD).expect("open /bin");
        let mut dirbuf = [0u8; 4096];
        let n = devmnt::MNT.read(&bin, &mut dirbuf, 0).expect("read /bin");
        let mut names = Vec::new();
        let mut rest = &dirbuf[..n as usize];
        while !rest.is_empty() {
            let size = u16::from_le_bytes([rest[0], rest[1]]) as usize + 2;
            let (_, stat) = crate::fcall::Stat::decode(&rest[..size]).expect("a stat record");
            names.push(stat.name);
            rest = &rest[size..];
        }
        assert_eq!(names, ["echo", "cat"], "boot's files through the mount");
        // A missing file, and a create, through the mount: the
        // server's "file does not exist" maps back to ENONEXIST, as
        // the client maps it, and a create carries the server's
        // error string as it stands.
        assert_eq!(
            devmnt::MNT.walk(&mounted, &["nosuch"]).err(),
            Some(crate::error::ENONEXIST),
            "a missing file"
        );
        assert_eq!(
            devmnt::create(&mounted, "new", 2, 0o644).err(),
            Some(crate::error::Error::Msg("not supported".into())),
            "devroot creates nothing"
        );
        // A wstat through the mount is the backend's refusal, read
        // back as its static string.
        let mut stat = crate::fcall::Stat::unchanged();
        stat.mode = 0o600;
        assert_eq!(
            devmnt::MNT.wstat(&echo, &stat).err(),
            Some(crate::error::ENOTSUP),
            "devroot changes nothing"
        );
        // Dropping the mount's channels closes the connection, so the
        // server ends cleanly.
        drop(bin);
        drop(echo);
        drop(mounted);
        server_thread.join().expect("the server thread");
    }

    #[test]
    fn wstat_through_a_mount_applies_to_the_served_tree() {
        use crate::chan::ORDWR;
        use crate::devsrv;
        use crate::fake::TEST_CURRENT;
        use crate::proc::init_current;
        init_current(&TEST_CURRENT);
        let (server_conn, client_conn) = pipe();
        // Serve #s, with a service posted on it: the registry is
        // per test thread, so the service is created in the
        // server's thread, where the served tree reads it.
        let server_thread = std::thread::spawn(move || {
            init_current(&TEST_CURRENT);
            let root = devsrv::SRV.attach("").expect("attach #s");
            let _posted = devsrv::SRV.create(&root, "boot", ORDWR, 0o666).expect("post boot");
            serve(&server_conn, root).expect("the server")
        });
        let mounted = devmnt::mount(client_conn, None, "").expect("a mount");
        let boot = devmnt::MNT.walk(&mounted, &["boot"]).expect("walk to boot");
        // Mode, owner and rename through the mount, applied to
        // the served tree by its device's wstat.
        let mut stat = crate::fcall::Stat::unchanged();
        stat.mode = 0o600;
        stat.uid = "sevki".into();
        stat.name = "root".into();
        devmnt::MNT.wstat(&boot, &stat).expect("a wstat through the mount");
        let (dc, s) = devmnt::stat(&boot).expect("stat, after");
        assert_eq!(dc, 's', "the served device's letter");
        assert_eq!(s.name, "root", "renamed");
        assert_eq!(s.mode, 0o600, "the permission");
        assert_eq!(s.uid, "sevki", "the owner");
        assert_eq!(
            devmnt::MNT.walk(&mounted, &["boot"]).err(),
            Some(crate::error::ENONEXIST),
            "the old name is gone"
        );
        devmnt::MNT.walk(&mounted, &["root"]).expect("the new name walks");
        drop(boot);
        drop(mounted);
        server_thread.join().expect("the server thread");
    }
}
