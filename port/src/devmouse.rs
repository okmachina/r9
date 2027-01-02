//! The mouse device, #m, as Plan 9's port/devmouse.c: its files cursor,
//! mouse, mousein and mousectl over one global mouse state.
//!
//! Hand-written Rust from the pinned upstream source as the executable
//! spec — plan9foundation/plan9 @ ed1a9c21e3297d7497a48053d33683375c75fbb4,
//! sys/src/9/port/devmouse.c, sha256
//! 9bbe0718758801e9ad36dd86a3e8be350131c363a73063fc76caf79b1a099ccf —
//! per the C2Rust assessment on #486: the file is Plan 9 plumbing r9
//! already has in Rust form (devtab dispatch, walks, Rendez), so c2rust
//! would only produce pointer transliterations to rewrite anyway. The
//! protocol and state semantics are upstream's, including its quirks,
//! each noted where it lands. What upstream keeps in the arch screen
//! code — cursor rendering, the serial mouse parsers, the clock-driven
//! redraw — is not here: rendering belongs to the #422 presentation
//! sink, hardware event sources to #488 and the arch input work, and
//! this device consumes their events through [`track`].
//!
//! Two seams stand in for the screen upstream reads from gscreen:
//! [`set_screen`] registers the screen rectangle (the #422 scanout and,
//! later, Rio call it; a resize is counted, so the next mouse record is
//! an 'r' record), and [`track`] is mousetrack, the entry every event
//! source feeds. Until a screen registers, the device tracks against an
//! unbounded virtual screen rather than dropping the events a source
//! deliberately fed it, as upstream drops them while gscreen is nil:
//! r9 has no screen at all in most guests yet, and the portable device
//! is what the guest test source (#486) and #488 integrate against.
//! Clamping and warp bounds take effect with the first real screen.

use alloc::format;
use alloc::sync::Arc;

use crate::chan::{openmode, Chan, Qid, OREAD, QTDIR, QTFILE};
use crate::clock;
use crate::dat::Rendez;
use crate::dev::{self, Dev, ReadReady};
use crate::error::{EBADARG, EBADCTL, EINUSE, EISDIR, ENONEXIST, ENOTDIR, ENOTSUP, EPERM, ESHORT};
use crate::mcslock::{Lock, LockNode};

/// The mouse device, as Plan 9's mousedevtab, reached as #m, with the
/// root directory and the files in FILES.
pub struct MouseDev;

pub static MOUSE: MouseDev = MouseDev;

/// A point, as Plan 9's Point in draw.h: integer coordinates, x right,
/// y down.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub const fn new(x: i32, y: i32) -> Self {
        Point { x, y }
    }
}

/// A rectangle, as Plan 9's Rectangle: min inclusive, max exclusive,
/// as rects in draw.h are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub min: Point,
    pub max: Point,
}

impl Rect {
    pub const fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Rect { min: Point::new(x0, y0), max: Point::new(x1, y1) }
    }

    /// Whether `p` is in the rectangle, as Plan 9's ptinrect: max is
    /// exclusive.
    fn contains(self, p: Point) -> bool {
        p.x >= self.min.x && p.x < self.max.x && p.y >= self.min.y && p.y < self.max.y
    }
}

/// The cursor image, as Plan 9's Cursor in cursor.h: a hot-spot offset
/// and two 16x16 bitmaps, clr and set, two bytes a row. Its file form
/// is 72 bytes: the offset as two little-endian i32s, then clr, then
/// set, as the draw protocol's BPLONG order puts them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub offset: Point,
    pub clr: [u8; 32],
    pub set: [u8; 32],
}

/// The cursor's file length: 2*4 + 2*2*16, as upstream's cursor read
/// and write count it.
const CURSOR_LEN: usize = 72;

impl Cursor {
    /// The default arrow cursor, as bcm/screen.c's arrow at the pin:
    /// the cursor a short cursor write, the last client's close, and
    /// boot all reset to.
    pub const ARROW: Cursor = Cursor {
        offset: Point::new(-1, -1),
        clr: [
            0xFF, 0xFF, 0x80, 0x01, 0x80, 0x02, 0x80, 0x0C, 0x80, 0x10, 0x80, 0x10, 0x80, 0x08,
            0x80, 0x04, 0x80, 0x02, 0x80, 0x01, 0x80, 0x02, 0x8C, 0x04, 0x92, 0x08, 0x91, 0x10,
            0xA0, 0xA0, 0xC0, 0x40,
        ],
        set: [
            0x00, 0x00, 0x7F, 0xFE, 0x7F, 0xFC, 0x7F, 0xF0, 0x7F, 0xE0, 0x7F, 0xE0, 0x7F, 0xF0,
            0x7F, 0xF8, 0x7F, 0xFC, 0x7F, 0xFE, 0x7F, 0xFC, 0x73, 0xF8, 0x61, 0xF0, 0x60, 0xE0,
            0x40, 0x40, 0x00, 0x00,
        ],
    };

    /// The cursor in its 72-byte file form.
    fn to_bytes(self) -> [u8; CURSOR_LEN] {
        let mut b = [0u8; CURSOR_LEN];
        b[0..4].copy_from_slice(&self.offset.x.to_le_bytes());
        b[4..8].copy_from_slice(&self.offset.y.to_le_bytes());
        b[8..40].copy_from_slice(&self.clr);
        b[40..72].copy_from_slice(&self.set);
        b
    }

    /// The cursor a file write of at least CURSOR_LEN bytes names, from
    /// its first CURSOR_LEN bytes, as upstream's cursor write reads
    /// them.
    fn from_bytes(b: &[u8]) -> Cursor {
        let mut clr = [0u8; 32];
        let mut set = [0u8; 32];
        clr.copy_from_slice(&b[8..40]);
        set.copy_from_slice(&b[40..72]);
        Cursor {
            offset: Point::new(
                i32::from_le_bytes(b[0..4].try_into().expect("offset x")),
                i32::from_le_bytes(b[4..8].try_into().expect("offset y")),
            ),
            clr,
            set,
        }
    }
}

