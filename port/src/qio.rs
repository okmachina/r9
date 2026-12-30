//! IO queues, as Plan 9's port/qio.c: a queue is a list of blocks a
//! reader takes from and a writer puts into, with flow control, and the
//! pipe device is its main user. A reader waits when the queue is empty,
//! and a writer waits when it's full past its limit, as Plan 9 does.

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::vec::Vec;

use crate::dat::{QLock, Rendez};
use crate::error::{EHUNGUP, EWOULDBLOCK, Error};
use crate::mcslock::{Lock, LockGuard, LockNode};

/// The state bits of a queue, as Plan 9's Qstate in portdat.h.
pub const QSTARVE: u32 = 1 << 0;
pub const QMSG: u32 = 1 << 1;
pub const QCLOSED: u32 = 1 << 2;
pub const QFLOW: u32 = 1 << 3;
pub const QCOALESCE: u32 = 1 << 4;
pub const QKICK: u32 = 1 << 5;

/// The most a single qwrite writes at a time, as Plan 9's Maxatomic
/// (qiomaxatomic): only this many bytes at a time is atomic.
pub const MAXATOMIC: usize = 64 * 1024;

/// A block of bytes in a queue, as Plan 9's Block (portdat.h): a buffer
/// with a read pointer and a write pointer into it.
///
/// Plan 9's Block is a linked list node with a reference count, so one
/// block can be shared and put on several queues; r9's is owned, never
/// shared, and dropping it frees it, so it has no next link and no
/// reference count, and a queue holds its blocks in a VecDeque instead
/// of a linked list. Plan 9's allocb also leaves 64 bytes of headroom at
/// the front of the buffer for headers to be prepended; a pipe never
/// prepends a header, so r9's allocb gives the whole buffer to the data.
#[derive(Debug, PartialEq)]
pub struct Block {
    buf: Box<[u8]>,
    /// The first unconsumed byte, as Plan 9's rp.
    rp: usize,
    /// The first empty byte, as Plan 9's wp.
    wp: usize,
}

impl Block {
    /// The bytes in the block, as Plan 9's BLEN.
    pub fn len(&self) -> usize {
        self.wp - self.rp
    }

    /// Whether the block is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The bytes allocated for the block, as Plan 9's BALLOC.
    pub fn alloc_len(&self) -> usize {
        self.buf.len()
    }

    /// The unconsumed bytes.
    pub fn data(&self) -> &[u8] {
        &self.buf[self.rp..self.wp]
    }

    /// The room left to write into.
    pub fn space(&self) -> usize {
        self.buf.len() - self.wp
    }

    /// Append bytes, as Plan 9's memmove into wp: only as many as fit.
    /// Returns how many were written.
    pub fn write(&mut self, bytes: &[u8]) -> usize {
        let n = bytes.len().min(self.space());
        self.buf[self.wp..self.wp + n].copy_from_slice(&bytes[..n]);
        self.wp += n;
        n
    }

    /// Consume bytes from the front, as Plan 9's rp += n.
    pub fn consume(&mut self, n: usize) {
        debug_assert!(n <= self.len());
        self.rp += n;
    }

    /// Shorten the block to `len` bytes, as Plan 9's wp = rp + len.
    pub fn truncate(&mut self, len: usize) {
        debug_assert!(len <= self.len());
        self.wp = self.rp + len;
    }
}

/// Allocate a block with room for `size` bytes, as Plan 9's allocb.
/// Aborts on out of memory, as Plan 9's allocb panics: the kernel's
/// allocator has no way to report it, and a pipe never asks for more
/// than Maxatomic at a time.
pub fn allocb(size: usize) -> Block {
    Block { buf: alloc::vec![0; size].into_boxed_slice(), rp: 0, wp: 0 }
}

/// Free a block, as Plan 9's freeb: dropping it frees it.
pub fn freeb(_b: Block) {}

/// The state of a queue, guarded by the queue's lock, as Plan 9's Queue
/// fields that its ilock protects.
struct QState {
    /// The queued blocks, as Plan 9's bfirst/blast.
    blocks: VecDeque<Block>,
    /// The bytes allocated in the queued blocks, as Plan 9's len.
    len: usize,
    /// The data bytes in the queued blocks, as Plan 9's dlen.
    dlen: usize,
    /// The limit past which a writer waits, as Plan 9's limit.
    limit: usize,
    /// The limit the queue opened with, as Plan 9's inilim.
    inilim: usize,
    /// The state bits, as Plan 9's state.
    state: u32,
    /// Whether a writer drops a block instead of waiting when the queue
    /// is full, as Plan 9's noblock.
    noblock: bool,
    /// How many reads a closed queue has answered with EOF, as Plan 9's
    /// eof.
    eof: usize,
    /// The error a closed queue reports, as Plan 9's err: empty until
    /// the queue is closed, then Ehungup, or the message qhangup gave.
    err: &'static str,
}

/// An IO queue, as Plan 9's Queue (portdat.h): a list of blocks, with a
/// lock for the list, a reader lock and a writer lock, and a rendezvous
/// for a reader waiting for data and a writer waiting for room.
pub struct Queue {
    state: Lock<QState>,
    /// The readers' lock, as Plan 9's rlock: one reader at a time.
    rlock: QLock,
    /// Where a reader waits for data, as Plan 9's rr.
    rr: Rendez,
    /// The writers' lock, as Plan 9's wlock: one writer at a time.
    wlock: QLock,
    /// Where a writer waits for room, as Plan 9's wr.
    wr: Rendez,
}

/// Open a queue with `limit`, as Plan 9's qopen. `msg` is the initial
/// state bits, as Plan 9's msg: Qmsg for a message queue, Qcoalesce to
/// coalesce reads, Qkick to call a kick on wakeup. The kick and bypass
/// hooks Plan 9's qopen takes are not carried: no r9 device uses them,
/// and the pipe device passes null for both.
pub fn qopen(limit: usize, msg: u32) -> Queue {
    Queue {
        state: Lock::new(
            "queue",
            QState {
                blocks: VecDeque::new(),
                len: 0,
                dlen: 0,
                limit,
                inilim: limit,
                state: msg | QSTARVE,
                noblock: false,
                eof: 0,
                err: "",
            },
        ),
        rlock: QLock::new(),
        rr: Rendez::new(),
        wlock: QLock::new(),
        wr: Rendez::new(),
    }
}

