// Native read-only installed-font server core. JetStream 9P2000 is
// the sole service protocol. One independent Server is created per
// accepted connection; no ambient global handle registry or webfonts.
extern crate alloc;
use crate::fontsrv_codec::{Node, parse_size, parse_subfont, read_at};
use crate::fontsrv_native_face::{Face, LISTED_SIZES};
use alloc::{
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use core::num::NonZeroU8;
use jetstream_9p::core as p9;
use jetstream_wireformat::{Data, WireFormat};

pub const MAXRPC: usize = 8192 + 24;
const IOHDRSZ: u32 = 24;
const MAX_FIDS: usize = 24;
const MAX_SNAPSHOT: usize = 300 * 1024;

enum OpenData {
    File(Vec<u8>),
    Directory { bytes: Vec<u8>, ends: Vec<usize> },
}
struct Fid {
    id: u32,
    node: Node,
    open: Option<OpenData>,
}
impl Fid {
    fn new(id: u32, node: Node) -> Self {
        Self { id, node, open: None }
    }
}

pub struct Server<'a> {
    face: &'a Face<'a>,
    msize: u32,
    negotiated: bool,
    fids: Vec<Fid>,
}
fn err(s: &str) -> p9::Rmessage {
    p9::Rmessage::Error { ename: s.into() }
}
fn data(bytes: &[u8]) -> p9::Rmessage {
    p9::Rmessage::Read { data: Data(bytes.to_vec()) }
}
fn is_dir(n: Node) -> bool {
    matches!(n, Node::Root | Node::Face { .. } | Node::Size { .. })
}
fn qid(n: Node) -> p9::Qid {
    // All admitted nodes use bounded, checked path values.
    let path = n.qpath().expect("admitted node");
    debug_assert_eq!(Node::from_qpath(path), Some(n));
    p9::Qid { ty: if is_dir(n) { p9::P9_QTDIR } else { p9::P9_QTFILE }, version: 0, path }
}
impl<'a> Server<'a> {
    pub fn new(face: &'a Face<'a>) -> Self {
        Self { face, msize: 0, negotiated: false, fids: Vec::new() }
    }
    pub fn frame_limit(&self) -> usize {
        if self.negotiated { self.msize as usize } else { MAXRPC }
    }
    fn find(&self, id: u32) -> Option<usize> {
        self.fids.iter().position(|f| f.id == id)
    }
    fn add(&mut self, id: u32, node: Node) -> Result<(), &'static str> {
        if id == u32::MAX || self.find(id).is_some() {
            return Err("bad or duplicate fid");
        }
        if self.fids.len() >= MAX_FIDS {
            return Err("too many fids");
        }
        self.fids.try_reserve(1).map_err(|_| "allocation failed")?;
        self.fids.push(Fid::new(id, node));
        Ok(())
    }
    fn step(&self, n: Node, name: &str) -> Option<Node> {
        match (n, name) {
            (Node::Root, "..") => Some(Node::Root),
            (Node::Face { .. }, "..") => Some(Node::Root),
            (Node::Size { face, .. }, "..") => Some(Node::Face { face }),
            (n, ".") if is_dir(n) => Some(n),
            (Node::Root, s) if s == self.face.name() => Some(Node::Face { face: 0 }),
            (Node::Face { face }, s) => {
                let (points, antialias) = parse_size(s)?;
                (points.get() <= 48).then_some(Node::Size { face, points, antialias })
            }
            (Node::Size { face, points, antialias }, "font") => {
                Some(Node::Font { face, points, antialias })
            }
            (Node::Size { face, points, antialias }, s) => {
                let range = parse_subfont(s)?;
                self.face.ranges().binary_search(&range).ok()?;
                Some(Node::Subfont { face, points, antialias, range })
            }
            _ => None,
        }
    }
    fn stat(&self, n: Node) -> p9::Stat {
        let name = match n {
            Node::Root => "/".into(),
            Node::Face { .. } => self.face.name().into(),
            Node::Size { points, antialias, .. } => {
                format!("{}{}", points.get(), if antialias { "a" } else { "" })
            }
            Node::Font { .. } => "font".into(),
            Node::Subfont { range, .. } => format!("x{:06x}.bit", range * 32),
        };
        p9::Stat {
            ty: 0,
            dev: 0,
            qid: qid(n),
            mode: if is_dir(n) { p9::P9_DMDIR | 0o555 } else { 0o444 },
            atime: 0,
            mtime: 0,
            length: if matches!(n, Node::Font { .. }) {
                (24 + 30 * self.face.ranges().len()) as u64
            } else {
                0
            },
            name,
            uid: "font".into(),
            gid: "font".into(),
            muid: "".into(),
        }
    }
    fn children(&self, n: Node) -> Vec<Node> {
        match n {
            Node::Root => vec![Node::Face { face: 0 }],
            Node::Face { face } => LISTED_SIZES
                .iter()
                .flat_map(|p| {
                    let points = NonZeroU8::new(*p).unwrap();
                    [
                        Node::Size { face, points, antialias: false },
                        Node::Size { face, points, antialias: true },
                    ]
                })
                .collect(),
            Node::Size { face, points, antialias } => {
                let mut v = vec![Node::Font { face, points, antialias }];
                v.extend(self.face.ranges().iter().map(|range| Node::Subfont {
                    face,
                    points,
                    antialias,
                    range: *range,
                }));
                v
            }
            _ => Vec::new(),
        }
    }
    fn snapshot(&self, n: Node) -> Option<OpenData> {
        if is_dir(n) {
            let mut bytes = Vec::new();
            let mut ends = Vec::new();
            for child in self.children(n) {
                let stat = self.stat(child);
                let len = stat.byte_size() as usize;
                let old = bytes.len();
                let end = old.checked_add(len)?;
                if end > MAX_SNAPSHOT {
                    return None;
                }
                bytes.try_reserve_exact(len).ok()?;
                bytes.resize(end, 0);
                stat.encode(&mut &mut bytes[old..end]).ok()?;
                ends.try_reserve(1).ok()?;
                ends.push(end);
            }
            return Some(OpenData::Directory { bytes, ends });
        }
        let bytes = match n {
            Node::Font { points, .. } => self.face.descriptor(points)?,
            Node::Subfont { points, antialias, range, .. } => {
                self.face.bitmap(points, antialias, range)?
            }
            _ => return None,
        };
        (bytes.len() <= MAX_SNAPSHOT).then_some(OpenData::File(bytes))
    }
    fn walk(&mut self, fid: u32, newfid: u32, names: &[String]) -> p9::Rmessage {
        let Some(i) = self.find(fid) else {
            return err("bad fid");
        };
        if self.fids[i].open.is_some()
            || newfid == u32::MAX
            || (fid != newfid && self.find(newfid).is_some())
            || names.len() > 16
        {
            return err("bad walk");
        }
        let mut node = self.fids[i].node;
        let mut qids = Vec::new();
        for name in names {
            let Some(next) = self.step(node, name) else {
                // Partial walks report the successfully walked qids but
                // do not modify either fid unless all names were walked.
                return if qids.is_empty() {
                    err("not found")
                } else {
                    p9::Rmessage::Walk { qid: qids }
                };
            };
            node = next;
            qids.push(qid(node));
        }
        if fid == newfid {
            self.fids[i] = Fid::new(fid, node);
        } else if let Err(e) = self.add(newfid, node) {
            return err(e);
        }
        p9::Rmessage::Walk { qid: qids }
    }
    fn read(&self, fid: u32, offset: u64, count: u32) -> p9::Rmessage {
        let Some(i) = self.find(fid) else {
            return err("bad fid");
        };
        let Some(open) = &self.fids[i].open else {
            return err("fid not open");
        };
        let count = count.min(self.msize - IOHDRSZ);
        match open {
            OpenData::File(bytes) => data(read_at(bytes, offset, count)),
            OpenData::Directory { bytes, ends } => {
                let Ok(off) = usize::try_from(offset) else {
                    return err("bad directory offset");
                };
                if off > bytes.len() || (off != 0 && ends.binary_search(&off).is_err()) {
                    return err("bad directory offset");
                }
                if off == bytes.len() || count == 0 {
                    return data(&[]);
                }
                let limit = off.saturating_add(count as usize);
                let last =
                    ends.iter().copied().take_while(|e| *e <= limit).filter(|e| *e > off).last();
                match last {
                    Some(end) => data(&bytes[off..end]),
                    // Return a short directory read rather than a partial
                    // stat record (Plan 9 dirread). The mount client may
                    // ask again at this same offset with a larger count.
                    None => data(&[]),
                }
            }
        }
    }
    pub fn dispatch(&mut self, msg: p9::Tmessage) -> p9::Rmessage {
        if let p9::Tmessage::Version { msize, ref version } = msg {
            self.fids.clear();
            self.negotiated = false;
            if msize < 256 {
                return err("bad msize");
            }
            self.msize = msize.min(MAXRPC as u32);
            // Plan 9 version(5): an unknown version receives Rversion
            // "unknown", not Rerror. A period suffix may be negotiated
            // down to the supported base protocol. No fid survives reset.
            self.negotiated = version.split('.').next() == Some(p9::VERSION_9P2000);
            return p9::Rmessage::Version {
                msize: self.msize,
                version: if self.negotiated {
                    p9::VERSION_9P2000
                } else {
                    "unknown"
                }
                .to_string(),
            };
        }
        if !self.negotiated {
            return err("version required");
        }
        match msg {
            p9::Tmessage::Attach { fid, afid, aname, .. } => {
                // This is the deliberately exported read-only installed
                // face, no authentication grant for webfont/private data.
                if afid != u32::MAX || !aname.is_empty() {
                    return err("bad attach");
                }
                match self.add(fid, Node::Root) {
                    Ok(()) => p9::Rmessage::Attach { qid: qid(Node::Root) },
                    Err(e) => err(e),
                }
            }
            p9::Tmessage::Walk { fid, newfid, wname } => self.walk(fid, newfid, &wname),
            p9::Tmessage::Open { fid, mode } => {
                let Some(i) = self.find(fid) else {
                    return err("bad fid");
                };
                if mode != p9::P9_OREAD || self.fids[i].open.is_some() {
                    return err("read-only");
                }
                let node = self.fids[i].node;
                let Some(snapshot) = self.snapshot(node) else {
                    return err("font unavailable");
                };
                self.fids[i].open = Some(snapshot);
                p9::Rmessage::Open { qid: qid(node), iounit: self.msize - IOHDRSZ }
            }
            p9::Tmessage::Read { fid, offset, count } => self.read(fid, offset, count),
            p9::Tmessage::Stat { fid } => match self.find(fid) {
                Some(i) => p9::Rmessage::Stat { stat: self.stat(self.fids[i].node) },
                None => err("bad fid"),
            },
            p9::Tmessage::Clunk { fid } => {
                let Some(i) = self.find(fid) else {
                    return err("bad fid");
                };
                self.fids.swap_remove(i);
                p9::Rmessage::Clunk
            }
            // This initial read-only service completes requests serially.
            // There is no outstanding operation at dispatch-time flush.
            p9::Tmessage::Flush { .. } => p9::Rmessage::Flush,
            _ => err("read-only or unsupported"),
        }
    }
}