/// A logical mouse button, as the numbers 1, 2 and 3 a buttonmap names:
/// the finite semantic choice a physical button bit stands for (#485).
/// Its bit in a buttons word is 1<<index, as Plan 9's LMR=124 order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Button {
    One,
    Two,
    Three,
}

impl Button {
    /// The button's index, 0 to 2: its bit position in a buttons word
    /// and its place in a buttonmap.
    fn index(self) -> usize {
        match self {
            Button::One => 0,
            Button::Two => 1,
            Button::Three => 2,
        }
    }

    /// The button a buttonmap character names: '1', '2' or '3'.
    fn from_char(c: u8) -> Option<Button> {
        match c {
            b'1' => Some(Button::One),
            b'2' => Some(Button::Two),
            b'3' => Some(Button::Three),
            _ => None,
        }
    }
}

/// A button map, as upstream's buttonmap[8] built by setbuttonmap: the
/// logical button each physical button bit reports as. `at[i]` is the
/// button on physical bit i, so a press of physical bit i reports
/// 1<<at[i].index. The wire form is upstream's: a record's buttons are
/// mapped through this at read time, never in the queued states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ButtonMap {
    at: [Button; 3],
}

impl ButtonMap {
    /// The identity map, "123".
    const IDENTITY: ButtonMap = ButtonMap { at: [Button::One, Button::Two, Button::Three] };

    /// The map a buttonmap string names, as setbuttonmap builds it:
    /// exactly three characters, each '1', '2' or '3', none repeated —
    /// anything else is EBADARG, as upstream's checks refuse it.
    fn parse(s: &[u8]) -> crate::Result<ButtonMap> {
        if s.len() != 3 {
            return Err(EBADARG);
        }
        let mut at = [Button::One; 3];
        let mut seen = [false; 3];
        for (i, &c) in s.iter().enumerate() {
            let b = Button::from_char(c).ok_or(EBADARG)?;
            if seen[b.index()] {
                return Err(EBADARG);
            }
            seen[b.index()] = true;
            at[i] = b;
        }
        Ok(ButtonMap { at })
    }

    /// The reported buttons for a state's raw buttons, as mouseread
    /// maps them: bits 0 to 2 through the map, scroll bits 3 and 4
    /// (8 and 16) through unchanged, the rest dropped.
    fn apply(&self, buttons: u32) -> u32 {
        let mut b = 0u32;
        for (i, logical) in self.at.iter().enumerate() {
            if buttons & (1 << i) != 0 {
                b |= 1 << logical.index();
            }
        }
        b | (buttons & (3 << 3))
    }
}

/// A mousectl verb, as upstream's mousectlmsg Cmdtab resolves a write:
/// the finite set this device takes itself (#485). Anything else fell
/// through upstream's wildcard to the arch mousectl hook; r9 has no
/// arch hook yet, so it is EBADCTL here, as a ctl no device knows is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CtlVerb {
    /// buttonmap [perm]: a new map, or the identity with no perm, as
    /// the Cmdtab's nf of 0 takes any field count and the verb reads
    /// field 1 if there is one.
    ButtonMap(Option<ButtonMap>),
    /// swap: swap buttons 1 and 3, or back, as the Cmdtab's nf of 1
    /// takes the verb alone.
    Swap,
    /// scrollswap: exchange the scroll buttons 8 and 16, or back; the
    /// Cmdtab's nf of 0 takes any field count.
    ScrollSwap,
}

impl CtlVerb {
    /// The verb a mousectl write names, tokenised on whitespace as
    /// Plan 9's parsecmd splits a ctl write for these verbs (none of
    /// them takes a quoted field). A bad buttonmap perm is EBADARG, as
    /// setbuttonmap's error; an unknown verb is EBADCTL.
    fn parse(buf: &[u8]) -> crate::Result<CtlVerb> {
        let fields: alloc::vec::Vec<&[u8]> =
            buf.split(|b| b" \t\n\r\x0b\x0c".contains(b)).filter(|f| !f.is_empty()).collect();
        match fields.first().copied() {
            Some(b"buttonmap") => Ok(CtlVerb::ButtonMap(match fields.get(1) {
                Some(perm) => Some(ButtonMap::parse(perm)?),
                None => None,
            })),
            Some(b"swap") if fields.len() == 1 => Ok(CtlVerb::Swap),
            Some(b"scrollswap") => Ok(CtlVerb::ScrollSwap),
            _ => Err(EBADCTL),
        }
    }
}

/// One mouse state, as upstream's Mousestate: where the pointer is, its
/// raw (unmapped) buttons, a counter that increments at every update,
/// and the update's time in milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Mousestate {
    xy: Point,
    buttons: u32,
    counter: u64,
    msec: u32,
}

/// The mouse read record's length: 'm' (or 'r' after a resize), four
/// 12-byte fields — an 11-wide number and a space — and a trailing
/// space, as mouseread's snprint makes it.
const RECORD_LEN: usize = 1 + 4 * 12;

/// The event queue's depth, as upstream's queue[16].
const QUEUE_LEN: usize = 16;

