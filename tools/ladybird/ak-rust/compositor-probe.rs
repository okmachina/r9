// First trusted native compositor file slice of docs/ladybird-compositor-9p.md.
// One context, resource-free real upstream rectangle tapes, no reader grants,
// events or untrusted admission. The serial
// runner cannot claim pending-operation cancellation or #299 isolation.
use crate::fontsrv_runner::{StreamService, serve_stream};
use crate::replay_probe::render_rect_frame;
use jetstream_9p::core as p9;
use jetstream_wireformat::{Data, WireFormat};
use libcompositing_rust::display_list::{
    IntoBytes,
    builder::{DisplayListBuilder, RecordedDisplayList},
    commands::{ContextRef, EffectNodeIndex, FillRect},
    storage::{PackedChunkSize, receive_packed_chunks},
};
use libgfx_rust::{Color, CompositingAndBlendingOperator, IntRect};
use libipc_rust::wire::{Decoder, Encoder};
use std::{
    ffi::{CStr, CString},
    sync::Arc,
};

const MAXRPC: usize = crate::fontsrv_classic_server::MAXRPC;
const MAX_EXTENT: u32 = 256;
const MAX_STAGE: usize = 64 * 1024;
// Two retained encodings, at most 512 KiB apiece; the restricted 256²
// extent permits even incompressible RGBA within this output cap.
const MAX_PNG: usize = 512 * 1024;
const MAX_FIDS: usize = 64;
const MAX_ID: u64 = u64::MAX >> 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Kind {
    Root,
    Contexts,
    New,
    Context,
    Ctl,
    Info,
    Staging,
    Current,
    Stage,
    Display,
    Resources,
    Frames,
    Frame,
    FrameInfo,
    Pixels,
    Png,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Node {
    kind: Kind,
    context: u64,
    generation: u64,
}
impl Node {
    fn root(kind: Kind) -> Self {
        Self {
            kind,
            context: 0,
            generation: 0,
        }
    }
    fn within(self, kind: Kind) -> Self {
        Self { kind, ..self }
    }
    fn context(id: u64, kind: Kind) -> Self {
        Self {
            kind,
            context: id,
            generation: 0,
        }
    }
    fn generation(self, id: u64, kind: Kind) -> Self {
        Self {
            kind,
            generation: id,
            ..self
        }
    }
    fn name(self) -> String {
        use Kind::*;
        match self.kind {
            Root => "/".into(),
            Contexts => "contexts".into(),
            New => "new".into(),
            Context => self.context.to_string(),
            Stage | Frame => self.generation.to_string(),
            Ctl => "ctl".into(),
            Info | FrameInfo => "info".into(),
            Staging => "staging".into(),
            Current => "current".into(),
            Display => "display-list".into(),
            Resources => "resources".into(),
            Frames => "frames".into(),
            Pixels => "pixels".into(),
            Png => "png".into(),
        }
    }
    fn directory(self) -> bool {
        matches!(
            self.kind,
            Kind::Root
                | Kind::Contexts
                | Kind::Context
                | Kind::Staging
                | Kind::Stage
                | Kind::Resources
                | Kind::Frames
                | Kind::Frame
        )
    }
    fn parent(self) -> Self {
        use Kind::*;
        match self.kind {
            Root | Contexts => Self::root(Root),
            New | Context => Self::root(Contexts),
            Ctl | Info | Staging | Frames => Self::context(self.context, Context),
            Current | Stage => Self::context(self.context, Staging),
            Display | Resources => self.within(Stage),
            Frame => Self::context(self.context, Frames),
            FrameInfo | Pixels | Png => self.within(Frame),
        }
    }
    fn mode(self) -> u32 {
        match self.kind {
            Kind::Ctl | Kind::Display => 0o200,
            Kind::Resources => p9::P9_DMDIR | 0o733,
            _ if self.directory() => p9::P9_DMDIR | 0o555,
            _ => 0o444,
        }
    }
    fn qid(self, version: u32) -> p9::Qid {
        // Context and generation IDs are monotonic and never re-used;
        // the kind tag distinguishes nodes that share an owner ID.
        let id = if self.generation != 0 {
            self.generation
        } else {
            self.context
        };
        p9::Qid {
            ty: if self.directory() {
                p9::P9_QTDIR
            } else {
                p9::P9_QTFILE
            },
            version: if matches!(
                self.kind,
                Kind::Frame | Kind::FrameInfo | Kind::Pixels | Kind::Png
            ) {
                0
            } else {
                version
            },
            path: (id << 8) | self.kind as u64,
        }
    }
}
struct Stage {
    id: u64,
    extent: (u32, u32),
    data: Vec<u8>,
    opened: bool,
    sealed: bool,
}
struct Frame {
    id: u64,
    extent: (u32, u32),
    pixels: Arc<Vec<u32>>,
    png: PngState,
}
enum PngState {
    Lazy,
    Ready(Arc<Vec<u8>>),
    Unsupported,
}
impl PngState {
    fn label(&self) -> &'static str {
        match self {
            Self::Lazy => "lazy",
            Self::Ready(_) => "ready",
            Self::Unsupported => "unsupported",
        }
    }
    fn version(&self) -> u32 {
        u32::from(!matches!(self, Self::Lazy))
    }
    fn len(&self) -> usize {
        match self {
            Self::Ready(bytes) => bytes.len(),
            _ => 0,
        }
    }
}
fn encode_png(frame: &Frame) -> Result<Vec<u8>, &'static str> {
    use core::ffi::c_void;
    use libgfx_rust::png_encoder::{PNGEncodeOptions, png_rust_encode};
    struct Sink {
        bytes: Vec<u8>,
        error: Option<&'static str>,
    }
    unsafe extern "C" fn append(ctx: *mut c_void, data: *const u8, len: usize) -> bool {
        // SAFETY: synchronous upstream callback, valid context and lent slice.
        let sink = unsafe { &mut *ctx.cast::<Sink>() };
        if len > MAX_PNG - sink.bytes.len() {
            sink.error = Some("too-large");
            return false;
        }
        if sink.bytes.try_reserve_exact(len).is_err() {
            sink.error = Some("busy");
            return false;
        }
        sink.bytes
            .extend_from_slice(unsafe { ak::slice_from_raw_parts(data, len) });
        true
    }
    let (w, h) = frame.extent;
    if w == 0
        || h == 0
        || w > MAX_EXTENT
        || h > MAX_EXTENT
        || frame.pixels.len() != w as usize * h as usize
    {
        return Err("invalid");
    }
    let options = PNGEncodeOptions {
        icc_profile: core::ptr::null(),
        icc_profile_len: 0,
        has_cicp: false,
        cicp_color_primaries: 0,
        cicp_transfer_function: 0,
        cicp_matrix_coefficients: 0,
        cicp_video_full_range_flag: 0,
        fast: false,
        premultiplied: true,
    };
    let mut sink = Sink {
        bytes: Vec::new(),
        error: None,
    };
    // SAFETY: checked packed extent and stride; live options and synchronous sink.
    let ok = unsafe {
        png_rust_encode(
            frame.pixels.as_ptr().cast(),
            w,
            h,
            w as usize * 4,
            false,
            &raw const options,
            (&raw mut sink).cast(),
            append,
        )
    };
    if !ok || sink.bytes.is_empty() {
        return Err(sink.error.unwrap_or("unsupported"));
    }
    Ok(sink.bytes)
}
impl Frame {
    fn info(&self) -> String {
        let (w, h) = self.extent;
        format!(
            "v1 generation={} width={w} height={h} stride={} format=RGBA8888 bytes={} png={} commit-time=0\n",
            self.id,
            w * 4,
            self.pixels.len() * 4,
            self.png.label()
        )
    }
}
struct Context {
    id: u64,
    extent: (u32, u32),
    stage: Option<Stage>,
    frames: Vec<Frame>,
    seq: u64,
}
impl Context {
    fn info(&self) -> String {
        format!(
            "v1 latest={} desired={}x{} staging={} seq={} state=active\n",
            self.frames.last().map_or(0, |f| f.id),
            self.extent.0,
            self.extent.1,
            self.stage.as_ref().map_or(0, |s| s.id),
            self.seq
        )
    }
}
enum Open {
    Snapshot(Vec<u8>, Vec<usize>),
    Pixels(Arc<Vec<u32>>),
    Png {
        bytes: Arc<Vec<u8>>,
        _pixels: Arc<Vec<u32>>,
    },
    Write,
}
struct Fid {
    id: u32,
    node: Node,
    open: Option<Open>,
    open_qid: Option<p9::Qid>,
}
struct Server {
    negotiated: bool,
    attached: bool,
    msize: u32,
    version: u32,
    next_context: u64,
    next_generation: u64,
    context: Option<Context>,
    fids: Vec<Fid>,
}
fn err(code: &str) -> p9::Rmessage {
    p9::Rmessage::Error { ename: code.into() }
}
fn read_reply(bytes: &[u8], offset: u64, count: usize) -> p9::Rmessage {
    let from = usize::try_from(offset)
        .unwrap_or(usize::MAX)
        .min(bytes.len());
    p9::Rmessage::Read {
        data: Data(bytes[from..from.saturating_add(count).min(bytes.len())].to_vec()),
    }
}
fn allocate(next: &mut u64) -> Option<u64> {
    if *next > MAX_ID {
        return None;
    }
    let id = *next;
    *next += 1;
    Some(id)
}
impl Server {
    fn new() -> Self {
        Self {
            negotiated: false,
            attached: false,
            msize: 0,
            version: 0,
            next_context: 1,
            next_generation: 1,
            context: None,
            fids: Vec::new(),
        }
    }
    fn valid(&self, n: Node) -> bool {
        use Kind::*;
        if matches!(n.kind, Root | Contexts | New) {
            return true;
        }
        let Some(ctx) = &self.context else {
            return false;
        };
        if ctx.id != n.context {
            return false;
        }
        match n.kind {
            Stage | Display | Resources => ctx.stage.as_ref().is_some_and(|s| s.id == n.generation),
            Frame | FrameInfo | Pixels | Png => ctx.frames.iter().any(|f| f.id == n.generation),
            _ => true,
        }
    }
    fn frame(&self, n: Node) -> Option<&Frame> {
        self.context
            .as_ref()?
            .frames
            .iter()
            .find(|f| f.id == n.generation)
    }
    fn children(&self, n: Node) -> Vec<Node> {
        use Kind::*;
        match n.kind {
            Root => vec![Node::root(Contexts)],
            Contexts => {
                let mut children = vec![Node::root(New)];
                if let Some(c) = &self.context {
                    children.push(Node::context(c.id, Context));
                }
                children
            }
            Context => [Ctl, Info, Staging, Frames].map(|k| n.within(k)).to_vec(),
            Staging => {
                let mut children = vec![n.within(Current)];
                if let Some(s) = self.context.as_ref().and_then(|c| c.stage.as_ref()) {
                    children.push(n.generation(s.id, Stage));
                }
                children
            }
            Stage => [Display, Resources].map(|k| n.within(k)).to_vec(),
            Frames => self
                .context
                .as_ref()
                .unwrap()
                .frames
                .iter()
                .map(|f| n.generation(f.id, Frame))
                .collect(),
            Frame => [FrameInfo, Pixels, Png].map(|k| n.within(k)).to_vec(),
            _ => Vec::new(),
        }
    }
    fn snapshot(&self, n: Node) -> Option<Vec<u8>> {
        let c = self.context.as_ref()?;
        match n.kind {
            Kind::Info => Some(c.info().into_bytes()),
            Kind::Current => Some(
                c.stage
                    .as_ref()
                    .map_or("none\n".into(), |s| format!("{}\n", s.id))
                    .into_bytes(),
            ),
            Kind::FrameInfo => Some(self.frame(n)?.info().into_bytes()),
            _ => None,
        }
    }
    fn qid(&self, n: Node) -> p9::Qid {
        let mut qid = n.qid(self.version);
        if matches!(n.kind, Kind::Frame | Kind::FrameInfo | Kind::Png) {
            qid.version = self.frame(n).map_or(0, |f| f.png.version());
        }
        qid
    }
    fn stat(&self, n: Node) -> p9::Stat {
        let length = match n.kind {
            Kind::Pixels => self.frame(n).map_or(0, |f| f.pixels.len() * 4),
            Kind::Png => self.frame(n).map_or(0, |f| f.png.len()),
            Kind::Display => self
                .context
                .as_ref()
                .and_then(|c| c.stage.as_ref())
                .map_or(0, |s| s.data.len()),
            _ => self.snapshot(n).map_or(0, |b| b.len()),
        };
        p9::Stat {
            ty: 0,
            dev: 0,
            qid: self.qid(n),
            mode: n.mode(),
            atime: 0,
            mtime: 0,
            length: length as u64,
            name: n.name(),
            uid: "compositor".into(),
            gid: "compositor".into(),
            muid: "".into(),
        }
    }
    fn add(&mut self, id: u32, node: Node) -> bool {
        if id == u32::MAX || self.fids.len() >= MAX_FIDS || self.find(id).is_some() {
            return false;
        }
        self.fids.push(Fid {
            id,
            node,
            open: None,
            open_qid: None,
        });
        true
    }
    fn find(&self, id: u32) -> Option<usize> {
        self.fids.iter().position(|f| f.id == id)
    }
    fn control(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        let command = std::str::from_utf8(bytes).map_err(|_| "invalid")?;
        if bytes.len() > 256 || !command.is_ascii() {
            return Err("invalid");
        }
        let line = command.strip_suffix('\n').ok_or("invalid")?;
        if line.bytes().any(|b| !(b' '..=b'~').contains(&b)) {
            return Err("invalid");
        }
        let fields: Vec<_> = line.split(' ').collect();
        let parse_id = |s: &str| {
            if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
                return Err("invalid");
            }
            s.parse::<u64>().map_err(|_| "invalid")
        };
        let c = self.context.as_mut().ok_or("stale")?;
        match fields.as_slice() {
            ["resize", w, h] => {
                let w = u32::try_from(parse_id(w)?).map_err(|_| "too-large")?;
                let h = u32::try_from(parse_id(h)?).map_err(|_| "too-large")?;
                if w == 0 || h == 0 || w > MAX_EXTENT || h > MAX_EXTENT {
                    return Err("too-large");
                }
                let seq = c.seq.checked_add(1).ok_or("too-large")?;
                c.extent = (w, h);
                c.stage = None;
                c.seq = seq;
            }
            ["begin"] => {
                if c.extent == (0, 0) {
                    return Err("invalid");
                }
                if c.stage.is_some() {
                    return Err("busy");
                }
                let id = allocate(&mut self.next_generation).ok_or("too-large")?;
                c.stage = Some(Stage {
                    id,
                    extent: c.extent,
                    data: Vec::new(),
                    opened: false,
                    sealed: false,
                });
            }
            ["abandon", id] => {
                let id = parse_id(id)?;
                if c.stage.as_ref().is_none_or(|s| s.id != id) {
                    return Err("stale");
                }
                c.stage = None;
            }
            ["commit", id] => {
                let id = parse_id(id)?;
                let s = c.stage.as_ref().filter(|s| s.id == id).ok_or("stale")?;
                if !s.sealed || s.data.is_empty() {
                    return Err("invalid");
                }
                let seq = c.seq.checked_add(1).ok_or("too-large")?;
                let tape = decode_tape(&s.data).ok_or("invalid")?;
                if c.frames.len() == 2 {
                    if Arc::strong_count(&c.frames[0].pixels) > 1 {
                        return Err("busy");
                    }
                    c.frames.remove(0);
                }
                let (w, h) = s.extent;
                let pixels = render_rect_frame(&tape, w as i32, h as i32).ok_or("invalid")?;
                c.frames.push(Frame {
                    id,
                    extent: s.extent,
                    pixels: Arc::new(pixels),
                    png: PngState::Lazy,
                });
                c.stage = None;
                c.seq = seq;
            }
            ["release"] => {
                self.context = None;
                // Only writer fids exist in this profile. Revoke their
                // backing even if the client keeps stale fid numbers.
                for f in &mut self.fids {
                    if f.node.context != 0 {
                        f.open = None;
                        f.open_qid = None;
                    }
                }
            }
            _ => return Err("invalid"),
        }
        self.version = self.version.wrapping_add(1);
        Ok(())
    }
    fn open(&mut self, i: usize, mode: u8) -> p9::Rmessage {
        let n = self.fids[i].node;
        if !self.valid(n) || self.fids[i].open.is_some() {
            return err("stale");
        }
        if mode
            != if matches!(n.kind, Kind::Ctl | Kind::Display) {
                p9::P9_OWRITE
            } else {
                p9::P9_OREAD
            }
        {
            return err("permission");
        }
        let data = match n.kind {
            Kind::New => {
                if self.context.is_some() {
                    return err("busy");
                }
                let Some(id) = allocate(&mut self.next_context) else {
                    return err("too-large");
                };
                self.context = Some(Context {
                    id,
                    extent: (0, 0),
                    stage: None,
                    frames: Vec::new(),
                    seq: 0,
                });
                self.version = self.version.wrapping_add(1);
                Open::Snapshot(format!("{id}\n").into_bytes(), Vec::new())
            }
            Kind::Display => {
                let s = self.context.as_mut().unwrap().stage.as_mut().unwrap();
                if s.opened || s.sealed {
                    return err("busy");
                }
                s.opened = true;
                Open::Write
            }
            Kind::Ctl => Open::Write,
            Kind::Pixels => Open::Pixels(self.frame(n).unwrap().pixels.clone()),
            Kind::Png => {
                let frame = self
                    .context
                    .as_mut()
                    .unwrap()
                    .frames
                    .iter_mut()
                    .find(|f| f.id == n.generation)
                    .unwrap();
                if matches!(frame.png, PngState::Lazy) {
                    match encode_png(frame) {
                        Ok(bytes) => {
                            frame.png = PngState::Ready(Arc::new(bytes));
                            self.version = self.version.wrapping_add(1);
                        }
                        Err("busy") => return err("busy"),
                        Err(code) => {
                            frame.png = PngState::Unsupported;
                            self.version = self.version.wrapping_add(1);
                            return err(code);
                        }
                    }
                }
                match &frame.png {
                    PngState::Ready(bytes) => Open::Png {
                        bytes: bytes.clone(),
                        _pixels: frame.pixels.clone(),
                    },
                    _ => return err("unsupported"),
                }
            }
            _ if n.directory() => {
                let mut bytes = Vec::new();
                let mut ends = Vec::new();
                for child in self.children(n) {
                    let stat = self.stat(child);
                    let start = bytes.len();
                    let end = start + stat.byte_size() as usize;
                    bytes.resize(end, 0);
                    if stat.encode(&mut &mut bytes[start..end]).is_err() {
                        return err("invalid");
                    }
                    ends.push(bytes.len());
                }
                Open::Snapshot(bytes, ends)
            }
            _ => match self.snapshot(n) {
                Some(bytes) => Open::Snapshot(bytes, Vec::new()),
                None => return err("invalid"),
            },
        };
        let qid = self.qid(n);
        self.fids[i].open = Some(data);
        self.fids[i].open_qid = Some(qid);
        p9::Rmessage::Open {
            qid,
            iounit: self.msize - 24,
        }
    }
}
fn decode_tape(bytes: &[u8]) -> Option<RecordedDisplayList> {
    if bytes.len() > MAX_STAGE {
        return None;
    }
    let mut decoder = Decoder::new(bytes, []);
    let sizes: PackedChunkSize = decoder.decode().ok()?;
    let records = decoder.read_bytes(decoder.remaining_bytes()).ok()?;
    // Same original packed-chunk receiver; no POSIX attachment or
    // shared memory. One upstream chunk, size record followed by its bytes.
    let chunks = receive_packed_chunks(records, &[sizes]).ok()?;
    let [chunk] = chunks.as_slice() else {
        return None;
    };
    Some(RecordedDisplayList {
        bytes: chunk.records().to_vec(),
        command_runs: chunk.runs().to_vec(),
        chunks: Vec::new(),
    })
}
impl StreamService for Server {
    fn frame_limit(&self) -> usize {
        if self.negotiated {
            self.msize as usize
        } else {
            MAXRPC
        }
    }
    fn dispatch(&mut self, msg: p9::Tmessage) -> p9::Rmessage {
        use p9::{Rmessage as R, Tmessage as T};
        match msg {
            T::Version { msize, version } => {
                self.fids.clear();
                self.context = None;
                self.attached = false;
                self.negotiated = false;
                self.version = self.version.wrapping_add(1);
                if msize < 256 {
                    return err("invalid");
                }
                self.msize = msize.min(MAXRPC as u32);
                self.negotiated = version.split('.').next() == Some(p9::VERSION_9P2000);
                R::Version {
                    msize: self.msize,
                    version: if self.negotiated {
                        p9::VERSION_9P2000
                    } else {
                        "unknown"
                    }
                    .into(),
                }
            }
            _ if !self.negotiated => err("invalid"),
            T::Attach {
                fid, afid, aname, ..
            } => {
                let root = Node::root(Kind::Root);
                if self.attached || afid != u32::MAX || !aname.is_empty() || !self.add(fid, root) {
                    return err("permission");
                }
                self.attached = true;
                R::Attach {
                    qid: root.qid(self.version),
                }
            }
            T::Walk { fid, newfid, wname } => {
                let Some(i) = self.find(fid) else {
                    return err("invalid");
                };
                let mut n = self.fids[i].node;
                if !self.valid(n)
                    || self.fids[i].open.is_some()
                    || newfid == u32::MAX
                    || (newfid != fid && self.find(newfid).is_some())
                    || wname.len() > 16
                {
                    return err("invalid");
                }
                let mut qids = Vec::new();
                for name in wname {
                    let next = match name.as_str() {
                        "." if n.directory() => Some(n),
                        ".." if n.directory() => Some(n.parent()),
                        _ => self
                            .children(n)
                            .into_iter()
                            .find(|child| child.name() == name),
                    };
                    let Some(next) = next else {
                        return if qids.is_empty() {
                            err("stale")
                        } else {
                            R::Walk { qid: qids }
                        };
                    };
                    n = next;
                    qids.push(self.qid(n));
                }
                if newfid == fid {
                    self.fids[i].node = n;
                } else if !self.add(newfid, n) {
                    return err("busy");
                }
                R::Walk { qid: qids }
            }
            T::Open { fid, mode } => match self.find(fid) {
                Some(i) => self.open(i, mode),
                None => err("invalid"),
            },
            T::Stat { fid } => {
                let Some(i) = self.find(fid) else {
                    return err("invalid");
                };
                let f = &self.fids[i];
                if !self.valid(f.node) {
                    return err("stale");
                }
                let mut stat = self.stat(f.node);
                match &f.open {
                    Some(Open::Snapshot(bytes, _)) => {
                        stat.length = bytes.len() as u64;
                        stat.qid = f.open_qid.expect("snapshot qid");
                    }
                    Some(Open::Png { bytes, .. }) => {
                        stat.length = bytes.len() as u64;
                        stat.qid = f.open_qid.expect("PNG lease qid");
                    }
                    Some(Open::Pixels(pixels)) => {
                        stat.length = (pixels.len() * 4) as u64;
                        stat.qid = f.open_qid.expect("lease qid");
                    }
                    _ => {}
                }
                R::Stat { stat }
            }
            T::Read { fid, offset, count } => {
                let Some(i) = self.find(fid) else {
                    return err("invalid");
                };
                let f = &self.fids[i];
                if !self.valid(f.node) {
                    return err("stale");
                }
                let count = count.min(self.msize - 24) as usize;
                match &f.open {
                    Some(Open::Png { bytes, .. }) => read_reply(bytes, offset, count),
                    Some(Open::Pixels(pixels)) => {
                        read_reply(pixels.as_slice().as_bytes(), offset, count)
                    }
                    Some(Open::Snapshot(bytes, ends)) => {
                        if ends.is_empty() {
                            return read_reply(bytes, offset, count);
                        }
                        let Ok(off) = usize::try_from(offset) else {
                            return err("invalid");
                        };
                        if off > bytes.len() || (off != 0 && ends.binary_search(&off).is_err()) {
                            return err("invalid");
                        }
                        let end = ends
                            .iter()
                            .copied()
                            .take_while(|&end| end <= off.saturating_add(count))
                            .filter(|&end| end > off)
                            .last()
                            .unwrap_or(off);
                        read_reply(&bytes[off..end], 0, count)
                    }
                    _ => err("permission"),
                }
            }
            T::Write { fid, offset, data } => {
                let Some(i) = self.find(fid) else {
                    return err("invalid");
                };
                let f = &self.fids[i];
                let n = f.node;
                if !self.valid(n) || !matches!(f.open, Some(Open::Write)) {
                    return err("stale");
                }
                let count = data.0.len();
                let result = match n.kind {
                    Kind::Ctl if offset == 0 => self.control(&data.0),
                    Kind::Display => {
                        let s = self.context.as_mut().unwrap().stage.as_mut().unwrap();
                        if s.sealed || offset != s.data.len() as u64 {
                            Err("invalid")
                        } else if count == 0 {
                            Ok(())
                        } else if count > MAX_STAGE - s.data.len() {
                            Err("too-large")
                        } else {
                            if s.data.try_reserve_exact(count).is_err() {
                                return err("busy");
                            }
                            s.data.extend_from_slice(&data.0);
                            self.version = self.version.wrapping_add(1);
                            Ok(())
                        }
                    }
                    _ => Err("invalid"),
                };
                match result {
                    Ok(()) => R::Write {
                        count: count as u32,
                    },
                    Err(code) => err(code),
                }
            }
            T::Clunk { fid } => {
                let Some(i) = self.find(fid) else {
                    return err("invalid");
                };
                let f = self.fids.swap_remove(i);
                if f.node.kind == Kind::Display
                    && matches!(f.open, Some(Open::Write))
                    && self.valid(f.node)
                {
                    let s = self.context.as_mut().unwrap().stage.as_mut().unwrap();
                    s.sealed = true;
                    self.version = self.version.wrapping_add(1);
                }
                R::Clunk
            }
            // Serial trusted fixture: never has an outstanding decoder or
            // event operation. Not the contract's tag-specific Tflush.
            T::Flush { .. } => R::Flush,
            _ => err("unsupported"),
        }
    }
}

