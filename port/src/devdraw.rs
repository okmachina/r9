//! The draw device, #i, as Plan 9's port/devdraw.c: the draw
//! directory, a directory per client holding colormap, ctl, data and
//! refresh, and the draw protocol the data file carries, against
//! libmemdraw images (#421).
//!
//! Hand-written Rust from the pinned upstream source as the executable
//! spec — plan9foundation/plan9 @ ed1a9c21e3297d7497a48053d33683375c75fbb4,
//! sys/src/9/port/devdraw.c, sha256
//! 38a4f0725603cf261bcd10ee748b1e6047d6a94b3d1d11a60ce84a40c3b4e18f,
//! and sys/include/draw.h, sha256
//! 928010bab17b0f498f0b0fdbbb90b04be67adce3eb737bd62b8ae28c8efb4383 —
//! per the C2Rust assessment on #486: the file is Plan 9 plumbing r9
//! already has in Rust form (devtab dispatch, walks, locks), so c2rust
//! would only produce pointer transliterations of the Client/DImage
//! graphs to rewrite into owned structures anyway. The protocol and
//! state semantics are upstream's, including its quirks, each noted
//! where it lands.
//!
//! This is stage 1 of the #486 devdraw order: the namespace, the
//! client lifecycle, and the protocol plumbing that stands on the
//! merged libmemdraw core — allocate ('b'), free ('f'), attach by
//! name ('n'), name ('N'), set repl/clipr ('c'), read image ('r'),
//! write image ('y'), flush ('v') and set operator ('O'). The raster
//! ops (draw, ellipse, line, polygon, string) call libmemdraw's
//! rasteriser and memlayer, which #421 has not ported yet, and screen
//! allocation ('A'/'F') is memlayer work too; those ops are refused
//! with EDRAWOP, not silently dropped, and land with the slices they
//! call. Two consequences of the core's current shape are recorded
//! rather than papered over: a Memimage's own clipr has no setter in
//! the core, so the device keeps each image's repl flag and protocol
//! clipr beside the image (the values ctl reports and 'c' changes),
//! and 'b' does not yet fill the new image with its rrggbbaa value —
//! memfillcolor is part of the unported rasteriser, so a stage-1
//! image starts zeroed, as Memimage::alloc leaves it.
//!
//! The screen is a seam, as devmouse's is: upstream's attach asks the
//! arch for a frame buffer and fails the attach without one. r9's
//! presentation sink is #422's, so the arch registers its screen
//! image through [`set_screen`] when it has one; until then the
//! device attaches and serves clients normally, but image 0 — the
//! screen derivation a ctl open installs — does not exist, and a ctl
//! read naming it fails with Enodrawimage. Untrusted-client authority
//! stays gated on #299: per-client fid lifetime is the ownership and
//! revocation mechanism, as the architecture rule (#242) has it.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;

use memdraw::geom::{Rectangle, rect_in_rect, rectclip};
use memdraw::{ChannelDescriptor, Memimage, bytesperline, chantostr};

use crate::chan::{Chan, OREAD, QTDIR, QTFILE, Qid, openmode};
use crate::dev::{self, Dev};
use crate::error::{
    EBADARG, EBADUSEFD, EINUSE, EISDIR, ENONEXIST, ENOTDIR, ENOTSUP, EPERM, ETOOBIG,
};
use crate::fcall::Stat;
use crate::mcslock::{Lock, LockNode};
use sys::DMDIR;

/// The draw device, as Plan 9's drawdevtab, reached as #i.
pub struct DrawDev;

pub static DRAW: DrawDev = DrawDev;

/// No such draw client, as Plan 9's Enoclient: a file of a client
/// whose channels have all closed.
pub const ENOCLIENT: &str = "no such draw client";
/// Unknown id for draw image, as Plan 9's Enodrawimage.
pub const ENODRAWIMAGE: &str = "unknown id for draw image";
/// Unknown id for draw screen, as Plan 9's Enodrawscreen: any screen
/// id names nothing until screen allocation lands with memlayer.
pub const ENODRAWSCREEN: &str = "unknown id for draw screen";
/// Short draw message, as Plan 9's Eshortdraw: an op that runs past
/// the end of its write fails the whole write.
pub const ESHORTDRAW: &str = "short draw message";
/// Draw read too short, as Plan 9's Eshortread: a ctl read into a
/// buffer under the record's 144 bytes, or a data read at an offset
/// past the staged readimage bytes.
pub const ESHORTREAD: &str = "draw read too short";
/// Image id in use, as Plan 9's Eimageexists.
pub const EIMAGEEXISTS: &str = "image id in use";
/// Image memory allocation failed, as Plan 9's Edrawmem: the image
/// the core refused — a bad rectangle, an invalid channel descriptor
/// (upstream's allocmemimage returns nil for both), or no memory.
pub const EDRAWMEM: &str = "image memory allocation failed";
/// Readimage outside image, as Plan 9's Ereadoutside.
pub const EREADOUTSIDE: &str = "readimage outside image";
/// Writeimage outside image, as Plan 9's Ewriteoutside.
pub const EWRITEOUTSIDE: &str = "writeimage outside image";
/// Image name in use, as Plan 9's Enameused.
pub const ENAMEUSED: &str = "image name in use";
/// No image with that name, as Plan 9's Enoname.
pub const ENONAME: &str = "no image with that name";
/// Named image no longer valid, as Plan 9's Eoldname: an image
/// derived by name whose name is gone or has moved to a newer image.
pub const EOLDNAME: &str = "named image no longer valid";
/// Image already has name, as Plan 9's Enamed.
pub const ENAMED: &str = "image already has name";
/// Wrong name for image, as Plan 9's Ewrongname: an unname whose name
/// belongs to a different image.
pub const EWRONGNAME: &str = "wrong name for image";
/// Bad draw command, as upstream's drawmesg default: a byte that is
/// no draw op at all.
pub const EBADDRAW: &str = "bad draw command";
/// A draw op this stage does not serve: a real upstream op whose
/// implementation is paced by the #421 rasteriser and memlayer
/// slices, refused rather than dropped.
pub const EDRAWOP: &str = "draw op not yet ported";

/// Aggregate admission caps for the device's shared state. The
/// per-image bound lives in libmemdraw; these bound what one device
/// (and so every client together) can hold at once, so a client
/// cannot grow the kernel's draw state without limit. Refusals are
/// errors at the cap, never truncation.
pub const MAX_CLIENTS: usize = 64;
/// The most images one client may hold at once.
pub const MAX_IMAGES_PER_CLIENT: usize = 256;
/// The most entries the global image name table may hold.
pub const MAX_NAMES: usize = 256;
/// The most bytes one 'r' op may stage for a data read.
pub const MAX_READDATA: usize = 1 << 20;
/// The largest data write the device takes as one indivisible unit,
/// declared through `Dev::write_unit`: a draw protocol write is a
/// sequence of whole ops, so the syscall layer must not split one
/// across its 256-byte chunk — a 'y' op alone can carry a whole
/// image row. A longer write is refused whole (Etoobig), as a
/// datagram file's is.
pub const MAX_DRAW_WRITE: usize = 64 * 1024;

/// The files of the draw device, as devdraw.c's enum: the finite
/// set a qid path's low four bits name. The raw discriminant is the
/// wire/qid encoding only, kept at the pack/unpack boundary (#485):
/// internally a file is always this typed value, decoded with the
/// checked conversion below.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DrawFile {
    TopDir,
    New,
    WinName,
    Third,
    Second,
    Colormap,
    Ctl,
    Data,
    Refresh,
}

impl DrawFile {
    /// The qid low-bits encoding of this file, as devdraw.c's enum
    /// orders them.
    const fn encode(self) -> u64 {
        match self {
            DrawFile::TopDir => 0,
            DrawFile::New => 1,
            DrawFile::WinName => 2,
            DrawFile::Third => 3,
            DrawFile::Second => 4,
            DrawFile::Colormap => 5,
            DrawFile::Ctl => 6,
            DrawFile::Data => 7,
            DrawFile::Refresh => 8,
        }
    }

    /// Whether this file belongs to one client (its four files), as
    /// drawclose's early return divides them from the rest.
    const fn is_client_file(self) -> bool {
        matches!(self, DrawFile::Colormap | DrawFile::Ctl | DrawFile::Data | DrawFile::Refresh)
    }
}

impl TryFrom<u64> for DrawFile {
    type Error = &'static str;

    fn try_from(v: u64) -> Result<DrawFile, &'static str> {
        Ok(match v {
            0 => DrawFile::TopDir,
            1 => DrawFile::New,
            2 => DrawFile::WinName,
            3 => DrawFile::Third,
            4 => DrawFile::Second,
            5 => DrawFile::Colormap,
            6 => DrawFile::Ctl,
            7 => DrawFile::Data,
            8 => DrawFile::Refresh,
            _ => return Err(ENONEXIST),
        })
    }
}

const QSHIFT: u32 = 4;

/// The file a qid path names: its low four bits, decoded. Qids in
/// channels are device-made, so the encoding is always one of the
/// nine; the checked conversion is the boundary.
fn file_of(path: u64) -> DrawFile {
    DrawFile::try_from(path & 0xF).expect("a device-made qid path")
}

/// The client id a qid path names, zero for no client: the path's
/// CLIENTPATH above QSHIFT. Client ids are never reused (see
/// `Draw::new_client`), so a channel walked to a client that has
/// since died names an id no living client has, and resolving it
/// fails instead of rebinding to a replacement client that happens
/// to reuse the dead client's slot.
fn id_of(path: u64) -> i32 {
    (path >> QSHIFT) as i32
}

/// The qid path of `file` in the client with id `clientid`.
fn client_path(clientid: i32, file: DrawFile) -> u64 {
    ((clientid as u64) << QSHIFT) | file.encode()
}

/// A Porter-Duff compositing operator, as draw.h's Drawop: the
/// finite set a client's 'O' op selects for its next draw (#485).
/// The wire byte is the upstream discriminant; values at or beyond
/// Ncomp (12) are refused at the boundary, where upstream stores the
/// byte unchecked and lets the rasteriser meet it later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DrawOp {
    Clear,
    DoutS,
    SoutD,
    SxorD,
    DinS,
    D,
    DatopS,
    DoverS,
    SinD,
    SatopD,
    S,
    SoverD,
}