/// The outcome of waiting for a queue to have data or to close, as Plan
/// 9's qwait returns 1, 0, or -1.
enum QWait {
    /// There's a block to read.
    Data,
    /// The queue closed, and this read is its EOF.
    Closed,
    /// The read is past the queue's EOFs, or the queue closed with an
    /// error other than Ehungup: the error to report.
    Hungup(&'static str),
}

/// Wait for the queue to be non-empty or closed, as Plan 9's qwait:
/// called with the queue locked, as Plan 9 calls it, and returning the
/// lock with the outcome. The lock is dropped while asleep and taken
/// again on waking, as Plan 9's iunlock and ilock around sleep.
fn qwait<'a>(
    q: &'a Queue,
    node: &'a LockNode,
    mut guard: LockGuard<'a, QState>,
) -> (LockGuard<'a, QState>, QWait) {
    loop {
        if !guard.blocks.is_empty() {
            return (guard, QWait::Data);
        }
        if guard.state & QCLOSED != 0 {
            guard.eof += 1;
            if guard.eof > 3 {
                let err = guard.err;
                return (guard, QWait::Hungup(err));
            }
            if !guard.err.is_empty() && guard.err != EHUNGUP {
                let err = guard.err;
                return (guard, QWait::Hungup(err));
            }
            return (guard, QWait::Closed);
        }
        guard.state |= QSTARVE;
        drop(guard);
        q.rr.sleep(|| {
            let n = LockNode::new();
            let s = q.state.ilock(&n);
            s.state & QCLOSED != 0 || !s.blocks.is_empty()
        });
        guard = q.state.ilock(node);
    }
}

/// Whether a writer can write without waiting, as Plan 9's qnotfull:
/// the queue is below its limit, or it's closed.
fn qnotfull(s: &QState) -> bool {
    s.len < s.limit || s.state & QCLOSED != 0
}

/// Flow control, get the producer going again, as Plan 9's
/// qwakeup_iunlock: called with the queue locked, and unlocking it, then
/// waking a flow-controlled writer if the queue has drained below half
/// its limit.
fn qwakeup_iunlock(q: &Queue, mut guard: LockGuard<QState>) {
    let dowakeup = guard.state & QFLOW != 0 && guard.len < guard.limit / 2;
    if dowakeup {
        guard.state &= !QFLOW;
    }
    drop(guard);
    if dowakeup {
        q.wr.wakeup();
    }
}

/// Copy from a list of blocks into `buf`, as Plan 9's bl2mem: emptied
/// blocks are freed, and the blocks that weren't emptied, if any, are
/// returned for the caller to put back or free.
fn bl2mem(buf: &mut [u8], blocks: Vec<Block>) -> (usize, Vec<Block>) {
    let mut n = 0;
    let mut leftover = Vec::new();
    let mut it = blocks.into_iter();
    for mut b in it.by_ref() {
        if n >= buf.len() {
            leftover.push(b);
            leftover.extend(it);
            break;
        }
        let take = b.len().min(buf.len() - n);
        buf[n..n + take].copy_from_slice(&b.data()[..take]);
        b.consume(take);
        n += take;
        if !b.is_empty() {
            leftover.push(b);
            leftover.extend(it);
            break;
        }
    }
    (n, leftover)
}

/// Put a block back at the front of the queue, as Plan 9's qputback:
/// called with the queue locked.
fn qputback(s: &mut QState, b: Block) {
    s.len += b.alloc_len();
    s.dlen += b.len();
    s.blocks.push_front(b);
}

/// Read a queue, as Plan 9's qread: the bytes read, or 0 at EOF, or the
/// queue's error past its EOFs. A reader waits when the queue is empty.
pub fn qread(q: &Queue, buf: &mut [u8]) -> Result<usize, Error> {
    qread_mode(q, buf, false)
}

/// Read a queue without waiting (#184): as qread, but an empty,
/// still-open queue is EWOULDBLOCK instead of a wait, and so is a
/// reader lock another reader holds — waiting for that reader is
/// still waiting. EOF and hangup report exactly as qread's do, so
/// a nonblocking reader tells "nothing yet" from "nothing ever"
/// by the error, never by guessing. This is per-operation, from
/// the channel's ONONBLOCK flag, not the queue's noblock: two
/// channels on one pipe end can disagree about blocking, as two
/// open file descriptions can.
pub fn qread_nonblocking(q: &Queue, buf: &mut [u8]) -> Result<usize, Error> {
    qread_mode(q, buf, true)
}

fn qread_mode(q: &Queue, buf: &mut [u8], nonblocking: bool) -> Result<usize, Error> {
    if buf.is_empty() {
        return Ok(0);
    }
    if nonblocking {
        if !q.rlock.canqlock() {
            return Err(EWOULDBLOCK.into());
        }
    } else {
        q.rlock.qlock();
    }
    let node = LockNode::new();
    let mut guard = q.state.ilock(&node);
    // Wait for data, dropping empty blocks at the front when coalescing,
    // as Plan 9's qread does with its `again` label. A nonblocking
    // reader checks before each wait: no queued block on an open
    // queue would block. (A queued empty block is data of length
    // zero, as qread reports it, not would-block; coalescing drops
    // such blocks below and the check runs again.)
    loop {
        if nonblocking && guard.blocks.is_empty() && guard.state & QCLOSED == 0 {
            drop(guard);
            q.rlock.qunlock();
            return Err(EWOULDBLOCK.into());
        }
        let (g, wait) = qwait(q, &node, guard);
        guard = g;
        match wait {
            QWait::Hungup(err) => {
                drop(guard);
                q.rlock.qunlock();
                return Err(err.into());
            }
            QWait::Closed => {
                drop(guard);
                q.rlock.qunlock();
                return Ok(0);
            }
            QWait::Data => {}
        }
        if guard.state & QCOALESCE == 0 {
            break;
        }
        while guard.blocks.front().is_some_and(|b| b.is_empty()) {
            let b = guard.blocks.pop_front().unwrap();
            guard.len -= b.alloc_len();
            drop(b);
        }
        if !guard.blocks.is_empty() {
            break;
        }
    }
    // Grab the blocks to copy from.
    let mut grabbed = Vec::new();
    if guard.state & QCOALESCE != 0 {
        // Coalescing: the first block plus as many following blocks as
        // will completely fit in the read.
        let mut n = 0;
        while let Some(b) = guard.blocks.pop_front() {
            let m = b.len();
            guard.len -= b.alloc_len();
            guard.dlen -= m;
            n += m;
            grabbed.push(b);
            let Some(next) = guard.blocks.front() else {
                break;
            };
            if n + next.len() > buf.len() {
                break;
            }
        }
    } else {
        let b = guard.blocks.pop_front().expect("qwait saw a block");
        guard.len -= b.alloc_len();
        guard.dlen -= b.len();
        grabbed.push(b);
    }
    // Copy out, outside the queue lock, as Plan 9 copies outside the
    // ilock, holding only the reader lock.
    drop(guard);
    let (n, leftover) = bl2mem(buf, grabbed);
    // Take care of any leftover partial block.
    let node = LockNode::new();
    let mut guard = q.state.ilock(&node);
    let put_back = !leftover.is_empty() && guard.state & QMSG == 0;
    if !leftover.is_empty() {
        if guard.state & QMSG != 0 {
            drop(leftover);
        } else {
            for b in leftover.into_iter().rev() {
                qputback(&mut guard, b);
            }
        }
    }
    qwakeup_iunlock(q, guard);
    q.rlock.qunlock();
    if put_back {
        crate::readiness::notify();
    }
    Ok(n)
}