/// The mouse's state, as upstream's Mouseinfo, minus the parts that
/// render the cursor or parse hardware bytes, which are not this
/// device's (see the module comment). One global state, as upstream's
/// is: the queue and the reader's counters are the device's, not any
/// client's; per-client lifetime is the open file's, as mouseopen and
/// mouseclose keep it.
struct State {
    /// The current state, as mouse's embedded Mousestate.
    cur: Mousestate,
    /// The queued button-change states, as mouse.queue.
    queue: [Mousestate; QUEUE_LEN],
    /// The queue's read and write indices, as mouse.ri and mouse.wi.
    ri: usize,
    wi: usize,
    /// The queue filled and was discarded, as mouse.qfull: set when a
    /// push catches the read index, cleared by the next read, and no
    /// event queues while it holds.
    qfull: bool,
    /// The counter the last read reported, as mouse.lastcounter.
    lastcounter: u64,
    /// The resize count and the value the reader last saw, as
    /// mouse.resize and mouse.lastresize.
    resize: u64,
    lastresize: u64,
    /// A channel has mouse open, as mouse.open.
    open: bool,
    /// The channels referring to the device, as mouse's Ref: at zero,
    /// the last close resets the cursor.
    refs: usize,
    /// The read-time button map, as the file-static buttonmap.
    buttonmap: ButtonMap,
    /// Buttons 1 and 3 are swapped, as the file-static mouseswap.
    swapped: bool,
    /// The scroll buttons are exchanged at read, as the file-static
    /// scrollswap.
    scrollswap: bool,
    /// The acceleration and its cap, as mouse.acceleration and
    /// mouse.maxacc: zero acceleration is off, as upstream's is until
    /// mouseaccelerate is called.
    acceleration: u32,
    maxacc: u32,
    /// Buttons the keyboard holds down, as the file-static kbdbuttons,
    /// OR'd into every tracked state.
    kbdbuttons: u32,
    /// The cursor image, as the file-static curs.
    cursor: Cursor,
    /// The screen rectangle and its clip rectangle, as gscreen->r and
    /// gscreen->clipr, and whether a screen has registered at all.
    screen: Rect,
    clipr: Rect,
    have_screen: bool,
}

impl State {
    const fn new() -> State {
        State {
            cur: Mousestate { xy: Point::new(0, 0), buttons: 0, counter: 0, msec: 0 },
            queue: [Mousestate { xy: Point::new(0, 0), buttons: 0, counter: 0, msec: 0 };
                QUEUE_LEN],
            ri: 0,
            wi: 0,
            qfull: false,
            lastcounter: 0,
            resize: 0,
            lastresize: 0,
            open: false,
            refs: 0,
            buttonmap: ButtonMap::IDENTITY,
            swapped: false,
            scrollswap: false,
            acceleration: 0,
            maxacc: 0,
            kbdbuttons: 0,
            cursor: Cursor::ARROW,
            screen: Rect::new(0, 0, 0, 0),
            clipr: Rect::new(0, 0, 0, 0),
            have_screen: false,
        }
    }

    /// Whether a read would find anything: a state newer than the last
    /// read reported, or a resize it hasn't, as mousechanged.
    fn changed(&self) -> bool {
        self.lastcounter != self.cur.counter || self.lastresize != self.resize
    }

    /// The acceleration curve, as upstream's scale: counts to 3 pass,
    /// 4 and 5 jump by the acceleration, the rest multiply by maxacc,
    /// sign preserved. Only called with acceleration on.
    fn scale(&self, mut x: i32) -> i32 {
        let sign = if x < 0 { -1 } else { 1 };
        if x < 0 {
            x = -x;
        }
        let y = match x {
            0..=3 => x,
            4 => 6 + (self.acceleration >> 2) as i32,
            5 => 9 + (self.acceleration >> 1) as i32,
            _ => x.saturating_mul(self.maxacc as i32),
        };
        sign * y
    }

    /// Set the acceleration, as upstream's mouseaccelerate: under 3,
    /// the cap is 2; at or over, the cap is the acceleration itself.
    fn accelerate(&mut self, x: u32) {
        self.acceleration = x;
        self.maxacc = if x < 3 { 2 } else { x };
    }

    /// Feed a relative motion and a button state, as mousetrack: scale
    /// the deltas if acceleration is on, clamp the new position into
    /// the clip rectangle — to its max, not max-1, when it reaches it,
    /// as upstream's clamp leaves it — count the update, and queue the
    /// new state if the buttons changed and the queue is not in its
    /// discarded-full state. With no screen registered there is no
    /// clamp (see the module comment).
    fn track(&mut self, dx: i32, dy: i32, buttons: u32, msec: u32) {
        let (dx, dy) =
            if self.acceleration != 0 { (self.scale(dx), self.scale(dy)) } else { (dx, dy) };
        let mut x = self.cur.xy.x.saturating_add(dx);
        let mut y = self.cur.xy.y.saturating_add(dy);
        if self.have_screen {
            if x < self.clipr.min.x {
                x = self.clipr.min.x;
            }
            if x >= self.clipr.max.x {
                x = self.clipr.max.x;
            }
            if y < self.clipr.min.y {
                y = self.clipr.min.y;
            }
            if y >= self.clipr.max.y {
                y = self.clipr.max.y;
            }
        }
        let lastb = self.cur.buttons;
        self.cur.xy = Point::new(x, y);
        self.cur.buttons = buttons | self.kbdbuttons;
        self.cur.counter += 1;
        self.cur.msec = msec;
        // Upstream compares the previous combined buttons against the
        // raw buttons fed, kbdbuttons included in the former only:
        // preserve the comparison as written.
        if !self.qfull && lastb != buttons {
            self.queue[self.wi] = self.cur;
            self.wi = (self.wi + 1) % QUEUE_LEN;
            if self.wi == self.ri {
                self.qfull = true;
            }
        }
    }

    /// Take the state a read reports, as mouseread does once
    /// mousechanged holds: the queue's head if it has one, else the
    /// current state; the read clears the discarded-full state, and
    /// records the reported counter and resize as seen. The bool is
    /// whether the record is a resize record, 'r' for 'm'.
    fn take_record(&mut self) -> (Mousestate, bool) {
        self.qfull = false;
        let m = if self.ri != self.wi {
            let m = self.queue[self.ri];
            self.ri = (self.ri + 1) % QUEUE_LEN;
            m
        } else {
            self.cur
        };
        self.lastcounter = m.counter;
        let resized = self.lastresize != self.resize;
        if resized {
            self.lastresize = self.resize;
        }
        (m, resized)
    }