impl TryFrom<u8> for DrawOp {
    type Error = &'static str;

    fn try_from(v: u8) -> Result<DrawOp, &'static str> {
        Ok(match v {
            0 => DrawOp::Clear,
            1 => DrawOp::DoutS,
            2 => DrawOp::SoutD,
            3 => DrawOp::SxorD,
            4 => DrawOp::DinS,
            5 => DrawOp::D,
            6 => DrawOp::DatopS,
            7 => DrawOp::DoverS,
            8 => DrawOp::SinD,
            9 => DrawOp::SatopD,
            10 => DrawOp::S,
            11 => DrawOp::SoverD,
            _ => return Err(EBADARG),
        })
    }
}

/// One allocated image's shared record: the Memimage itself, and the
/// protocol repl flag and clip rectangle the core's Memimage cannot
/// yet hold (see the module comment). A record is shared by every
/// DImage that names the same pixels — the owner's and the ones
/// derived from it by name — and freed when the last DImage goes, as
/// upstream's refcounted Memimage is.
struct ImageRec {
    mem: Memimage,
    repl: bool,
    clipr: Rectangle,
    refs: usize,
}

/// A client's handle on an image, as upstream's DImage minus the
/// font and screen parts stage 1 does not have: its id in the
/// client's table, the shared record, and — for an image derived by
/// name — the name it came by and that name's version, the pair
/// drawgoodname validates. An image named by 'N' keeps name None, as
/// upstream's does: naming adds a table entry, it does not mark the
/// image, so only derivations can go stale.
struct DImage {
    id: i32,
    rec: usize,
    name: Option<Vec<u8>>,
    vers: i32,
    fromname: bool,
}

/// What a global name points at, as upstream's DName->dimage: the
/// screen, or one client's image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NameSrc {
    Screen,
    Client(usize, i32),
}

/// One entry of the global image name table, as upstream's DName:
/// the name, the shared record, the version the name was minted
/// at, and the image it names (its source). A name dies with its record's last reference
/// (see `Draw::drop_rec`), as drawfreedimage's decref has it.
struct DName {
    name: Vec<u8>,
    rec: usize,
    vers: i32,
    src: NameSrc,
}

/// A draw client, as upstream's Client minus refresh and screens:
/// its reference count of open channels, whose fall to zero tears
/// the client down at close, as upstream's Ref does.
struct Client {
    clientid: i32,
    refs: usize,
    /// ctl is open, as Client.busy: a second ctl opener is Einuse.
    busy: bool,
    /// The image a ctl read reports, as Client.infoid: 0, the
    /// screen, at birth, and -1 once a read has reported.
    infoid: i32,
    /// The operator the next draw op uses, as Client.op, reset to
    /// SoverD by each draw — stage 1 stores it for the raster ops.
    op: DrawOp,
    images: Vec<DImage>,
    /// The bytes an 'r' op staged for a data read, as Client.readdata.
    readdata: Option<Vec<u8>>,
}

/// The registered screen, as upstream's screendimage and screenname:
/// the shared record ctl's image 0 derives from, and the name it was
/// published under.
struct Screen {
    rec: usize,
    name: Vec<u8>,
    vers: i32,
}

/// The draw device's state, as upstream's Draw (sdraw) behind its
/// QLock: the client slots (a slot is reused once its client is
/// gone, as upstream's is), the image records, the name table and
/// its version counter, the screen, and the colour map.
struct Draw {
    clientid: i32,
    vers: i32,
    clients: Vec<Option<Client>>,
    recs: Vec<Option<ImageRec>>,
    names: Vec<DName>,
    screen: Option<Screen>,
    screennameid: i32,
    cmap: Option<[[u32; 3]; 256]>,
}

impl Draw {
    const fn new() -> Draw {
        Draw {
            clientid: 0,
            vers: 0,
            clients: Vec::new(),
            recs: Vec::new(),
            names: Vec::new(),
            screen: None,
            screennameid: 0,
            cmap: None,
        }
    }

    /// The client at slot index `slot`, if it lives.
    fn client(&mut self, slot: usize) -> Option<&mut Client> {
        self.clients.get_mut(slot)?.as_mut()
    }

    /// A new client in the first free slot, as drawnewclient: slots
    /// are reused, client ids never are — the never-reused id is
    /// what a qid path packs, so a stale channel can never rebind
    /// to a slot's next occupant. Returns the slot index, or the
    /// aggregate client cap's refusal.
    fn new_client(&mut self) -> Result<usize, &'static str> {
        if self.clients.iter().filter(|c| c.is_some()).count() >= MAX_CLIENTS {
            return Err("too many draw clients");
        }
        let slot = match self.clients.iter().position(|c| c.is_none()) {
            Some(slot) => slot,
            None => {
                self.clients.push(None);
                self.clients.len() - 1
            }
        };
        self.clientid += 1;
        self.clients[slot] = Some(Client {
            clientid: self.clientid,
            refs: 0,
            busy: false,
            infoid: 0,
            op: DrawOp::SoverD,
            images: Vec::new(),
            readdata: None,
        });
        Ok(slot)
    }

    /// The slot index of the living client with id `clientid`, as a
    /// walk of the draw directory resolves a client's name.
    fn slot_of_id(&self, clientid: i32) -> Option<usize> {
        self.clients.iter().position(|c| c.as_ref().is_some_and(|c| c.clientid == clientid))
    }

    /// Install a shared record, returning its index, as drawinstall
    /// wraps a Memimage in a DImage's ownership.
    fn install_rec(&mut self, rec: ImageRec) -> usize {
        match self.recs.iter().position(|r| r.is_none()) {
            Some(i) => {
                self.recs[i] = Some(rec);
                i
            }
            None => {
                self.recs.push(Some(rec));
                self.recs.len() - 1
            }
        }
    }

    /// Drop one reference to a record, freeing it at zero, as
    /// drawfreedimage's decref of the Memimage. A name minted on
    /// the record dies only here, with the record's last reference:
    /// while another client's DImage derived by 'n' still holds the
    /// record, the name — and so that derivation — stays valid, as
    /// upstream's refcounted Memimage keeps it.
    fn drop_rec(&mut self, rec: usize) {
        let dead = match self.recs.get_mut(rec) {
            Some(Some(r)) => {
                r.refs = r.refs.saturating_sub(1);
                r.refs == 0
            }
            _ => false,
        };
        if dead {
            self.recs[rec] = None;
            self.names.retain(|n| n.rec != rec);
        }
    }

    /// The index of the client's image `id`, as drawlookup without
    /// its name check.
    fn lookup(&self, slot: usize, id: i32) -> Option<usize> {
        self.clients.get(slot)?.as_ref()?.images.iter().position(|d| d.id == id)
    }

    /// Whether the image's name is still good, as drawgoodname: an
    /// image that did not come by name always is; a derived image is
    /// good while the name it came by still stands at its version.
    fn goodname(&self, d: &DImage) -> bool {
        if !d.fromname {
            return true;
        }
        let Some(name) = &d.name else { return true };
        match self.names.iter().find(|n| &n.name == name) {
            Some(n) => n.vers == d.vers,
            None => false,
        }
    }

    /// The index of the client's image `id`, with the name check, as
    /// drawlookup with checkname set: a stale derivation is Eoldname.
    fn lookup_checked(&self, slot: usize, id: i32) -> Result<usize, &'static str> {
        let i = self.lookup(slot, id).ok_or(ENODRAWIMAGE)?;
        let d = &self.clients[slot].as_ref().expect("a looked-up client").images[i];
        if !self.goodname(d) {
            return Err(EOLDNAME);
        }
        Ok(i)
    }

    /// The global name `name`, as drawlookupname.
    fn lookup_name(&self, name: &[u8]) -> Option<usize> {
        self.names.iter().position(|n| n.name == name)
    }

    /// Name the client's image, as drawaddname: the name must be
    /// free, and it is minted at a fresh version. The image itself
    /// is not marked, as upstream's is not.
    fn add_name(&mut self, src: NameSrc, rec: usize, name: &[u8]) -> Result<(), &'static str> {
        if self.lookup_name(name).is_some() {
            return Err(ENAMEUSED);
        }
        if self.names.len() >= MAX_NAMES {
            return Err("too many draw image names");
        }
        self.vers += 1;
        let vers = self.vers;
        self.names.push(DName { name: name.to_vec(), rec, vers, src });
        Ok(())
    }

    /// Uninstall the client's image `id`, as drawuninstall: the
    /// image goes and the shared record loses the reference. Names
    /// minted on the image are the record's, not this handle's:
    /// they die in drop_rec only when the record's last reference
    /// drops, so a name survives while another client's derivation
    /// by 'n' still references the record.
    fn uninstall(&mut self, slot: usize, id: i32) -> Result<(), &'static str> {
        let i = self.lookup(slot, id).ok_or(ENODRAWIMAGE)?;
        let d = self.clients[slot].as_mut().expect("a looked-up client").images.remove(i);
        self.drop_rec(d.rec);
        Ok(())
    }

    /// Install image 0, the screen derivation, in the client, as
    /// drawopen's Qctl case installs it by the screen's name. A
    /// client that already holds an image 0 keeps it: upstream
    /// installs a second, shadowing DImage on a ctl re-open, and
    /// stage 1 does not reproduce that.
    fn install_screen(&mut self, slot: usize) {
        let Some(scr) = &self.screen else { return };
        if self.lookup(slot, 0).is_some() {
            return;
        }
        let (rec, name, vers) = (scr.rec, scr.name.clone(), scr.vers);
        if let Some(r) = self.recs.get_mut(rec).and_then(|r| r.as_mut()) {
            r.refs += 1;
        }
        self.clients[slot].as_mut().expect("the client being opened").images.push(DImage {
            id: 0,
            rec,
            name: Some(name),
            vers,
            fromname: true,
        });
    }

    /// Tear a client down, as drawclose does when its reference
    /// count reaches zero: its images go, and with each image's
    /// record its names, when the record's last reference drops.
    fn teardown(&mut self, slot: usize) {
        while let Some(cl) = self.clients.get(slot).and_then(|c| c.as_ref()) {
            let Some(d) = cl.images.first() else { break };
            let id = d.id;
            let _ = self.uninstall(slot, id);
        }
        if let Some(c) = self.clients.get_mut(slot) {
            *c = None;
        }
    }

    /// Register the screen image, as makescreenimage publishes the
    /// arch's frame buffer under a fresh noborder.screen name. A
    /// screen already registered stays, as initscreenimage's does.
    fn set_screen(&mut self, image: Memimage) {
        if self.screen.is_some() {
            return;
        }
        let r = image.r();
        let rec = self.install_rec(ImageRec { mem: image, repl: false, clipr: r, refs: 1 });
        self.screennameid += 1;
        let name = format!("noborder.screen.{}", self.screennameid).into_bytes();
        self.vers += 1;
        let vers = self.vers;
        self.names.push(DName { name: name.clone(), rec, vers, src: NameSrc::Screen });
        self.screen = Some(Screen { rec, name, vers });
    }

    /// The colour map, computed on first use by drawcmap's colour
    /// cube, as the arch palette holds it upstream: r9 has no
    /// palette hardware behind the device yet, so the map lives
    /// here until a sink takes it, and a colormap write replaces
    /// entries, as setcolor replaces them in the palette.
    fn cmap(&mut self) -> &mut [[u32; 3]; 256] {
        if self.cmap.is_none() {
            self.cmap = Some(default_cmap());
        }
        self.cmap.as_mut().expect("the map just computed")
    }
}