/// Get the next block from a queue, up to `len` bytes, as Plan 9's
/// qbread: None at EOF, the queue's error past its EOFs. A reader waits
/// when the queue is empty.
pub fn qbread(q: &Queue, len: usize) -> Result<Option<Block>, Error> {
    q.rlock.qlock();
    let node = LockNode::new();
    let guard = q.state.ilock(&node);
    let (mut guard, wait) = qwait(q, &node, guard);
    match wait {
        QWait::Hungup(err) => {
            drop(guard);
            q.rlock.qunlock();
            return Err(err.into());
        }
        QWait::Closed => {
            drop(guard);
            q.rlock.qunlock();
            return Ok(None);
        }
        QWait::Data => {}
    }
    let mut b = guard.blocks.pop_front().expect("qwait saw a block");
    guard.len -= b.alloc_len();
    guard.dlen -= b.len();
    // Split the block if it's too big and this is not a message queue.
    let put_back = b.len() > len && guard.state & QMSG == 0;
    if b.len() > len {
        if guard.state & QMSG == 0 {
            let rest = b.len() - len;
            let mut nb = allocb(rest);
            nb.write(&b.data()[len..]);
            qputback(&mut guard, nb);
        }
        b.truncate(len);
    }
    qwakeup_iunlock(q, guard);
    q.rlock.qunlock();
    if put_back {
        crate::readiness::notify();
    }
    Ok(Some(b))
}

/// Add a block to a queue obeying flow control, as Plan 9's qbwrite:
/// the block's bytes. A writer waits when the queue is full past its
/// limit, unless the queue is nonblocking, when the block is dropped
/// and its bytes are still reported as written.
pub fn qbwrite(q: &Queue, b: Block) -> Result<usize, Error> {
    qbwrite_mode(q, b, false)
}

/// Add a block without waiting (#184): as qbwrite, but a queue at
/// or past its limit is EWOULDBLOCK — the block is not queued and
/// not silently dropped. The decision is made under the short
/// queue-state lock alone, never the writer lock: EWOULDBLOCK
/// must mean the queue is actually full, because a caller like
/// an event loop's wake() treats EAGAIN as proof a wake is
/// already pending. Reporting it merely because another writer
/// holds wlock — after queueing its block and notifying, before
/// unlocking — loses the wake once the loop drains that block
/// and waits again (#357 review). So a nonblocking writer does
/// not take wlock at all, as qiwrite does not; concurrent
/// nonblocking blocks queue in state-lock order, each whole.
/// A block that fits under
/// the limit queues whole and returns at once, even if it takes
/// the queue past the limit: the next write is the one that
/// would block. Per-operation, from the channel's ONONBLOCK
/// flag, as qread_nonblocking is; the queue's own noblock
/// (qnoblock, Plan 9's drop-and-report) is a different promise
/// and still applies to blocking writers.
pub fn qbwrite_nonblocking(q: &Queue, b: Block) -> Result<usize, Error> {
    qbwrite_mode(q, b, true)
}

fn qbwrite_mode(q: &Queue, b: Block, nonblocking: bool) -> Result<usize, Error> {
    let n = b.len();
    // Only a blocking writer serialises on wlock (and may sleep
    // in flow control below holding it). A nonblocking writer
    // decides under the state lock alone, above.
    if !nonblocking {
        q.wlock.qlock();
    }
    let node = LockNode::new();
    let mut guard = q.state.ilock(&node);
    // Give up if the queue is closed.
    if guard.state & QCLOSED != 0 {
        let err = guard.err;
        drop(guard);
        if !nonblocking {
            q.wlock.qunlock();
        }
        drop(b);
        return Err(err.into());
    }
    // Per-operation nonblocking refusal comes first: qnoblock's
    // drop-and-report is only for blocking writers, so a full
    // qnoblock queue still refuses an explicit nonblocking
    // write with EWOULDBLOCK (#357 review).
    if nonblocking && guard.len >= guard.limit {
        drop(guard);
        drop(b);
        return Err(EWOULDBLOCK.into());
    }
    // If nonblocking (qnoblock), don't queue over the limit.
    if guard.len >= guard.limit && guard.noblock {
        drop(guard);
        q.wlock.qunlock();
        drop(b);
        return Ok(n);
    }
    // Queue the block.
    guard.len += b.alloc_len();
    guard.dlen += n;
    let dowakeup = if guard.state & QSTARVE != 0 {
        guard.state &= !QSTARVE;
        true
    } else {
        false
    };
    guard.blocks.push_back(b);
    drop(guard);
    crate::readiness::notify();
    // Wake anyone consuming at the other end.
    if dowakeup {
        q.rr.wakeup();
    }
    // Flow control: wait for the queue to get below the limit before
    // allowing the process to continue and queue more. This is done
    // here, after the data is queued, so a note can't interrupt the
    // process before its data is in, as Plan 9's comment says.
    loop {
        let node = LockNode::new();
        let mut g = q.state.ilock(&node);
        if nonblocking || g.noblock || qnotfull(&g) {
            break;
        }
        g.state |= QFLOW;
        drop(g);
        q.wr.sleep(|| {
            let n = LockNode::new();
            let s = q.state.ilock(&n);
            qnotfull(&s)
        });
    }
    if !nonblocking {
        q.wlock.qunlock();
    }
    Ok(n)
}