    /// A state's read record, as mouseread's snprint: 'm', or 'r' for
    /// a resize, then x, y, the mapped buttons and msec, each
    /// right-aligned in 11 and followed by a space, and a trailing
    /// space. The scroll exchange applies only when the mapped
    /// buttons are exactly 8 or exactly 16, as upstream's test on the
    /// whole word has it.
    fn record(&self, m: &Mousestate, resized: bool) -> [u8; RECORD_LEN] {
        let mut b = self.buttonmap.apply(m.buttons);
        if self.scrollswap {
            if b == 8 {
                b = 16;
            } else if b == 16 {
                b = 8;
            }
        }
        let text = format!(
            "{}{:11} {:11} {:11} {:11} ",
            if resized { 'r' } else { 'm' },
            m.xy.x,
            m.xy.y,
            b,
            m.msec
        );
        text.as_bytes().try_into().expect("a mouse record is RECORD_LEN bytes")
    }

    /// Warp the pointer to `pt`, as a mouse write does: nothing if the
    /// point is outside the screen rectangle; else the position is
    /// set and an update counted with the current buttons, as
    /// mouseclock's track of zero deltas follows the warp. Returns
    /// whether the warp landed. With no screen registered every point
    /// is in bounds (see the module comment).
    fn warp(&mut self, pt: Point, msec: u32) -> bool {
        if self.have_screen && !self.screen.contains(pt) {
            return false;
        }
        self.cur.xy = pt;
        let buttons = self.cur.buttons;
        self.track(0, 0, buttons, msec);
        true
    }

    /// Apply a mousectl verb, as mousewrite's Qmousectl switch.
    fn ctl(&mut self, verb: CtlVerb) {
        match verb {
            CtlVerb::ButtonMap(map) => {
                self.buttonmap = map.unwrap_or(ButtonMap::IDENTITY);
            }
            CtlVerb::Swap => {
                self.buttonmap = if self.swapped {
                    ButtonMap::IDENTITY
                } else {
                    ButtonMap::parse(b"321").expect("the swap map parses")
                };
                self.swapped = !self.swapped;
            }
            CtlVerb::ScrollSwap => {
                self.scrollswap = !self.scrollswap;
            }
        }
    }

    /// Register the screen rectangle, as a screen coming up sets
    /// gscreen: the clip rectangle is the screen's, and the resize
    /// count bumps, as mouseresize counts it, so a reader is told.
    fn set_screen(&mut self, r: Rect) {
        self.screen = r;
        self.clipr = r;
        self.have_screen = true;
        self.resize += 1;
    }

    /// Count a resize, as mouseresize.
    fn resize(&mut self) {
        self.resize += 1;
    }
}

/// The one mouse state, as upstream's file-static mouse, behind its
/// lock, and the rendezvous its reader sleeps on, as mouse.r.
static STATE: Lock<State> = Lock::new("mouse", State::new());
static RENDEZ: Rendez = Rendez::new();

/// The clock's time in milliseconds, as TK2MS(MACHP(0)->ticks) gives
/// upstream's mousein and warp their default msec: the count since the
/// counter started, or 0 without a clock.
fn now_ms() -> u32 {
    match (clock::now(), clock::frequency()) {
        (Some(ticks), Some(hz)) => (u128::from(ticks) * 1000 / u128::from(hz)) as u32,
        _ => 0,
    }
}

/// Feed a relative motion and a button state, as mousetrack — the
/// entry every event source uses: mousein writes in this device, and
/// the hardware sources of #488 and the arch input work as they land.
/// Wakes the mouse reader, as mousetrack's wakeup does.
pub fn track(dx: i32, dy: i32, buttons: u32, msec: u32) {
    {
        let node = LockNode::new();
        STATE.ilock(&node).track(dx, dy, buttons, msec);
    }
    RENDEZ.wakeup();
}

/// Register the screen rectangle, as a screen coming up sets gscreen
/// for upstream: the #422 scanout registers its scanout size, and Rio
/// will register the real screen. A reader is woken, as mouseresize's
/// wakeup does, and its next record is a resize record.
pub fn set_screen(r: Rect) {
    {
        let node = LockNode::new();
        STATE.ilock(&node).set_screen(r);
    }
    RENDEZ.wakeup();
}

/// Count a resize of the registered screen, as mouseresize, and wake
/// the reader to hear of it.
pub fn resize() {
    {
        let node = LockNode::new();
        STATE.ilock(&node).resize();
    }
    RENDEZ.wakeup();
}

/// Set the pointer acceleration, as upstream's mouseaccelerate: a
/// kernel seam for the arch and Rio, not a file operation, as it is
/// upstream.
pub fn accelerate(x: u32) {
    let node = LockNode::new();
    STATE.ilock(&node).accelerate(x);
}

/// Set the buttons the keyboard holds down, as upstream's
/// mousefromkbd does when they change, and feed the zero-delta update
/// it feeds, so a reader sees the change.
pub fn kbd_buttons(buttons: u32) {
    {
        let node = LockNode::new();
        STATE.ilock(&node).kbdbuttons = buttons;
    }
    track(0, 0, 0, now_ms());
}

/// A file of the mouse device, as an entry of Plan 9's mousedir.
struct File {
    name: &'static str,
    path: u64,
    mode: u32,
    /// The file's length, as the Dirtab gives it: the cursor's record
    /// length, else 0.
    length: u64,
}

/// The root directory's qid path, and its mode, as `.` in mousedir.
const ROOT: u64 = 0;
const ROOT_MODE: u32 = 0o555;

