//! A directory's entries, as Plan 9's dirread parses the 9P stat
//! records a directory read returns: each record a name and a mode,
//! the directory bit of which says whether it's a directory.  Pure,
//! so it's tested on the host.  A record is read as Plan 9's
//! convM2D reads it: a size, then the type, dev, qid, mode, times,
//! length, and the name, uid, gid and muid strings.

use alloc::vec::Vec;

use sys::DMDIR;

/// One entry of a directory: its name, and whether it's a directory.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry<'a> {
    pub name: &'a [u8],
    pub is_dir: bool,
}

/// A reader of the fields of a stat record, as Plan 9's convM2D
/// walks one, refusing a record that runs short.
struct Reader<'a> {
    buf: &'a [u8],
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf }
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.buf.len() < n {
            return None;
        }
        let (take, rest) = self.buf.split_at(n);
        self.buf = rest;
        Some(take)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn u64(&mut self) -> Option<u64> {
        self.take(8).map(|b| u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
    }

    fn str(&mut self) -> Option<&'a [u8]> {
        let len = self.u16()? as usize;
        self.take(len)
    }
}

/// One entry from a stat record, or None for a record that runs
/// short, as a short read ends a directory listing.
fn parse_record(record: &[u8]) -> Option<(Entry<'_>, u64)> {
    let mut r = Reader::new(record);
    let _type = r.u16()?;
    let _dev = r.u32()?;
    let _qid_type = r.u8()?;
    let _vers = r.u32()?;
    let _path = r.u64()?;
    let mode = r.u32()?;
    let _atime = r.u32()?;
    let _mtime = r.u32()?;
    let length = r.u64()?;
    let name = r.str()?;
    let _uid = r.str()?;
    let _gid = r.str()?;
    let _muid = r.str()?;
    Some((Entry { name, is_dir: mode & DMDIR != 0 }, length))
}

/// The fields of one complete stat record that a POSIX-shaped
/// struct stat carries (#179, for LibCore): mode with its directory
/// bit, length, access/modify times, and the qid path as inode.
/// The record's type field is the serving device's letter, as
/// Plan 9's Dir.type: it is what tells a seekable regular tree
/// (the boot tree '/', the environment 'e') from a device whose
/// reads may block ('c', '|', 'p', …), which the mode alone
/// cannot, as r9 has no DMDEVICE bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatFields {
    pub mode: u32,
    pub length: u64,
    pub atime: u32,
    pub mtime: u32,
    pub qid_path: u64,
    pub dev: u16,
}

/// Parse one complete stat record (size prefix included), or None
/// for a record that runs short or has trailing bytes.
pub fn stat_fields(buf: &[u8]) -> Option<StatFields> {
    let size = u16::from_le_bytes(buf.get(..2)?.try_into().ok()?) as usize;
    if size + 2 != buf.len() {
        return None;
    }
    let mut r = Reader::new(&buf[2..]);
    let dev = r.u16()?;
    let _dev_no = r.u32()?;
    let _qid_type = r.u8()?;
    let _vers = r.u32()?;
    let qid_path = r.u64()?;
    let mode = r.u32()?;
    let atime = r.u32()?;
    let mtime = r.u32()?;
    let length = r.u64()?;
    let _name = r.str()?;
    let _uid = r.str()?;
    let _gid = r.str()?;
    let _muid = r.str()?;
    Some(StatFields { mode, length, atime, mtime, qid_path, dev })
}

/// Read the current file length from one complete native fstat record.
/// The channel's cached open-time length may be stale after writes.
pub fn stat_length(buf: &[u8]) -> Option<u64> {
    let size = u16::from_le_bytes(buf.get(..2)?.try_into().ok()?) as usize;
    if size + 2 != buf.len() {
        return None;
    }
    let (entry, length) = parse_record(&buf[2..])?;
    (!entry.is_dir).then_some(length)
}

/// A stat record that changes nothing but the mode, as Plan 9's
/// nulldir leaves a Dir for dirwstat: every other number all ones
/// and every string empty, which a wstat reads as "leave it as it
/// is".  The record is the size, then the fields convD2M writes.
pub fn nulldir(mode: u32) -> Vec<u8> {
    nulldir_record(Some(mode), None)
}

/// A stat record that changes nothing but the length, for
/// ftruncate through fwstat (#179): nulldir's shape with the mode
/// left alone and the length set.
pub fn nulldir_length(length: u64) -> Vec<u8> {
    nulldir_record(None, Some(length))
}

fn nulldir_record(mode: Option<u32>, length: Option<u64>) -> Vec<u8> {
    let mut buf = Vec::new();
    let put_u16 = |buf: &mut Vec<u8>, v: u16| buf.extend_from_slice(&v.to_le_bytes());
    let put_u32 = |buf: &mut Vec<u8>, v: u32| buf.extend_from_slice(&v.to_le_bytes());
    let put_u64 = |buf: &mut Vec<u8>, v: u64| buf.extend_from_slice(&v.to_le_bytes());
    put_u16(&mut buf, 0);
    put_u16(&mut buf, u16::MAX);
    put_u32(&mut buf, u32::MAX);
    buf.push(u8::MAX);
    put_u32(&mut buf, u32::MAX);
    put_u64(&mut buf, u64::MAX);
    put_u32(&mut buf, mode.unwrap_or(u32::MAX));
    put_u32(&mut buf, u32::MAX);
    put_u32(&mut buf, u32::MAX);
    put_u64(&mut buf, length.unwrap_or(u64::MAX));
    for _ in 0..4 {
        put_u16(&mut buf, 0);
    }
    let size = (buf.len() - 2) as u16;
    buf[..2].copy_from_slice(&size.to_le_bytes());
    buf
}