/// The default colour map, as drawcmap computes it: the 4x4x4 colour
/// cube with grey shades on its diagonal, each component spread over
/// the full 32-bit range, as setcolor's callers store them.
fn default_cmap() -> [[u32; 3]; 256] {
    let mut map = [[0u32; 3]; 256];
    let mut i = 0usize;
    for r in 0..4u32 {
        for v in 0..4u32 {
            let mut j: i32 = v as i32 - r as i32;
            for g in 0..4u32 {
                for b in 0..4u32 {
                    let den = r.max(g).max(b);
                    let (cr, cg, cb) = if den == 0 {
                        (v * 17, v * 17, v * 17)
                    } else {
                        let num = 17 * (4 * den + v);
                        (r * num / den, g * num / den, b * num / den)
                    };
                    map[i + (j & 15) as usize] =
                        [cr * 0x0101_0101, cg * 0x0101_0101, cb * 0x0101_0101];
                    j += 1;
                }
            }
            i += 16;
        }
    }
    map
}

/// The one draw state, as upstream's sdraw, behind its lock.
static STATE: Lock<Draw> = Lock::new("draw", Draw::new());

/// Register the screen image, as a screen coming up gives upstream's
/// initscreenimage its frame buffer: the #422 presentation sink
/// registers its scanout image here when it has one, and ctl opens
/// then install it as image 0. Until a screen registers, the device
/// serves everything but image 0 (see the module comment).
pub fn set_screen(image: Memimage) {
    let node = LockNode::new();
    STATE.ilock(&node).set_screen(image);
}

/// A file of the draw device below a client, with its mode, as
/// drawgen's third level gives them. Upstream's modes are the
/// owner's 0600 and 0400; r9 has no user model and its permission
/// check reads the group slot (see dev::perm_ok), so the same
/// access is carried in the group slot here — 0660 and 0440 — as
/// the other devices' modes carry theirs.
struct ClientFile {
    name: &'static str,
    file: DrawFile,
    mode: u32,
}

const CLIENT_FILES: &[ClientFile] = &[
    ClientFile { name: "colormap", file: DrawFile::Colormap, mode: 0o660 },
    ClientFile { name: "ctl", file: DrawFile::Ctl, mode: 0o660 },
    ClientFile { name: "data", file: DrawFile::Data, mode: 0o660 },
    ClientFile { name: "refresh", file: DrawFile::Refresh, mode: 0o440 },
];

/// The mode of a directory of the device, as drawgen gives it: the
/// top is 0500 upstream, the draw directory and a client's 0555 —
/// the top's access carried in the group slot, as the client
/// files' is.
fn dir_mode(path: u64) -> u32 {
    match file_of(path) {
        DrawFile::TopDir => 0o550,
        _ => 0o555,
    }
}

/// A stat record for a path of the device, as drawgen's devdir
/// fills it: its name, its qid, and its mode with the directory bit.
fn stat_for(state: &Draw, qid: Qid) -> (char, Stat) {
    let (name, mode): (String, u32) = match file_of(qid.path) {
        DrawFile::TopDir => ("#i".to_string(), DMDIR | 0o550),
        DrawFile::Second => ("draw".to_string(), DMDIR | 0o555),
        DrawFile::WinName => ("winname".to_string(), 0o444),
        DrawFile::New => ("new".to_string(), 0o666),
        DrawFile::Third => {
            let name = match state.slot_of_id(id_of(qid.path)) {
                Some(slot) => {
                    state.clients[slot].as_ref().expect("a living client").clientid.to_string()
                }
                None => "??".to_string(),
            };
            (name, DMDIR | 0o555)
        }
        f => {
            let cf = CLIENT_FILES.iter().find(|cf| cf.file == f).expect("a client file");
            (cf.name.to_string(), cf.mode)
        }
    };
    let stat = Stat {
        qid,
        vers: 0,
        mode,
        atime: 0,
        mtime: 0,
        length: 0,
        name,
        uid: "eve".to_string(),
        gid: "eve".to_string(),
        muid: "eve".to_string(),
    };
    ('i', stat)
}

/// Read a directory of the device as 9P stat records, as drawread's
/// devdirread through drawgen does: the top lists draw and winname,
/// the draw directory lists new and one directory per living client,
/// and a client's directory lists its four files.
fn read_dir(state: &Draw, c: &Chan, buf: &mut [u8], offset: u64) -> crate::Result<u64> {
    let mut bytes = Vec::new();
    let mut push = |qid: Qid| {
        let (_, stat) = stat_for(state, qid);
        bytes.extend_from_slice(&stat.encode('i'));
    };
    match file_of(c.qid().path) {
        DrawFile::TopDir => {
            push(Qid { path: DrawFile::Second.encode(), kind: QTDIR });
            push(Qid { path: DrawFile::WinName.encode(), kind: QTFILE });
        }
        DrawFile::Second => {
            push(Qid { path: DrawFile::New.encode(), kind: QTFILE });
            for cl in state.clients.iter().flatten() {
                push(Qid { path: client_path(cl.clientid, DrawFile::Third), kind: QTDIR });
            }
        }
        DrawFile::Third => {
            let clientid = id_of(c.qid().path);
            for cf in CLIENT_FILES {
                push(Qid { path: client_path(clientid, cf.file), kind: QTFILE });
            }
        }
        _ => return Err(ENOTDIR),
    }
    Ok(dev::readstr(offset, buf, &bytes))
}

/// The draw protocol's little-endian long at `off`, as BGLONG reads
/// it. Callers have checked the op's full length already.
fn plong(a: &[u8], off: usize) -> i32 {
    i32::from_le_bytes(a[off..off + 4].try_into().expect("a checked long"))
}

/// The draw protocol's little-endian short at `off`, as BGSHORT
/// reads it: the screen id of a 'b' lives in one, at offset 5 of the
/// message, the rest of its four-byte field unused upstream.
fn pshort(a: &[u8], off: usize) -> u16 {
    u16::from_le_bytes(a[off..off + 2].try_into().expect("a checked short"))
}

/// A rectangle from its four longs at `off`, as drawrectangle.
fn prect(a: &[u8], off: usize) -> Rectangle {
    Rectangle::new(
        memdraw::geom::Point::new(plong(a, off), plong(a, off + 4)),
        memdraw::geom::Point::new(plong(a, off + 8), plong(a, off + 12)),
    )
}

/// The ctl record's length: twelve fields of eleven columns and a
/// space, as drawread's snprint makes it.
const CTL_LEN: usize = 12 * 12;

