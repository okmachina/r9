//! The 9P2000 wire format, as Plan 9's sys/include/fcall.h and
//! lib/9sys/convS2M.c and convM2S.c: the messages devmnt speaks over a
//! connection channel.  A message is a little-endian size[4], a type[1]
//! and a tag[2], then its fields; a string is a length[2] and its bytes.
//! The kernel has no port/fcall.c in this tree, so this is the codec.

use alloc::string::String;
use alloc::vec::Vec;

use crate::chan::{QTDIR, QTFILE, Qid};

/// The 9P version devmnt asks for, as Plan 9's VERSION9P.
pub const VERSION9P: &str = "9P2000";

/// The most elements a Twalk names, as Plan 9's MAXWELEM.
pub const MAXWELEM: usize = 16;

/// The tag of a message with no tag, as Plan 9's NOTAG: Tversion's.
pub const NOTAG: u16 = 0xFFFF;

/// The fid of no file, as Plan 9's NOFID: a channel that is not on a
/// mounted tree carries it.
pub const NOFID: u32 = u32::MAX;

/// The size of a 9P header and its largest message, as Plan 9's IOHDRSZ
/// and MAXRPC: a header is size[4] type[1] tag[2], and the largest
/// message is a header plus the 8192 bytes a read or write carries.
pub const IOHDRSZ: usize = 24;
pub const MAXRPC: usize = IOHDRSZ + 8192;

/// The 9P message types, as Plan 9's fcall.h.
pub const TVERSION: u8 = 100;
pub const RVERSION: u8 = 101;
pub const TAUTH: u8 = 102;
pub const RAUTH: u8 = 103;
pub const TATTACH: u8 = 104;
pub const RATTACH: u8 = 105;
pub const TERROR: u8 = 106;
pub const RERROR: u8 = 107;
pub const TFLUSH: u8 = 108;
pub const RFLUSH: u8 = 109;
pub const TWALK: u8 = 110;
pub const RWALK: u8 = 111;
pub const TOPEN: u8 = 112;
pub const ROPEN: u8 = 113;
pub const TCREATE: u8 = 114;
pub const RCREATE: u8 = 115;
pub const TREAD: u8 = 116;
pub const RREAD: u8 = 117;
pub const TWRITE: u8 = 118;
pub const RWRITE: u8 = 119;
pub const TCLUNK: u8 = 120;
pub const RCLUNK: u8 = 121;
pub const TREMOVE: u8 = 122;
pub const RREMOVE: u8 = 123;
pub const TSTAT: u8 = 124;
pub const RSTAT: u8 = 125;
pub const TWSTAT: u8 = 126;
pub const RWSTAT: u8 = 127;

/// A 9P message, as Plan 9's Fcall, for the messages devmnt speaks:
/// the version and attach handshake, walk, open, read, write and clunk.
/// Tcreate, Tremove, Tstat, Twstat and Tflush are not in: r9 has no
/// create, remove or stat syscall, and no way to interrupt a blocked
/// RPC, so nothing sends them.
#[derive(Clone, Debug, PartialEq)]
pub enum Fcall {
    Tversion {
        msize: u32,
        version: String,
    },
    Rversion {
        msize: u32,
        version: String,
    },
    Tauth {
        afid: u32,
        uname: String,
        aname: String,
    },
    Rauth {
        aqid: Qid,
    },
    Tattach {
        fid: u32,
        afid: u32,
        uname: String,
        aname: String,
    },
    Rattach {
        qid: Qid,
    },
    /// A server's error, as Plan 9's Rerror: its string is the error.
    Rerror {
        ename: String,
    },
    Twalk {
        fid: u32,
        newfid: u32,
        wnames: Vec<String>,
    },
    Rwalk {
        qids: Vec<Qid>,
    },
    Topen {
        fid: u32,
        mode: u8,
    },
    Ropen {
        qid: Qid,
        iounit: u32,
    },
    Tread {
        fid: u32,
        offset: u64,
        count: u32,
    },
    Rread {
        data: Vec<u8>,
    },
    Twrite {
        fid: u32,
        offset: u64,
        data: Vec<u8>,
    },
    Rwrite {
        count: u32,
    },
    Tclunk {
        fid: u32,
    },
    Rclunk,
}