/// Write to a queue, as Plan 9's qwrite: only Maxatomic bytes at a time
/// is atomic. Returns the length given, as Plan 9 returns len.
pub fn qwrite(q: &Queue, data: &[u8]) -> Result<usize, Error> {
    qwrite_mode(q, data, false)
}

/// Write to a queue without waiting (#184): as qwrite, but
/// EWOULDBLOCK when nothing could be queued. A write that queued
/// some Maxatomic chunks before the queue filled reports those
/// bytes — a short write, as a nonblocking pipe gives — rather
/// than an error that would hide bytes already in the queue.
pub fn qwrite_nonblocking(q: &Queue, data: &[u8]) -> Result<usize, Error> {
    qwrite_mode(q, data, true)
}

fn qwrite_mode(q: &Queue, data: &[u8], nonblocking: bool) -> Result<usize, Error> {
    let mut sofar = 0;
    loop {
        let n = (data.len() - sofar).min(MAXATOMIC);
        let mut b = allocb(n);
        b.write(&data[sofar..sofar + n]);
        let written = if nonblocking { qbwrite_nonblocking(q, b) } else { qbwrite(q, b) };
        match written {
            Ok(_) => {}
            Err(error) => {
                if sofar > 0 && error == Error::Str(EWOULDBLOCK) {
                    return Ok(sofar);
                }
                return Err(error);
            }
        }
        sofar += n;
        if sofar >= data.len() || qstate(q) & QMSG != 0 {
            break;
        }
    }
    Ok(data.len())
}

/// Write to a queue from an interrupt handler, as Plan 9's qiwrite:
/// it doesn't take the writer lock, and it drops the block if the queue
/// already holds 16 KiB of data. Returns the bytes written.
///
/// Plan 9's qiwrite merges a block into the previous block when it fits
/// in its free space; r9's blocks are allocated exactly to size, so
/// there's no free space to merge into, and it appends instead.
pub fn qiwrite(q: &Queue, data: &[u8]) -> usize {
    let mut sofar = 0;
    loop {
        let n = (data.len() - sofar).min(MAXATOMIC);
        let mut b = allocb(n);
        b.write(&data[sofar..sofar + n]);
        let node = LockNode::new();
        let mut guard = q.state.ilock(&node);
        if guard.dlen >= 16 * 1024 {
            drop(guard);
            drop(b);
            break;
        }
        guard.len += b.alloc_len();
        guard.dlen += n;
        let dowakeup = if guard.state & QSTARVE != 0 {
            guard.state &= !QSTARVE;
            true
        } else {
            false
        };
        guard.blocks.push_back(b);
        drop(guard);
        crate::readiness::notify();
        if dowakeup {
            q.rr.wakeup();
        }
        sofar += n;
        if sofar >= data.len() || qstate(q) & QMSG != 0 {
            break;
        }
    }
    sofar
}

/// Copy bytes into a queue without waiting, as Plan 9's qproduce: the
/// bytes copied, -1 if the queue is full, or 0 if the block couldn't be
/// allocated. r9's allocb aborts on out of memory, as Plan 9's allocb
/// panics, so the 0 case doesn't occur here.
pub fn qproduce(q: &Queue, data: &[u8]) -> isize {
    let node = LockNode::new();
    let mut guard = q.state.ilock(&node);
    // No waiting receivers, room in buffer?
    if guard.len >= guard.limit {
        guard.state |= QFLOW;
        return -1;
    }
    let mut b = allocb(data.len());
    b.write(data);
    guard.len += b.alloc_len();
    guard.dlen += b.len();
    let dowakeup = if guard.state & QSTARVE != 0 {
        guard.state &= !QSTARVE;
        true
    } else {
        false
    };
    if guard.len >= guard.limit {
        guard.state |= QFLOW;
    }
    guard.blocks.push_back(b);
    drop(guard);
    crate::readiness::notify();
    if dowakeup {
        q.rr.wakeup();
    }
    data.len() as isize
}

/// Copy bytes out of a queue without waiting, as Plan 9's qconsume: the
/// bytes copied, or -1 if the queue is empty.
pub fn qconsume(q: &Queue, buf: &mut [u8]) -> isize {
    let node = LockNode::new();
    let mut guard = q.state.ilock(&node);
    loop {
        if guard.blocks.front().is_none() {
            guard.state |= QSTARVE;
            return -1;
        }
        if guard.blocks.front().unwrap().is_empty() {
            // An empty block at the front just goes away.
            let b = guard.blocks.pop_front().unwrap();
            guard.len -= b.alloc_len();
            drop(b);
            continue;
        }
        break;
    }
    let n = guard.blocks.front().unwrap().len().min(buf.len());
    {
        let b = guard.blocks.front_mut().unwrap();
        buf[..n].copy_from_slice(&b.data()[..n]);
        b.consume(n);
    }
    guard.dlen -= n;
    // Discard the block if we're done with it.
    let discard = guard.state & QMSG != 0 || guard.blocks.front().unwrap().is_empty();
    if discard {
        let b = guard.blocks.pop_front().unwrap();
        guard.len -= b.alloc_len();
        guard.dlen -= b.len();
        drop(b);
    }
    qwakeup_iunlock(q, guard);
    n as isize
}

/// Pass a block to a queue, as Plan 9's qpass: the block's allocated
/// length, or -1 if the queue is over its limit, when the block is
/// freed. A closed queue frees the block and reports its length.
pub fn qpass(q: &Queue, b: Block) -> isize {
    let node = LockNode::new();
    let mut guard = q.state.ilock(&node);
    if guard.len >= guard.limit {
        drop(guard);
        drop(b);
        return -1;
    }
    let len = b.alloc_len() as isize;
    if guard.state & QCLOSED != 0 {
        drop(guard);
        drop(b);
        return len;
    }
    let dlen = b.len();
    guard.len += b.alloc_len();
    guard.dlen += dlen;
    if guard.len >= guard.limit / 2 {
        guard.state |= QFLOW;
    }
    let dowakeup = if guard.state & QSTARVE != 0 {
        guard.state &= !QSTARVE;
        true
    } else {
        false
    };
    guard.blocks.push_back(b);
    drop(guard);
    crate::readiness::notify();
    if dowakeup {
        q.rr.wakeup();
    }
    len
}