fn encode_fixture_tape(background: Color) -> Vec<u8> {
    let mut builder = DisplayListBuilder::new();
    let fill = |rect, color| FillRect {
        rect,
        color,
        compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
        background_color_animation_effect: EffectNodeIndex::NONE,
    };
    builder.append(
        &fill(IntRect::new(0, 0, 127, 61), background),
        &[],
        ContextRef::default(),
    );
    builder.append(
        &fill(IntRect::new(7, 8, 79, 37), Color::from_rgb(255, 0, 0)),
        &[],
        ContextRef::default(),
    );
    let tape = builder.finish();
    let mut encoder = Encoder::new();
    encoder
        .encode(&PackedChunkSize {
            record_bytes: tape.bytes.len() as u64,
            run_count: tape.command_runs.len() as u64,
        })
        .unwrap();
    let (mut bytes, attachments) = encoder.finish();
    assert!(attachments.is_empty());
    bytes.extend_from_slice(&tape.bytes);
    bytes.extend_from_slice(tape.command_runs.as_slice().as_bytes());
    bytes
}

struct Fd(i32);
impl Fd {
    fn open(path: &str, mode: u32) -> Option<Self> {
        let path = CString::new(path).ok()?;
        let fd = r9_native::open(&path, mode);
        if fd >= 0 { Some(Self(fd)) } else { None }
    }
    fn bytes(&self) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        let mut buf = [0; 1031];
        loop {
            let count = usize::try_from(r9_native::read(self.0, &mut buf)).ok()?;
            if count == 0 {
                return Some(bytes);
            }
            if count > buf.len() || bytes.len() + count > MAX_PNG {
                return None;
            }
            bytes.extend_from_slice(&buf[..count]);
        }
    }
}
impl Drop for Fd {
    fn drop(&mut self) {
        r9_native::close(self.0);
    }
}
fn read_file(path: &str) -> Option<Vec<u8>> {
    Fd::open(path, r9_native::OREAD)?.bytes()
}