impl Fcall {
    /// The message's type byte.
    pub fn mtype(&self) -> u8 {
        match self {
            Fcall::Tversion { .. } => TVERSION,
            Fcall::Rversion { .. } => RVERSION,
            Fcall::Tauth { .. } => TAUTH,
            Fcall::Rauth { .. } => RAUTH,
            Fcall::Tattach { .. } => TATTACH,
            Fcall::Rattach { .. } => RATTACH,
            Fcall::Rerror { .. } => RERROR,
            Fcall::Twalk { .. } => TWALK,
            Fcall::Rwalk { .. } => RWALK,
            Fcall::Topen { .. } => TOPEN,
            Fcall::Ropen { .. } => ROPEN,
            Fcall::Tread { .. } => TREAD,
            Fcall::Rread { .. } => RREAD,
            Fcall::Twrite { .. } => TWRITE,
            Fcall::Rwrite { .. } => RWRITE,
            Fcall::Tclunk { .. } => TCLUNK,
            Fcall::Rclunk => RCLUNK,
        }
    }

    /// Encode the message with `tag`, as Plan 9's convS2M: size, type,
    /// tag, then the fields, the size filled in last.
    pub fn encode(&self, tag: u16) -> Vec<u8> {
        let mut w = Writer::new();
        w.put_u32(0);
        w.put_u8(self.mtype());
        w.put_u16(tag);
        match self {
            Fcall::Tversion { msize, version } | Fcall::Rversion { msize, version } => {
                w.put_u32(*msize);
                w.put_str(version);
            }
            Fcall::Tauth { afid, uname, aname } => {
                w.put_u32(*afid);
                w.put_str(uname);
                w.put_str(aname);
            }
            Fcall::Rauth { aqid } => w.put_qid(aqid),
            Fcall::Tattach { fid, afid, uname, aname } => {
                w.put_u32(*fid);
                w.put_u32(*afid);
                w.put_str(uname);
                w.put_str(aname);
            }
            Fcall::Rattach { qid } => w.put_qid(qid),
            Fcall::Rerror { ename } => w.put_str(ename),
            Fcall::Twalk { fid, newfid, wnames } => {
                w.put_u32(*fid);
                w.put_u32(*newfid);
                w.put_u16(wnames.len() as u16);
                for name in wnames {
                    w.put_str(name);
                }
            }
            Fcall::Rwalk { qids } => {
                w.put_u16(qids.len() as u16);
                for qid in qids {
                    w.put_qid(qid);
                }
            }
            Fcall::Topen { fid, mode } => {
                w.put_u32(*fid);
                w.put_u8(*mode);
            }
            Fcall::Ropen { qid, iounit } => {
                w.put_qid(qid);
                w.put_u32(*iounit);
            }
            Fcall::Tread { fid, offset, count } => {
                w.put_u32(*fid);
                w.put_u64(*offset);
                w.put_u32(*count);
            }
            Fcall::Rread { data } => {
                w.put_u32(data.len() as u32);
                w.put_bytes(data);
            }
            Fcall::Twrite { fid, offset, data } => {
                w.put_u32(*fid);
                w.put_u64(*offset);
                w.put_u32(data.len() as u32);
                w.put_bytes(data);
            }
            Fcall::Rwrite { count } => w.put_u32(*count),
            Fcall::Tclunk { fid } => w.put_u32(*fid),
            Fcall::Rclunk => {}
        }
        let size = w.buf.len() as u32;
        w.buf[..4].copy_from_slice(&size.to_le_bytes());
        w.buf
    }

