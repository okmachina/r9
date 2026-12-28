//! The 9P2000 wire format, as Plan 9's sys/include/fcall.h: the
//! messages devmnt speaks over a connection channel.  A message is a
//! little-endian size[4], a type[1] and a tag[2], then its fields; a
//! string is a length[2] and its bytes.
//!
//! The codec is no longer r9's own: it is JetStream's no-std 9P2000
//! core (`jetstream_9p::core`, vendored in `vendor/jetstream` from the
//! `jetstream-9p-no-std` branch, r9 #32 slice 1).  The core owns the
//! message types (`Tmessage`/`Rmessage`), the framing
//! (`encode_tframe`/`decode_rframe`), version negotiation and the
//! session state, all over caller-owned buffers, and speaks 9P2000
//! only.  What stays here is r9's own view of it: the constants that
//! are r9 policy, the qid conversion between the core's `Qid` and
//! r9's, and the `Stat` record, which devproc builds for `/proc`
//! directory reads.  The core's `Stat` is the wire form; this one's
//! `vers` is kept apart from its qid, as r9's `Qid` carries none.

use alloc::string::String;
use alloc::vec::Vec;

use jetstream_9p::core as p9;
use jetstream_wireformat::WireFormat;

use crate::chan::{QTDIR, QTFILE, Qid};

/// The 9P version devmnt asks for, the tag of a message with no tag,
/// and the fid of no file, as Plan 9's VERSION9P, NOTAG and NOFID:
/// re-exported from the core, so there is one definition of each.
pub use p9::{NOFID, NOTAG, VERSION_9P2000 as VERSION9P};

/// The most elements a Twalk names, as Plan 9's MAXWELEM: devmnt
/// walks in chunks of this many, and the core puts no limit on a walk.
pub const MAXWELEM: usize = 16;

/// The size of a 9P header and its largest message, as Plan 9's IOHDRSZ
/// and MAXRPC: a header is size[4] type[1] tag[2], and the largest
/// message is a header plus the 8192 bytes a read or write carries.
/// This is r9's message-size policy: the version handshake offers
/// MAXRPC, and the iounit is the negotiated msize less IOHDRSZ.
pub const IOHDRSZ: usize = 24;
pub const MAXRPC: usize = IOHDRSZ + 8192;

/// The core's qid for r9's, as Plan 9's qid: the type is r9's kind,
/// the version 0, as r9's Qid carries none.
pub fn qid_to_core(qid: &Qid) -> p9::Qid {
    p9::Qid { ty: qid.kind, version: 0, path: qid.path }
}

/// r9's qid for the core's, as Plan 9's qid: the kind is the type, a
/// dir for QTDIR and a file for anything else, as the old codec read
/// one, and the version is dropped, as r9's Qid carries none.
pub fn qid_from_core(qid: p9::Qid) -> Qid {
    Qid { path: qid.path, kind: if qid.ty & QTDIR != 0 { QTDIR } else { QTFILE } }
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
    /// A record that changes nothing, as Plan 9's nulldir leaves a
    /// Dir: every number all ones and every string empty, which a
    /// wstat reads as "leave it as it is".  A caller sets the fields
    /// it means to change.
    pub fn unchanged() -> Stat {
        Stat {
            qid: Qid { path: u64::MAX, kind: u8::MAX },
            vers: u32::MAX,
            mode: u32::MAX,
            atime: u32::MAX,
            mtime: u32::MAX,
            length: u64::MAX,
            name: String::new(),
            uid: String::new(),
            gid: String::new(),
            muid: String::new(),
        }
    }

    /// The core's wire form of the record, as Plan 9's convD2M: the
    /// type is the device's letter, the device 0, and the version
    /// rides in the qid.  The server answers a Tstat with this, where
    /// `encode` answers a directory read with its bytes.
    pub fn to_core(&self, dc: char) -> p9::Stat {
        p9::Stat {
            ty: dc as u16,
            dev: 0,
            qid: p9::Qid { ty: self.qid.kind, version: self.vers, path: self.qid.path },
            mode: self.mode,
            atime: self.atime,
            mtime: self.mtime,
            length: self.length,
            name: self.name.clone(),
            uid: self.uid.clone(),
            gid: self.gid.clone(),
            muid: self.muid.clone(),
        }
    }

    /// Encode the record, as Plan 9's convD2M: the size first, then the
    /// fields, the size filled in last.
    pub fn encode(&self, dc: char) -> Vec<u8> {
        let core_stat = self.to_core(dc);
        let mut buf = alloc::vec![0u8; core_stat.byte_size() as usize];
        let mut out: &mut [u8] = &mut buf;
        core_stat.encode(&mut out).expect("a stat encodes into its own size");
        buf
    }

    /// Decode one record, as Plan 9's convM2D: its size must be the
    /// buffer's.  The type comes back as the device's letter, and the
    /// version apart from the qid.
    pub fn decode(buf: &[u8]) -> crate::Result<(char, Stat)> {
        if buf.len() < 2 {
            return Err("short 9P message");
        }
        let size = u16::from_le_bytes([buf[0], buf[1]]) as usize;
        if size + 2 != buf.len() || size < 39 {
            return Err("bad 9P stat size");
        }
        let mut input: &[u8] = buf;
        let core_stat = p9::Stat::decode(&mut input).map_err(|_| "bad 9P stat")?;
        if !input.is_empty() {
            return Err("trailing bytes in 9P stat");
        }
        stat_from_core(core_stat)
    }
}