const CURSOR_PATH: u64 = 1;
const MOUSE_PATH: u64 = 2;
const MOUSEIN_PATH: u64 = 3;
const MOUSECTL_PATH: u64 = 4;

/// The mouse device's files, as Plan 9's mousedir: mousein and
/// mousectl are 0220, write-only — upstream also asks iseve() at open,
/// and r9's processes are the system user (see dev::perm_ok), so the
/// mode's write-only slot is the restriction there is.
const FILES: &[File] = &[
    File { name: "cursor", path: CURSOR_PATH, mode: 0o666, length: CURSOR_LEN as u64 },
    File { name: "mouse", path: MOUSE_PATH, mode: 0o666, length: 0 },
    File { name: "mousein", path: MOUSEIN_PATH, mode: 0o220, length: 0 },
    File { name: "mousectl", path: MOUSECTL_PATH, mode: 0o220, length: 0 },
];

fn file(path: u64) -> Option<&'static File> {
    FILES.iter().find(|f| f.path == path)
}

/// The number at `pos` in `text`, as Plan 9's strtol with base 0 reads
/// it for mousein and the mouse warp: blanks skipped, then a sign, then
/// hex after 0x, octal after a 0, or decimal, up to the first byte that
/// isn't one of its digits. Advances `pos` past the number; None, with
/// `pos` unmoved, is no digits at all, where upstream's strtol leaves
/// its end pointer at the start and its callers error Eshort.
fn strtol0(text: &[u8], pos: &mut usize) -> Option<i64> {
    let mut i = *pos;
    while i < text.len() && b" \t\n\r\x0b\x0c".contains(&text[i]) {
        i += 1;
    }
    let (neg, digits_at) = match text.get(i) {
        Some(b'-') => (true, i + 1),
        Some(b'+') => (false, i + 1),
        _ => (false, i),
    };
    let (base, start) = match text.get(digits_at) {
        Some(b'0') if matches!(text.get(digits_at + 1), Some(b'x' | b'X')) => (16, digits_at + 2),
        Some(b'0') => (8, digits_at),
        _ => (10, digits_at),
    };
    let mut n: i64 = 0;
    let mut any = false;
    let mut j = start;
    while j < text.len() {
        let Some(d) = char::from(text[j]).to_digit(base) else { break };
        any = true;
        n = n.saturating_mul(base as i64).saturating_add(d as i64);
        j += 1;
    }
    if !any {
        return None;
    }
    *pos = j;
    Some(if neg { -n } else { n })
}

impl Dev for MouseDev {
    fn dc(&self) -> char {
        'm'
    }

    fn attach(&self, _spec: &str) -> crate::Result<Arc<Chan>> {
        Ok(Chan::new(&MOUSE, Qid { path: ROOT, kind: QTDIR }))
    }

    fn walk(&self, c: &Arc<Chan>, elems: &[&str]) -> crate::Result<Arc<Chan>> {
        let mut c = c.clone();
        for elem in elems {
            if c.qid().kind != QTDIR {
                return Err(ENOTDIR);
            }
            // The root is the only directory, so .. from it is itself,
            // as Plan 9's devgen gives for DEVDOTDOT.
            if *elem == ".." {
                c = Chan::new(&MOUSE, Qid { path: ROOT, kind: QTDIR });
                continue;
            }
            let f = FILES.iter().find(|f| f.name == *elem).ok_or(ENONEXIST)?;
            c = Chan::new(&MOUSE, Qid { path: f.path, kind: QTFILE });
        }
        Ok(c)
    }

    fn open(&self, c: &Arc<Chan>, omode: u32) -> crate::Result<Arc<Chan>> {
        let (mode, length) = match file(c.qid().path) {
            Some(f) => (f.mode, f.length),
            None => (ROOT_MODE, 0),
        };
        // The permission check, as Plan 9's devpermcheck, comes before
        // the directory check, as devopen's order.
        if !dev::perm_ok(mode, omode) {
            return Err(EPERM);
        }
        // A directory opens OREAD only, as Plan 9's devopen.
        if c.qid().kind == QTDIR && omode != OREAD {
            return Err(EPERM);
        }
        match c.qid().path {
            MOUSE_PATH => {
                let node = LockNode::new();
                let mut s = STATE.ilock(&node);
                // mouse is exclusive, as mouseopen's Einuse: one
                // reader at a time, whose lastresize starts at the
                // resize count, so it is not told of resizes from
                // before its open.
                if s.open {
                    return Err(EINUSE);
                }
                s.open = true;
                s.refs += 1;
                s.lastresize = s.resize;
            }
            CURSOR_PATH | MOUSECTL_PATH => {
                let node = LockNode::new();
                STATE.ilock(&node).refs += 1;
            }
            _ => {}
        }
        Ok(Chan::opened(&MOUSE, *c.qid(), openmode(omode)?, length))
    }

    fn read(&self, c: &Arc<Chan>, buf: &mut [u8], offset: u64) -> crate::Result<u64> {
        match c.qid().path {
            CURSOR_PATH => {
                if offset != 0 {
                    return Ok(0);
                }
                if buf.len() < CURSOR_LEN {
                    return Err(ESHORT);
                }
                let node = LockNode::new();
                let bytes = STATE.ilock(&node).cursor.to_bytes();
                buf[..CURSOR_LEN].copy_from_slice(&bytes);
                Ok(CURSOR_LEN as u64)
            }
            MOUSE_PATH => {
                // Wait for an update, as mouseread sleeps on
                // mousechanged: a nonblocking channel refuses instead
                // (#184), as a pipe's does.
                loop {
                    {
                        let node = LockNode::new();
                        if STATE.ilock(&node).changed() {
                            break;
                        }
                    }
                    if c.nonblock() {
                        return Err(crate::error::EWOULDBLOCK);
                    }
                    RENDEZ.sleep(|| {
                        let node = LockNode::new();
                        STATE.ilock(&node).changed()
                    });
                }
                let node = LockNode::new();
                let mut s = STATE.ilock(&node);
                let (m, resized) = s.take_record();
                let record = s.record(&m, resized);
                drop(s);
                let n = buf.len().min(RECORD_LEN);
                buf[..n].copy_from_slice(&record[..n]);
                Ok(n as u64)
            }
            _ => Err(ENOTSUP),
        }
    }