fn file_stat(path: &str) -> Option<p9::Stat> {
    let mut buf = [0; 512];
    let path = CString::new(path).ok()?;
    let n = usize::try_from(r9_native::stat(&path, &mut buf)).ok()?;
    p9::Stat::decode(&mut buf.get(..n)?).ok()
}
fn listed_png(path: &str) -> Option<p9::Stat> {
    let bytes = read_file(path)?;
    let mut records = bytes.as_slice();
    while !records.is_empty() {
        let stat = p9::Stat::decode(&mut records).ok()?;
        if stat.name == "png" {
            return Some(stat);
        }
    }
    None
}
fn client_fixture() -> Option<Vec<u8>> {
    let check = |ok: bool, label: &str| {
        if !ok {
            r9_native::fprint(2, format_args!("compositor fixture: failed {label}\n"));
        }
        ok.then_some(())
    };
    let id = read_file("/env/contexts/new")?;
    let id = std::str::from_utf8(&id).ok()?.trim().parse::<u64>().ok()?;
    let root = format!("/env/contexts/{id}");
    check(
        Fd::open("/env/contexts/new", r9_native::OREAD).is_none(),
        "one context cap",
    )?;
    let ctl = |command: &str| {
        Fd::open(&format!("{root}/ctl"), r9_native::OWRITE)
            .is_some_and(|fd| r9_native::write(fd.0, command.as_bytes()) == command.len() as isize)
    };
    let current = || {
        let bytes = read_file(&format!("{root}/staging/current"))?;
        std::str::from_utf8(&bytes).ok()?.trim().parse::<u64>().ok()
    };
    let display = |id: u64| {
        Fd::open(
            &format!("{root}/staging/{id}/display-list"),
            r9_native::OWRITE,
        )
    };
    let frame = |id: u64| format!("{root}/frames/{id}/pixels");
    let info = || read_file(&format!("{root}/info"));
    check(!ctl("begin\n"), "begin before resize")?;
    check(!ctl("resize 257 61\n"), "configured dimension limit")?;
    check(ctl("resize 127 61\n") && ctl("begin\n"), "resize and begin")?;
    check(!ctl("begin\n"), "one active generation")?;
    let abandoned = current()?;
    let stale = display(abandoned)?;
    check(r9_native::write(stale.0, b"x") == 1, "write before resize")?;
    check(ctl("resize 127 61\n"), "resize abandons active generation")?;
    check(
        r9_native::write(stale.0, b"x") < 0,
        "stale staging write after resize",
    )?;
    drop(stale);
    check(
        !ctl(&format!("commit {abandoned}\n")),
        "stale generation commit",
    )?;
    check(ctl("begin\n"), "begin after resize")?;
    let first = current()?;
    check(first > abandoned, "generation IDs never reused")?;
    let first_tape = encode_fixture_tape(Color::from_rgb(0, 0, 255));
    let fd = display(first)?;
    check(
        r9_native::write(fd.0, &first_tape[..13]) == 13,
        "first partial write",
    )?;
    check(
        r9_native::pwrite(fd.0, b"x", 1) < 0,
        "reject overlapping write",
    )?;
    check(
        r9_native::write(fd.0, &first_tape[13..]) == (first_tape.len() - 13) as isize,
        "remaining write",
    )?;
    check(!ctl(&format!("commit {first}\n")), "unsealed commit")?;
    drop(fd);
    check(ctl(&format!("commit {first}\n")), "publish first")?;
    let meta_path = format!("{root}/frames/{first}/info");
    let png_path = format!("{root}/frames/{first}/png");
    let lazy_meta = Fd::open(&meta_path, r9_native::OREAD)?;
    let metadata = read_file(&meta_path)?;
    check(metadata==format!("v1 generation={first} width=127 height=61 stride=508 format=RGBA8888 bytes=30988 png=lazy commit-time=0\n").into_bytes(),"frame metadata")?;
    let frame_dir = format!("{root}/frames/{first}");
    let lazy = file_stat(&png_path)?;
    let listed = listed_png(&frame_dir)?;
    check(
        lazy.length == 0 && lazy.qid.version == 0 && listed.length == 0 && listed.qid == lazy.qid,
        "stat and directory leave PNG lazy",
    )?;
    check(
        Fd::open(&png_path, r9_native::OWRITE).is_none(),
        "reject PNG write",
    )?;
    check(
        file_stat(&png_path)?.qid == lazy.qid && file_stat(&png_path)?.length == 0,
        "failed open leaves PNG lazy",
    )?;
    let old_png = Fd::open(&png_path, r9_native::OREAD)?;
    let png = read_file(&png_path)?;
    check(
        !png.is_empty() && {
            let ready = file_stat(&png_path)?;
            let listed = listed_png(&frame_dir)?;
            let mut buf = [0; 512];
            let n = usize::try_from(r9_native::fstat(old_png.0, &mut buf)).ok()?;
            let open_stat = p9::Stat::decode(&mut buf.get(..n)?).ok()?;
            ready.qid.path == lazy.qid.path
                && ready.qid.version == 1
                && ready.length == png.len() as u64
                && listed.qid == ready.qid
                && listed.length == ready.length
                && open_stat.qid == ready.qid
                && open_stat.length == ready.length
        },
        "materialized PNG length and version",
    )?;
    check(
        lazy_meta.bytes()? == metadata,
        "open lazy metadata preserved",
    )?;
    drop(lazy_meta);
    check(
        read_file(&meta_path)?.windows(9).any(|w| w == b"png=ready"),
        "new metadata advertises PNG ready",
    )?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(&png))
        .read_info()
        .ok()?;
    check(
        (
            decoder.info().width,
            decoder.info().height,
            decoder.info().color_type,
            decoder.info().bit_depth,
        ) == (127, 61, png::ColorType::Rgba, png::BitDepth::Eight),
        "service PNG dimensions and format",
    )?;
    let mut decoded = vec![0; 127 * 61 * 4];
    check(
        decoder.next_frame(&mut decoded).ok()?.buffer_size() == decoded.len(),
        "decode service PNG",
    )?;
    decoder.finish().ok()?;
    let old = Fd::open(&frame(first), r9_native::OREAD)?;
    let first_pixels = read_file(&frame(first))?;
    check(
        decoded == first_pixels,
        "9P PNG matches all independently read raster bytes",
    )?;
    check(first_pixels.len() == 127 * 61 * 4, "packed pixel extent")?;
    for (index, pixel) in first_pixels.as_chunks::<4>().0.iter().enumerate() {
        let x = index % 127;
        let y = index / 127;
        let expected = if (7..86).contains(&x) && (8..45).contains(&y) {
            [255, 0, 0, 255]
        } else {
            [0, 0, 255, 255]
        };
        check(*pixel == expected, "actual raster pixels")?;
    }
    // Both the next frame and the blocked third generation are genuine
    // upstream display lists, not generated pixel placeholders.
    let stage = |color: Color| -> Option<u64> {
        check(ctl("begin\n"), "begin successor")?;
        let id = current()?;
        let tape = encode_fixture_tape(color);
        let fd = display(id)?;
        check(
            r9_native::write(fd.0, &tape) == tape.len() as isize,
            "stage successor",
        )?;
        drop(fd);
        Some(id)
    };
    let status_snapshot = Fd::open(&format!("{root}/info"), r9_native::OREAD)?;
    let old_status = info()?;
    let second = stage(Color::from_rgb(0, 255, 0))?;
    check(ctl(&format!("commit {second}\n")), "publish second")?;
    check(
        status_snapshot.bytes()? == old_status,
        "immutable open info snapshot",
    )?;
    drop(status_snapshot);
    let third = stage(Color::from_rgb(255, 255, 255))?;
    check(!ctl(&format!("commit {third}\n")), "leased old frame busy")?;
    check(
        old.bytes()? == first_pixels,
        "old frame immutable while latest advances",
    )?;
    check(
        info()?.starts_with(format!("v1 latest={second} ").as_bytes()),
        "failed commit preserves latest",
    )?;
    drop(old);
    check(
        !ctl(&format!("commit {third}\n")),
        "PNG lease alone pins old frame",
    )?;
    check(old_png.bytes()? == png, "immutable PNG across later commit")?;
    drop(old_png);
    check(ctl(&format!("commit {third}\n")), "retry after lease clunk")?;
    check(
        Fd::open(&frame(first), r9_native::OREAD).is_none(),
        "evicted frame stale",
    )?;
    let third_pixels = read_file(&frame(third))?;
    check(
        third_pixels.len() == first_pixels.len() && third_pixels[..4] == [255, 255, 255, 255],
        "third rendered pixels",
    )?;
    check(ctl("begin\n"), "begin malformed generation")?;
    let bad = current()?;
    let fd = display(bad)?;
    check(
        r9_native::write(fd.0, b"bad") == 3,
        "stage malformed payload",
    )?;
    drop(fd);
    check(!ctl(&format!("commit {bad}\n")), "malformed data rejected")?;
    check(
        info()?.starts_with(format!("v1 latest={third} ").as_bytes()),
        "malformed commit preserves latest",
    )?;
    check(
        ctl(&format!("abandon {bad}\n")),
        "abandon malformed generation",
    )?;
    check(ctl("release\n"), "release writer context")?;
    check(
        Fd::open(&frame(third), r9_native::OREAD).is_none(),
        "released context inaccessible",
    )?;
    Some(png)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn r9_compositor_child(number: *const core::ffi::c_char) -> i32 {
    if number.is_null() {
        return 1;
    }
    // SAFETY: C++ entry passes the live exec argument.
    let Some(fd) = unsafe { CStr::from_ptr(number) }
        .to_str()
        .ok()
        .and_then(|s| s.parse::<i32>().ok())
    else {
        return 1;
    };
    if !(3..64).contains(&fd) {
        return 1;
    }
    match serve_stream(fd, Server::new()) {
        Ok(()) => {
            r9_native::fprint(2, format_args!("compositor fixture: peer closed\n"));
            0
        }
        Err(error) => {
            r9_native::fprint(2, format_args!("compositor fixture: {error}\n"));
            1
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn r9_compositor_probe() -> bool {
    use r9_native::{MREPL, RFNAMEG, close, exec, exits, fork, mount, pipe, rfork, unmount, wait};
    if rfork(RFNAMEG) < 0 {
        return false;
    }
    let mut pair = [-1; 2];
    if pipe(&mut pair) < 0 {
        return false;
    }
    let [client, server] = pair;
    let argument = CString::new(server.to_string()).unwrap();
    let pid = fork();
    if pid < 0 {
        close(client);
        close(server);
        return false;
    }
    if pid == 0 {
        close(client);
        if rfork(RFNAMEG) < 0 {
            exits("compositor private namespace failed");
        }
        exec(
            c"/bin/stdgfx",
            &[c"stdgfx", c"compositor-fixture", &argument],
        );
        exits("compositor fixture exec failed");
    }
    close(server);
    // Bound actual startup readiness with the same JetStream request
    // helper as the fontsrv fixture; the kernel mount renegotiates.
    if !matches!(crate::fontsrv_client::protocol_rpc(client,p9::Tmessage::Version{
        msize:MAXRPC as u32,version:p9::VERSION_9P2000.into()
    }),Some(p9::Rmessage::Version{version,..}) if version==p9::VERSION_9P2000)
    {
        close(client);
        crate::fontsrv_service::abort_service(pid);
        return false;
    }
    if mount(client, -1, c"/env", MREPL, None) < 0 {
        close(client);
        crate::fontsrv_service::abort_service(pid);
        return false;
    }
    let png = client_fixture();
    if unmount(None, c"/env") != 0 {
        crate::fontsrv_service::abort_service(pid);
        return false;
    }
    if !wait().is_some_and(|w| w.pid == pid && w.msg().is_empty()) {
        return false;
    }
    let Some(png) = png else {
        return false;
    };
    // Publish the exact encoded PNG retrieved through the mounted 9P file,
    // independently decoded and compared against the native pixel readback.
    use std::fmt::Write;
    let mut hex = String::with_capacity(png.len() * 2);
    for byte in png {
        write!(&mut hex, "{byte:02x}").unwrap();
    }
    println!("r9 guest-png compositor-frame {hex}");
    r9_native::fprint(
        2,
        format_args!(
            "r9 actual compositor 9P: delegated process, frame commit, immutable pixel/PNG leases, lazy PNG and busy retry ok\n"
        ),
    );
    true
}