impl Draw {
    /// The ctl record for the client's selected image, as drawread's
    /// Qctl case: the client id, the info id, the channel string,
    /// the repl flag, and the image and clip rectangles, each field
    /// eleven wide and followed by a space. A reported selection is
    /// spent, as upstream sets infoid to -1.
    fn ctl_record(&mut self, slot: usize) -> Result<[u8; CTL_LEN], &'static str> {
        let (clientid, infoid) = {
            let cl = self.clients[slot].as_ref().ok_or(ENOCLIENT)?;
            (cl.clientid, cl.infoid)
        };
        if infoid < 0 {
            return Err(ENODRAWIMAGE);
        }
        let (desc, repl, r, clipr) = if infoid == 0 {
            let scr = self.screen.as_ref().ok_or(ENODRAWIMAGE)?;
            let rec = self.recs[scr.rec].as_ref().expect("the screen's record");
            (rec.mem.chan(), rec.repl, rec.mem.r(), rec.clipr)
        } else {
            let i = self.lookup_checked(slot, infoid)?;
            let rec_idx = self.clients[slot].as_ref().expect("a looked-up client").images[i].rec;
            let rec = self.recs[rec_idx].as_ref().expect("the image's record");
            (rec.mem.chan(), rec.repl, rec.mem.r(), rec.clipr)
        };
        let text = format!(
            "{:11} {:11} {:>11} {:11} {:11} {:11} {:11} {:11} {:11} {:11} {:11} {:11} ",
            clientid,
            infoid,
            chantostr(desc),
            repl as i32,
            r.min.x,
            r.min.y,
            r.max.x,
            r.max.y,
            clipr.min.x,
            clipr.min.y,
            clipr.max.x,
            clipr.max.y,
        );
        let bytes: [u8; CTL_LEN] = text.as_bytes().try_into().expect("a ctl record is CTL_LEN");
        self.clients[slot].as_mut().expect("the reporting client").infoid = -1;
        Ok(bytes)
    }

    /// The colour map as text, as drawread's Qcolormap case prints
    /// it through getcolor: one line per entry, the index and the
    /// three components' top bytes, eleven wide.
    fn colormap_text(&mut self) -> Vec<u8> {
        let cmap = self.cmap();
        let mut text = Vec::with_capacity(256 * 48);
        for (i, rgb) in cmap.iter().enumerate() {
            let line =
                format!("{:11} {:11} {:11} {:11}\n", i, rgb[0] >> 24, rgb[1] >> 24, rgb[2] >> 24);
            text.extend_from_slice(line.as_bytes());
        }
        text
    }

    /// One colormap line's four fields, as drawwrite's Qcolormap
    /// case tokenises and checks them: the index and the three
    /// components, each a base-0 number of at most 255. The first
    /// three fields parse as strtoul does, garbage counting as 0, as
    /// upstream's unchecked conversions do; the fourth must have
    /// digits, as upstream's endpointer check requires.
    fn colormap_line(&mut self, line: &[u8]) -> Result<(), &'static str> {
        let text = core::str::from_utf8(line).map_err(|_| EBADARG)?;
        let fields: Vec<&str> = text
            .split(|b: char| b" \t\n\r\x0b\x0c".contains(&(b as u8)))
            .filter(|f| !f.is_empty())
            .collect();
        if fields.len() != 4 {
            return Err(EBADARG);
        }
        let num = |f: &str| -> u32 {
            let f = f.trim_start_matches([' ', '\t']);
            let (base, digits) =
                if let Some(h) = f.strip_prefix("0x").or_else(|| f.strip_prefix("0X")) {
                    (16, h)
                } else if f.len() > 1 && f.starts_with('0') {
                    (8, f)
                } else {
                    (10, f)
                };
            let mut n: u32 = 0;
            for ch in digits.chars() {
                match ch.to_digit(base) {
                    Some(d) => n = n.saturating_mul(base).saturating_add(d),
                    None => break,
                }
            }
            n
        };
        let index = num(fields[0]);
        let red = num(fields[1]);
        let green = num(fields[2]);
        // The fourth field must convert, as upstream checks its
        // endpointer; the others' garbage is upstream's 0.
        let blue_field = fields[3];
        let blue_digits = blue_field
            .strip_prefix("0x")
            .or_else(|| blue_field.strip_prefix("0X"))
            .unwrap_or(blue_field);
        if blue_digits.chars().next().is_none_or(|c| !c.is_ascii_alphanumeric()) {
            return Err(EBADARG);
        }
        let blue = num(blue_field);
        if index > 255 || red > 255 || green > 255 || blue > 255 {
            return Err(EBADARG);
        }
        // As upstream's two doublings make it: the byte repeated
        // over all four bytes of the stored value.
        let spread = |v: u32| v * 0x0101_0101;
        self.cmap()[index as usize] = [spread(red), spread(green), spread(blue)];
        Ok(())
    }

    /// Write the colour map, as drawwrite's Qcolormap case: complete
    /// lines apply in order, and the count returned is the bytes the
    /// lines took, as upstream's count is — a trailing partial line
    /// is left unwritten and uncounted.
    fn colormap_write(&mut self, buf: &[u8]) -> Result<u64, &'static str> {
        let mut consumed = 0usize;
        let mut rest = buf;
        while !rest.is_empty() {
            // Upstream reads its lines through a 128-byte buffer: a
            // line with no newline in its first 127 bytes ends the
            // write, as memccpy finds none.
            let window = &rest[..rest.len().min(127)];
            let Some(nl) = window.iter().position(|&b| b == b'\n') else { break };
            self.colormap_line(&rest[..nl])?;
            consumed += nl + 1;
            rest = &rest[nl + 1..];
        }
        Ok(consumed as u64)
    }

    /// Run one data write's ops, as drawmesg: in order, each op
    /// checked whole before it applies — a truncated op is
    /// Eshortdraw and fails the write, as do the ops' own errors,
    /// with the ops before the failing one already applied, as
    /// upstream's are.
    fn drawmesg(&mut self, slot: usize, buf: &[u8]) -> Result<(), &'static str> {
        let mut pos = 0usize;
        while pos < buf.len() {
            let a = &buf[pos..];
            let n = a.len();
            match a[0] {
                // allocate image: 'b' id[4] screenid[2]+2 refresh[1]
                // chan[4] repl[1] R[4*4] clipR[4*4] rrggbbaa[4]
                b'b' => {
                    let m = 1 + 4 + 4 + 1 + 4 + 1 + 4 * 4 + 4 * 4 + 4;
                    if n < m {
                        return Err(ESHORTDRAW);
                    }
                    let id = plong(a, 1);
                    let scrnid = pshort(a, 5);
                    let chan = plong(a, 10) as u32;
                    let repl = a[14] != 0;
                    let r = prect(a, 15);
                    let mut clipr = prect(a, 31);
                    if self.lookup(slot, id).is_some() {
                        return Err(EIMAGEEXISTS);
                    }
                    if scrnid != 0 {
                        // No screens exist until memlayer lands, so
                        // every screen id is unknown, as
                        // drawlookupscreen finds it — before the
                        // refresh byte is ever read, as upstream's
                        // lookup precedes its refresh switch.
                        return Err(ENODRAWSCREEN);
                    }
                    if self.clients[slot].as_ref().ok_or(ENOCLIENT)?.images.len()
                        >= MAX_IMAGES_PER_CLIENT
                    {
                        return Err("too many draw images");
                    }
                    let desc = ChannelDescriptor::try_from(chan).map_err(|_| EDRAWMEM)?;
                    let mem = Memimage::alloc(r, desc).map_err(|_| EDRAWMEM)?;
                    if !repl {
                        rectclip(&mut clipr, r);
                    }
                    let rec = self.install_rec(ImageRec { mem, repl, clipr, refs: 1 });
                    self.clients[slot].as_mut().ok_or(ENOCLIENT)?.images.push(DImage {
                        id,
                        rec,
                        name: None,
                        vers: 0,
                        fromname: false,
                    });
                    pos += m;
                }
                // free image: 'f' id[4]
                b'f' => {
                    let m = 1 + 4;
                    if n < m {
                        return Err(ESHORTDRAW);
                    }
                    self.uninstall(slot, plong(a, 1))?;
                    pos += m;
                }
                // attach to named image: 'n' id[4] j[1] name[j]
                b'n' => {
                    let mut m = 1 + 4 + 1;
                    if n < m {
                        return Err(ESHORTDRAW);
                    }
                    let j = a[5] as usize;
                    if j == 0 {
                        return Err(ESHORTDRAW);
                    }
                    m += j;
                    if n < m {
                        return Err(ESHORTDRAW);
                    }
                    let id = plong(a, 1);
                    if self.lookup(slot, id).is_some() {
                        return Err(EIMAGEEXISTS);
                    }
                    if self.clients[slot].as_ref().ok_or(ENOCLIENT)?.images.len()
                        >= MAX_IMAGES_PER_CLIENT
                    {
                        return Err("too many draw images");
                    }
                    let ni = self.lookup_name(&a[6..6 + j]).ok_or(ENONAME)?;
                    let (rec, vers) = (self.names[ni].rec, self.names[ni].vers);
                    if let Some(r) = self.recs.get_mut(rec).and_then(|r| r.as_mut()) {
                        r.refs += 1;
                    }
                    let cl = self.clients[slot].as_mut().ok_or(ENOCLIENT)?;
                    cl.images.push(DImage {
                        id,
                        rec,
                        name: Some(a[6..6 + j].to_vec()),
                        vers,
                        fromname: true,
                    });
                    cl.infoid = id;
                    pos += m;
                }
                // name an image: 'N' id[4] in[1] j[1] name[j]
                b'N' => {
                    let mut m = 1 + 4 + 1 + 1;
                    if n < m {
                        return Err(ESHORTDRAW);
                    }
                    let in_flag = a[5];
                    let j = a[6] as usize;
                    if j == 0 {
                        return Err(ESHORTDRAW);
                    }
                    m += j;
                    if n < m {
                        return Err(ESHORTDRAW);
                    }
                    let id = plong(a, 1);
                    let name = &a[7..7 + j];
                    let i = self.lookup(slot, id).ok_or(ENODRAWIMAGE)?;
                    let (has_name, rec) = {
                        let d = &self.clients[slot].as_ref().ok_or(ENOCLIENT)?.images[i];
                        (d.name.is_some(), d.rec)
                    };
                    if has_name {
                        return Err(ENAMED);
                    }
                    if in_flag != 0 {
                        self.add_name(NameSrc::Client(slot, id), rec, name)?;
                    } else {
                        let ni = self.lookup_name(name).ok_or(ENONAME)?;
                        if self.names[ni].src != NameSrc::Client(slot, id) {
                            return Err(EWRONGNAME);
                        }
                        self.names.remove(ni);
                    }
                    pos += m;
                }
                // set repl and clip: 'c' dstid[4] repl[1] clipR[4*4]
                b'c' => {
                    let m = 1 + 4 + 1 + 4 * 4;
                    if n < m {
                        return Err(ESHORTDRAW);
                    }
                    let i = self.lookup_checked(slot, plong(a, 1))?;
                    let (has_name, rec) = {
                        let d = &self.clients[slot].as_ref().ok_or(ENOCLIENT)?.images[i];
                        (d.name.is_some(), d.rec)
                    };
                    if has_name {
                        return Err("cannot change repl/clipr of shared image");
                    }
                    let rec = self.recs[rec].as_mut().expect("the image's record");
                    if a[5] != 0 {
                        rec.repl = true;
                    }
                    rec.clipr = prect(a, 6);
                    pos += m;
                }
                // read image: 'r' id[4] R[4*4] — stage the pixels
                // for the data read that follows, as drawmesg's 'r'
                // fills Client.readdata through memunload.
                b'r' => {
                    let m = 1 + 4 + 4 * 4;
                    if n < m {
                        return Err(ESHORTDRAW);
                    }
                    let i = self.lookup_checked(slot, plong(a, 1))?;
                    let rec = self.clients[slot].as_ref().ok_or(ENOCLIENT)?.images[i].rec;
                    let r = prect(a, 5);
                    let rec = self.recs[rec].as_ref().expect("the image's record");
                    // A non-well-formed rectangle is refused before
                    // any containment test or arithmetic: raw
                    // containment admits inverted ranges, whose
                    // extents and row ends are meaningless (#495
                    // documents the caller-side guard).
                    if r.is_inverted() || !rect_in_rect(r, rec.mem.r()) {
                        return Err(EREADOUTSIDE);
                    }
                    let bpl = bytesperline(r, rec.mem.depth()).ok_or("bad readimage call")?;
                    let total = (bpl as i64 * r.dy()).try_into().unwrap_or(0usize);
                    if total > MAX_READDATA {
                        return Err(ETOOBIG);
                    }
                    let mut data = alloc::vec![0u8; total];
                    let used = rec.mem.unload(r, &mut data).map_err(|_| "bad readimage call")?;
                    data.truncate(used);
                    self.clients[slot].as_mut().ok_or(ENOCLIENT)?.readdata = Some(data);
                    pos += m;
                }
                // write image: 'y' id[4] R[4*4] data[...] — raw
                // pixels through the core's memload; the compressed
                // 'Y' waits on memcread in #421.
                b'y' => {
                    let m = 1 + 4 + 4 * 4;
                    if n < m {
                        return Err(ESHORTDRAW);
                    }
                    let i = self.lookup_checked(slot, plong(a, 1))?;
                    let rec_idx = self.clients[slot].as_ref().ok_or(ENOCLIENT)?.images[i].rec;
                    let r = prect(a, 5);
                    let data = &a[m..];
                    let (depth, mem_r) = {
                        let rec = self.recs[rec_idx].as_ref().expect("the image's record");
                        (rec.mem.depth(), rec.mem.r())
                    };
                    // As 'r': an inverted rectangle is refused
                    // before containment or row arithmetic — its
                    // `min.y + rows` end can overflow i32 and its
                    // inverted ranges pass raw containment.
                    if r.is_inverted() || !rect_in_rect(r, mem_r) {
                        return Err(EWRITEOUTSIDE);
                    }
                    let bpl = bytesperline(r, depth).ok_or("bad writeimage call")? as usize;
                    let rows = data.len().checked_div(bpl).map_or(0, |q| q.min(r.dy() as usize));
                    if rows == 0 && r.dy() > 0 {
                        return Err("bad writeimage call");
                    }
                    // The sub-rectangle's end, widened to i64 and
                    // clamped to the rectangle's own end: rows is
                    // at most dy, so this is r.min.y + rows without
                    // the i32 overflow the raw sum invites.
                    let end_y = (r.min.y as i64 + rows as i64).min(r.max.y as i64) as i32;
                    let sub = Rectangle::new(r.min, memdraw::geom::Point::new(r.max.x, end_y));
                    let rec = self.recs[rec_idx].as_mut().expect("the image's record");
                    rec.mem.load(sub, &data[..rows * bpl]).map_err(|_| "bad writeimage call")?;
                    pos += m + rows * bpl;
                }
                // flush: 'v' — nothing is on a screen yet, so the
                // flush drawflush would do has nothing to present.
                b'v' => {
                    pos += 1;
                }
                // set operator: 'O' op[1]
                b'O' => {
                    let m = 1 + 1;
                    if n < m {
                        return Err(ESHORTDRAW);
                    }
                    let op = DrawOp::try_from(a[1])?;
                    self.clients[slot].as_mut().ok_or(ENOCLIENT)?.op = op;
                    pos += m;
                }
                // Real ops whose rasteriser and layer calls #421
                // has not ported: refused, never dropped.
                b'd' | b'e' | b'E' | b'l' | b'L' | b'p' | b'P' | b's' | b'x' | b'i' | b'o'
                | b'S' | b't' | b'D' | b'Y' | b'A' | b'F' => {
                    return Err(EDRAWOP);
                }
                _ => return Err(EBADDRAW),
            }
        }
        Ok(())
    }
}