/// r9's Stat for the core's, as Stat::decode does from its bytes: the
/// type comes back as the device's letter, and the version apart from
/// the qid, as r9's Qid carries none.
pub fn stat_from_core(stat: p9::Stat) -> crate::Result<(char, Stat)> {
    Ok((
        char::from_u32(stat.ty as u32).ok_or("bad 9P stat device")?,
        Stat {
            qid: qid_from_core(stat.qid),
            vers: stat.qid.version,
            mode: stat.mode,
            atime: stat.atime,
            mtime: stat.mtime,
            length: stat.length,
            name: stat.name,
            uid: stat.uid,
            gid: stat.gid,
            muid: stat.muid,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetstream_9p::core::{Rframe, Rmessage, Tframe, Tmessage};
    use jetstream_wireformat::{Data, io::ErrorKind};

    /// An encode then a decode, which must give the message back.
    fn troundtrip(msg: &Tmessage, tag: u16) {
        let frame = Tframe { tag, msg: msg.clone() };
        let mut buf = [0u8; 256];
        let n = p9::encode_tframe(&frame, &mut buf).expect("encode");
        let (back, used) = p9::decode_tframe(&buf[..n]).expect("decode");
        assert_eq!(used, n, "the whole frame is consumed");
        assert_eq!(back, frame, "{msg:?}");
    }

    /// An encode then a decode, which must give the reply back.
    fn rroundtrip(msg: &Rmessage, tag: u16) {
        let frame = Rframe { tag, msg: msg.clone() };
        let mut buf = [0u8; 256];
        let n = p9::encode_rframe(&frame, &mut buf).expect("encode");
        let (back, used) = p9::decode_rframe(&buf[..n]).expect("decode");
        assert_eq!(used, n, "the whole frame is consumed");
        assert_eq!(back, frame, "{msg:?}");
    }

    #[test]
    fn roundtrips() {
        troundtrip(&Tmessage::Version { msize: 8192, version: VERSION9P.into() }, NOTAG);
        troundtrip(&Tmessage::Auth { afid: 3, uname: "root".into(), aname: "".into() }, 1);
        troundtrip(
            &Tmessage::Attach { fid: 1, afid: NOFID, uname: "root".into(), aname: "".into() },
            2,
        );
        troundtrip(&Tmessage::Walk { fid: 1, newfid: 2, wname: vec!["a".into(), "b".into()] }, 3);
        troundtrip(&Tmessage::Open { fid: 2, mode: 0 }, 4);
        troundtrip(&Tmessage::Create { fid: 2, name: "new".into(), perm: 0o666, mode: 0 }, 5);
        troundtrip(&Tmessage::Read { fid: 2, offset: 0, count: 8192 }, 6);
        troundtrip(&Tmessage::Write { fid: 2, offset: 0, data: Data(b"hello".to_vec()) }, 7);
        troundtrip(&Tmessage::Clunk { fid: 2 }, 8);
        troundtrip(&Tmessage::Remove { fid: 2 }, 9);
        troundtrip(&Tmessage::Stat { fid: 2 }, 10);
        troundtrip(&Tmessage::Wstat { fid: 2, stat: Stat::unchanged().to_core('M') }, 11);
        rroundtrip(&Rmessage::Version { msize: 4096, version: VERSION9P.into() }, NOTAG);
        rroundtrip(&Rmessage::Auth { aqid: p9::Qid::file(7) }, 1);
        rroundtrip(&Rmessage::Attach { qid: p9::Qid::dir(0) }, 2);
        rroundtrip(&Rmessage::Error { ename: "file does not exist".into() }, 2);
        rroundtrip(&Rmessage::Walk { qid: vec![p9::Qid::dir(1), p9::Qid::file(2)] }, 3);
        rroundtrip(&Rmessage::Open { qid: p9::Qid::file(2), iounit: 8192 }, 4);
        rroundtrip(&Rmessage::Create { qid: p9::Qid::file(2), iounit: 8192 }, 5);
        rroundtrip(&Rmessage::Read { data: Data(b"hello".to_vec()) }, 6);
        rroundtrip(&Rmessage::Write { count: 5 }, 7);
        rroundtrip(&Rmessage::Clunk, 8);
        rroundtrip(&Rmessage::Remove, 9);
        rroundtrip(
            &Rmessage::Stat {
                stat: p9::Stat {
                    ty: b'M' as u16,
                    dev: 0,
                    qid: p9::Qid::file(2),
                    mode: 0o666,
                    atime: 0,
                    mtime: 0,
                    length: 5,
                    name: "hello".into(),
                    uid: "root".into(),
                    gid: "root".into(),
                    muid: "root".into(),
                },
            },
            10,
        );
        rroundtrip(&Rmessage::Wstat, 11);
    }

    #[test]
    fn version_encodes_as_plan9_writes_it() {
        // size[4] type[1] tag[2] msize[4] version[2] "9P2000": the
        // bytes convS2M writes for a Tversion.
        let frame = Tframe { tag: NOTAG, msg: p9::client_version(8216) };
        let mut buf = [0u8; 64];
        let n = p9::encode_tframe(&frame, &mut buf).expect("encode");
        assert_eq!(
            &buf[..n],
            [
                19, 0, 0, 0, 100, 0xFF, 0xFF, 0x18, 0x20, 0, 0, 6, 0, b'9', b'P', b'2', b'0', b'0',
                b'0'
            ]
        );
    }

    #[test]
    fn qids_convert() {
        let qid = Qid { path: 42, kind: QTDIR };
        assert_eq!(qid_from_core(qid_to_core(&qid)), qid, "a directory qid");
        let qid = Qid { path: 7, kind: QTFILE };
        assert_eq!(qid_from_core(qid_to_core(&qid)), qid, "a file qid");
        // A server qid with other type bits is a file to r9, as the old
        // codec read one, and its version is dropped.
        let core_qid = p9::Qid { ty: p9::P9_QTAPPEND, version: 9, path: 3 };
        assert_eq!(
            qid_from_core(core_qid),
            Qid { path: 3, kind: QTFILE },
            "other type bits are a file"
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
        assert_eq!(
            p9::decode_rframe(&[]).err().map(|e| e.kind()),
            Some(ErrorKind::UnexpectedEof),
            "empty"
        );
        let frame = Rframe { tag: 1, msg: Rmessage::Clunk };
        let mut buf = [0u8; 64];
        let n = p9::encode_rframe(&frame, &mut buf).expect("encode");
        assert_eq!(
            p9::decode_rframe(&buf[..n - 1]).err().map(|e| e.kind()),
            Some(ErrorKind::UnexpectedEof),
            "a short buffer"
        );
        // A buffer with bytes after the frame: the decoder takes the
        // frame and reports how many it used, so the caller must check
        // the rest, as rpc_raw does by reading exactly the size.
        let (back, used) = p9::decode_rframe(&buf[..n + 1]).expect("decode");
        assert_eq!(back, frame, "the frame");
        assert_eq!(used, n, "the trailing byte is not consumed");
        // An unknown type: the body has no decoder for it.
        let mut buf = [0u8; 64];
        let n = p9::encode_rframe(&frame, &mut buf).expect("encode");
        buf[4] = 200;
        assert_eq!(
            p9::decode_rframe(&buf[..n]).err().map(|e| e.kind()),
            Some(ErrorKind::InvalidData),
            "an unknown type"
        );
        // A message whose size field is larger than its body: the
        // frame's size must match its message.  The buffer holds the
        // claimed size, so the decoder gets that far and then refuses
        // the mismatch.
        let mut buf = [0u8; 64];
        let n = p9::encode_rframe(&frame, &mut buf).expect("encode");
        buf[0] = 8;
        assert_eq!(
            p9::decode_rframe(&buf[..n + 1]).err().map(|e| e.kind()),
            Some(ErrorKind::InvalidData),
            "a size that is not the message's"
        );
    }
}