/// Pass a block to a queue without a limit, as Plan 9's qpassnolim: the
/// block's allocated length. A closed queue frees the block and reports
/// its length.
pub fn qpassnolim(q: &Queue, b: Block) -> isize {
    let node = LockNode::new();
    let mut guard = q.state.ilock(&node);
    let len = b.alloc_len() as isize;
    if guard.state & QCLOSED != 0 {
        drop(guard);
        drop(b);
        return len;
    }
    let dlen = b.len();
    guard.len += b.alloc_len();
    guard.dlen += dlen;
    if guard.len >= guard.limit / 2 {
        guard.state |= QFLOW;
    }
    let dowakeup = if guard.state & QSTARVE != 0 {
        guard.state &= !QSTARVE;
        true
    } else {
        false
    };
    guard.blocks.push_back(b);
    drop(guard);
    crate::readiness::notify();
    if dowakeup {
        q.rr.wakeup();
    }
    len
}

/// Copy from an offset in the queue, as Plan 9's qcopy: a block with up
/// to `len` bytes from `offset`, without removing them.
pub fn qcopy(q: &Queue, len: usize, offset: usize) -> Block {
    let mut nb = allocb(len);
    let node = LockNode::new();
    let guard = q.state.ilock(&node);
    let mut sofar = 0;
    let mut written = 0;
    for b in guard.blocks.iter() {
        let n = b.len();
        if sofar + n <= offset {
            sofar += n;
            continue;
        }
        // This block holds bytes from `offset` onwards.
        let start = offset.saturating_sub(sofar);
        let data = &b.data()[start..];
        let take = data.len().min(len - written);
        nb.write(&data[..take]);
        written += take;
        sofar += n;
        if written >= len {
            break;
        }
    }
    nb
}

/// Get the next block from a queue, as Plan 9's qget: None if it's
/// empty. Unlike qbread, it doesn't wait.
pub fn qget(q: &Queue) -> Option<Block> {
    let node = LockNode::new();
    let mut guard = q.state.ilock(&node);
    let b = guard.blocks.pop_front()?;
    guard.len -= b.alloc_len();
    guard.dlen -= b.len();
    qwakeup_iunlock(q, guard);
    Some(b)
}

/// Throw away the next `len` bytes in the queue, as Plan 9's qdiscard:
/// the bytes thrown away.
pub fn qdiscard(q: &Queue, len: usize) -> usize {
    let node = LockNode::new();
    let mut guard = q.state.ilock(&node);
    let mut sofar = 0;
    while sofar < len {
        let Some(b) = guard.blocks.front_mut() else {
            break;
        };
        let n = b.len();
        if n <= len - sofar {
            let b = guard.blocks.pop_front().unwrap();
            guard.len -= b.alloc_len();
            guard.dlen -= b.len();
            drop(b);
            sofar += n;
        } else {
            let n = len - sofar;
            guard.blocks.front_mut().unwrap().consume(n);
            guard.dlen -= n;
            sofar += n;
        }
    }
    // If a writer was flow controlled, restart it: qdiscard wakes it
    // once the queue is below its limit, not half of it, as Plan 9's
    // comment says the half-limit test slows TCP down.
    let dowakeup = guard.state & QFLOW != 0 && guard.len < guard.limit;
    if dowakeup {
        guard.state &= !QFLOW;
    }
    drop(guard);
    if dowakeup {
        q.wr.wakeup();
    }
    sofar
}

/// Free a queue, as Plan 9's qfree: close it, then drop it. Dropping a
/// queue closes it anyway, so this is just the drop, made explicit.
pub fn qfree(q: Queue) {
    drop(q);
}

impl Drop for Queue {
    /// Close the queue on drop, as Plan 9's qfree calls qclose: mark it
    /// closed, free its queued blocks, and wake its readers and writers,
    /// so nobody waits on a queue that's gone.
    fn drop(&mut self) {
        qclose(self);
    }
}

/// Mark a queue as closed, as Plan 9's qclose: no further IO is
/// permitted, its queued blocks are released, and its readers and
/// writers are woken.
pub fn qclose(q: &Queue) {
    let node = LockNode::new();
    let mut guard = q.state.ilock(&node);
    guard.state |= QCLOSED;
    guard.state &= !(QFLOW | QSTARVE);
    guard.err = EHUNGUP;
    let blocks = core::mem::take(&mut guard.blocks);
    guard.len = 0;
    guard.dlen = 0;
    guard.noblock = false;
    drop(guard);
    drop(blocks);
    crate::readiness::notify();
    q.rr.wakeup();
    q.wr.wakeup();
}

/// Mark a queue as closed, as Plan 9's qhangup: wake its readers and
/// writers, but keep its queued blocks, so a reader still gets what's
/// there before the EOF. `msg` is the error a read past the EOFs
/// reports, or None for Ehungup.
pub fn qhangup(q: &Queue, msg: Option<&'static str>) {
    let node = LockNode::new();
    let mut guard = q.state.ilock(&node);
    guard.state |= QCLOSED;
    guard.err = msg.unwrap_or(EHUNGUP);
    drop(guard);
    crate::readiness::notify();
    q.rr.wakeup();
    q.wr.wakeup();
}

/// Return whether the queue is hung up, as Plan 9's qisclosed.
pub fn qisclosed(q: &Queue) -> bool {
    let node = LockNode::new();
    let guard = q.state.ilock(&node);
    guard.state & QCLOSED != 0
}

/// Mark a queue as no longer hung up, as Plan 9's qreopen: its limit
/// goes back to what it opened with, and its EOF count clears.
pub fn qreopen(q: &Queue) {
    let node = LockNode::new();
    let mut guard = q.state.ilock(&node);
    guard.state &= !QCLOSED;
    guard.state |= QSTARVE;
    guard.eof = 0;
    guard.limit = guard.inilim;
}