    /// Decode a whole message, as Plan 9's convM2S: its size must be the
    /// buffer's, and its type one this module knows.  The tag comes back
    /// with the message, since the caller matches it to the request.
    pub fn decode(buf: &[u8]) -> crate::Result<(u16, Fcall)> {
        let mut r = Reader::new(buf);
        let size = r.get_u32()?;
        if size as usize != buf.len() || size < 7 {
            return Err("bad 9P message size");
        }
        let mtype = r.get_u8()?;
        let tag = r.get_u16()?;
        let call = match mtype {
            TVERSION | RVERSION => {
                let msize = r.get_u32()?;
                let version = r.get_str()?;
                if mtype == TVERSION {
                    Fcall::Tversion { msize, version }
                } else {
                    Fcall::Rversion { msize, version }
                }
            }
            TAUTH => Fcall::Tauth { afid: r.get_u32()?, uname: r.get_str()?, aname: r.get_str()? },
            RAUTH => Fcall::Rauth { aqid: r.get_qid()? },
            TATTACH => Fcall::Tattach {
                fid: r.get_u32()?,
                afid: r.get_u32()?,
                uname: r.get_str()?,
                aname: r.get_str()?,
            },
            RATTACH => Fcall::Rattach { qid: r.get_qid()? },
            RERROR => Fcall::Rerror { ename: r.get_str_lossy()? },
            TWALK => {
                let fid = r.get_u32()?;
                let newfid = r.get_u32()?;
                let nwname = r.get_u16()? as usize;
                if nwname > MAXWELEM {
                    return Err("9P walk names too many");
                }
                let mut wnames = Vec::new();
                for _ in 0..nwname {
                    wnames.push(r.get_str()?);
                }
                Fcall::Twalk { fid, newfid, wnames }
            }
            RWALK => {
                let nqid = r.get_u16()? as usize;
                if nqid > MAXWELEM {
                    return Err("9P walk returns too many qids");
                }
                let mut qids = Vec::new();
                for _ in 0..nqid {
                    qids.push(r.get_qid()?);
                }
                Fcall::Rwalk { qids }
            }
            TOPEN => Fcall::Topen { fid: r.get_u32()?, mode: r.get_u8()? },
            ROPEN => Fcall::Ropen { qid: r.get_qid()?, iounit: r.get_u32()? },
            TREAD => Fcall::Tread { fid: r.get_u32()?, offset: r.get_u64()?, count: r.get_u32()? },
            RREAD => {
                let count = r.get_u32()? as usize;
                Fcall::Rread { data: r.get_bytes(count)?.to_vec() }
            }
            TWRITE => {
                let fid = r.get_u32()?;
                let offset = r.get_u64()?;
                let count = r.get_u32()? as usize;
                Fcall::Twrite { fid, offset, data: r.get_bytes(count)?.to_vec() }
            }
            RWRITE => Fcall::Rwrite { count: r.get_u32()? },
            TCLUNK => Fcall::Tclunk { fid: r.get_u32()? },
            RCLUNK => Fcall::Rclunk,
            _ => return Err("unknown 9P message type"),
        };
        if !r.done() {
            return Err("trailing bytes in 9P message");
        }
        Ok((tag, call))
    }
}

/// A file's stat, as Plan 9's Dir in a 9P stat record (convS2M's
/// convD2M): the size, the type and device, the qid, the mode, the
/// times, the length, and the names.  A directory read returns one
/// record per entry, each prefixed by its size, as Plan 9's
/// devdirread does.  The version is kept apart from the qid, since
/// r9's Qid carries none: 0, except for a /proc file, where it's the
/// pid, as Plan 9's devproc puts it in the qid's version.  The type
/// is the device's letter, and the device 0, as r9 numbers no devices.
#[derive(Clone, Debug, PartialEq)]
pub struct Stat {
    pub qid: Qid,
    pub vers: u32,
    pub mode: u32,
    pub atime: u32,
    pub mtime: u32,
    pub length: u64,
    pub name: String,
    pub uid: String,
    pub gid: String,
    pub muid: String,
}