impl Dev for DrawDev {
    fn dc(&self) -> char {
        'i'
    }

    fn attach(&self, _spec: &str) -> crate::Result<Arc<Chan>> {
        Ok(Chan::new(&DRAW, Qid { path: DrawFile::TopDir.encode(), kind: QTDIR }))
    }

    /// The data file's writes are draw protocol messages: whole
    /// ops, indivisible up to the device's bound (see
    /// [`MAX_DRAW_WRITE`]), so the syscall layer delivers a guest
    /// write in one device call instead of splitting it at its
    /// 256-byte chunk mid-op.
    fn write_unit(&self, c: &Arc<Chan>) -> Option<usize> {
        if c.qid().kind != QTDIR && file_of(c.qid().path) == DrawFile::Data {
            Some(MAX_DRAW_WRITE)
        } else {
            None
        }
    }

    fn walk(&self, c: &Arc<Chan>, elems: &[&str]) -> crate::Result<Arc<Chan>> {
        let mut c = c.clone();
        for elem in elems {
            let path = c.qid().path;
            // .. from a file is its directory, from a directory its
            // parent, as devgen's DEVDOTDOT gives them: the top's
            // parent is itself.
            if *elem == ".." {
                let parent = match file_of(path) {
                    DrawFile::TopDir => Qid { path: DrawFile::TopDir.encode(), kind: QTDIR },
                    DrawFile::Second | DrawFile::WinName => {
                        Qid { path: DrawFile::TopDir.encode(), kind: QTDIR }
                    }
                    DrawFile::New => Qid { path: DrawFile::Second.encode(), kind: QTDIR },
                    DrawFile::Third => Qid { path: DrawFile::Second.encode(), kind: QTDIR },
                    _ => Qid { path: client_path(id_of(path), DrawFile::Third), kind: QTDIR },
                };
                c = Chan::new(&DRAW, parent);
                continue;
            }
            if c.qid().kind != QTDIR {
                return Err(ENOTDIR);
            }
            let next = match file_of(path) {
                DrawFile::TopDir => match *elem {
                    "draw" => Qid { path: DrawFile::Second.encode(), kind: QTDIR },
                    "winname" => Qid { path: DrawFile::WinName.encode(), kind: QTFILE },
                    _ => return Err(ENONEXIST),
                },
                DrawFile::Second => match *elem {
                    "new" => Qid { path: DrawFile::New.encode(), kind: QTFILE },
                    name => {
                        let clientid: i32 = name.parse().map_err(|_| ENONEXIST)?;
                        let node = LockNode::new();
                        STATE.ilock(&node).slot_of_id(clientid).ok_or(ENONEXIST)?;
                        Qid { path: client_path(clientid, DrawFile::Third), kind: QTDIR }
                    }
                },
                DrawFile::Third => {
                    let cf = CLIENT_FILES.iter().find(|cf| cf.name == *elem).ok_or(ENONEXIST)?;
                    Qid { path: client_path(id_of(path), cf.file), kind: QTFILE }
                }
                _ => return Err(ENOTDIR),
            };
            c = Chan::new(&DRAW, next);
        }
        Ok(c)
    }

    fn open(&self, c: &Arc<Chan>, omode: u32) -> crate::Result<Arc<Chan>> {
        let path = c.qid().path;
        let f = file_of(path);
        if c.qid().kind == QTDIR {
            let mode = dir_mode(path);
            if !dev::perm_ok(mode, omode) {
                return Err(EPERM);
            }
            if omode != OREAD {
                return Err(EPERM);
            }
            return Ok(Chan::opened(&DRAW, *c.qid(), openmode(omode)?, 0));
        }
        let mode = match f {
            DrawFile::WinName => 0o444,
            DrawFile::New => 0o666,
            DrawFile::Colormap | DrawFile::Ctl | DrawFile::Data => 0o660,
            DrawFile::Refresh => 0o440,
            _ => return Err(ENONEXIST),
        };
        if !dev::perm_ok(mode, omode) {
            return Err(EPERM);
        }
        let mode_bits = openmode(omode)?;
        match f {
            DrawFile::WinName => Ok(Chan::opened(&DRAW, *c.qid(), mode_bits, 0)),
            DrawFile::New => {
                // Opening new makes the client, and the channel
                // becomes its ctl channel, as drawopen rewrites the
                // qid: busy with the ctl, holding the first of the
                // references whose end tears the client down, and
                // holding image 0 if a screen is registered.
                let node = LockNode::new();
                let mut s = STATE.ilock(&node);
                let slot = s.new_client()?;
                let clientid = s.client(slot).expect("the client just made").clientid;
                s.install_screen(slot);
                let cl = s.client(slot).expect("the client just made");
                cl.busy = true;
                cl.refs = 1;
                Ok(Chan::opened(
                    &DRAW,
                    Qid { path: client_path(clientid, DrawFile::Ctl), kind: QTFILE },
                    mode_bits,
                    0,
                ))
            }
            DrawFile::Colormap | DrawFile::Ctl | DrawFile::Data | DrawFile::Refresh => {
                // The qid packs the never-reused client id, resolved
                // here: a channel walked to a client that has died
                // finds no living client with its id and fails, even
                // if a replacement client now sits in the dead
                // client's slot.
                let clientid = id_of(path);
                if clientid == 0 {
                    return Err(ENOCLIENT);
                }
                let node = LockNode::new();
                let mut s = STATE.ilock(&node);
                let slot = s.slot_of_id(clientid).ok_or(ENOCLIENT)?;
                if f == DrawFile::Ctl {
                    if s.client(slot).expect("checked above").busy {
                        return Err(EINUSE);
                    }
                    s.install_screen(slot);
                    let cl = s.client(slot).expect("checked above");
                    cl.busy = true;
                    cl.refs += 1;
                } else {
                    s.client(slot).expect("checked above").refs += 1;
                }
                Ok(Chan::opened(&DRAW, *c.qid(), mode_bits, 0))
            }
            _ => Err(ENONEXIST),
        }
    }