/// Return the bytes queued, as Plan 9's qlen.
pub fn qlen(q: &Queue) -> usize {
    let node = LockNode::new();
    q.state.ilock(&node).dlen
}

/// Return the space remaining before flow control, as Plan 9's qwindow.
pub fn qwindow(q: &Queue) -> usize {
    let node = LockNode::new();
    let guard = q.state.ilock(&node);
    guard.limit.saturating_sub(guard.len)
}

/// Return whether the queue can be read without blocking, as Plan 9's
/// qcanread.
pub fn qcanread(q: &Queue) -> bool {
    let node = LockNode::new();
    !q.state.ilock(&node).blocks.is_empty()
}

/// Unlike qcanread, this includes EOF/error, and ignores empty blocks
/// that a coalescing read would discard before sleeping.
pub(crate) fn read_ready(q: &Queue) -> bool {
    let node = LockNode::new();
    let s = q.state.ilock(&node);
    s.state & QCLOSED != 0
        || if s.state & QCOALESCE != 0 { s.dlen != 0 } else { !s.blocks.is_empty() }
}

/// Change a queue's limit, as Plan 9's qsetlimit. Note it writes the
/// limit without the queue lock, as Plan 9 does: a limit change races
/// with a writer's flow-control check either way.
pub fn qsetlimit(q: &Queue, limit: usize) {
    let node = LockNode::new();
    q.state.ilock(&node).limit = limit;
}

/// Set blocking or nonblocking, as Plan 9's qnoblock.
pub fn qnoblock(q: &Queue, onoff: bool) {
    let node = LockNode::new();
    q.state.ilock(&node).noblock = onoff;
}

/// Flush a queue, as Plan 9's qflush: throw its queued blocks away and
/// wake its writers.
pub fn qflush(q: &Queue) {
    let node = LockNode::new();
    let mut guard = q.state.ilock(&node);
    let blocks = core::mem::take(&mut guard.blocks);
    guard.len = 0;
    guard.dlen = 0;
    drop(guard);
    drop(blocks);
    q.wr.wakeup();
}

/// Return whether a writer is flow controlled, as Plan 9's qfull.
pub fn qfull(q: &Queue) -> bool {
    let node = LockNode::new();
    q.state.ilock(&node).state & QFLOW != 0
}