impl Stat {
    /// Encode the record, as Plan 9's convD2M: the size first, then the
    /// fields, the size filled in last.
    pub fn encode(&self, dc: char) -> Vec<u8> {
        let mut w = Writer::new();
        w.put_u16(0);
        w.put_u16(dc as u16);
        w.put_u32(0);
        w.put_u8(self.qid.kind);
        w.put_u32(self.vers);
        w.put_u64(self.qid.path);
        w.put_u32(self.mode);
        w.put_u32(self.atime);
        w.put_u32(self.mtime);
        w.put_u64(self.length);
        w.put_str(&self.name);
        w.put_str(&self.uid);
        w.put_str(&self.gid);
        w.put_str(&self.muid);
        let size = (w.buf.len() - 2) as u16;
        w.buf[..2].copy_from_slice(&size.to_le_bytes());
        w.buf
    }

    /// Decode one record, as Plan 9's convM2D: its size must be the
    /// buffer's.  The type comes back as the device's letter.
    pub fn decode(buf: &[u8]) -> crate::Result<(char, Stat)> {
        let mut r = Reader::new(buf);
        let size = r.get_u16()? as usize;
        if size + 2 != buf.len() || size < 39 {
            return Err("bad 9P stat size");
        }
        let dc = r.get_u16()?;
        let _dev = r.get_u32()?;
        let (qid, vers) = r.get_qid_vers()?;
        let mode = r.get_u32()?;
        let atime = r.get_u32()?;
        let mtime = r.get_u32()?;
        let length = r.get_u64()?;
        let name = r.get_str()?;
        let uid = r.get_str()?;
        let gid = r.get_str()?;
        let muid = r.get_str()?;
        if !r.done() {
            return Err("trailing bytes in 9P stat");
        }
        Ok((
            char::from_u32(dc as u32).ok_or("bad 9P stat device")?,
            Stat { qid, vers, mode, atime, mtime, length, name, uid, gid, muid },
        ))
    }
}

/// A 9P message being written, as Plan 9's convS2M writes one.
struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    fn new() -> Writer {
        Writer { buf: Vec::new() }
    }

    fn put_u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    fn put_u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn put_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn put_u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn put_str(&mut self, s: &str) {
        self.put_u16(s.len() as u16);
        self.buf.extend_from_slice(s.as_bytes());
    }

    fn put_bytes(&mut self, b: &[u8]) {
        self.buf.extend_from_slice(b);
    }

    /// A qid: its type, its version, and its path, as Plan 9's convS2M
    /// writes one.  The version is 0: r9's Qid carries none, and devmnt
    /// needs none, the cache that used it not being in.
    fn put_qid(&mut self, qid: &Qid) {
        self.put_u8(qid.kind);
        self.put_u32(0);
        self.put_u64(qid.path);
    }
}