    fn read(&self, c: &Arc<Chan>, buf: &mut [u8], offset: u64) -> crate::Result<u64> {
        let path = c.qid().path;
        if c.qid().kind == QTDIR {
            let node = LockNode::new();
            let s = STATE.ilock(&node);
            return read_dir(&s, c, buf, offset);
        }
        match file_of(path) {
            DrawFile::WinName => {
                let node = LockNode::new();
                let s = STATE.ilock(&node);
                let name: &[u8] = match &s.screen {
                    Some(scr) => &scr.name,
                    None => &[],
                };
                Ok(dev::readstr(offset, buf, name))
            }
            DrawFile::Ctl => {
                if buf.len() < CTL_LEN {
                    return Err(ESHORTREAD);
                }
                let clientid = id_of(path);
                if clientid == 0 {
                    return Err(ENOCLIENT);
                }
                let node = LockNode::new();
                let mut s = STATE.ilock(&node);
                let slot = s.slot_of_id(clientid).ok_or(ENOCLIENT)?;
                let record = s.ctl_record(slot)?;
                buf[..CTL_LEN].copy_from_slice(&record);
                Ok(CTL_LEN as u64)
            }
            DrawFile::Colormap => {
                let node = LockNode::new();
                let mut s = STATE.ilock(&node);
                let text = s.colormap_text();
                Ok(dev::readstr(offset, buf, &text))
            }
            DrawFile::Data => {
                let clientid = id_of(path);
                if clientid == 0 {
                    return Err(ENOCLIENT);
                }
                let node = LockNode::new();
                let mut s = STATE.ilock(&node);
                let slot = s.slot_of_id(clientid).ok_or(ENOCLIENT)?;
                let cl = s.client(slot).ok_or(ENOCLIENT)?;
                // The staged readimage drains by offset, in
                // whatever chunks the reader asks for (the syscall
                // layer's reads are IOUNIT at most, and a staged
                // record may be larger): each read returns the
                // slice at its offset, and the record is cleared
                // only once a read reaches its end. This replaces
                // stage 1's take-all-or-Eshortread behaviour, under
                // which a record over IOUNIT could never drain.
                let data = cl.readdata.as_ref().ok_or("no draw data")?;
                let start = usize::try_from(offset).map_err(|_| ESHORTREAD)?;
                if start > data.len() {
                    return Err(ESHORTREAD);
                }
                let n = buf.len().min(data.len() - start);
                buf[..n].copy_from_slice(&data[start..start + n]);
                if start + n == data.len() {
                    s.client(slot).expect("the client just read").readdata = None;
                }
                Ok(n as u64)
            }
            // Refresh records arrive with the memlayer slice, whose
            // layer callbacks produce them; the file stands in the
            // namespace, and a read refuses rather than blocking on
            // a producer that does not exist yet.
            DrawFile::Refresh => Err(ENOTSUP),
            _ => Err(ENOTSUP),
        }
    }

    fn write(&self, c: &Arc<Chan>, buf: &[u8], _offset: u64) -> crate::Result<u64> {
        let path = c.qid().path;
        if c.qid().kind == QTDIR {
            return Err(EISDIR);
        }
        match file_of(path) {
            DrawFile::Ctl => {
                if buf.len() != 4 {
                    return Err("unknown draw control request");
                }
                let clientid = id_of(path);
                if clientid == 0 {
                    return Err(ENOCLIENT);
                }
                let node = LockNode::new();
                let mut s = STATE.ilock(&node);
                let slot = s.slot_of_id(clientid).ok_or(ENOCLIENT)?;
                let cl = s.client(slot).ok_or(ENOCLIENT)?;
                cl.infoid = plong(buf, 0);
                Ok(4)
            }
            DrawFile::Colormap => {
                let node = LockNode::new();
                let mut s = STATE.ilock(&node);
                s.colormap_write(buf)
            }
            DrawFile::Data => {
                if buf.len() > MAX_DRAW_WRITE {
                    return Err(ETOOBIG);
                }
                let clientid = id_of(path);
                if clientid == 0 {
                    return Err(ENOCLIENT);
                }
                let node = LockNode::new();
                let mut s = STATE.ilock(&node);
                let slot = s.slot_of_id(clientid).ok_or(ENOCLIENT)?;
                s.drawmesg(slot, buf)?;
                Ok(buf.len() as u64)
            }
            _ => Err(EBADUSEFD),
        }
    }

    fn close(&self, c: &Chan) {
        if !c.is_open() {
            return;
        }
        let f = file_of(c.qid().path);
        // The top, new, winname and the directories have no client,
        // as drawclose's early return has it: only a client's four
        // files carry the reference.
        if !f.is_client_file() {
            return;
        }
        let clientid = id_of(c.qid().path);
        if clientid == 0 {
            return;
        }
        let node = LockNode::new();
        let mut s = STATE.ilock(&node);
        // A stale channel's id resolves to no living client: its
        // close touches nothing, least of all a replacement client
        // in the dead client's slot.
        let Some(slot) = s.slot_of_id(clientid) else { return };
        let dead = match s.client(slot) {
            Some(cl) => {
                if f == DrawFile::Ctl {
                    cl.busy = false;
                }
                cl.refs = cl.refs.saturating_sub(1);
                cl.refs == 0
            }
            None => false,
        };
        if dead {
            s.teardown(slot);
        }
    }