    fn read_ready(&self, c: &Arc<Chan>) -> crate::Result<ReadReady> {
        match c.qid().path {
            MOUSE_PATH => {
                let node = LockNode::new();
                Ok(ReadReady::notification(STATE.ilock(&node).changed()))
            }
            CURSOR_PATH => Ok(ReadReady::notification(true)),
            _ => Err(ENOTSUP),
        }
    }

    fn write(&self, c: &Arc<Chan>, buf: &[u8], _offset: u64) -> crate::Result<u64> {
        match c.qid().path {
            ROOT => Err(EISDIR),
            CURSOR_PATH => {
                // A short write resets to the arrow; a full one sets
                // the cursor from its first 72 bytes and reports 72,
                // as mousewrite's Qcursor does. Rendering the cursor
                // is the sink's business, not this device's.
                let node = LockNode::new();
                let mut s = STATE.ilock(&node);
                if buf.len() < CURSOR_LEN {
                    s.cursor = Cursor::ARROW;
                    Ok(buf.len() as u64)
                } else {
                    s.cursor = Cursor::from_bytes(buf);
                    Ok(CURSOR_LEN as u64)
                }
            }
            MOUSECTL_PATH => {
                let verb = CtlVerb::parse(buf)?;
                let node = LockNode::new();
                STATE.ilock(&node).ctl(verb);
                Ok(buf.len() as u64)
            }
            MOUSEIN_PATH => {
                // Parse from the second byte, as mousewrite's Qmousein
                // starts at buf+1 whatever the first byte is, over at
                // most a 63-byte buffer, four base-0 numbers — the
                // deltas, the buttons, the msec — and a field missing
                // is Eshort. A msec of 0 takes the clock's, as
                // upstream's does.
                let text = &buf[..buf.len().min(63)];
                let mut pos = 1.min(text.len());
                let dx = strtol0(text, &mut pos).ok_or(ESHORT)?;
                let dy = strtol0(text, &mut pos).ok_or(ESHORT)?;
                let b = strtol0(text, &mut pos).ok_or(ESHORT)?;
                let msec = strtol0(text, &mut pos).ok_or(ESHORT)?;
                let msec = if msec == 0 { now_ms() } else { msec as u32 };
                track(dx as i32, dy as i32, b as u32, msec);
                Ok(buf.len() as u64)
            }
            MOUSE_PATH => {
                // A write of m x y warps the pointer, as mousewrite's
                // Qmouse: unsigned base-0 numbers from the second
                // byte, the first's failure Eshort, the second's
                // unchecked upstream, so 0. Out-of-bounds is a no-op
                // that still reports the write.
                let text = &buf[..buf.len().min(63)];
                let mut pos = 1.min(text.len());
                let x = strtol0(text, &mut pos).ok_or(ESHORT)?;
                let y = strtol0(text, &mut pos).unwrap_or(0);
                let landed = {
                    let node = LockNode::new();
                    STATE.ilock(&node).warp(Point::new(x as i32, y as i32), now_ms())
                };
                if landed {
                    RENDEZ.wakeup();
                }
                Ok(buf.len() as u64)
            }
            _ => Err(ENOTSUP),
        }
    }