/// The entries a directory read of `buf` holds, as 9P stat records:
/// each record its size and its fields, the next after it.  A
/// truncated record ends the list, as a short read does.
pub fn entries(buf: &[u8]) -> Vec<Entry<'_>> {
    let mut out = Vec::new();
    let mut rest = buf;
    while rest.len() >= 2 {
        let size = u16::from_le_bytes([rest[0], rest[1]]) as usize;
        if size == 0 || rest.len() < 2 + size {
            break;
        }
        if let Some((entry, _)) = parse_record(&rest[2..2 + size]) {
            out.push(entry);
        }
        rest = &rest[2 + size..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_size_is_current_file_length() {
        let mut buf = record("file", 0o666);
        buf[33..41].copy_from_slice(&12345_u64.to_le_bytes());
        assert_eq!(stat_length(&buf), Some(12345));
        assert_eq!(stat_length(&buf[..buf.len() - 1]), None);
        assert_eq!(stat_length(&record("dir", DMDIR)), None);
    }

    #[test]
    fn stat_fields_parse_mode_length_times_qid() {
        let mut buf = record("file", DMDIR | 0o755);
        // qid path at 13..21, mode 21..25, atime 25..29, mtime 29..33, length 33..41
        // (record layout: size, type, dev, qid type/vers/path, mode, ...).
        buf[13..21].copy_from_slice(&77_u64.to_le_bytes());
        buf[25..29].copy_from_slice(&100_u32.to_le_bytes());
        buf[29..33].copy_from_slice(&200_u32.to_le_bytes());
        buf[33..41].copy_from_slice(&12345_u64.to_le_bytes());
        assert_eq!(
            stat_fields(&buf),
            Some(StatFields {
                mode: DMDIR | 0o755,
                length: 12345,
                atime: 100,
                mtime: 200,
                qid_path: 77,
                dev: b'p' as u16,
            })
        );
        assert_eq!(stat_fields(&buf[..buf.len() - 1]), None);
    }

    #[test]
    fn nulldir_length_changes_only_the_length() {
        let buf = nulldir_length(42);
        // Mode field (offset 21..25) stays all-ones; length is set.
        assert_eq!(&buf[21..25], &u32::MAX.to_le_bytes());
        assert_eq!(&buf[33..41], &42_u64.to_le_bytes());
    }

    /// A stat record for `name`, as the kernel encodes it: the size,
    /// then the fields, the strings empty but for the name.
    fn record(name: &str, mode: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        let put_u16 = |buf: &mut Vec<u8>, v: u16| buf.extend_from_slice(&v.to_le_bytes());
        let put_u32 = |buf: &mut Vec<u8>, v: u32| buf.extend_from_slice(&v.to_le_bytes());
        let put_u64 = |buf: &mut Vec<u8>, v: u64| buf.extend_from_slice(&v.to_le_bytes());
        let put_str = |buf: &mut Vec<u8>, s: &str| {
            put_u16(buf, s.len() as u16);
            buf.extend_from_slice(s.as_bytes());
        };
        put_u16(&mut buf, 0);
        put_u16(&mut buf, b'p' as u16);
        put_u32(&mut buf, 0);
        buf.push(0);
        put_u32(&mut buf, 0);
        put_u64(&mut buf, 0);
        put_u32(&mut buf, mode);
        put_u32(&mut buf, 0);
        put_u32(&mut buf, 0);
        put_u64(&mut buf, 0);
        put_str(&mut buf, name);
        put_str(&mut buf, "");
        put_str(&mut buf, "");
        put_str(&mut buf, "");
        let size = (buf.len() - 2) as u16;
        buf[..2].copy_from_slice(&size.to_le_bytes());
        buf
    }

    #[test]
    fn parses_a_directory() {
        let mut buf = record("42", DMDIR | 0o555);
        buf.extend_from_slice(&record("status", 0o444));
        buf.extend_from_slice(&record("ctl", 0o660));
        let parsed = entries(&buf);
        assert_eq!(
            parsed,
            [
                Entry { name: b"42", is_dir: true },
                Entry { name: b"status", is_dir: false },
                Entry { name: b"ctl", is_dir: false },
            ],
            "a directory, a file, and a write-only file"
        );
    }

    #[test]
    fn nulldir_changes_only_the_mode() {
        let buf = nulldir(0o600);
        // The size is the rest of the record, and the mode is where
        // convD2M puts it: after the size, type, dev and qid.
        assert_eq!(u16::from_le_bytes([buf[0], buf[1]]) as usize, buf.len() - 2, "its size");
        let mode = u32::from_le_bytes([buf[21], buf[22], buf[23], buf[24]]);
        assert_eq!(mode, 0o600, "the mode");
        // Every other number is all ones and every string empty.
        assert!(buf[2..21].iter().all(|&b| b == 0xff), "the type, dev and qid");
        assert!(buf[25..41].iter().all(|&b| b == 0xff), "the times and length");
        assert!(buf[41..].iter().all(|&b| b == 0), "the strings");
    }

    #[test]
    fn a_truncated_record_ends_the_list() {
        let mut buf = record("42", DMDIR | 0o555);
        buf.extend_from_slice(&record("status", 0o444)[..10]);
        assert_eq!(entries(&buf).len(), 1, "only the whole record");
        assert_eq!(entries(&buf[..1]).len(), 0, "not even a size");
        assert_eq!(entries(&[]).len(), 0, "nothing");
    }
}