/// A 9P message being read, as Plan 9's convM2S reads one.
struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Reader<'a> {
        Reader { buf, pos: 0 }
    }

    fn done(&self) -> bool {
        self.pos == self.buf.len()
    }

    fn get_bytes(&mut self, n: usize) -> crate::Result<&'a [u8]> {
        if self.buf.len() - self.pos < n {
            return Err("short 9P message");
        }
        let b = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(b)
    }

    fn get_u8(&mut self) -> crate::Result<u8> {
        Ok(self.get_bytes(1)?[0])
    }

    fn get_u16(&mut self) -> crate::Result<u16> {
        let b = self.get_bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn get_u32(&mut self) -> crate::Result<u32> {
        let b = self.get_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn get_u64(&mut self) -> crate::Result<u64> {
        let b = self.get_bytes(8)?;
        Ok(u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    }

    fn get_str(&mut self) -> crate::Result<String> {
        let len = self.get_u16()? as usize;
        let b = self.get_bytes(len)?;
        String::from_utf8(b.to_vec()).map_err(|_| "9P string is not UTF-8")
    }

    /// An error string, which a server may write in any bytes: read it
    /// lossily, so the error still reaches the user.
    fn get_str_lossy(&mut self) -> crate::Result<String> {
        let len = self.get_u16()? as usize;
        let b = self.get_bytes(len)?;
        Ok(String::from_utf8_lossy(b).into_owned())
    }

    /// A qid: its type, its version, and its path.  The version is
    /// dropped: r9's Qid carries none, and the kind is the type, a dir
    /// for QTDIR and a file for anything else, as Plan 9's qid type.
    fn get_qid(&mut self) -> crate::Result<Qid> {
        Ok(self.get_qid_vers()?.0)
    }

    /// A qid and its version, as the stat record needs the version a
    /// plain qid drops.
    fn get_qid_vers(&mut self) -> crate::Result<(Qid, u32)> {
        let kind = self.get_u8()?;
        let vers = self.get_u32()?;
        let path = self.get_u64()?;
        Ok((Qid { path, kind: if kind & QTDIR != 0 { QTDIR } else { QTFILE } }, vers))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An encode then a decode, which must give the message back.
    fn roundtrip(call: &Fcall, tag: u16) {
        let buf = call.encode(tag);
        assert_eq!(Fcall::decode(&buf).expect("decode"), (tag, (*call).clone()), "{call:?}");
    }

    #[test]
    fn roundtrips() {
        roundtrip(&Fcall::Tversion { msize: 8192, version: VERSION9P.into() }, NOTAG);
        roundtrip(&Fcall::Rversion { msize: 4096, version: VERSION9P.into() }, NOTAG);
        roundtrip(&Fcall::Tauth { afid: 3, uname: "root".into(), aname: "".into() }, 1);
        roundtrip(&Fcall::Rauth { aqid: Qid { path: 7, kind: QTFILE } }, 1);
        roundtrip(
            &Fcall::Tattach { fid: 1, afid: NOFID, uname: "root".into(), aname: "".into() },
            2,
        );
        roundtrip(&Fcall::Rattach { qid: Qid { path: 0, kind: QTDIR } }, 2);
        roundtrip(&Fcall::Rerror { ename: "file does not exist".into() }, 2);
        roundtrip(&Fcall::Twalk { fid: 1, newfid: 2, wnames: vec!["a".into(), "b".into()] }, 3);
        roundtrip(
            &Fcall::Rwalk {
                qids: vec![Qid { path: 1, kind: QTDIR }, Qid { path: 2, kind: QTFILE }],
            },
            3,
        );
        roundtrip(&Fcall::Topen { fid: 2, mode: 0 }, 4);
        roundtrip(&Fcall::Ropen { qid: Qid { path: 2, kind: QTFILE }, iounit: 8192 }, 4);
        roundtrip(&Fcall::Tread { fid: 2, offset: 0, count: 8192 }, 5);
        roundtrip(&Fcall::Rread { data: b"hello".to_vec() }, 5);
        roundtrip(&Fcall::Twrite { fid: 2, offset: 0, data: b"hello".to_vec() }, 6);
        roundtrip(&Fcall::Rwrite { count: 5 }, 6);
        roundtrip(&Fcall::Tclunk { fid: 2 }, 7);
        roundtrip(&Fcall::Rclunk, 7);
    }

    #[test]
    fn version_encodes_as_plan9_writes_it() {
        // size[4] type[1] tag[2] msize[4] version[2] "9P2000": the
        // bytes convS2M writes for a Tversion.
        let buf = Fcall::Tversion { msize: 8216, version: VERSION9P.into() }.encode(NOTAG);
        assert_eq!(
            buf,
            [
                19, 0, 0, 0, 100, 0xFF, 0xFF, 0x18, 0x20, 0, 0, 6, 0, b'9', b'P', b'2', b'0', b'0',
                b'0'
            ]
        );
    }

    #[test]
    fn stat_roundtrips() {
        let stat = Stat {
            qid: Qid { path: 42, kind: QTDIR },
            vers: 7,
            mode: 0o555 | sys::DMDIR,
            atime: 0,
            mtime: 0,
            length: 0,
            name: "42".into(),
            uid: "eve".into(),
            gid: "eve".into(),
            muid: "eve".into(),
        };
        let buf = stat.encode('p');
        assert_eq!(Stat::decode(&buf).expect("decode"), ('p', stat));
    }

    #[test]
    fn stat_encodes_as_plan9_writes_it() {
        // size[2] type[2] dev[4] qid type[1] vers[4] path[8] mode[4]
        // atime[4] mtime[4] length[8] name[2] uid[2] gid[2] muid[2]:
        // the bytes convD2M writes for a stat of "42", a directory.
        let stat = Stat {
            qid: Qid { path: 42, kind: QTDIR },
            vers: 7,
            mode: 0o555 | sys::DMDIR,
            atime: 0,
            mtime: 0,
            length: 0,
            name: "42".into(),
            uid: "eve".into(),
            gid: "eve".into(),
            muid: "eve".into(),
        };
        let buf = stat.encode('p');
        // 39 fixed bytes after the size, plus 2 per string header, plus
        // the strings' 2 + 3 + 3 + 3 bytes.
        assert_eq!(buf.len(), 2 + 39 + 8 + 11);
        assert_eq!(u16::from_le_bytes([buf[0], buf[1]]) as usize, buf.len() - 2);
        assert_eq!(u16::from_le_bytes([buf[2], buf[3]]), b'p' as u16, "the type");
        assert_eq!(buf[8], QTDIR, "the qid's type");
        assert_eq!(u32::from_le_bytes(buf[9..13].try_into().unwrap()), 7, "the version");
        assert_eq!(u64::from_le_bytes(buf[13..21].try_into().unwrap()), 42, "the path");
        assert_eq!(
            u32::from_le_bytes(buf[21..25].try_into().unwrap()),
            0o555 | sys::DMDIR,
            "the mode"
        );
        assert_eq!(&buf[43..45], b"42", "the name, after its length");
    }

    #[test]
    fn stat_decode_rejects_bad_records() {
        let stat = Stat {
            qid: Qid { path: 1, kind: QTFILE },
            vers: 0,
            mode: 0o444,
            atime: 0,
            mtime: 0,
            length: 0,
            name: "status".into(),
            uid: "eve".into(),
            gid: "eve".into(),
            muid: "eve".into(),
        };
        let buf = stat.encode('p');
        assert_eq!(Stat::decode(&[]).err(), Some("short 9P message"), "empty");
        assert_eq!(
            Stat::decode(&buf[..buf.len() - 1]).err(),
            Some("bad 9P stat size"),
            "a short buffer"
        );
        let mut long = buf.clone();
        long.push(0);
        assert_eq!(Stat::decode(&long).err(), Some("bad 9P stat size"), "a long buffer");
    }

    #[test]
    fn decode_rejects_bad_messages() {
        assert_eq!(Fcall::decode(&[]).err(), Some("short 9P message"), "empty");
        let buf = Fcall::Rclunk.encode(1);
        assert_eq!(
            Fcall::decode(&buf[..buf.len() - 1]).err(),
            Some("bad 9P message size"),
            "a short buffer"
        );
        let mut buf = Fcall::Rclunk.encode(1);
        buf.push(0);
        assert_eq!(Fcall::decode(&buf).err(), Some("bad 9P message size"), "a long buffer");
        let mut buf = Fcall::Rclunk.encode(1);
        buf[4] = 200;
        assert_eq!(Fcall::decode(&buf).err(), Some("unknown 9P message type"), "an unknown type");
        let mut buf = Fcall::Tversion { msize: 8216, version: VERSION9P.into() }.encode(NOTAG);
        buf.push(0);
        assert_eq!(
            Fcall::decode(&buf).err(),
            Some("bad 9P message size"),
            "trailing bytes change the size"
        );
        // A message whose size field is right but with bytes after the
        // fields: the size is the buffer, so this is a bad size instead.
        let mut buf = Fcall::Rclunk.encode(1);
        buf.push(0);
        buf[0] = 8;
        assert_eq!(
            Fcall::decode(&buf).err(),
            Some("trailing bytes in 9P message"),
            "bytes after the fields"
        );
    }
}