/// Return a queue's state bits, as Plan 9's qstate.
pub fn qstate(q: &Queue) -> u32 {
    let node = LockNode::new();
    q.state.ilock(&node).state
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(data: &[u8]) -> Block {
        let mut b = allocb(data.len());
        b.write(data);
        b
    }

    #[test]
    fn qbread_split_publishes_remaining_bytes_to_readiness() {
        let q = qopen(1024, 0);
        assert_eq!(qwrite(&q, b"abc").unwrap(), 3);
        let watch = crate::readiness::Watch::new().unwrap();
        watch.begin_scan();
        assert_eq!(qbread(&q, 1).unwrap().unwrap().data(), b"a");
        assert!(watch.changed());
        assert!(read_ready(&q));
        assert_eq!(qbread(&q, 8).unwrap().unwrap().data(), b"bc");
        assert!(!read_ready(&q));
    }

    #[test]
    fn readiness_is_nonconsuming_and_includes_hangup() {
        let q = qopen(1024, 0);
        assert!(!read_ready(&q));
        assert_eq!(qwrite(&q, b"abc").unwrap(), 3);
        assert!(read_ready(&q));
        assert!(read_ready(&q));
        assert_eq!(qlen(&q), 3);
        let mut buf = [0; 3];
        assert_eq!(qread(&q, &mut buf).unwrap(), 3);
        assert_eq!(&buf, b"abc");
        assert!(!read_ready(&q));
        qhangup(&q, Some("test error"));
        assert!(read_ready(&q));
        assert!(qread(&q, &mut buf).is_err());
        assert!(read_ready(&q));
        qreopen(&q);
        assert!(!read_ready(&q));
        let q = qopen(1024, QCOALESCE);
        assert_eq!(qwrite(&q, b"").unwrap(), 0);
        assert!(!read_ready(&q));
        qclose(&q);
        assert!(read_ready(&q));
    }

    #[test]
    fn block() {
        let mut b = allocb(8);
        assert_eq!(b.len(), 0);
        assert_eq!(b.alloc_len(), 8);
        assert_eq!(b.space(), 8);
        assert_eq!(b.write(b"hello"), 5);
        assert_eq!(b.len(), 5);
        assert_eq!(b.data(), b"hello");
        assert_eq!(b.write(b"world!"), 3, "only the room left");
        assert_eq!(b.data(), b"hellowor");
        b.consume(5);
        assert_eq!(b.data(), b"wor");
        b.truncate(2);
        assert_eq!(b.data(), b"wo");
    }

    #[test]
    fn produce_consume() {
        let q = qopen(64, 0);
        assert_eq!(qproduce(&q, b"hello"), 5);
        assert_eq!(qlen(&q), 5);
        assert!(qcanread(&q));
        let mut buf = [0u8; 8];
        assert_eq!(qconsume(&q, &mut buf), 5);
        assert_eq!(&buf[..5], b"hello");
        assert_eq!(qlen(&q), 0);
        assert!(!qcanread(&q));
        assert_eq!(qconsume(&q, &mut buf), -1, "empty");
    }

    #[test]
    fn produce_full() {
        let q = qopen(8, 0);
        assert_eq!(qproduce(&q, b"12345678"), 8);
        assert_eq!(qproduce(&q, b"x"), -1, "at the limit");
        assert!(qfull(&q), "flow controlled");
        let mut buf = [0u8; 8];
        assert_eq!(qconsume(&q, &mut buf), 8);
        assert!(!qfull(&q), "drained below half the limit");
    }

    #[test]
    fn write_read() {
        let q = qopen(64, 0);
        assert_eq!(qwrite(&q, b"hello world").unwrap(), 11);
        let mut buf = [0u8; 16];
        assert_eq!(qread(&q, &mut buf).unwrap(), 11);
        assert_eq!(&buf[..11], b"hello world");
        // A read on an empty, open queue would block, so there's no
        // second read here: close_eof covers the closed case.
    }

    #[test]
    fn write_read_split() {
        // A read shorter than the block leaves the rest for the next read.
        let q = qopen(64, 0);
        qwrite(&q, b"hello world").unwrap();
        let mut buf = [0u8; 5];
        assert_eq!(qread(&q, &mut buf).unwrap(), 5);
        assert_eq!(&buf, b"hello");
        let mut buf = [0u8; 16];
        assert_eq!(qread(&q, &mut buf).unwrap(), 6);
        assert_eq!(&buf[..6], b" world");
    }

    #[test]
    fn bread_split() {
        let q = qopen(64, 0);
        qwrite(&q, b"hello world").unwrap();
        let b = qbread(&q, 5).unwrap().unwrap();
        assert_eq!(b.data(), b"hello");
        let b = qbread(&q, 16).unwrap().unwrap();
        assert_eq!(b.data(), b" world");
    }

    #[test]
    fn close_eof() {
        // A closed queue answers three reads with EOF, then an error.
        let q = qopen(64, 0);
        qwrite(&q, b"hi").unwrap();
        qclose(&q);
        let mut buf = [0u8; 8];
        assert_eq!(qread(&q, &mut buf).unwrap(), 0, "queued blocks are dropped");
        assert_eq!(qread(&q, &mut buf).unwrap(), 0);
        assert_eq!(qread(&q, &mut buf).unwrap(), 0);
        assert_eq!(qread(&q, &mut buf), Err(EHUNGUP.into()), "fourth read");
        assert_eq!(qbread(&q, 8), Err(EHUNGUP.into()));
        assert_eq!(qwrite(&q, b"x"), Err(EHUNGUP.into()));
    }

    #[test]
    fn hangup_keeps_data() {
        // A hung-up queue keeps its blocks: a reader gets what's there,
        // then EOF, then an error.
        let q = qopen(64, 0);
        qwrite(&q, b"hi").unwrap();
        qhangup(&q, None);
        let mut buf = [0u8; 8];
        assert_eq!(qread(&q, &mut buf).unwrap(), 2);
        assert_eq!(&buf[..2], b"hi");
        assert_eq!(qread(&q, &mut buf).unwrap(), 0);
        assert_eq!(qread(&q, &mut buf).unwrap(), 0);
        assert_eq!(qread(&q, &mut buf).unwrap(), 0);
        assert_eq!(qread(&q, &mut buf), Err(EHUNGUP.into()));
    }

    #[test]
    fn hangup_message() {
        let q = qopen(64, 0);
        qhangup(&q, Some("gone away"));
        let mut buf = [0u8; 8];
        assert_eq!(qread(&q, &mut buf), Err("gone away".into()), "a non-Ehungup error at once");
    }

    #[test]
    fn reopen() {
        let q = qopen(64, 0);
        qclose(&q);
        assert!(qisclosed(&q));
        qreopen(&q);
        assert!(!qisclosed(&q));
        qwrite(&q, b"back").unwrap();
        let mut buf = [0u8; 8];
        assert_eq!(qread(&q, &mut buf).unwrap(), 4);
        assert_eq!(&buf[..4], b"back");
    }

    #[test]
    fn limits() {
        let q = qopen(64, 0);
        assert_eq!(qwindow(&q), 64);
        qproduce(&q, b"1234");
        assert_eq!(qwindow(&q), 60);
        qsetlimit(&q, 8);
        assert_eq!(qwindow(&q), 4);
        assert_eq!(qproduce(&q, b"1234"), 4);
        assert_eq!(qproduce(&q, b"x"), -1, "at the new limit");
    }

    #[test]
    fn noblock_drops() {
        let q = qopen(8, 0);
        qnoblock(&q, true);
        assert_eq!(qwrite(&q, b"12345678").unwrap(), 8);
        assert_eq!(qwrite(&q, b"more").unwrap(), 4, "dropped, but reported");
        // But an explicit nonblocking write to the same full
        // qnoblock queue is refused, not silently dropped:
        // qnoblock only applies to blocking writers (#357 review).
        assert_eq!(
            qwrite_nonblocking(&q, b"more"),
            Err(Error::Str(EWOULDBLOCK)),
            "explicit nonblocking refusal beats qnoblock drop"
        );
        assert_eq!(qlen(&q), 8, "only the first write is queued");
        let mut buf = [0u8; 8];
        assert_eq!(qread(&q, &mut buf).unwrap(), 8);
    }

    #[test]
    fn nonblocking_read_write() {
        // Empty and open: would block, not EOF. Data reads back,
        // a full queue refuses instead of dropping or waiting,
        // and draining makes room again (#184).
        let q = qopen(8, 0);
        let mut buf = [0u8; 8];
        assert_eq!(qread_nonblocking(&q, &mut buf), Err(Error::Str(EWOULDBLOCK)));
        assert_eq!(qwrite_nonblocking(&q, b"12345678").unwrap(), 8);
        assert_eq!(qwrite_nonblocking(&q, b"more"), Err(Error::Str(EWOULDBLOCK)));
        assert_eq!(qlen(&q), 8, "the refused write queued nothing");
        assert_eq!(qread_nonblocking(&q, &mut buf).unwrap(), 8);
        assert_eq!(&buf, b"12345678");
        assert_eq!(qwrite_nonblocking(&q, b"more").unwrap(), 4, "room again after drain");
        // Closed is EOF, not would-block, even nonblocking
        // (qclose discards what was queued, as qread sees it).
        qclose(&q);
        assert_eq!(qread_nonblocking(&q, &mut buf).unwrap(), 0, "EOF");
        // A write that queues a whole chunk before filling
        // reports the short count, not an error.
        let q = qopen(8, 0);
        let big = alloc::vec![0u8; MAXATOMIC + 4];
        assert_eq!(qwrite_nonblocking(&q, &big).unwrap(), MAXATOMIC);
        assert_eq!(qwrite_nonblocking(&q, b"x"), Err(Error::Str(EWOULDBLOCK)));
    }

    #[test]
    fn nonblocking_write_ignores_writer_lock() {
        // EWOULDBLOCK must mean the queue is full, never merely
        // that another writer holds wlock (#357 review): a
        // producer that queued its wake and notified, then is
        // descheduled before qunlock, must not make the next
        // producer's wake fail EAGAIN into an empty queue — the
        // loop drains the first wake, waits, and the second
        // callback is stranded. Hold wlock across the writes
        // to stand in for that producer deterministically.
        let q = qopen(8, 0);
        q.wlock.qlock();
        assert_eq!(qwrite_nonblocking(&q, b"wake").unwrap(), 4, "empty queue, wlock held");
        assert_eq!(qlen(&q), 4, "the wake is queued, not refused");
        // Full is still EWOULDBLOCK, wlock or not.
        assert_eq!(qwrite_nonblocking(&q, b"1234").unwrap(), 4);
        assert_eq!(qwrite_nonblocking(&q, b"more"), Err(Error::Str(EWOULDBLOCK)));
        q.wlock.qunlock();
        let mut buf = [0u8; 4];
        assert_eq!(qread(&q, &mut buf).unwrap(), 4);
        assert_eq!(&buf, b"wake");
        // Closed still reports its error, not EWOULDBLOCK, and
        // does not unlock a wlock it never took.
        let q = qopen(8, 0);
        qclose(&q);
        q.wlock.qlock();
        assert!(qwrite_nonblocking(&q, b"wake").is_err());
        q.wlock.qunlock();
    }

    #[test]
    fn pass() {
        let q = qopen(8, 0);
        assert_eq!(qpass(&q, bytes(b"1234")), 4);
        assert_eq!(qpass(&q, bytes(b"5678")), 4);
        assert_eq!(qpass(&q, bytes(b"x")), -1, "over the limit");
        assert_eq!(qlen(&q), 8);
        assert_eq!(qpassnolim(&q, bytes(b"!")), 1, "no limit");
        assert_eq!(qlen(&q), 9);
    }

    #[test]
    fn pass_closed() {
        let q = qopen(8, 0);
        qclose(&q);
        assert_eq!(qpass(&q, bytes(b"x")), 1, "freed, length reported");
        assert_eq!(qpassnolim(&q, bytes(b"x")), 1);
    }

    #[test]
    fn discard() {
        let q = qopen(64, 0);
        qwrite(&q, b"hello world").unwrap();
        assert_eq!(qdiscard(&q, 6), 6);
        let mut buf = [0u8; 8];
        assert_eq!(qread(&q, &mut buf).unwrap(), 5);
        assert_eq!(&buf[..5], b"world");
    }

    #[test]
    fn get() {
        let q = qopen(64, 0);
        assert_eq!(qget(&q), None);
        qwrite(&q, b"hi").unwrap();
        let b = qget(&q).unwrap();
        assert_eq!(b.data(), b"hi");
        assert_eq!(qget(&q), None);
    }

    #[test]
    fn copy() {
        let q = qopen(64, 0);
        qwrite(&q, b"hello").unwrap();
        qwrite(&q, b" world").unwrap();
        let b = qcopy(&q, 5, 6);
        assert_eq!(b.data(), b"world");
        assert_eq!(qlen(&q), 11, "copy doesn't remove");
    }

    #[test]
    fn flush() {
        let q = qopen(64, 0);
        qwrite(&q, b"hello").unwrap();
        qflush(&q);
        assert_eq!(qlen(&q), 0);
        assert!(!qcanread(&q));
    }

    #[test]
    fn message_queue() {
        // A message queue writes one chunk per qwrite, and a read drops
        // a partial block instead of putting it back.
        let q = qopen(64, QMSG);
        qwrite(&q, b"hello world").unwrap();
        let mut buf = [0u8; 5];
        assert_eq!(qread(&q, &mut buf).unwrap(), 5);
        assert_eq!(&buf, b"hello");
        assert_eq!(qlen(&q), 0, "the rest was dropped, not put back");
        assert!(!qcanread(&q));
    }

    #[test]
    fn qiwrite_drops_over_16k() {
        let q = qopen(64 * 1024, 0);
        assert_eq!(qiwrite(&q, &[0u8; 16 * 1024]), 16 * 1024);
        assert_eq!(qiwrite(&q, b"more"), 0, "dropped past 16 KiB");
        assert_eq!(qlen(&q), 16 * 1024);
    }

    #[test]
    fn reader_blocks_until_writer() {
        use crate::fake::{TEST_CURRENT, wait_parked};
        use crate::proc::init_current;
        use alloc::sync::Arc;
        // The waking thread, this one, registers a Current too, so the
        // write's wakeup signals the reader.
        init_current(&TEST_CURRENT);
        let q = Arc::new(qopen(64, 0));
        let qr = q.clone();
        let reader = std::thread::spawn(move || {
            init_current(&TEST_CURRENT);
            let mut buf = [0u8; 8];
            let n = qread(&qr, &mut buf).expect("read");
            assert_eq!(n, 5);
            assert_eq!(&buf[..5], b"hello");
        });
        // Wait until the reader is parked on the empty queue, then write.
        wait_parked(&q.rr);
        qwrite(&q, b"hello").unwrap();
        reader.join().unwrap();
    }

    #[test]
    fn writer_blocks_until_reader() {
        // A writer blocks on flow control when the queue is full, and
        // goes on once a reader drains it below half the limit. The
        // queue is filled with qproduce, which doesn't wait: a qwrite
        // of exactly the limit would block on the test thread, which
        // has no Current to sleep through. The writer writes "mo", two
        // bytes, so after the first read of eight the queue holds two,
        // below half of eight, and the read's below-half wakeup fires.
        use crate::fake::{TEST_CURRENT, wait_parked};
        use crate::proc::init_current;
        use alloc::sync::Arc;
        // The waking thread, this one, registers a Current too, so the
        // read's wakeup signals the writer.
        init_current(&TEST_CURRENT);
        let q = Arc::new(qopen(8, 0));
        assert_eq!(qproduce(&q, b"12345678"), 8);
        let qw = q.clone();
        let writer = std::thread::spawn(move || {
            init_current(&TEST_CURRENT);
            qwrite(&qw, b"mo").unwrap();
        });
        // Wait until the writer is parked on the full queue, then read.
        wait_parked(&q.wr);
        let mut buf = [0u8; 8];
        assert_eq!(qread(&q, &mut buf).unwrap(), 8);
        assert_eq!(&buf, b"12345678");
        writer.join().unwrap();
        assert_eq!(qread(&q, &mut buf).unwrap(), 2);
        assert_eq!(&buf[..2], b"mo");
    }
}
