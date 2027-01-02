// First trusted native compositor file slice of docs/ladybird-compositor-9p.md.
// One context, real upstream rectangle/glyph tapes, no reader grants,
// untrusted admission. Event reads support tag-specific cancellation;
// the serial raster/PNG operations do not yet support worker cancellation or #299 isolation.
use crate::fontsrv_runner::{StreamService, serve_stream};
use crate::replay_probe::{render_bound_frame, render_rect_frame, render_resource_frame};
use jetstream_9p::core as p9;
use jetstream_wireformat::{Data, WireFormat};
use libcompositing_rust::display_list::{
    IntoBytes,
    builder::{DisplayListBuilder, RecordedDisplayList},
    commands::{ContextRef, EffectNodeIndex, FillRect, FontResourceId},
    storage::{PackedChunkSize, receive_packed_chunks},
};
use libcompositing_rust::font_description::FontDescription;
use libgfx_rust::{Color, CompositingAndBlendingOperator, IntRect};
use libgfx_rust::{font::FontHandle, font_data::FontData};
use libipc_rust::wire::{Decoder, Encoder};
use std::{
    collections::VecDeque,
    ffi::{CStr, CString},
    sync::Arc,
};

const MAXRPC: usize = crate::fontsrv_classic_server::MAXRPC;
const MAX_EXTENT: u32 = 256;
const MAX_STAGE: usize = 64 * 1024;
const MAX_FONTS: usize = 2;
// Two retained encodings, at most 512 KiB apiece. Both trusted fixture
// extent caps (256 and 320) fit even incompressible RGBA in this bound.
const MAX_PNG: usize = 512 * 1024;
const MAX_FIDS: usize = 64;
const MAX_EVENTS: usize = 64;
const MAX_EVENT_FIDS: usize = 8;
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
    Event,
    Typeface,
    Font,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Node {
    kind: Kind,
    context: u64,
    generation: u64,
    resource: u64,
    resource_slot: u8,
}
impl Node {
    fn root(kind: Kind) -> Self {
        Self {
            kind,
            context: 0,
            generation: 0,
            resource: 0,
            resource_slot: 0,
        }
    }
    fn within(self, kind: Kind) -> Self {
        Self {
            kind,
            resource: 0,
            resource_slot: 0,
            ..self
        }
    }
    fn context(id: u64, kind: Kind) -> Self {
        Self {
            kind,
            context: id,
            generation: 0,
            resource: 0,
            resource_slot: 0,
        }
    }
    fn generation(self, id: u64, kind: Kind) -> Self {
        Self {
            kind,
            generation: id,
            resource: 0,
            resource_slot: 0,
            ..self
        }
    }
    fn resource(self, kind: Kind, id: u64, slot: u8) -> Self {
        Self {
            kind,
            resource: id,
            resource_slot: slot,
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
            Event => "event".into(),
            Typeface => format!("typeface-{}", self.resource),
            Font => format!("font-{}", self.resource),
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
            Ctl | Info | Staging | Frames | Event => Self::context(self.context, Context),
            Current | Stage => Self::context(self.context, Staging),
            Display | Resources => self.within(Stage),
            Typeface | Font => self.within(Resources),
            Frame => Self::context(self.context, Frames),
            FrameInfo | Pixels | Png => self.within(Frame),
        }
    }
    fn mode(self) -> u32 {
        match self.kind {
            Kind::Ctl | Kind::Display | Kind::Typeface | Kind::Font => 0o200,
            Kind::Resources => p9::P9_DMDIR | 0o733,
            _ if self.directory() => p9::P9_DMDIR | 0o555,
            _ => 0o444,
        }
    }
    fn qid(self, version: u32) -> p9::Qid {
        // Context and generation IDs are monotonic and never re-used;
        // the kind tag and bounded font slot distinguish nodes that share a generation.
        // Bit 7 is reserved for the second font slot, never derived from a wire ID.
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
            path: (id << 8) | ((self.resource_slot as u64) << 7) | self.kind as u64,
        }
    }
}
struct Stage {
    id: u64,
    extent: (u32, u32),
    data: Vec<u8>,
    opened: bool,
    sealed: bool,
    typeface: Option<Resource>,
    fonts: Vec<Resource>,
}
struct Resource {
    id: u64,
    bytes: Vec<u8>,
    sealed: bool,
}
impl Stage {
    fn slot(&self, node: Node) -> Option<&Resource> {
        let resource = match node.kind {
            Kind::Typeface if node.resource_slot == 0 => self.typeface.as_ref(),
            Kind::Font => self.fonts.get(node.resource_slot as usize),
            _ => None,
        }?;
        (resource.id == node.resource).then_some(resource)
    }
    fn slot_mut(&mut self, node: Node) -> Option<&mut Resource> {
        let resource = match node.kind {
            Kind::Typeface if node.resource_slot == 0 => self.typeface.as_mut(),
            Kind::Font => self.fonts.get_mut(node.resource_slot as usize),
            _ => None,
        }?;
        (resource.id == node.resource).then_some(resource)
    }
    fn len(&self) -> usize {
        self.data.len()
            + self.typeface.as_ref().map_or(0, |r| r.bytes.len())
            + self.fonts.iter().map(|r| r.bytes.len()).sum::<usize>()
    }
    fn bound_fonts(&self) -> Result<Vec<(FontResourceId, FontHandle)>, &'static str> {
        let face = match &self.typeface {
            None if self.fonts.is_empty() => return Ok(Vec::new()),
            Some(face)
                if face.sealed
                    && !self.fonts.is_empty()
                    && self.fonts.len() <= MAX_FONTS
                    && self.fonts.iter().all(|r| r.sealed) =>
            {
                face
            }
            _ => return Err("invalid"),
        };
        // Upstream font realization/shaping can initialize secure hash maps.
        // Fail closed before unpacking or decoding without native entropy.
        let mut entropy = [0u8; 16];
        if !r9_native::secure_random(&mut entropy) {
            r9_native::fprint(
                2,
                format_args!(
                    "r9 compositor font server: entropy gate rejected before font realization\n"
                ),
            );
            return Err("entropy-required");
        }
        // Restricted trusted acceptance: only exact pinned WOFF2 data is
        // supported. No arbitrary font admission, host path or shared pointer.
        if face.bytes != crate::font_unpack_probe::FIRA {
            return Err("invalid");
        }
        let data = FontData::unpack(&face.bytes).map_err(|_| "invalid")?;
        let local_face = data.typeface(0, None).map_err(|_| "invalid")?;
        let mut fonts = Vec::new();
        for desc in &self.fonts {
            if desc.bytes.len() > 256 {
                return Err("invalid");
            }
            let mut decoder = Decoder::new(&desc.bytes, []);
            let description: FontDescription = decoder.decode().map_err(|_| "invalid")?;
            if decoder.remaining_bytes() != 0
                || description.id != FontResourceId(desc.id)
                || description.typeface_id != face.id
                || !description.point_size.is_finite()
                || !(6.0..=24.0).contains(&description.point_size)
                || description.is_invisible
                || description.is_bold
                || description.oblique_angle != 0.0
                || !description.variations.is_empty()
                || !description.palette_overrides.is_empty()
                || description.palette_index != 0
                || ![
                    description.ascent_override,
                    description.descent_override,
                    description.line_gap_override,
                ]
                .iter()
                .all(|v| v.is_nan())
            {
                return Err("invalid");
            }
            let font = description.font(&local_face).ok_or("invalid")?;
            fonts.push((description.id, font));
        }
        Ok(fonts)
    }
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
fn encode_png(frame: &Frame, max_extent: u32) -> Result<Vec<u8>, &'static str> {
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
        || w > max_extent
        || h > max_extent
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
    events: VecDeque<(u64, String)>,
}
#[derive(Clone, Copy)]
struct PendingEvent {
    tag: u16,
    fid: u32,
    count: usize,
}
struct EventCursor {
    seq: u64,
    terminal: Option<(u64, bool)>,
}
impl Context {
    fn publish_event(&mut self, seq: u64, message: String) {
        debug_assert_eq!(self.seq.checked_add(1), Some(seq));
        if self.events.len() == MAX_EVENTS {
            self.events.pop_front();
        }
        self.events
            .push_back((seq, format!("v1 {seq} {message}\n")));
        self.seq = seq;
    }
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
    Event(EventCursor),
    Write,
}
struct Fid {
    id: u32,
    node: Node,
    open: Option<Open>,
    open_qid: Option<p9::Qid>,
}
struct Server {
    max_extent: u32,
    negotiated: bool,
    attached: bool,
    msize: u32,
    version: u32,
    next_context: u64,
    next_generation: u64,
    context: Option<Context>,
    fids: Vec<Fid>,
    pending: Vec<PendingEvent>,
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
    fn new(max_extent: u32) -> Self {
        Self {
            max_extent,
            negotiated: false,
            attached: false,
            msize: 0,
            version: 0,
            next_context: 1,
            next_generation: 1,
            context: None,
            fids: Vec::new(),
            pending: Vec::new(),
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
            Typeface | Font => ctx
                .stage
                .as_ref()
                .is_some_and(|s| s.id == n.generation && s.slot(n).is_some()),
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
            Context => [Ctl, Info, Staging, Frames, Event]
                .map(|k| n.within(k))
                .to_vec(),
            Staging => {
                let mut children = vec![n.within(Current)];
                if let Some(s) = self.context.as_ref().and_then(|c| c.stage.as_ref()) {
                    children.push(n.generation(s.id, Stage));
                }
                children
            }
            Stage => [Display, Resources].map(|k| n.within(k)).to_vec(),
            Resources => {
                let s = self.context.as_ref().unwrap().stage.as_ref().unwrap();
                let mut children = Vec::new();
                if let Some(r) = &s.typeface {
                    children.push(n.resource(Typeface, r.id, 0));
                }
                children.extend(
                    s.fonts
                        .iter()
                        .enumerate()
                        .map(|(i, r)| n.resource(Font, r.id, i as u8)),
                );
                children
            }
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
        if n.kind == Kind::Event {
            qid.version = self.context.as_ref().map_or(0, |c| c.seq as u32);
        } else if matches!(n.kind, Kind::Frame | Kind::FrameInfo | Kind::Png) {
            qid.version = self.frame(n).map_or(0, |f| f.png.version());
        }
        qid
    }
    fn stat(&self, n: Node) -> p9::Stat {
        let length = match n.kind {
            Kind::Pixels => self.frame(n).map_or(0, |f| f.pixels.len() * 4),
            Kind::Png => self.frame(n).map_or(0, |f| f.png.len()),
            Kind::Typeface | Kind::Font => self
                .context
                .as_ref()
                .and_then(|c| c.stage.as_ref())
                .and_then(|s| s.slot(n))
                .map_or(0, |r| r.bytes.len()),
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
    // A pending read owns only a tag/fid/count, not a cursor advance.
    // The serial dispatcher linearizes reply delivery before reading another
    // request; canceling before this point leaves the cursor unchanged.
    fn event_reply(&mut self, fid: u32, count: usize) -> Option<p9::Rmessage> {
        let i = self.find(fid)?;
        let f = &mut self.fids[i];
        let Some(Open::Event(cursor)) = &mut f.open else {
            return Some(err("permission"));
        };
        if count == 0 {
            return Some(read_reply(&[], 0, 0));
        }
        let (seq, line) = if let Some((seq, delivered)) = cursor.terminal {
            if delivered {
                return Some(read_reply(&[], 0, 0));
            }
            (seq, format!("v1 {seq} error released\n"))
        } else {
            let Some(c) = self.context.as_ref().filter(|c| c.id == f.node.context) else {
                return Some(err("stale"));
            };
            if cursor.seq == c.seq {
                return None;
            }
            let next = cursor.seq.checked_add(1)?;
            if c.events.front().is_some_and(|(seq, _)| next < *seq) {
                (
                    c.seq,
                    format!("v1 {} gap {}\n", c.seq, c.frames.last().map_or(0, |f| f.id)),
                )
            } else {
                let (seq, line) = c.events.iter().find(|(seq, _)| *seq == next)?;
                (*seq, line.clone())
            }
        };
        if line.len() > count {
            return Some(err("too-small"));
        }
        cursor.seq = seq;
        if let Some((_, delivered)) = &mut cursor.terminal {
            *delivered = true;
        }
        Some(read_reply(line.as_bytes(), 0, count))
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
                if w == 0 || h == 0 || w > self.max_extent || h > self.max_extent {
                    return Err("too-large");
                }
                let seq = c.seq.checked_add(1).ok_or("too-large")?;
                c.extent = (w, h);
                c.stage = None;
                c.publish_event(seq, format!("resize {w} {h}"));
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
                    typeface: None,
                    fonts: Vec::new(),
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
                let fonts = s.bound_fonts()?;
                let replace_oldest = c.frames.len() == 2;
                if replace_oldest && Arc::strong_count(&c.frames[0].pixels) > 1 {
                    return Err("busy");
                }
                let (w, h) = s.extent;
                let refs: Vec<_> = fonts.iter().map(|(id, font)| (*id, font)).collect();
                let pixels = if refs.is_empty() {
                    render_rect_frame(&tape, w as i32, h as i32)
                } else {
                    render_resource_frame(&tape, w as i32, h as i32, &refs)
                }
                .ok_or("invalid")?;
                // The serial dispatcher prevents a lease change during
                // replay. Keep both committed frames until admission and
                // rendering succeed; only then replace the oldest.
                if replace_oldest {
                    c.frames.remove(0);
                }
                c.frames.push(Frame {
                    id,
                    extent: s.extent,
                    pixels: Arc::new(pixels),
                    png: PngState::Lazy,
                });
                c.stage = None;
                c.publish_event(seq, format!("frame {id}"));
            }
            ["release"] => {
                let terminal = c.seq.saturating_add(1);
                self.context = None;
                // Only writer fids exist in this profile. Revoke their
                // backing even if the client keeps stale fid numbers.
                for f in &mut self.fids {
                    if let Some(Open::Event(cursor)) = &mut f.open {
                        if cursor.terminal.is_none() {
                            cursor.terminal = Some((terminal, false));
                        }
                    } else if f.node.context != 0 {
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
            != if matches!(
                n.kind,
                Kind::Ctl | Kind::Display | Kind::Typeface | Kind::Font
            ) {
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
                    events: VecDeque::new(),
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
            Kind::Typeface | Kind::Font => return err("busy"),
            Kind::Event => {
                if self
                    .fids
                    .iter()
                    .filter(|f| matches!(f.open, Some(Open::Event(_))))
                    .count()
                    >= MAX_EVENT_FIDS
                {
                    return err("busy");
                }
                Open::Event(EventCursor {
                    seq: self.context.as_ref().unwrap().seq,
                    terminal: None,
                })
            }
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
                    match encode_png(frame, self.max_extent) {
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
    fn dispatch_frame(&mut self, frame: p9::Tframe) -> Result<Vec<p9::Rframe>, &'static str> {
        use p9::{Rmessage as R, Tmessage as T};
        if !self.negotiated && !matches!(frame.msg, T::Version { .. }) {
            return Ok(vec![p9::Rframe {
                tag: frame.tag,
                msg: err("invalid"),
            }]);
        }
        if self.pending.iter().any(|p| p.tag == frame.tag) {
            return Err("duplicate outstanding 9P tag");
        }
        let tag = frame.tag;
        let mut replies = Vec::new();
        let msg = match frame.msg {
            T::Flush { oldtag } => {
                self.pending.retain(|p| p.tag != oldtag);
                R::Flush
            }
            T::Read { fid, count, .. }
                if self
                    .find(fid)
                    .is_some_and(|i| matches!(self.fids[i].open, Some(Open::Event(_)))) =>
            {
                if self.pending.iter().any(|p| p.fid == fid) {
                    err("busy")
                } else {
                    let count = count.min(self.msize - 24) as usize;
                    match self.event_reply(fid, count) {
                        Some(reply) => reply,
                        None => {
                            if self.pending.len() >= MAX_EVENT_FIDS {
                                err("busy")
                            } else {
                                self.pending.push(PendingEvent { tag, fid, count });
                                return Ok(replies);
                            }
                        }
                    }
                }
            }
            T::Clunk { fid } => {
                if let Some(i) = self.pending.iter().position(|p| p.fid == fid) {
                    let canceled = self.pending.remove(i);
                    replies.push(p9::Rframe {
                        tag: canceled.tag,
                        msg: err("interrupted"),
                    });
                }
                self.dispatch(T::Clunk { fid })
            }
            T::Version { .. } => {
                self.pending.clear();
                self.dispatch(frame.msg)
            }
            _ => self.dispatch(frame.msg),
        };
        replies.push(p9::Rframe { tag, msg });
        let mut i = 0;
        while i < self.pending.len() {
            let pending = self.pending[i];
            if let Some(msg) = self.event_reply(pending.fid, pending.count) {
                self.pending.remove(i);
                replies.push(p9::Rframe {
                    tag: pending.tag,
                    msg,
                });
            } else {
                i += 1;
            }
        }
        Ok(replies)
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
            T::Create {
                fid,
                name,
                perm,
                mode,
            } => {
                let Some(i) = self.find(fid) else {
                    return err("invalid");
                };
                let n = self.fids[i].node;
                if n.kind != Kind::Resources
                    || !self.valid(n)
                    || self.fids[i].open.is_some()
                    || perm != 0o200
                    || mode != p9::P9_OWRITE
                {
                    return err("permission");
                }
                let (kind, id) = if let Some(id) = name.strip_prefix("typeface-") {
                    (Kind::Typeface, id)
                } else if let Some(id) = name.strip_prefix("font-") {
                    (Kind::Font, id)
                } else {
                    return err("invalid");
                };
                let Ok(number) = id.parse::<u64>() else {
                    return err("invalid");
                };
                if number == 0 || number.to_string() != id {
                    return err("invalid");
                }
                let s = self.context.as_mut().unwrap().stage.as_mut().unwrap();
                let resource = Resource {
                    id: number,
                    bytes: Vec::new(),
                    sealed: false,
                };
                let slot = match kind {
                    Kind::Typeface if s.typeface.is_none() => {
                        s.typeface = Some(resource);
                        0
                    }
                    Kind::Font
                        if s.fonts.len() < MAX_FONTS && !s.fonts.iter().any(|r| r.id == number) =>
                    {
                        let slot = s.fonts.len() as u8;
                        s.fonts.push(resource);
                        slot
                    }
                    _ => return err("busy"),
                };
                let node = n.resource(kind, number, slot);
                self.version = self.version.wrapping_add(1);
                let qid = self.qid(node);
                self.fids[i].node = node;
                self.fids[i].open = Some(Open::Write);
                self.fids[i].open_qid = Some(qid);
                R::Create {
                    qid,
                    iounit: self.msize - 24,
                }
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
                    Kind::Typeface | Kind::Font => {
                        let s = self.context.as_mut().unwrap().stage.as_mut().unwrap();
                        let total = s.len();
                        let resource = s.slot_mut(n).unwrap();
                        let cap = if n.kind == Kind::Typeface {
                            crate::font_unpack_probe::FIRA.len()
                        } else {
                            256
                        };
                        if resource.sealed || offset != resource.bytes.len() as u64 {
                            Err("invalid")
                        } else if count > cap - resource.bytes.len() || count > MAX_STAGE - total {
                            Err("too-large")
                        } else if resource.bytes.try_reserve_exact(count).is_err() {
                            Err("busy")
                        } else {
                            resource.bytes.extend_from_slice(&data.0);
                            self.version = self.version.wrapping_add(1);
                            Ok(())
                        }
                    }
                    Kind::Display => {
                        let s = self.context.as_mut().unwrap().stage.as_mut().unwrap();
                        if s.sealed || offset != s.data.len() as u64 {
                            Err("invalid")
                        } else if count == 0 {
                            Ok(())
                        } else if count > MAX_STAGE - s.len() {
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
                if matches!(f.node.kind, Kind::Typeface | Kind::Font)
                    && matches!(f.open, Some(Open::Write))
                    && self.valid(f.node)
                {
                    let s = self.context.as_mut().unwrap().stage.as_mut().unwrap();
                    s.slot_mut(f.node).unwrap().sealed = true;
                    self.version = self.version.wrapping_add(1);
                }
                R::Clunk
            }
            // Tagged flush is handled in dispatch_frame; no worker operations.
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

// Test the actual delegated 9P channel before mounting it. Explicit tags
// permit multiple outstanding reads on a single native transport.
struct EventWire(i32);
impl EventWire {
    fn send(&self, tag: u16, msg: p9::Tmessage) -> Option<()> {
        let mut buf = vec![0; MAXRPC];
        let n = p9::encode_tframe(&p9::Tframe { tag, msg }, &mut buf).ok()?;
        let mut left = &buf[..n];
        while !left.is_empty() {
            let n = usize::try_from(r9_native::write(self.0, left)).ok()?;
            if n == 0 || n > left.len() {
                return None;
            }
            left = &left[n..];
        }
        Some(())
    }
    fn recv(&self, tag: u16) -> Option<p9::Rmessage> {
        let mask = 1u64.checked_shl(self.0.try_into().ok()?)?;
        let read_exact = |mut left: &mut [u8]| {
            while !left.is_empty() {
                if r9_native::waitread(mask, 10_000) != mask as i64 {
                    return None;
                }
                let n = usize::try_from(r9_native::read(self.0, left)).ok()?;
                if n == 0 || n > left.len() {
                    return None;
                }
                left = &mut left[n..];
            }
            Some(())
        };
        let mut buf = vec![0; MAXRPC];
        read_exact(&mut buf[..4])?;
        let size = u32::from_le_bytes(buf[..4].try_into().ok()?) as usize;
        if !(7..=MAXRPC).contains(&size) {
            return None;
        }
        read_exact(&mut buf[4..size])?;
        let (reply, used) = p9::decode_rframe(&buf[..size]).ok()?;
        if used != size || reply.tag != tag {
            r9_native::fprint(
                2,
                format_args!(
                    "compositor event fixture: expected reply tag {tag}, got {}\n",
                    reply.tag
                ),
            );
            return None;
        }
        Some(reply.msg)
    }
    fn rpc(&self, msg: p9::Tmessage) -> Option<p9::Rmessage> {
        let tag = if matches!(msg, p9::Tmessage::Version { .. }) {
            p9::NOTAG
        } else {
            17
        };
        self.send(tag, msg)?;
        self.recv(tag)
    }
}

fn event_protocol_fixture(fd: i32) -> Option<()> {
    use p9::{Rmessage as R, Tmessage as T};
    let wire = EventWire(fd);
    let check = |ok: bool, label: &str| {
        if !ok {
            r9_native::fprint(
                2,
                format_args!("compositor event fixture: failed {label}\n"),
            );
        }
        ok.then_some(())
    };
    let walk = |fid, names: &[&str]| T::Walk {
        fid: 1,
        newfid: fid,
        wname: names.iter().map(|s| (*s).into()).collect(),
    };
    let open = |fid, mode| T::Open { fid, mode };
    let read = |fid, count| T::Read {
        fid,
        count,
        offset: 777,
    }; // event offset is ignored
    let record = |msg: R, text: &str| matches!(msg,R::Read{data} if data.0==text.as_bytes());
    let ctl = |command: &str| matches!(wire.rpc(T::Write{fid:3,offset:0,data:Data(command.as_bytes().to_vec())}),Some(R::Write{count}) if count as usize==command.len());
    let version = || T::Version {
        msize: MAXRPC as u32,
        version: p9::VERSION_9P2000.into(),
    };
    check(
        matches!(
            wire.rpc(T::Attach {
                fid: 1,
                afid: u32::MAX,
                uname: "fixture".into(),
                aname: "".into()
            })?,
            R::Attach { .. }
        ),
        "attach",
    )?;
    check(
        matches!(wire.rpc(walk(2,&["contexts","new"]))?,R::Walk{qid} if qid.len()==2),
        "new walk",
    )?;
    check(
        matches!(wire.rpc(open(2, p9::P9_OREAD))?, R::Open { .. }),
        "allocate context",
    )?;
    let R::Read { data } = wire.rpc(T::Read {
        fid: 2,
        count: 32,
        offset: 0,
    })?
    else {
        return None;
    };
    let id = std::str::from_utf8(&data.0).ok()?.trim().to_owned();
    check(
        matches!(wire.rpc(walk(3,&["contexts",&id,"ctl"]))?,R::Walk{qid} if qid.len()==3),
        "ctl walk",
    )?;
    check(
        matches!(wire.rpc(open(3, p9::P9_OWRITE))?, R::Open { .. }),
        "ctl open",
    )?;
    for fid in 4..=11 {
        check(
            matches!(wire.rpc(walk(fid,&["contexts",&id,"event"]))?,R::Walk{qid} if qid.len()==3),
            "event walk",
        )?;
        check(
            matches!(wire.rpc(open(fid, p9::P9_OREAD))?, R::Open { .. }),
            "event open",
        )?;
    }
    check(
        matches!(wire.rpc(walk(12,&["contexts",&id,"event"]))?,R::Walk{qid} if qid.len()==3),
        "ninth event walk",
    )?;
    check(
        matches!(wire.rpc(open(12, p9::P9_OREAD))?, R::Error { .. }),
        "event fid cap",
    )?;
    check(record(wire.rpc(read(4, 0))?, ""), "zero read")?;
    wire.send(40, read(4, 128))?;
    wire.send(41, read(5, 128))?;
    check(
        matches!(wire.rpc(read(4, 128))?, R::Error { .. }),
        "second pending read rejected",
    )?;
    check(
        matches!(wire.rpc(T::Flush { oldtag: 40 })?, R::Flush),
        "flush first tag",
    )?;
    check(ctl("resize 127 61\n"), "resize publishes one event")?;
    check(
        record(wire.recv(41)?, "v1 1 resize 127 61\n"),
        "only unflushed fid wakes",
    )?;
    check(
        matches!(wire.rpc(read(4, 1))?, R::Error { .. }),
        "short read preserves event",
    )?;
    check(
        record(wire.rpc(read(4, 128))?, "v1 1 resize 127 61\n"),
        "flushed cursor unchanged",
    )?;
    check(
        matches!(wire.rpc(T::Stat{fid:4})?,R::Stat{stat} if stat.qid.version==1),
        "event qid sequence",
    )?;
    // Later open starts at current sequence, never replays the previous one.
    check(
        matches!(wire.rpc(T::Clunk { fid: 11 })?, R::Clunk),
        "clunk event slot",
    )?;
    check(
        matches!(wire.rpc(open(12, p9::P9_OREAD))?, R::Open { .. }),
        "reuse event slot",
    )?;
    wire.send(42, read(12, 128))?;
    check(!ctl("resize 0 61\n"), "invalid ctl no event")?;
    check(ctl("begin\n"), "stage actual tape")?;
    // Staging generation is server-assigned; read its ID through 9P.
    check(
        matches!(wire.rpc(walk(13,&["contexts",&id,"staging","current"]))?,R::Walk{qid} if qid.len()==4),
        "current walk",
    )?;
    check(
        matches!(wire.rpc(open(13, p9::P9_OREAD))?, R::Open { .. }),
        "current open",
    )?;
    let R::Read { data } = wire.rpc(T::Read {
        fid: 13,
        count: 32,
        offset: 0,
    })?
    else {
        return None;
    };
    let generation = std::str::from_utf8(&data.0).ok()?.trim().to_owned();
    check(
        matches!(wire.rpc(walk(14,&["contexts",&id,"staging",&generation,"display-list"]))?,R::Walk{qid} if qid.len()==5),
        "display walk",
    )?;
    check(
        matches!(wire.rpc(open(14, p9::P9_OWRITE))?, R::Open { .. }),
        "display open",
    )?;
    let tape = encode_fixture_tape(Color::from_rgb(0, 0, 255));
    let len = tape.len();
    check(
        matches!(wire.rpc(T::Write{fid:14,offset:0,data:Data(tape)})?,R::Write{count} if count as usize==len),
        "actual tape write",
    )?;
    check(
        !ctl(&format!("commit {generation}\n")),
        "unsealed commit emits no event",
    )?;
    check(
        matches!(wire.rpc(T::Clunk { fid: 14 })?, R::Clunk),
        "seal tape",
    )?;
    check(
        ctl(&format!("commit {generation}\n")),
        "actual frame commit",
    )?;
    let frame = format!("v1 2 frame {generation}\n");
    check(
        record(wire.recv(42)?, &frame),
        "late subscriber gets only new frame",
    )?;
    check(
        record(wire.rpc(read(4, 128))?, &frame),
        "existing fid gets frame",
    )?;
    // A pending read on another fid can be clunked, not flushed.
    wire.send(43, read(4, 128))?;
    wire.send(44, T::Clunk { fid: 4 })?;
    check(
        matches!(wire.recv(43)?, R::Error { .. }) && matches!(wire.recv(44)?, R::Clunk),
        "clunk cancels only its pending read",
    )?;
    // Retained history has exactly 64 entries. A slow fid skips to
    // current state with one gap record, then sees only the next record.
    for _ in 0..65 {
        check(ctl("resize 127 61\n"), "bounded history resize")?;
    }
    check(
        record(
            wire.rpc(read(5, 128))?,
            &format!("v1 67 gap {generation}\n"),
        ),
        "bounded gap",
    )?;
    wire.send(45, read(5, 128))?;
    check(ctl("resize 127 61\n"), "resize after gap")?;
    check(
        record(wire.recv(45)?, "v1 68 resize 127 61\n"),
        "gap resumes at next seq",
    )?;
    wire.send(46, read(5, 128))?;
    check(ctl("release\n"), "release context")?;
    check(
        record(wire.recv(46)?, "v1 69 error released\n"),
        "pending reader sees terminal",
    )?;
    check(record(wire.rpc(read(5, 128))?, ""), "terminal EOF")?;
    check(
        record(wire.rpc(read(6, 128))?, "v1 69 error released\n"),
        "slow fid gets sticky terminal not stale history",
    )?;
    check(
        record(wire.rpc(read(6, 128))?, ""),
        "sticky terminal only once",
    )?;
    check(
        matches!(wire.rpc(walk(15,&["contexts","new"]))?,R::Walk{qid} if qid.len()==2),
        "new context walk after release",
    )?;
    check(
        matches!(wire.rpc(open(15, p9::P9_OREAD))?, R::Open { .. }),
        "new context after release",
    )?;
    let R::Read { data } = wire.rpc(T::Read {
        fid: 15,
        count: 32,
        offset: 0,
    })?
    else {
        return None;
    };
    let new_id = std::str::from_utf8(&data.0).ok()?.trim().to_owned();
    check(new_id != id, "context ID never reused")?;
    check(
        matches!(wire.rpc(walk(16,&["contexts",&new_id,"event"]))?,R::Walk{qid} if qid.len()==3),
        "new context event walk",
    )?;
    check(
        matches!(wire.rpc(open(16, p9::P9_OREAD))?, R::Open { .. }),
        "new context event open",
    )?;
    wire.send(47, read(16, 128))?;
    check(
        matches!(wire.rpc(T::Stat { fid: 16 })?, R::Stat { .. }),
        "pending read and stat coexist",
    )?;
    check(
        matches!(wire.rpc(version())?, R::Version { .. }),
        "reset attachment with pending tag",
    )?;
    check(
        matches!(wire.rpc(T::Flush { oldtag: 47 })?, R::Flush),
        "old tag discarded on version reset",
    )?;

    // Mount renegotiates on this same delegated channel; no stale fids
    // from the raw client are retained.
    r9_native::fprint(
        2,
        format_args!(
            "r9 compositor event 9P: broadcast, flush, clunk, bounded gap and terminal EOF ok\n"
        ),
    );
    Some(())
}

struct Fd(i32);
impl Fd {
    fn create(path: &str, mode: u32, perm: u32) -> Option<Self> {
        let path = CString::new(path).ok()?;
        let fd = r9_native::create(&path, mode, perm);
        if fd >= 0 { Some(Self(fd)) } else { None }
    }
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
// This adapter is intentionally read-only and scoped to its caller-supplied
// mounted context. The trusted fixture currently holds the writer mount;
// separate server-granted reader authority remains #299/#245.
struct MountedSurface<'a> {
    root: &'a str,
}

impl r9_surface::ReadAt for Fd {
    fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, r9_surface::Error> {
        let off = i64::try_from(offset).map_err(|_| r9_surface::Error::TooLarge)?;
        // Exercise partial reads across the actual native 9P mount.
        let n = buffer.len().min(1031);
        usize::try_from(r9_native::pread(self.0, &mut buffer[..n], off))
            .map_err(|_| r9_surface::Error::Io)
    }
}

impl r9_surface::ContextFiles for MountedSurface<'_> {
    type File = Fd;

    fn open_read(&mut self, file: r9_surface::ReaderFile) -> Result<Fd, r9_surface::Error> {
        use r9_surface::ReaderFile;
        let root = self.root;
        let path = match file {
            ReaderFile::ContextInfo => format!("{root}/info"),
            ReaderFile::FrameInfo(generation) => format!("{root}/frames/{}/info", generation.get()),
            ReaderFile::Pixels(generation) => format!("{root}/frames/{}/pixels", generation.get()),
        };
        Fd::open(&path, r9_native::OREAD).ok_or(r9_surface::Error::Io)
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
fn glyph_tape(font: &FontHandle, id: FontResourceId) -> RecordedDisplayList {
    use crate::layout::glyph_payload::CommandPayloadBuilder;
    use libcompositing_rust::display_list::commands::{
        DisplayListGlyph, DrawGlyphRun, FontSmoothing,
    };
    use libgfx_rust::{
        FloatPoint, GlyphRunOrientation,
        text_layout::{ShapingLanguage, TextType, shape_text},
    };
    let text: Vec<u16> = "r9-via-9P".encode_utf16().collect();
    let shaped = shape_text(
        font,
        &text,
        TextType::Ltr,
        0.0,
        0.0,
        0.0,
        ShapingLanguage::default(),
    );
    let mut builder = DisplayListBuilder::new();
    builder.append(
        &FillRect {
            rect: IntRect::new(0, 0, 127, 61),
            color: Color::from_rgb(255, 255, 255),
            compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
            background_color_animation_effect: EffectNodeIndex::NONE,
        },
        &[],
        ContextRef::default(),
    );
    let mut payload = CommandPayloadBuilder::new::<DrawGlyphRun>(&builder);
    let glyphs = payload.append_objects(
        shaped
            .glyphs()
            .placed()
            .filter(|g| g.glyph.should_paint())
            .map(|g| DisplayListGlyph {
                position: FloatPoint { x: g.x, y: g.y },
                glyph_id: u32::from(g.glyph.glyph_id),
            }),
    );
    let rect = IntRect::new(8, 12, shaped.width().ceil() as i32, 24);
    builder.append(
        &DrawGlyphRun {
            font_id: id,
            stroke_width: 0.0,
            glyphs,
            rect,
            glyph_bounding_rect: rect,
            translation: FloatPoint { x: 8.0, y: 32.0 },
            scale: 1.0,
            horizontal_scale: 1.0,
            color: Color::from_rgb(33, 51, 68),
            orientation: GlyphRunOrientation::Horizontal,
            font_smoothing: FontSmoothing::Auto,
        },
        payload.inline_data(),
        ContextRef::default(),
    );
    builder.finish()
}
fn packed_tape(tape: &RecordedDisplayList) -> Vec<u8> {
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
fn write_all(fd: &Fd, data: &[u8]) -> Option<()> {
    let mut rest = data;
    while !rest.is_empty() {
        let n = usize::try_from(r9_native::write(fd.0, &rest[..rest.len().min(1024)])).ok()?;
        if n == 0 || n > rest.len().min(1024) {
            return None;
        }
        rest = &rest[n..];
    }
    Some(())
}
fn glyph_resource_fixture(
    root: &str,
    ctl: impl Fn(&str) -> bool,
    current: impl Fn() -> Option<u64>,
) -> Option<Vec<u8>> {
    use libgfx_rust::font::FfiFontRequest;
    let check = |ok: bool, label: &str| {
        if !ok {
            r9_native::fprint(2, format_args!("compositor font fixture: failed {label}\n"));
        }
        ok.then_some(())
    };
    let data = FontData::unpack(crate::font_unpack_probe::FIRA).ok()?;
    let face = data.typeface(0, None).ok()?;
    let font = face.font_for(&FfiFontRequest::at_size(12.0));
    let id = FontResourceId(17777);
    let typeface_id = 27777;
    check(
        font.id().0 != id.0 && face.facts().id.0 != typeface_id,
        "opaque wire IDs differ from local handles",
    )?;
    let tape = glyph_tape(&font, id);
    let packed = packed_tape(&tape);
    // The expected reference is actual local pinned font replay of the same
    // shaped tape, not a raster fabricated by the writer.
    let expected = render_bound_frame(&tape, 127, 61, Some((id, &font)));
    check(expected.is_some(), "local bound glyph replay")?;
    let expected = expected?;
    let ink = expected
        .iter()
        .enumerate()
        .filter(|(_, p)| **p != u32::MAX)
        .collect::<Vec<_>>();
    check(
        ink.len() > 100
            && ink
                .iter()
                .all(|(i, _)| (8..100).contains(&(i % 127)) && (10..52).contains(&(i / 127))),
        "genuine glyph ink in expected bounds",
    )?;
    let description = |face_id| {
        let mut description = FontDescription::of(&font);
        description.id = id;
        description.typeface_id = face_id;
        let mut e = Encoder::new();
        e.encode(&description).unwrap();
        let (bytes, attachments) = e.finish();
        assert!(attachments.is_empty());
        bytes
    };
    let prepare = |face_id: u64| -> Option<(u64, Fd)> {
        check(ctl("begin\n"), "begin glyph generation")?;
        let generation = current()?;
        let base = format!("{root}/staging/{generation}");
        let display = Fd::open(&format!("{base}/display-list"), r9_native::OWRITE)?;
        write_all(&display, &packed)?;
        drop(display);
        check(
            !ctl(&format!("commit {generation}\n")),
            "missing resources rejected",
        )?;
        let font_path = format!("{base}/resources/font-{}", id.0);
        let face_path = format!("{base}/resources/typeface-{typeface_id}");
        check(
            Fd::create(
                &format!("{base}/resources/font-0"),
                r9_native::OWRITE,
                0o200,
            )
            .is_none(),
            "zero ID rejected",
        )?;
        check(
            Fd::create(&font_path, r9_native::OREAD, 0o200).is_none(),
            "wrong create mode rejected",
        )?;
        let descriptor = Fd::create(&font_path, r9_native::OWRITE, 0o200);
        check(descriptor.is_some(), "descriptor create")?;
        let descriptor = descriptor?;
        write_all(&descriptor, &description(face_id))?;
        drop(descriptor);
        check(
            Fd::create(&font_path, r9_native::OWRITE, 0o200).is_none(),
            "duplicate resource rejected",
        )?;
        let face_fd = Fd::create(&face_path, r9_native::OWRITE, 0o200);
        check(face_fd.is_some(), "typeface create")?;
        let face_fd = face_fd?;
        write_all(&face_fd, crate::font_unpack_probe::FIRA)?;
        check(r9_native::write(face_fd.0, b"x") < 0, "font bounds")?;
        check(
            file_stat(&face_path)?.length == crate::font_unpack_probe::FIRA.len() as u64,
            "precise font byte count",
        )?;
        check(
            !ctl(&format!("commit {generation}\n")),
            "unsealed face rejected",
        )?;
        Some((generation, face_fd))
    };
    let (wrong, face_fd) = prepare(typeface_id + 1)?;
    drop(face_fd);
    check(
        !ctl(&format!("commit {wrong}\n")),
        "foreign typeface reference rejected",
    )?;
    check(
        ctl(&format!("abandon {wrong}\n")),
        "abandon invalid resource closure",
    )?;
    check(
        file_stat(&format!(
            "{root}/staging/{wrong}/resources/typeface-{typeface_id}"
        ))
        .is_none(),
        "stale resource revoked",
    )?;
    let (good, face_fd) = prepare(typeface_id)?;
    drop(face_fd);
    check(
        ctl(&format!("commit {good}\n")),
        "real detached glyph raster commit",
    )?;
    let pixels = read_file(&format!("{root}/frames/{good}/pixels"))?;
    check(
        pixels == expected.as_slice().as_bytes(),
        "detached pixels match local real font replay",
    )?;
    let png = read_file(&format!("{root}/frames/{good}/png"))?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(&png))
        .read_info()
        .ok()?;
    check(
        (
            decoder.info().width,
            decoder.info().height,
            decoder.info().color_type,
        ) == (127, 61, png::ColorType::Rgba),
        "glyph PNG extent",
    )?;
    let mut decoded = vec![0; 127 * 61 * 4];
    check(
        decoder.next_frame(&mut decoded).ok()?.buffer_size() == decoded.len(),
        "glyph PNG decode",
    )?;
    decoder.finish().ok()?;
    check(decoded == pixels, "actual PNG glyph pixels")?;
    r9_native::fprint(
        2,
        format_args!(
            "r9 compositor font 9P: typed resource create, staged font bytes, foreign reference rejection and detached glyph pixels ok\n"
        ),
    );
    Some(png)
}

fn unseeded_font_fixture(
    root: &str,
    ctl: impl Fn(&str) -> bool,
    current: impl Fn() -> Option<u64>,
) -> Option<()> {
    if !ctl("begin\n") {
        return None;
    }
    let generation = current()?;
    let base = format!("{root}/staging/{generation}");
    let display = Fd::open(&format!("{base}/display-list"), r9_native::OWRITE)?;
    write_all(&display, &encode_fixture_tape(Color::from_rgb(0, 0, 255)))?;
    drop(display);
    let desc = FontDescription {
        id: FontResourceId(17777),
        typeface_id: 27777,
        point_size: 12.0,
        is_invisible: false,
        variations: Vec::new(),
        is_bold: false,
        oblique_angle: 0.0,
        ascent_override: f32::NAN,
        descent_override: f32::NAN,
        line_gap_override: f32::NAN,
        palette_index: 0,
        palette_overrides: Vec::new(),
    };
    let mut encoder = Encoder::new();
    encoder.encode(&desc).ok()?;
    let (bytes, attachments) = encoder.finish();
    if !attachments.is_empty() {
        return None;
    }
    let descriptor = Fd::create(
        &format!("{base}/resources/font-17777"),
        r9_native::OWRITE,
        0o200,
    )?;
    write_all(&descriptor, &bytes)?;
    drop(descriptor);
    let face = Fd::create(
        &format!("{base}/resources/typeface-27777"),
        r9_native::OWRITE,
        0o200,
    )?;
    write_all(&face, crate::font_unpack_probe::FIRA)?;
    drop(face);
    if ctl(&format!("commit {generation}\n")) {
        return None;
    }
    // The native mount currently maps the remote Rerror text to its
    // generic mount error. CI separately requires the server-side gate
    // marker before this observed failed commit/cleanup.
    if !ctl(&format!("abandon {generation}\n")) {
        return None;
    }
    r9_native::fprint(
        2,
        format_args!("r9 compositor font 9P: unseeded resource rejected before font realization\n"),
    );
    Some(())
}
fn multi_font_tape(fonts: &[(FontResourceId, &FontHandle)]) -> RecordedDisplayList {
    use crate::layout::glyph_payload::CommandPayloadBuilder;
    use libcompositing_rust::display_list::commands::{
        DisplayListGlyph, DrawGlyphRun, FontSmoothing,
    };
    use libgfx_rust::{
        FloatPoint, GlyphRunOrientation,
        text_layout::{ShapingLanguage, TextType, shape_text},
    };
    let mut builder = DisplayListBuilder::new();
    builder.append(
        &FillRect {
            rect: IntRect::new(0, 0, 127, 61),
            color: Color::from_rgb(255, 255, 255),
            compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
            background_color_animation_effect: EffectNodeIndex::NONE,
        },
        &[],
        ContextRef::default(),
    );
    for ((id, font), baseline) in fonts.iter().zip([18, 46]) {
        let text: Vec<u16> = "r9r9".encode_utf16().collect();
        let shaped = shape_text(
            font,
            &text,
            TextType::Ltr,
            0.0,
            0.0,
            0.0,
            ShapingLanguage::default(),
        );
        let mut payload = CommandPayloadBuilder::new::<DrawGlyphRun>(&builder);
        let glyphs = payload.append_objects(
            shaped
                .glyphs()
                .placed()
                .filter(|g| g.glyph.should_paint())
                .map(|g| DisplayListGlyph {
                    position: FloatPoint { x: g.x, y: g.y },
                    glyph_id: u32::from(g.glyph.glyph_id),
                }),
        );
        let rect = IntRect::new(8, (baseline - 24).max(0), shaped.width().ceil() as i32, 32);
        builder.append(
            &DrawGlyphRun {
                font_id: *id,
                stroke_width: 0.0,
                glyphs,
                rect,
                glyph_bounding_rect: rect,
                translation: FloatPoint {
                    x: 8.0,
                    y: baseline as f32,
                },
                scale: 1.0,
                horizontal_scale: 1.0,
                color: Color::from_rgb(33, 51, 68),
                orientation: GlyphRunOrientation::Horizontal,
                font_smoothing: FontSmoothing::Auto,
            },
            payload.inline_data(),
            ContextRef::default(),
        );
    }
    builder.finish()
}
fn multi_font_resource_fixture(
    root: &str,
    ctl: impl Fn(&str) -> bool,
    current: impl Fn() -> Option<u64>,
) -> Option<Vec<u8>> {
    use libgfx_rust::font::FfiFontRequest;
    let check = |ok: bool, label: &str| {
        if !ok {
            r9_native::fprint(
                2,
                format_args!("compositor multi-font fixture: failed {label}\n"),
            );
        }
        ok.then_some(())
    };
    let data = FontData::unpack(crate::font_unpack_probe::FIRA).ok()?;
    let face = data.typeface(0, None).ok()?;
    let small = face.font_for(&FfiFontRequest::at_size(12.0));
    let large = face.font_for(&FfiFontRequest::at_size(18.0));
    let ids = [FontResourceId(17777), FontResourceId(18888)];
    let typeface_id = 27777;
    let fonts = [(ids[0], &small), (ids[1], &large)];
    check(
        small.facts().pixel_size == 16.0 && large.facts().pixel_size == 24.0,
        "native distinct sizes",
    )?;
    let tape = multi_font_tape(&fonts);
    let expected = render_resource_frame(&tape, 127, 61, &fonts);
    check(expected.is_some(), "local multi-font replay")?;
    let expected = expected?;
    let ink = |lo: usize, hi: usize| {
        expected[lo * 127..hi * 127]
            .iter()
            .filter(|p| **p != u32::MAX)
            .count()
    };
    let small_ink = ink(0, 24);
    let large_ink = ink(24, 61);
    r9_native::fprint(
        2,
        format_args!(
            "compositor multi-font native coverage: small {small_ink}, large {large_ink}\n"
        ),
    );
    check(
        small_ink > 30 && large_ink > small_ink,
        "both sizes rendered with larger second line",
    )?;
    let stage = |tape: &RecordedDisplayList, missing_first: bool| -> Option<u64> {
        check(ctl("begin\n"), "begin multi-font generation")?;
        let generation = current()?;
        let base = format!("{root}/staging/{generation}");
        let display = Fd::open(&format!("{base}/display-list"), r9_native::OWRITE)?;
        write_all(&display, &packed_tape(tape))?;
        drop(display);
        let face = Fd::create(
            &format!("{base}/resources/typeface-{typeface_id}"),
            r9_native::OWRITE,
            0o200,
        )?;
        write_all(&face, crate::font_unpack_probe::FIRA)?;
        drop(face);
        // Reverse creation order deliberately; tape binding must use IDs,
        // not the order of descriptors, and Qids must be distinct/stable.
        let mut paths = Vec::new();
        for (id, font) in fonts.iter().rev() {
            let mut desc = FontDescription::of(font);
            desc.id = *id;
            desc.typeface_id = typeface_id;
            let mut encoder = Encoder::new();
            encoder.encode(&desc).ok()?;
            let (bytes, attachments) = encoder.finish();
            check(attachments.is_empty(), "data-only font description")?;
            let path = format!("{base}/resources/font-{}", id.0);
            let fd = Fd::create(&path, r9_native::OWRITE, 0o200)?;
            write_all(&fd, &bytes)?;
            drop(fd);
            paths.push(path);
            if paths.len() == 1 && missing_first {
                check(
                    !ctl(&format!("commit {generation}\n")),
                    "missing earlier tape font rejected",
                )?;
            }
        }
        let a = file_stat(&paths[0])?;
        let b = file_stat(&paths[1])?;
        check(
            a.qid.path != b.qid.path && file_stat(&paths[0])?.qid.path == a.qid.path,
            "two distinct stable font Qids",
        )?;
        check(
            Fd::create(
                &format!("{base}/resources/font-19999"),
                r9_native::OWRITE,
                0o200,
            )
            .is_none(),
            "third font rejected",
        )?;
        Some(generation)
    };
    let unreferenced = multi_font_tape(&fonts[..1]);
    let bad = stage(&unreferenced, false)?;
    check(
        !ctl(&format!("commit {bad}\n")),
        "unreferenced font rejected",
    )?;
    check(
        ctl(&format!("abandon {bad}\n")),
        "discard unreferenced resource closure",
    )?;
    let good = stage(&tape, true)?;
    check(ctl(&format!("commit {good}\n")), "commit two-font tape")?;
    let pixels = read_file(&format!("{root}/frames/{good}/pixels"))?;
    check(
        pixels == expected.as_slice().as_bytes(),
        "two detached font sizes match actual local pixels",
    )?;
    let png = read_file(&format!("{root}/frames/{good}/png"))?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(&png))
        .read_info()
        .ok()?;
    check(
        (
            decoder.info().width,
            decoder.info().height,
            decoder.info().color_type,
        ) == (127, 61, png::ColorType::Rgba),
        "multi-font PNG extent",
    )?;
    let mut decoded = vec![0; 127 * 61 * 4];
    check(
        decoder.next_frame(&mut decoded).ok()?.buffer_size() == decoded.len(),
        "multi-font PNG decode",
    )?;
    decoder.finish().ok()?;
    check(decoded == pixels, "multi-font PNG equals pixels")?;
    println!(
        "r9 compositor multi-font 9P: two scoped IDs, distinct sizes, missing and unused resources rejected, pixels equal ok"
    );
    Some(png)
}
struct FontFrames {
    single: Vec<u8>,
    multi: Vec<u8>,
}

fn client_fixture() -> Option<(Vec<u8>, Option<FontFrames>)> {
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
    let completed = r9_surface::read_latest(&mut MountedSurface { root: &root }).ok()??;
    check(
        completed.info().generation.get() == first,
        "surface reader exact first generation",
    )?;
    let first_pixels = completed.pixels();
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
    let first_generation = r9_surface::Generation::new(first)?;
    check(
        r9_surface::read_generation(&mut MountedSurface { root: &root }, first_generation).is_err(),
        "surface reader refuses evicted generation rather than substitution",
    )?;
    let latest = r9_surface::read_latest(&mut MountedSurface { root: &root }).ok()??;
    check(
        latest.info().generation.get() == third,
        "surface reader reconciles latest",
    )?;
    let third_pixels = latest.pixels();
    check(
        third_pixels.len() == first_pixels.len() && third_pixels[..4] == [255, 255, 255, 255],
        "third rendered pixels",
    )?;
    r9_native::fprint(
        2,
        format_args!(
            "r9 native surface reader 9P: typed metadata, exact partial reads, stale generation and lease cleanup ok\n"
        ),
    );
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
    // Structurally valid upstream tape, but one command beyond the
    // renderer's bounded admission profile. Both retained frames are
    // unleased: the invalid replacement must never evict the older one.
    let mut builder = DisplayListBuilder::new();
    for _ in 0..65 {
        builder.append(
            &FillRect {
                rect: IntRect::new(0, 0, 1, 1),
                color: Color::from_rgb(0, 0, 0),
                compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
                background_color_animation_effect: EffectNodeIndex::NONE,
            },
            &[],
            ContextRef::default(),
        );
    }
    let rejected = packed_tape(&builder.finish());
    check(
        decode_tape(&rejected).is_some(),
        "well-formed rejected tape",
    )?;
    check(ctl("begin\n"), "begin rejected replacement")?;
    let bad = current()?;
    let fd = display(bad)?;
    write_all(&fd, &rejected)?;
    drop(fd);
    let files = format!("{root}/frames");
    let second_path = frame(second);
    let third_path = frame(third);
    let second_pixels = read_file(&second_path)?;
    let before = info()?;
    let directory = read_file(&files)?;
    let directory_qid = file_stat(&files)?.qid;
    let event_qid = file_stat(&format!("{root}/event"))?.qid;
    let second_qid = file_stat(&second_path)?.qid;
    let third_qid = file_stat(&third_path)?.qid;
    check(
        !ctl(&format!("commit {bad}\n")),
        "valid wire tape rejected by render admission",
    )?;
    check(
        file_stat(&second_path).is_some_and(|s| s.qid == second_qid),
        "rejected replacement preserves older unleased frame",
    )?;
    check(
        file_stat(&third_path)?.qid == third_qid
            && read_file(&second_path)? == second_pixels
            && read_file(&third_path)? == third_pixels
            && read_file(&files)? == directory
            && file_stat(&files)?.qid == directory_qid
            && file_stat(&format!("{root}/event"))?.qid == event_qid
            && info()? == before
            && current()? == bad,
        "failed commit preserves both frames, directory, versions, event cursor and stage",
    )?;
    check(
        ctl(&format!("abandon {bad}\n")),
        "abandon rejected replacement",
    )?;
    let fourth = stage(Color::from_rgb(255, 255, 0))?;
    check(
        ctl(&format!("commit {fourth}\n")),
        "valid replacement commits after rejection",
    )?;
    check(
        file_stat(&second_path).is_none()
            && read_file(&third_path)? == third_pixels
            && read_file(&frame(fourth))?[..4] == [255, 255, 0, 255],
        "successful replacement alone evicts older frame",
    )?;
    r9_native::fprint(
        2,
        format_args!(
            "r9 compositor atomic commit: rejected valid wire tape leaves both retained frames, directory and event sequence unchanged ok\n"
        ),
    );
    let mut entropy = [0u8; 16];
    let glyph_png = if r9_native::secure_random(&mut entropy) {
        Some(FontFrames {
            single: glyph_resource_fixture(&root, ctl, current)?,
            multi: multi_font_resource_fixture(&root, ctl, current)?,
        })
    } else {
        unseeded_font_fixture(&root, ctl, current)?;
        None
    };
    check(ctl("release\n"), "release writer context")?;
    check(
        Fd::open(&frame(third), r9_native::OREAD).is_none(),
        "released context inaccessible",
    )?;
    Some((png, glyph_png))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn r9_compositor_child(number: *const core::ffi::c_char, scanout: bool) -> i32 {
    if number.is_null() {
        return 1;
    }
    // SAFETY: C++ entry passes the live exec argument.
    let Some(fd) =
        unsafe { CStr::from_ptr(number) }.to_str().ok().and_then(|s| s.parse::<i32>().ok())
    else {
        return 1;
    };
    if !(3..64).contains(&fd) {
        return 1;
    }
    if scanout
        && (r9_native::fdctl_cexec(3, true) >= 0 || r9_native::open(c"#F", r9_native::OWRITE) >= 0)
    {
        return 1;
    }
    let max_extent = if scanout { 320 } else { MAX_EXTENT };
    match serve_stream(fd, Server::new(max_extent)) {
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

// The caller receives an ordinary private mount; only 9P bytes cross
// the separately exec'd service boundary. Always unmount and reap before
// returning to the original caller, including on a failed transaction.
fn with_compositor_mount<T>(
    exercise_protocol: bool,
    action: impl FnOnce() -> Option<T>,
) -> Option<T> {
    with_compositor_mount_mode(exercise_protocol, false, action)
}

fn with_compositor_mount_mode<T>(
    exercise_protocol: bool,
    scanout: bool,
    action: impl FnOnce() -> Option<T>,
) -> Option<T> {
    use r9_native::{MREPL, RFNAMEG, close, exec, exits, fork, mount, pipe, rfork, unmount, wait};
    if rfork(RFNAMEG) < 0 {
        return None;
    }
    let mut pair = [-1; 2];
    if pipe(&mut pair) < 0 {
        return None;
    }
    let [client, server] = pair;
    let argument = CString::new(server.to_string()).unwrap();
    let pid = fork();
    if pid < 0 {
        close(client);
        close(server);
        return None;
    }
    if pid == 0 {
        close(client);
        // The trusted kernel writer belongs to the presenter only.
        // Close the fork copy before entering the compositor executable.
        if scanout && close(3) != 0 {
            exits("compositor inherited private writer close failed");
        }
        if rfork(RFNAMEG) < 0 {
            exits("compositor private namespace failed");
        }
        exec(
            c"/bin/stdgfx",
            &[
                c"stdgfx",
                if scanout { c"compositor-scanout-fixture" } else { c"compositor-fixture" },
                &argument,
            ],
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
        return None;
    }
    if exercise_protocol && event_protocol_fixture(client).is_none() {
        close(client);
        crate::fontsrv_service::abort_service(pid);
        return None;
    }
    if mount(client, -1, c"/env", MREPL, None) < 0 {
        close(client);
        crate::fontsrv_service::abort_service(pid);
        return None;
    }
    let result = action();
    if unmount(None, c"/env") != 0 {
        crate::fontsrv_service::abort_service(pid);
        return None;
    }
    if !wait().is_some_and(|w| w.pid == pid && w.msg().is_empty()) {
        return None;
    }
    result
}

// A separate trusted compositor instance has a 320-pixel extent cap.
// Ordinary service tests retain their existing, smaller admission limit.
fn encode_scanout_tape(first: bool) -> Vec<u8> {
    let mut builder = DisplayListBuilder::new();
    let mut fill = |rect, color| {
        builder.append(
            &FillRect {
                rect,
                color,
                compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
                background_color_animation_effect: EffectNodeIndex::NONE,
            },
            &[],
            ContextRef::default(),
        );
    };
    if first {
        fill(IntRect::new(0, 0, 320, 240), Color::from_rgb(255, 0, 255));
    } else {
        fill(IntRect::new(4, 4, 156, 116), Color::from_rgb(0, 255, 0));
        fill(IntRect::new(160, 4, 156, 116), Color::from_rgba(255, 0, 0, 128));
        fill(IntRect::new(4, 120, 156, 116), Color::from_rgb(0, 0, 255));
        fill(IntRect::new(160, 120, 156, 116), Color::from_rgb(255, 255, 255));
    }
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

fn scanout_fixture() -> Option<()> {
    use r9_native::{OWRITE, pwrite, write};
    const SINK: i32 = 3;
    let raw = read_file("/env/contexts/new")?;
    let id = std::str::from_utf8(&raw).ok()?.trim().parse::<u64>().ok()?;
    let root = format!("/env/contexts/{id}");
    let ctl = |command: &str| {
        Fd::open(&format!("{root}/ctl"), OWRITE)
            .is_some_and(|fd| write(fd.0, command.as_bytes()) == command.len() as isize)
    };
    if !ctl("resize 320 240\n") {
        return None;
    }
    let publish = |first: bool| -> Option<r9_surface::CompletedFrame> {
        if !ctl("begin\n") {
            return None;
        }
        let raw = read_file(&format!("{root}/staging/current"))?;
        let generation = std::str::from_utf8(&raw).ok()?.trim().parse::<u64>().ok()?;
        let tape = encode_scanout_tape(first);
        let fd = Fd::open(&format!("{root}/staging/{generation}/display-list"), OWRITE)?;
        if write(fd.0, &tape) != tape.len() as isize {
            return None;
        }
        drop(fd);
        if !ctl(&format!("commit {generation}\n")) {
            return None;
        }
        let frame = r9_surface::read_latest(&mut MountedSurface { root: &root }).ok()??;
        (frame.info().generation.get() == generation).then_some(frame)
    };
    let packet = |info: r9_surface::FrameInfo, pixels: &[u8]| -> Option<Vec<u8>> {
        let mut record = String::new();
        info.write_record(&mut record).ok()?;
        let mut bytes = record.into_bytes();
        bytes.try_reserve_exact(pixels.len()).ok()?;
        bytes.extend_from_slice(pixels);
        Some(bytes)
    };

    let first = publish(true)?;
    if first.pixels().as_chunks::<4>().0.iter().any(|p| *p != [255, 0, 255, 255]) {
        return None;
    }
    let old = packet(first.info(), first.pixels())?;
    if pwrite(SINK, &old, 0) != old.len() as isize {
        return None;
    }
    let second = publish(false)?;
    let info = second.info();
    if (info.extent.width(), info.extent.height()) != (320, 240) {
        return None;
    }
    for (i, p) in second.pixels().as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (i % 320, i / 320);
        let expected = if !(4..316).contains(&x) || !(4..236).contains(&y) {
            [0, 0, 0, 0]
        } else {
            match (x < 160, y < 120) {
                (true, true) => [0, 255, 0, 255],
                (false, true) => [128, 0, 0, 128],
                (true, false) => [0, 0, 255, 255],
                (false, false) => [255, 255, 255, 255],
            }
        };
        if *p != expected {
            r9_native::fprint(2, format_args!("private scanout pixels differ at {x},{y}: {p:?}\n"));
            return None;
        }
    }
    let valid = packet(info, second.pixels())?;
    if pwrite(SINK, &valid, 0) != valid.len() as isize {
        return None;
    }
    // The next legitimate compositor generation must survive every
    // malformed write attempt. Its same scene provides a stable oracle.
    let third = publish(false)?;
    let next = packet(third.info(), third.pixels())?;
    let mut malformed = next.clone();
    let pixel = malformed.iter().position(|&b| b == b'\n')? + 1;
    malformed[pixel..pixel + 4].copy_from_slice(&[255, 255, 255, 255]);
    let end = malformed.len();
    malformed[end - 4..].copy_from_slice(&[255, 0, 0, 0]);
    if pwrite(SINK, &old, 0) >= 0
        || pwrite(SINK, &next[..next.len() - 1], 0) >= 0
        || pwrite(SINK, &malformed, 0) >= 0
        || pwrite(SINK, &next, 1) >= 0
        || pwrite(SINK, &next, 0) != next.len() as isize
    {
        return None;
    }
    // A distinct later bad-generation write would change the first and
    // last pixels if the sink performed any stores before validation.
    let fourth = publish(false)?;
    let mut rejected = packet(fourth.info(), fourth.pixels())?;
    let first_pixel = rejected.iter().position(|&b| b == b'\n')? + 1;
    rejected[first_pixel..first_pixel + 4].copy_from_slice(&[255, 255, 255, 255]);
    let end = rejected.len();
    rejected[end - 4..].copy_from_slice(&[255, 0, 0, 0]);
    if pwrite(SINK, &rejected, 0) >= 0 || pwrite(SINK, &old, 0) >= 0 || !ctl("release\n") {
        return None;
    }
    Some(())
}

#[unsafe(no_mangle)]
extern "C" fn r9_private_scanout_probe() -> bool {
    if r9_native::fdctl_cexec(3, true) != 0 || r9_native::open(c"#F", r9_native::OWRITE) >= 0 {
        return false;
    }
    let passed = with_compositor_mount_mode(false, true, scanout_fixture).is_some();
    let closed = r9_native::close(3) == 0;
    if passed && closed {
        r9_native::fprint(
            2,
            format_args!(
                "native 9P surface private scanout: 320x240 RGB565 complete frame, invalid writes and teardown ok\n"
            ),
        );
        true
    } else {
        false
    }
}

#[unsafe(no_mangle)]
extern "C" fn r9_compositor_probe() -> bool {
    let Some((png, glyph_png)) = with_compositor_mount(true, client_fixture) else {
        return false;
    };
    // Publish the exact encoded PNG retrieved through the mounted 9P file,
    // independently decoded and compared against the native pixel readback.
    use std::fmt::Write;
    for (name, png) in
        std::iter::once(("compositor-frame", png)).chain(glyph_png.into_iter().flat_map(|frames| {
            [
                ("compositor-glyph-frame", frames.single),
                ("compositor-multi-font-frame", frames.multi),
            ]
        }))
    {
        let mut hex = String::with_capacity(png.len() * 2);
        for byte in png {
            write!(&mut hex, "{byte:02x}").unwrap();
        }
        println!("r9 guest-png {name} {hex}");
    }
    r9_native::fprint(
        2,
        format_args!(
            "r9 actual compositor 9P: delegated process, frame commit, immutable pixel/PNG leases, lazy PNG and busy retry ok\n"
        ),
    );
    true
}

// Wire IDs are selected by this trusted writer for the stage, not by the
// compositor's local font allocator; the tape already refers to font_id.
pub(crate) enum FetchedFrame {
    Text,
    Multi,
    Fixed,
    Aligned,
    Boxes,
    Borders,
    Margins,
    Sizing,
    MinMax,
    AutoMargins,
    Ua,
    ColorInput,
    ColorRef,
    HwbInput,
    HwbRef,
    OklchInput,
    OklchRef,
}

pub(crate) fn render_fetched_compositor(
    tape: &RecordedDisplayList,
    fonts: &[(FontResourceId, &FontHandle)],
    reference: &[u32],
    frame: FetchedFrame,
) -> Option<()> {
    let (w, h, font_count, name) = match frame {
        FetchedFrame::Text => (127, 61, 1, "css-fetched-compositor"),
        FetchedFrame::Multi => (127, 61, 2, "css-fetched-multi-compositor"),
        FetchedFrame::Boxes => (207, 85, 0, "css-fetched-boxes-compositor"),
        FetchedFrame::Borders => (207, 105, 0, "css-fetched-borders-compositor"),
        FetchedFrame::Margins => (207, 117, 0, "css-fetched-margins-compositor"),
        FetchedFrame::Sizing => (207, 144, 0, "css-fetched-sizing-compositor"),
        FetchedFrame::MinMax => (207, 144, 0, "css-fetched-minmax-compositor"),
        FetchedFrame::AutoMargins => (207, 144, 0, "css-fetched-auto-margins-compositor"),
        FetchedFrame::Ua => (207, 85, 0, "css-fetched-ua-compositor"),
        FetchedFrame::ColorInput => (240, 110, 1, "css-fetched-color-input-compositor"),
        FetchedFrame::ColorRef => (240, 110, 1, "css-fetched-color-ref-compositor"),
        FetchedFrame::HwbInput => (240, 190, 1, "css-fetched-hwb-input-compositor"),
        FetchedFrame::HwbRef => (240, 190, 1, "css-fetched-hwb-ref-compositor"),
        FetchedFrame::OklchInput => (240, 170, 1, "css-fetched-oklch-input-compositor"),
        FetchedFrame::OklchRef => (240, 170, 1, "css-fetched-oklch-ref-compositor"),
        FetchedFrame::Fixed => (127, 61, 2, "css-fetched-fixed-compositor"),
        FetchedFrame::Aligned => (127, 61, 2, "css-fetched-aligned-compositor"),
    };
    let multi = matches!(
        frame,
        FetchedFrame::Multi | FetchedFrame::Fixed | FetchedFrame::Aligned
    );
    let before = read_file("/proc/tabs/1/html")?;
    if before.is_empty()
        || before.len() > 4096
        || reference.len() != (w * h) as usize
        || fonts.len() != font_count
    {
        return None;
    }
    let png = with_compositor_mount(false, || {
        let check = |ok: bool, label: &str| {
            if !ok {
                r9_native::fprint(2, format_args!("fetched compositor: failed {label}\n"));
            }
            ok.then_some(())
        };
        // Namespace composition preserves the source tab, not a global
        // registry or a second client-side renderer hidden behind the mount.
        check(
            read_file("/proc/tabs/1/html")? == before,
            "source tab remains mounted",
        )?;
        let context = read_file("/env/contexts/new")?;
        let id = std::str::from_utf8(&context)
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()?;
        let root = format!("/env/contexts/{id}");
        let ctl = |command: &str| {
            Fd::open(&format!("{root}/ctl"), r9_native::OWRITE).is_some_and(|fd| {
                r9_native::write(fd.0, command.as_bytes()) == command.len() as isize
            })
        };
        check(
            ctl(&format!("resize {w} {h}\n")) && ctl("begin\n"),
            "begin document frame",
        )?;
        let generation = read_file(&format!("{root}/staging/current"))?;
        let generation = std::str::from_utf8(&generation)
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()?;
        let base = format!("{root}/staging/{generation}");
        let display = Fd::open(&format!("{base}/display-list"), r9_native::OWRITE)?;
        write_all(&display, &packed_tape(tape))?;
        drop(display);
        if !fonts.is_empty() {
            check(
                !ctl(&format!("commit {generation}\n")),
                "document with missing resources rejected",
            )?;
            let typeface_id = 27777;
            let face = Fd::create(
                &format!("{base}/resources/typeface-{typeface_id}"),
                r9_native::OWRITE,
                0o200,
            )?;
            write_all(&face, crate::font_unpack_probe::FIRA)?;
            drop(face);
            for (index, &(font_id, font)) in fonts.iter().enumerate() {
                let mut description = FontDescription::of(font);
                description.id = font_id;
                description.typeface_id = typeface_id;
                let mut encoder = Encoder::new();
                encoder.encode(&description).ok()?;
                let (bytes, attachments) = encoder.finish();
                check(attachments.is_empty(), "no font descriptor attachments")?;
                let descriptor = Fd::create(
                    &format!("{base}/resources/font-{}", font_id.0),
                    r9_native::OWRITE,
                    0o200,
                )?;
                write_all(&descriptor, &bytes)?;
                drop(descriptor);
                if multi && index == 0 {
                    check(
                        !ctl(&format!("commit {generation}\n")),
                        "document missing second font rejected",
                    )?;
                }
            }
        }
        check(
            ctl(&format!("commit {generation}\n")),
            "commit actual document tape",
        )?;
        let completed = r9_surface::read_latest(&mut MountedSurface { root: &root }).ok()??;
        check(
            completed.info().generation.get() == generation
                && completed.info().extent.width() == w
                && completed.info().extent.height() == h,
            "typed document frame identity and extent",
        )?;
        let pixels = completed.pixels();
        check(
            pixels == reference.as_bytes(),
            "returned document pixels equal native replay",
        )?;
        let png = read_file(&format!("{root}/frames/{generation}/png"))?;
        let mut decoder = png::Decoder::new(std::io::Cursor::new(&png))
            .read_info()
            .ok()?;
        check(
            (
                decoder.info().width,
                decoder.info().height,
                decoder.info().color_type,
                decoder.info().bit_depth,
            ) == (w, h, png::ColorType::Rgba, png::BitDepth::Eight),
            "document PNG extent and format",
        )?;
        let mut decoded = vec![0; (w * h * 4) as usize];
        check(
            decoder.next_frame(&mut decoded).ok()?.buffer_size() == decoded.len(),
            "document PNG decoded",
        )?;
        decoder.finish().ok()?;
        check(decoded == pixels, "document PNG equals returned pixels")?;
        check(ctl("release\n"), "release document context")?;
        check(
            Fd::open(
                &format!("{root}/frames/{generation}/pixels"),
                r9_native::OREAD,
            )
            .is_none(),
            "released frame inaccessible",
        )?;
        Some(png)
    })?;
    if read_file("/proc/tabs/1/html")? != before {
        return None;
    }
    // Emit the bytes actually returned by the separately spawned service.
    use std::fmt::Write;
    let mut hex = String::with_capacity(png.len() * 2);
    for byte in png {
        write!(&mut hex, "{byte:02x}").unwrap();
    }
    println!("r9 guest-png {name} {hex}");
    if matches!(
        frame,
        FetchedFrame::ColorInput
            | FetchedFrame::ColorRef
            | FetchedFrame::HwbInput
            | FetchedFrame::HwbRef
            | FetchedFrame::OklchInput
            | FetchedFrame::OklchRef
    ) {
        println!(
            "r9 upstream color reftest compositor: native font and detached PNG pixels equal ok"
        );
    } else if matches!(frame, FetchedFrame::Ua) {
        println!(
            "r9 fetched UA compositor: default block display, margins and detached pixels equal ok"
        );
    } else if matches!(frame, FetchedFrame::AutoMargins) {
        println!(
            "r9 fetched auto margins compositor: normal-flow horizontal margins and detached pixels equal ok"
        );
    } else if matches!(frame, FetchedFrame::MinMax) {
        println!(
            "r9 fetched minmax compositor: native definite constraints and detached pixels equal ok"
        );
    } else if matches!(frame, FetchedFrame::Sizing) {
        println!(
            "r9 fetched sizing compositor: definite percentage bases and detached pixels equal ok"
        );
    } else if matches!(frame, FetchedFrame::Margins) {
        println!(
            "r9 fetched margins compositor: collapsed signed margins and detached pixels equal ok"
        );
    } else if matches!(frame, FetchedFrame::Borders) {
        println!(
            "r9 fetched borders compositor: native solid borders, auto widths and detached pixels equal ok"
        );
    } else if matches!(frame, FetchedFrame::Boxes) {
        println!(
            "r9 fetched boxes compositor: no font resources, actual variable extent and detached pixels equal ok"
        );
    } else if matches!(frame, FetchedFrame::Aligned) {
        println!(
            "r9 fetched aligned compositor: native line alignment and detached PNG pixels equal ok"
        );
    } else if matches!(frame, FetchedFrame::Fixed) {
        println!(
            "r9 fetched fixed compositor: definite text height and detached PNG pixels equal ok"
        );
    } else if multi {
        println!(
            "r9 fetched multi-font compositor: inherited distinct sizes, native font files and detached PNG pixels equal ok"
        );
    } else {
        println!(
            "r9 fetched compositor: mounted HTML tape, native font files and detached PNG pixels equal ok"
        );
    }
    Some(())
}