    fn stat(&self, c: &Arc<Chan>) -> crate::Result<(char, Stat)> {
        let node = LockNode::new();
        let s = STATE.ilock(&node);
        Ok(stat_for(&s, *c.qid()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chan::{ORDWR, OWRITE};
    use crate::dev::open_name;
    use crate::error::Error;
    use crate::pgrp::Pgrp;
    use memdraw::geom::rect;

    /// The RGBA32 channel descriptor's wire value, CHAN4(CRED, 8,
    /// CGREEN, 8, CBLUE, 8, CALPHA, 8) as the core pins it.
    const RGBA32: u32 = 0x0818_2848;
    /// The GREY8 descriptor's wire value, CHAN1(CGREY, 8): the
    /// component byte is the kind in the high nibble, the width in
    /// the low, as the core pins GREY1 at 0x31.
    const GREY8: u32 = 0x38;

    fn long(b: &mut Vec<u8>, v: i32) {
        b.extend_from_slice(&v.to_le_bytes());
    }

    fn rectb(b: &mut Vec<u8>, r: Rectangle) {
        long(b, r.min.x);
        long(b, r.min.y);
        long(b, r.max.x);
        long(b, r.max.y);
    }

    /// A 'b' message allocating `id` with chan over r, clip clipr.
    fn alloc_msg(id: i32, chan: u32, repl: bool, r: Rectangle, clipr: Rectangle) -> Vec<u8> {
        let mut b = vec![b'b'];
        long(&mut b, id);
        long(&mut b, 0); // screen id field; its low short is read
        b.push(0); // refresh
        long(&mut b, chan as i32);
        b.push(repl as u8);
        rectb(&mut b, r);
        rectb(&mut b, clipr);
        long(&mut b, 0); // rrggbbaa fill value
        assert_eq!(b.len(), 51);
        b
    }

    /// A state with one client in slot 0.
    fn state_with_client() -> (Draw, usize) {
        let mut s = Draw::new();
        let slot = s.new_client().expect("under the client cap");
        (s, slot)
    }

    #[test]
    fn draw_ops_decode_from_the_wire() {
        let all = [
            DrawOp::Clear,
            DrawOp::DoutS,
            DrawOp::SoutD,
            DrawOp::SxorD,
            DrawOp::DinS,
            DrawOp::D,
            DrawOp::DatopS,
            DrawOp::DoverS,
            DrawOp::SinD,
            DrawOp::SatopD,
            DrawOp::S,
            DrawOp::SoverD,
        ];
        for (v, want) in all.iter().enumerate() {
            assert_eq!(DrawOp::try_from(v as u8), Ok(*want), "op {v}");
        }
        assert_eq!(DrawOp::try_from(12), Err(EBADARG), "Ncomp itself is not an op");
        assert_eq!(DrawOp::try_from(255), Err(EBADARG));
    }

    #[test]
    fn alloc_ctl_and_free_follow_upstream() {
        let (mut s, slot) = state_with_client();
        let r = rect(0, 0, 4, 3);
        s.drawmesg(slot, &alloc_msg(5, RGBA32, false, r, r)).expect("alloc");
        // A second allocation of the id is refused.
        assert_eq!(s.drawmesg(slot, &alloc_msg(5, RGBA32, false, r, r)), Err(EIMAGEEXISTS));
        // ctl reports the image: client 1, id 5, r8g8b8a8, repl 0,
        // r and clipr as allocated.
        s.client(slot).unwrap().infoid = 5;
        let record = s.ctl_record(slot).expect("ctl");
        let text = core::str::from_utf8(&record).unwrap();
        let fields: Vec<&str> = text.split(' ').filter(|f| !f.is_empty()).collect();
        assert_eq!(fields, ["1", "5", "r8g8b8a8", "0", "0", "0", "4", "3", "0", "0", "4", "3"]);
        // The report spends the selection.
        assert_eq!(s.ctl_record(slot), Err(ENODRAWIMAGE));
        // A short op fails the write whole.
        assert_eq!(s.drawmesg(slot, &alloc_msg(6, RGBA32, false, r, r)[..50]), Err(ESHORTDRAW));
        assert_eq!(s.lookup(slot, 6), None, "the truncated alloc did not apply");
        // Free, and the image is gone.
        s.drawmesg(slot, &[b'f', 5, 0, 0, 0]).expect("free");
        assert_eq!(s.lookup(slot, 5), None);
        assert_eq!(s.drawmesg(slot, &[b'f', 5, 0, 0, 0]), Err(ENODRAWIMAGE));
    }

    #[test]
    fn alloc_clips_clipr_unless_repl_and_c_moves_it() {
        let (mut s, slot) = state_with_client();
        let r = rect(0, 0, 10, 10);
        let big = rect(-5, -5, 20, 20);
        s.drawmesg(slot, &alloc_msg(1, GREY8, false, r, big)).expect("alloc");
        let rec = s.clients[slot].as_ref().unwrap().images[0].rec;
        assert_eq!(s.recs[rec].as_ref().unwrap().clipr, r, "clipped to r without repl");
        // 'c' sets the clip raw and turns repl on, as upstream's does.
        let mut c = vec![b'c'];
        long(&mut c, 1);
        c.push(1);
        rectb(&mut c, big);
        s.drawmesg(slot, &c).expect("set repl/clipr");
        let rec = s.recs[rec].as_ref().unwrap();
        assert!(rec.repl);
        assert_eq!(rec.clipr, big, "a 'c' clip is not clipped");
    }

    #[test]
    fn write_and_read_image_move_pixels() {
        let (mut s, slot) = state_with_client();
        let r = rect(0, 0, 4, 2);
        s.drawmesg(slot, &alloc_msg(2, RGBA32, false, r, r)).expect("alloc");
        // 'y' writes the whole image: 4*2 pixels of RGBA32, 32 bytes.
        let pixels: Vec<u8> = (0..32u8).collect();
        let mut y = vec![b'y'];
        long(&mut y, 2);
        rectb(&mut y, r);
        y.extend_from_slice(&pixels);
        s.drawmesg(slot, &y).expect("write image");
        // Outside the image is refused.
        let mut y2 = vec![b'y'];
        long(&mut y2, 2);
        rectb(&mut y2, rect(3, 0, 5, 2));
        y2.extend_from_slice(&pixels);
        assert_eq!(s.drawmesg(slot, &y2), Err(EWRITEOUTSIDE));
        // 'r' stages the pixels for a data read.
        let mut rd = vec![b'r'];
        long(&mut rd, 2);
        rectb(&mut rd, r);
        s.drawmesg(slot, &rd).expect("read image");
        let staged = s.client(slot).unwrap().readdata.take().expect("staged");
        assert_eq!(staged, pixels);
        // A partial 'y' loads whole rows only: two rows of data for
        // a three-row image loads two and consumes two.
        let r3 = rect(0, 0, 4, 3);
        s.drawmesg(slot, &alloc_msg(3, RGBA32, false, r3, r3)).expect("alloc 3");
        let mut y3 = vec![b'y'];
        long(&mut y3, 3);
        rectb(&mut y3, r3);
        y3.extend_from_slice(&pixels);
        s.drawmesg(slot, &y3).expect("partial write image");
        let mut rd3 = vec![b'r'];
        long(&mut rd3, 3);
        rectb(&mut rd3, r3);
        s.drawmesg(slot, &rd3).expect("read back 3");
        let staged = s.client(slot).unwrap().readdata.take().expect("staged");
        assert_eq!(staged.len(), 48);
        assert_eq!(&staged[..32], &pixels[..], "the two full rows");
        assert_eq!(&staged[32..], &[0u8; 16][..], "the third row untouched");
    }

    #[test]
    fn naming_deriving_and_staleness_follow_upstream() {
        let (mut s, a) = state_with_client();
        let b = s.new_client().expect("under the client cap");
        let r = rect(0, 0, 2, 2);
        s.drawmesg(a, &alloc_msg(5, GREY8, false, r, r)).expect("alloc");
        // Name it from A: 'N' id 5, in, "img".
        let mut n = vec![b'N'];
        long(&mut n, 5);
        n.push(1);
        n.push(3);
        n.extend_from_slice(b"img");
        s.drawmesg(a, &n).expect("name");
        // Naming again under another name is allowed upstream (the
        // image is not marked), but the taken name is not.
        let mut n2 = vec![b'N'];
        long(&mut n2, 5);
        n2.push(1);
        n2.push(3);
        n2.extend_from_slice(b"img");
        assert_eq!(s.drawmesg(a, &n2), Err(ENAMEUSED));
        // B derives it by name as id 7, and its ctl names it.
        let mut at = vec![b'n'];
        long(&mut at, 7);
        at.push(3);
        at.extend_from_slice(b"img");
        s.drawmesg(b, &at).expect("attach by name");
        assert_eq!(s.client(b).unwrap().infoid, 7, "an attach selects the image");
        let record = s.ctl_record(b).expect("derived ctl");
        let text = core::str::from_utf8(&record).unwrap();
        let fields: Vec<&str> = text.split(' ').filter(|f| !f.is_empty()).collect();
        assert_eq!(fields[1], "7");
        assert_eq!(fields[2], "k8", "grey is k in a channel string");
        // B cannot unname through its derivation: a derived image
        // already has a name, which upstream refuses first.
        let mut un = vec![b'N'];
        long(&mut un, 7);
        un.push(0);
        un.push(3);
        un.extend_from_slice(b"img");
        assert_eq!(s.drawmesg(b, &un), Err(ENAMED));
        // A, unnaming a name that belongs to a different image of
        // its own, is told the name is wrong for it.
        s.drawmesg(a, &alloc_msg(6, GREY8, false, r, r)).expect("alloc 6");
        let mut un2 = vec![b'N'];
        long(&mut un2, 6);
        un2.push(0);
        un2.push(3);
        un2.extend_from_slice(b"img");
        assert_eq!(s.drawmesg(a, &un2), Err(EWRONGNAME));
        // A frees its own handle: the name survives, because B's
        // derivation by 'n' still references the shared record —
        // the name is the record's, and dies only with its last
        // reference (see the name-preservation test below).
        s.drawmesg(a, &[b'f', 5, 0, 0, 0]).expect("free");
        assert!(s.lookup_name(b"img").is_some(), "the name outlives A's handle");
        s.client(b).unwrap().infoid = 7;
        assert!(s.ctl_record(b).is_ok(), "B's derivation is still good");
        // B frees its derivation: the last reference drops, the
        // record goes, and the name dies with it.
        s.drawmesg(b, &[b'f', 7, 0, 0, 0]).expect("free derivation");
        assert_eq!(s.lookup_name(b"img"), None, "the name died with the last reference");
        // And the name is free to mint again.
        s.drawmesg(a, &alloc_msg(9, GREY8, false, r, r)).expect("alloc 9");
        let mut n3 = vec![b'N'];
        long(&mut n3, 9);
        n3.push(1);
        n3.push(3);
        n3.extend_from_slice(b"img");
        s.drawmesg(a, &n3).expect("name again");
    }

    #[test]
    fn screen_install_and_client_teardown() {
        let (mut s, a) = state_with_client();
        // No screen: ctl for image 0 fails, as Enodrawimage.
        assert_eq!(s.ctl_record(a), Err(ENODRAWIMAGE));
        // Register a screen and a fresh client derives image 0.
        let img = Memimage::alloc(rect(0, 0, 8, 8), ChannelDescriptor::GREY8).expect("screen");
        s.set_screen(img);
        assert_eq!(s.names.len(), 1);
        assert_eq!(s.names[0].name, b"noborder.screen.1");
        let b = s.new_client().expect("under the client cap");
        s.install_screen(b);
        let record = s.ctl_record(b).expect("screen ctl");
        let text = core::str::from_utf8(&record).unwrap();
        let fields: Vec<&str> = text.split(' ').filter(|f| !f.is_empty()).collect();
        assert_eq!(fields[1], "0");
        assert_eq!(fields[2], "k8", "grey is k in a channel string");
        assert_eq!(fields[4..8], ["0", "0", "8", "8"], "the screen's rectangle");
        // The screen's record survives B's teardown: it is the
        // screen's own reference that holds it.
        s.teardown(b);
        assert!(s.recs[s.screen.as_ref().unwrap().rec].is_some(), "the screen stands");
        // A's names die with A.
        let r = rect(0, 0, 2, 2);
        s.drawmesg(a, &alloc_msg(5, GREY8, false, r, r)).expect("alloc");
        let mut n = vec![b'N'];
        long(&mut n, 5);
        n.push(1);
        n.push(1);
        n.push(b'x');
        s.drawmesg(a, &n).expect("name x");
        s.teardown(a);
        assert_eq!(s.lookup_name(b"x"), None, "a client's names die with it");
        assert!(s.clients[a].is_none());
    }

    #[test]
    fn colormap_defaults_and_writes() {
        let mut s = Draw::new();
        let text = s.colormap_text();
        assert_eq!(text.len(), 256 * 48);
        let lines: Vec<&[u8]> = text.split(|&b| b == b'\n').collect();
        // Entry 0 is the cube's black; entry 255 its full white.
        assert!(lines[0].starts_with(b"          0           0           0           0"));
        let last: Vec<&str> = core::str::from_utf8(lines[255])
            .unwrap()
            .split(' ')
            .filter(|f| !f.is_empty())
            .collect();
        assert_eq!(last, ["255", "255", "255", "255"]);
        // A write replaces an entry; the count is the line's bytes.
        assert_eq!(s.colormap_write(b"3 10 20 30\n"), Ok(11));
        let text = s.colormap_text();
        let lines: Vec<&[u8]> = text.split(|&b| b == b'\n').collect();
        let third: Vec<&str> =
            core::str::from_utf8(lines[3]).unwrap().split(' ').filter(|f| !f.is_empty()).collect();
        assert_eq!(third, ["3", "10", "20", "30"]);
        // Out of range and malformed lines are refused; a trailing
        // partial line is left unwritten and uncounted.
        assert_eq!(s.colormap_write(b"3 10 20 300\n"), Err(EBADARG));
        assert_eq!(s.colormap_write(b"3 10 20\n"), Err(EBADARG));
        assert_eq!(s.colormap_write(b"4 1 2 3"), Ok(0), "no newline, no write");
    }

    #[test]
    fn unported_and_unknown_ops_are_refused_not_dropped() {
        let (mut s, slot) = state_with_client();
        assert_eq!(s.drawmesg(slot, &[b'd']), Err(EDRAWOP), "draw waits on the rasteriser");
        assert_eq!(s.drawmesg(slot, &[b'A']), Err(EDRAWOP), "screens wait on memlayer");
        assert_eq!(s.drawmesg(slot, &[b'Y']), Err(EDRAWOP), "compressed writes wait on memcread");
        assert_eq!(s.drawmesg(slot, &[b'\x00']), Err(EBADDRAW));
        // 'O' stores the operator, checked at the boundary.
        s.drawmesg(slot, &[b'O', 3]).expect("set op");
        assert_eq!(s.client(slot).unwrap().op, DrawOp::SxorD);
        assert_eq!(s.drawmesg(slot, &[b'O', 12]), Err(EBADARG));
        // A screen id in 'b' is unknown while there are no screens.
        let r = rect(0, 0, 2, 2);
        let mut msg = alloc_msg(5, GREY8, false, r, r);
        msg[5] = 1; // the screen id's low byte
        assert_eq!(s.drawmesg(slot, &msg), Err(ENODRAWSCREEN));
        // 'v' flush is a single byte and succeeds.
        s.drawmesg(slot, &[b'v']).expect("flush");
    }

    #[test]
    fn draw_file_encodings_round_trip_and_reject_invalid() {
        let all = [
            DrawFile::TopDir,
            DrawFile::New,
            DrawFile::WinName,
            DrawFile::Third,
            DrawFile::Second,
            DrawFile::Colormap,
            DrawFile::Ctl,
            DrawFile::Data,
            DrawFile::Refresh,
        ];
        for (v, want) in all.iter().enumerate() {
            assert_eq!(want.encode(), v as u64, "the upstream enum order");
            assert_eq!(DrawFile::try_from(v as u64), Ok(*want), "decode {v}");
            assert_eq!(file_of(client_path(3, *want)), *want, "qid round trip {v}");
        }
        for v in 9..=15u64 {
            assert_eq!(DrawFile::try_from(v), Err(ENONEXIST), "reserved encoding {v}");
        }
        // The qid packs the client id, not the slot: two clients in
        // the same slot across time have different paths.
        assert_eq!(id_of(client_path(7, DrawFile::Data)), 7);
        assert_ne!(client_path(1, DrawFile::Data), client_path(2, DrawFile::Data));
    }

    #[test]
    fn writeimage_and_readimage_reject_inverted_and_extreme_rects() {
        let (mut s, slot) = state_with_client();
        let r = rect(0, 0, 4, 4);
        s.drawmesg(slot, &alloc_msg(2, RGBA32, false, r, r)).expect("alloc");
        let y = |rr: Rectangle| {
            let mut m = vec![b'y'];
            long(&mut m, 2);
            rectb(&mut m, rr);
            m.extend_from_slice(&[0u8; 4]);
            m
        };
        // The witness rectangle: (0, i32::MAX)-(1, 0) — inverted on
        // both axes, and r.min.y + rows overflows i32 if computed.
        assert_eq!(s.drawmesg(slot, &y(rect(0, i32::MAX, 1, 0))), Err(EWRITEOUTSIDE));
        // Inverted on x alone.
        assert_eq!(s.drawmesg(slot, &y(rect(2, 0, 1, 2))), Err(EWRITEOUTSIDE));
        // Well-formed but at the i32 extremes and outside the image.
        assert_eq!(
            s.drawmesg(slot, &y(rect(i32::MIN, i32::MIN, i32::MAX, i32::MAX))),
            Err(EWRITEOUTSIDE)
        );
        // 'r' rejects the same shapes before staging anything.
        let rd = |rr: Rectangle| {
            let mut m = vec![b'r'];
            long(&mut m, 2);
            rectb(&mut m, rr);
            m
        };
        assert_eq!(s.drawmesg(slot, &rd(rect(0, i32::MAX, 1, 0))), Err(EREADOUTSIDE));
        assert_eq!(s.drawmesg(slot, &rd(rect(0, 3, 4, 1))), Err(EREADOUTSIDE));
        assert!(s.client(slot).unwrap().readdata.is_none(), "nothing staged");
        // And a valid write still lands afterwards.
        let mut ok = vec![b'y'];
        long(&mut ok, 2);
        rectb(&mut ok, r);
        ok.extend_from_slice(&[7u8; 64]);
        s.drawmesg(slot, &ok).expect("a valid writeimage after the refusals");
    }

    #[test]
    fn name_survives_until_the_last_derivation_drops() {
        let (mut s, a) = state_with_client();
        let b = s.new_client().expect("under the client cap");
        let r = rect(0, 0, 2, 2);
        s.drawmesg(a, &alloc_msg(5, GREY8, false, r, r)).expect("alloc");
        let mut n = vec![b'N'];
        long(&mut n, 5);
        n.push(1);
        n.push(3);
        n.extend_from_slice(b"img");
        s.drawmesg(a, &n).expect("name");
        let mut at = vec![b'n'];
        long(&mut at, 7);
        at.push(3);
        at.extend_from_slice(b"img");
        s.drawmesg(b, &at).expect("attach by name");
        // A frees its own handle: B's derivation still works — a
        // readimage through the checked lookup is not Eoldname.
        s.drawmesg(a, &[b'f', 5, 0, 0, 0]).expect("A frees its handle");
        let mut rd = vec![b'r'];
        long(&mut rd, 7);
        rectb(&mut rd, r);
        s.drawmesg(b, &rd).expect("B's derivation still reads: no Eoldname");
        // B frees its derivation: the last reference drops and the
        // name is removed.
        s.drawmesg(b, &[b'f', 7, 0, 0, 0]).expect("B frees its derivation");
        assert_eq!(s.lookup_name(b"img"), None, "the name went with the last reference");
    }

    #[test]
    fn aggregate_caps_refuse_at_the_boundary() {
        // Clients.
        let mut s = Draw::new();
        for _ in 0..MAX_CLIENTS {
            s.new_client().expect("under the client cap");
        }
        assert_eq!(s.new_client(), Err("too many draw clients"));
        // Names.
        let (mut s, slot) = state_with_client();
        let rec = s.install_rec(ImageRec {
            mem: Memimage::alloc(rect(0, 0, 1, 1), ChannelDescriptor::GREY8).expect("image"),
            repl: false,
            clipr: rect(0, 0, 1, 1),
            refs: 1,
        });
        for i in 0..MAX_NAMES {
            let name = format!("n{i}");
            s.add_name(NameSrc::Client(slot, 1), rec, name.as_bytes()).expect("under the cap");
        }
        assert_eq!(
            s.add_name(NameSrc::Client(slot, 1), rec, b"one too many"),
            Err("too many draw image names")
        );
        // Images per client.
        let (mut s, slot) = state_with_client();
        let r = rect(0, 0, 1, 1);
        for id in 1..=(MAX_IMAGES_PER_CLIENT as i32) {
            s.drawmesg(slot, &alloc_msg(id, GREY8, false, r, r)).expect("under the image cap");
        }
        assert_eq!(
            s.drawmesg(slot, &alloc_msg(MAX_IMAGES_PER_CLIENT as i32 + 1, GREY8, false, r, r)),
            Err("too many draw images")
        );
    }

    #[test]
    fn device_namespace_and_lifecycle() {
        let root = crate::dev::root();
        let pgrp = Pgrp::new();
        let open = |name: &str, omode: u32| open_name(name, omode, &pgrp, &root);

        let top = open("#i", OREAD).expect("the top");
        assert_eq!(top.qid().kind, QTDIR);
        assert_eq!(
            open("#i/nope", OREAD).err(),
            Some(Error::Name("#i/nope".into(), ENONEXIST)),
            "no such file"
        );
        assert_eq!(
            open("#i/winname", OWRITE).err(),
            Some(Error::Name("#i/winname".into(), EPERM)),
            "winname is read-only"
        );
        // winname reads empty until a screen registers.
        let wn = open("#i/winname", OREAD).expect("winname");
        let mut buf = [0u8; 16];
        assert_eq!(wn.dev().read(&wn, &mut buf, 0), Ok(0));

        // Opening new makes client 1 and lands on its ctl.
        let ctl = open("#i/draw/new", ORDWR).expect("new client");
        assert_eq!(ctl.qid().path, client_path(1, DrawFile::Ctl));
        // A second ctl open is Einuse while the first is held.
        assert_eq!(
            open("#i/draw/1/ctl", ORDWR).err(),
            Some(Error::Name("#i/draw/1/ctl".into(), EINUSE)),
            "ctl is exclusive"
        );
        // ctl read for image 0 with no screen fails; the record for
        // an allocated image succeeds through the device.
        let mut record = [0u8; CTL_LEN];
        assert_eq!(ctl.dev().read(&ctl, &mut record, 0), Err(ENODRAWIMAGE));
        let data = open("#i/draw/1/data", ORDWR).expect("data");
        let r = rect(0, 0, 4, 3);
        let msg = alloc_msg(5, RGBA32, false, r, r);
        assert_eq!(data.dev().write(&data, &msg, 0), Ok(51));
        assert_eq!(ctl.dev().write(&ctl, &5i32.to_le_bytes(), 0), Ok(4));
        assert_eq!(ctl.dev().read(&ctl, &mut record, 0), Ok(CTL_LEN as u64));
        assert_eq!(&record[12..23], b"          5", "the info id field");
        // refresh refuses in stage 1 rather than blocking.
        let refresh = open("#i/draw/1/refresh", OREAD).expect("refresh");
        assert_eq!(refresh.dev().read(&refresh, &mut record, 0), Err(ENOTSUP));
        DRAW.close(&refresh);
        drop(refresh);
        // The data file declares its indivisible write unit; the
        // ctl file does not.
        assert_eq!(DRAW.write_unit(&data), Some(MAX_DRAW_WRITE));
        assert_eq!(DRAW.write_unit(&ctl), None);
        // A staged readimage larger than IOUNIT (8192) drains in
        // offset chunks instead of demanding one whole buffer:
        // 64x48 RGBA32 stages 12288 bytes.
        let big = rect(0, 0, 64, 48);
        let msg = alloc_msg(9, RGBA32, false, big, big);
        assert_eq!(data.dev().write(&data, &msg, 0), Ok(51));
        let mut rd = vec![b'r'];
        long(&mut rd, 9);
        rectb(&mut rd, big);
        assert_eq!(data.dev().write(&data, &rd, 0), Ok(rd.len() as u64));
        let mut chunk = alloc::vec![0u8; 8192];
        assert_eq!(data.dev().read(&data, &mut chunk, 0), Ok(8192), "the first chunk");
        let mut rest = alloc::vec![0u8; 8192];
        assert_eq!(data.dev().read(&data, &mut rest, 8192), Ok(4096), "the draining chunk");
        assert_eq!(
            data.dev().read(&data, &mut rest, 0),
            Err("no draw data"),
            "a fully drained record is cleared"
        );
        // Walk (without opening) to client 1's data file: this
        // channel must not rebind to the replacement client created
        // after client 1 is torn down below.
        let root_chan = DRAW.attach("").expect("attach");
        let stale = DRAW.walk(&root_chan, &["draw", "1", "data"]).expect("walk to data");
        assert_eq!(stale.qid().path, client_path(1, DrawFile::Data));
        // Closing data and ctl tears the client down: its directory
        // is gone from the listing and from walks.
        DRAW.close(&data);
        drop(data);
        DRAW.close(&ctl);
        drop(ctl);
        assert_eq!(
            open("#i/draw/1/data", ORDWR).err(),
            Some(Error::Name("#i/draw/1".into(), ENONEXIST)),
            "the client is gone: its directory no longer walks"
        );
        // A replacement client takes the freed slot but a new id,
        // and opening the stale walked channel fails against it
        // instead of rebinding.
        let ctl2 = open("#i/draw/new", ORDWR).expect("replacement client");
        assert_eq!(ctl2.qid().path, client_path(2, DrawFile::Ctl), "a fresh, never-reused id");
        assert_eq!(
            DRAW.open(&stale, ORDWR).err(),
            Some(ENOCLIENT),
            "the stale channel does not rebind"
        );
        drop(stale);
        drop(ctl2);
    }
}