    fn close(&self, c: &Chan) {
        if !c.is_open() {
            return;
        }
        match c.qid().path {
            MOUSE_PATH | CURSOR_PATH | MOUSECTL_PATH => {
                let node = LockNode::new();
                let mut s = STATE.ilock(&node);
                if c.qid().path == MOUSE_PATH {
                    s.open = false;
                }
                // The last client away resets the cursor, as
                // mouseclose does at a zero ref.
                s.refs = s.refs.saturating_sub(1);
                if s.refs == 0 {
                    s.cursor = Cursor::ARROW;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chan::{ORDWR, OWRITE};
    use crate::dev::open_name;
    use crate::error::Error;
    use crate::pgrp::Pgrp;

    /// The fields of a record: its letter, then x, y, buttons, msec,
    /// each field the 11-wide text between its spaces.
    fn fields(record: &[u8; RECORD_LEN]) -> (u8, i64, i64, i64, i64) {
        let field = |r: core::ops::Range<usize>| {
            core::str::from_utf8(&record[r]).unwrap().trim().parse::<i64>().unwrap()
        };
        (record[0], field(1..12), field(13..24), field(25..36), field(37..48))
    }

    #[test]
    fn record_format_is_upstreams() {
        let mut s = State::new();
        s.track(10, 4, 1, 110);
        let (m, resized) = s.take_record();
        assert!(!resized);
        let record = s.record(&m, resized);
        assert_eq!(record.len(), 49);
        assert_eq!(&record, b"m         10           4           1         110 ");
        assert_eq!(fields(&record), (b'm', 10, 4, 1, 110));
    }

    #[test]
    fn motion_updates_without_queueing_and_changes_queue_in_order() {
        let mut s = State::new();
        assert!(!s.changed(), "nothing yet");
        s.track(5, 5, 0, 10);
        assert!(s.changed(), "the counter moved");
        let (m, _) = s.take_record();
        assert_eq!((m.xy, m.buttons, m.msec), (Point::new(5, 5), 0, 10), "the current state");
        assert!(!s.changed(), "drained");

        s.track(1, 0, 1, 20);
        s.track(1, 0, 2, 30);
        s.track(1, 0, 3, 40);
        for want in [(6, 1, 20), (7, 2, 30), (8, 3, 40)] {
            let (m, _) = s.take_record();
            assert_eq!((m.xy.x, m.buttons, m.msec), want, "queued in order");
        }
        assert!(!s.changed());
    }

    #[test]
    fn a_full_queue_is_discarded_until_a_read() {
        let mut s = State::new();
        // Sixteen button changes fill the queue; the seventeenth finds
        // it full and is not queued, as upstream's qfull discards.
        for i in 0..17u32 {
            s.track(0, 0, if i % 2 == 0 { 1 } else { 0 }, 100 + i);
        }
        let (m, _) = s.take_record();
        assert_eq!((m.buttons, m.msec), (1, 116), "the current state, not the queue's head");
        assert!(!s.changed());
        // The read cleared the full state, so queueing resumes.
        s.track(0, 0, 0, 200);
        let (m, _) = s.take_record();
        assert_eq!((m.buttons, m.msec), (0, 200), "queued again after the read");
    }

    #[test]
    fn buttonmap_parses_and_maps_as_setbuttonmap() {
        assert_eq!(ButtonMap::parse(b"123"), Ok(ButtonMap::IDENTITY));
        let swap = ButtonMap::parse(b"321").expect("321");
        for (raw, mapped) in [(0, 0), (1, 4), (2, 2), (3, 6), (4, 1), (5, 5), (7, 7)] {
            assert_eq!(swap.apply(raw), mapped, "321 maps {raw}");
        }
        // Scroll bits pass through unmapped, other bits are dropped.
        assert_eq!(swap.apply(8 | 1), 8 | 4);
        assert_eq!(swap.apply(16 | 4), 16 | 1);
        assert_eq!(swap.apply(32 | 2), 2);
        for bad in [&b""[..], b"12", b"1234", b"112", b"12x", b"000", b"1 3"] {
            assert_eq!(ButtonMap::parse(bad), Err(EBADARG), "{bad:?}");
        }
    }

    #[test]
    fn scrollswap_exchanges_only_an_exact_scroll_button() {
        let mut s = State::new();
        s.ctl(CtlVerb::ScrollSwap);
        let record_of = |s: &State, buttons: u32| {
            let m = Mousestate { buttons, ..Default::default() };
            fields(&s.record(&m, false)).3
        };
        assert_eq!(record_of(&s, 8), 16);
        assert_eq!(record_of(&s, 16), 8);
        assert_eq!(record_of(&s, 9), 9, "8 with a button is not exactly 8");
        assert_eq!(record_of(&s, 24), 24, "both scroll bits is neither");
        assert_eq!(record_of(&s, 1), 1);
    }

    #[test]
    fn ctl_verbs_parse_and_apply() {
        assert_eq!(CtlVerb::parse(b"swap"), Ok(CtlVerb::Swap));
        assert_eq!(CtlVerb::parse(b"swap now"), Err(EBADCTL), "swap takes no argument");
        assert_eq!(CtlVerb::parse(b"scrollswap"), Ok(CtlVerb::ScrollSwap));
        assert_eq!(CtlVerb::parse(b"scrollswap x"), Ok(CtlVerb::ScrollSwap));
        assert_eq!(CtlVerb::parse(b"buttonmap"), Ok(CtlVerb::ButtonMap(None)));
        assert_eq!(
            CtlVerb::parse(b"buttonmap 321\n"),
            Ok(CtlVerb::ButtonMap(Some(ButtonMap::parse(b"321").unwrap())))
        );
        assert_eq!(CtlVerb::parse(b"buttonmap 112"), Err(EBADARG));
        assert_eq!(CtlVerb::parse(b"reset"), Err(EBADCTL), "no arch hook yet");
        assert_eq!(CtlVerb::parse(b""), Err(EBADCTL));
        assert_eq!(CtlVerb::parse(b"  \n"), Err(EBADCTL));

        let mut s = State::new();
        s.ctl(CtlVerb::Swap);
        assert_eq!(s.buttonmap.apply(1), 4, "swapped");
        s.ctl(CtlVerb::Swap);
        assert_eq!(s.buttonmap.apply(1), 1, "and back");
        s.ctl(CtlVerb::ButtonMap(Some(ButtonMap::parse(b"213").unwrap())));
        assert_eq!(s.buttonmap.apply(1), 2);
        s.ctl(CtlVerb::ButtonMap(None));
        assert_eq!(s.buttonmap.apply(1), 1, "no perm is the identity");
    }

    #[test]
    fn acceleration_scales_as_upstream() {
        let mut s = State::new();
        s.accelerate(4);
        assert_eq!(s.maxacc, 4);
        for (x, want) in [(0, 0), (3, 3), (4, 7), (5, 11), (6, 24), (-4, -7), (-6, -24)] {
            assert_eq!(s.scale(x), want, "scale({x})");
        }
        s.track(4, 0, 0, 1);
        assert_eq!(s.cur.xy.x, 7, "track applies the curve");
        let mut s = State::new();
        s.accelerate(1);
        assert_eq!(s.maxacc, 2, "under 3, the cap is 2");
        assert_eq!(s.scale(6), 12);
        // Off by default: no scaling.
        let mut s = State::new();
        s.track(10, 0, 0, 1);
        assert_eq!(s.cur.xy.x, 10);
    }

    #[test]
    fn clamping_keeps_upstreams_max_quirk_and_warp_checks_the_screen() {
        let mut s = State::new();
        s.set_screen(Rect::new(0, 0, 320, 240));
        s.track(1000, 0, 0, 1);
        assert_eq!(s.cur.xy.x, 320, "clamped to clipr.max, not max-1");
        s.track(0, 1000, 0, 2);
        assert_eq!(s.cur.xy.y, 240);
        s.track(-10000, -10000, 0, 3);
        assert_eq!(s.cur.xy, Point::new(0, 0), "clamped to the min");
        assert!(!s.warp(Point::new(320, 10), 4), "max is outside the screen rect");
        assert!(!s.warp(Point::new(-1, 10), 4));
        assert!(s.warp(Point::new(319, 239), 5));
        assert_eq!(s.cur.xy, Point::new(319, 239));

        let mut s = State::new();
        assert!(s.warp(Point::new(-5, -5), 1), "no screen: every point is in bounds");
        assert_eq!(s.cur.xy, Point::new(-5, -5));
    }

    #[test]
    fn a_resize_makes_one_r_record() {
        let mut s = State::new();
        s.track(1, 1, 0, 10);
        let _ = s.take_record();
        assert!(!s.changed());
        s.set_screen(Rect::new(0, 0, 100, 100));
        assert!(s.changed(), "a resize is a change");
        let (m, resized) = s.take_record();
        assert!(resized);
        assert_eq!(s.record(&m, resized)[0], b'r');
        assert!(!s.changed(), "the resize is reported once");
    }

    #[test]
    fn numbers_parse_as_strtol_base_0() {
        let mut pos = 0;
        assert_eq!(strtol0(b"  -0x1f rest", &mut pos), Some(-31));
        assert_eq!(pos, 7);
        let mut pos = 0;
        assert_eq!(strtol0(b"010", &mut pos), Some(8), "octal after a 0");
        let mut pos = 0;
        assert_eq!(strtol0(b"0", &mut pos), Some(0));
        assert_eq!(pos, 1);
        let mut pos = 0;
        assert_eq!(strtol0(b"+7", &mut pos), Some(7));
        let mut pos = 0;
        assert_eq!(strtol0(b"x1", &mut pos), None);
        assert_eq!(pos, 0, "unmoved on failure");
        let mut pos = 0;
        assert_eq!(strtol0(b"", &mut pos), None);
    }

    #[test]
    fn cursor_bytes_round_trip() {
        let c = Cursor { offset: Point::new(3, -4), clr: [0xAA; 32], set: [0x55; 32] };
        assert_eq!(Cursor::from_bytes(&c.to_bytes()), c);
        assert_eq!(Cursor::ARROW.to_bytes()[0..4], (-1i32).to_le_bytes());
    }

    /// Read one record from an open mouse channel, through the device.
    fn read_record(c: &Arc<Chan>) -> [u8; RECORD_LEN] {
        let mut buf = [0u8; 64];
        let n = c.dev().read(c, &mut buf, 0).expect("a record");
        assert_eq!(n, RECORD_LEN as u64);
        buf[..RECORD_LEN].try_into().unwrap()
    }

    #[test]
    fn device_namespace_permissions_exclusivity_and_cursor() {
        let root = crate::dev::root();
        let pgrp = Pgrp::new();
        let open = |name: &str, omode: u32| open_name(name, omode, &pgrp, &root);

        let dir = open("#m", OREAD).expect("the root");
        assert_eq!(dir.qid().kind, QTDIR);
        assert_eq!(
            open("#m/mousein", OREAD).err(),
            Some(Error::Name("#m/mousein".into(), EPERM)),
            "mousein is write-only"
        );
        assert_eq!(
            open("#m/mousectl", OREAD).err(),
            Some(Error::Name("#m/mousectl".into(), EPERM)),
            "mousectl is write-only"
        );
        assert_eq!(
            open("#m/nope", OREAD).err(),
            Some(Error::Name("#m/nope".into(), ENONEXIST)),
            "no such file"
        );

        // The cursor: a full write sets it, a read returns it, a short
        // read is Eshort, and the last close resets it to the arrow.
        let custom = Cursor { offset: Point::new(3, 4), clr: [0xAA; 32], set: [0x55; 32] };
        let cur = open("#m/cursor", ORDWR).expect("cursor");
        assert_eq!(cur.length(), CURSOR_LEN as u64);
        assert_eq!(cur.dev().write(&cur, &custom.to_bytes(), 0), Ok(CURSOR_LEN as u64));
        let mut buf = [0u8; CURSOR_LEN];
        assert_eq!(cur.dev().read(&cur, &mut buf, 0), Ok(CURSOR_LEN as u64));
        assert_eq!(buf, custom.to_bytes());
        let mut small = [0u8; CURSOR_LEN - 1];
        assert_eq!(cur.dev().read(&cur, &mut small, 0), Err(ESHORT), "a short buffer");
        assert_eq!(cur.dev().read(&cur, &mut buf, 1), Ok(0), "past the record");
        assert_eq!(cur.dev().write(&cur, &[1, 2, 3], 0), Ok(3), "a short write resets");
        assert_eq!(cur.dev().read(&cur, &mut buf, 0), Ok(CURSOR_LEN as u64));
        assert_eq!(buf, Cursor::ARROW.to_bytes(), "reset to the arrow");
        MOUSE.close(&cur);
        drop(cur);

        // Feed a click through mousein, then read it back from the
        // exclusively-open mouse.
        let mousein = open("#m/mousein", OWRITE).expect("mousein");
        assert_eq!(mousein.dev().write(&mousein, b"m 3 4 1 42", 0), Ok(10));
        assert_eq!(mousein.dev().write(&mousein, b"m 3 4", 0), Err(ESHORT), "a field missing");
        let mouse = open("#m/mouse", OREAD).expect("mouse");
        assert_eq!(
            open("#m/mouse", OREAD).err(),
            Some(Error::Name("#m/mouse".into(), EINUSE)),
            "a second opener is refused"
        );
        assert_eq!(fields(&read_record(&mouse)), (b'm', 3, 4, 1, 42));
        MOUSE.close(&mouse);
        drop(mouse);
        let mouse = open("#m/mouse", OREAD).expect("mouse again after the close");
        MOUSE.close(&mouse);
    }
}
