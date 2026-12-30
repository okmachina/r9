//! The pipe device, #|, as Plan 9's port/devpipe.c: a pipe is two queues,
//! one each way, and opening its data and data1 files gives the two ends
//! of it. The PIPE syscall creates a pipe and hands out its two ends.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU64, Ordering};

use crate::chan::{Chan, OREAD, QTDIR, QTFILE, Qid, openmode};
use crate::dev::{Dev, ReadReady, perm_ok};
use crate::error::{EBADSHARP, EMOUNT, ENONEXIST, ENOTDIR, ENOTSUP, EPERM, Error};
use crate::mcslock::{Lock, LockNode};
use crate::qio;

/// The pipe device, as Plan 9's pipedevtab, reached as #|.
pub struct PipeDev;

pub static PIPE: PipeDev = PipeDev;

/// The queue limit of a pipe, as Plan 9's conf.pipeqsize: 32 KiB on a
/// single-CPU machine, 256 KiB on a multiprocessor. r9 is uniprocessor.
const PIPEQSIZE: usize = 32 * 1024;

/// The files of a pipe, as Plan 9's Qdir, Qdata0 and Qdata1.
const QDIR: u64 = 0;
const QDATA0: u64 = 1;
const QDATA1: u64 = 2;

/// The mode of a pipe's directory, as Plan 9's pipedir, and of its data
/// files. Plan 9's data files are 0600, owner read-write; r9 has no user
/// model and its permission check reads the group slot, as cons's 0660
/// does, so the data files are 0660, group read-write, to be opened
/// read-write.
const DIR_MODE: u32 = 0o555;
const DATA_MODE: u32 = 0o660;

/// A pipe's identity in a qid path, as Plan 9's NETQID(2*path, type):
/// the file in the low bits, the pipe's id above it, so a pipe's dir is
/// (id << 6) | 0, its data (id << 6) | 1, and its data1 (id << 6) | 2.
fn qid_path(pipe_id: u64, file: u64) -> u64 {
    (pipe_id << 6) | file
}

fn pipe_id_of(path: u64) -> u64 {
    path >> 6
}

fn file_of(path: u64) -> u64 {
    path & 0x1f
}

/// A pipe, as Plan 9's Pipe: two queues, one each way, and the counts of
/// the channels referring to it and of its open ends. Plan 9's Pipe is a
/// QLock; r9's is a lock over its counts, and its queues carry their own.
struct Pipe {
    state: Lock<PipeState>,
    /// The two queues, as Plan 9's q[2]: data reads q[0] and writes q[1],
    /// data1 reads q[1] and writes q[0].
    q: [qio::Queue; 2],
}

struct PipeState {
    /// The channels referring to the pipe, as Plan 9's ref.
    refs: usize,
    /// The open ends, as Plan 9's qref[2].
    qref: [usize; 2],
}

/// The pipes, by id, as Plan 9's pipealloc: a channel's qid names its
/// pipe, and the device finds it here. A pipe stays in the table while
/// a channel refers to it, and leaves when its last channel closes.
static PIPES: Lock<Vec<(u64, Arc<Pipe>)>> = Lock::new("pipes", Vec::new());

/// The next pipe's id, as Plan 9's pipealloc.path.
static NEXT_PIPE_ID: AtomicU64 = AtomicU64::new(1);

impl PipeDev {
    /// The pipe `pipe_id` names, or None.
    fn pipe(&self, pipe_id: u64) -> Option<Arc<Pipe>> {
        let node = LockNode::new();
        let pipes = PIPES.ilock(&node);
        pipes.iter().find(|(id, _)| *id == pipe_id).map(|(_, p)| p.clone())
    }

    /// A channel on `pipe_id`'s file `file`, unopened, counting it in
    /// the pipe's refs, as Plan 9's pipewalk counts a cloned channel.
    fn chan(&self, pipe_id: u64, file: u64) -> crate::Result<Arc<Chan>> {
        let pipe = self.pipe(pipe_id).ok_or(ENONEXIST)?;
        let node = LockNode::new();
        pipe.state.ilock(&node).refs += 1;
        let kind = if file == QDIR { QTDIR } else { QTFILE };
        Ok(Chan::new(&PIPE, Qid { path: qid_path(pipe_id, file), kind }))
    }
}

/// The error string of a queue error, as the device's error.  A queue
/// error is never a server's string, so the Msg arm cannot be reached.
fn qerr(e: Error) -> &'static str {
    match e {
        Error::Str(s) => s,
        Error::Name(_, s) => s,
        Error::Msg(_) => EMOUNT,
    }
}

impl Dev for PipeDev {
    fn dc(&self) -> char {
        '|'
    }

    /// Create a pipe, as Plan 9's pipeattach: two queues, and a channel
    /// on its directory. No streams are created until an open, as Plan
    /// 9's comment says: the queues are empty, and qref is zero.
    fn attach(&self, spec: &str) -> crate::Result<Arc<Chan>> {
        if !spec.is_empty() {
            return Err(EBADSHARP);
        }
        let pipe_id = NEXT_PIPE_ID.fetch_add(1, Ordering::Relaxed);
        let pipe = Arc::new(Pipe {
            state: Lock::new("pipe", PipeState { refs: 1, qref: [0, 0] }),
            q: [qio::qopen(PIPEQSIZE, 0), qio::qopen(PIPEQSIZE, 0)],
        });
        let node = LockNode::new();
        PIPES.ilock(&node).push((pipe_id, pipe));
        Ok(Chan::new(&PIPE, Qid { path: qid_path(pipe_id, QDIR), kind: QTDIR }))
    }

    fn walk(&self, c: &Arc<Chan>, elems: &[&str]) -> crate::Result<Arc<Chan>> {
        let mut c = c.clone();
        for elem in elems {
            // .. goes up, even from a file: back to the pipe's directory,
            // as Plan 9's devgen gives for DEVDOTDOT.
            if *elem == ".." {
                let pipe_id = pipe_id_of(c.qid().path);
                c = self.chan(pipe_id, QDIR)?;
                continue;
            }
            if c.qid().kind != QTDIR {
                return Err(ENOTDIR);
            }
            let pipe_id = pipe_id_of(c.qid().path);
            let file = match *elem {
                "data" => QDATA0,
                "data1" => QDATA1,
                _ => return Err(ENONEXIST),
            };
            c = self.chan(pipe_id, file)?;
        }
        Ok(c)
    }

    /// Open a pipe's file, as Plan 9's pipeopen: a directory OREAD only,
    /// a data file in any mode its 0600 grants, counting the open end.
    /// The channel's length is 0, as Plan 9's pipedir gives it: a pipe's
    /// length is the bytes queued, which stat would report, and r9 has
    /// no stat.
    fn open(&self, c: &Arc<Chan>, omode: u32) -> crate::Result<Arc<Chan>> {
        let pipe_id = pipe_id_of(c.qid().path);
        let file = file_of(c.qid().path);
        let mode = if file == QDIR { DIR_MODE } else { DATA_MODE };
        // The permission check comes before the directory check, as
        // devopen's order, which devcons follows.
        if !perm_ok(mode, omode) {
            return Err(EPERM);
        }
        if file == QDIR && omode != OREAD {
            return Err(EPERM);
        }
        let pipe = self.pipe(pipe_id).ok_or(ENONEXIST)?;
        let node = LockNode::new();
        let mut state = pipe.state.ilock(&node);
        state.refs += 1;
        if file == QDATA0 {
            state.qref[0] += 1;
        } else if file == QDATA1 {
            state.qref[1] += 1;
        }
        drop(state);
        Ok(Chan::opened(&PIPE, *c.qid(), openmode(omode)?, 0))
    }

    /// Read a pipe, as Plan 9's piperead: data reads its queue, data1
    /// the other. A directory's read isn't supported, as devcons'.
    /// An ONONBLOCK channel reads without waiting (#184): an empty
    /// open pipe is EWOULDBLOCK, EOF still reads 0.
    fn read(&self, c: &Arc<Chan>, buf: &mut [u8], _offset: u64) -> crate::Result<u64> {
        let pipe = self.pipe(pipe_id_of(c.qid().path)).ok_or(ENONEXIST)?;
        let read = if c.nonblock() { qio::qread_nonblocking } else { qio::qread };
        match file_of(c.qid().path) {
            QDATA0 => Ok(read(&pipe.q[0], buf).map_err(qerr)? as u64),
            QDATA1 => Ok(read(&pipe.q[1], buf).map_err(qerr)? as u64),
            _ => Err(ENOTSUP),
        }
    }

    fn read_ready(&self, c: &Arc<Chan>) -> crate::Result<ReadReady> {
        let pipe = self.pipe(pipe_id_of(c.qid().path)).ok_or(ENONEXIST)?;
        match file_of(c.qid().path) {
            QDATA0 => Ok(ReadReady::notification(qio::read_ready(&pipe.q[0]))),
            QDATA1 => Ok(ReadReady::notification(qio::read_ready(&pipe.q[1]))),
            _ => Err(ENOTSUP),
        }
    }

    /// Write a pipe, as Plan 9's pipewrite: a write goes to the other
    /// queue, so data writes q[1] and data1 writes q[0].
    ///
    /// Plan 9 posts a note, "sys: write on closed pipe", when the other
    /// end is closed; r9 has no notes, so the write just reports the
    /// error, as its comment in syscall.rs says a bad call kills the
    /// process, which is the effect of the note.
    fn write(&self, c: &Arc<Chan>, buf: &[u8], _offset: u64) -> crate::Result<u64> {
        let pipe = self.pipe(pipe_id_of(c.qid().path)).ok_or(ENONEXIST)?;
        // An ONONBLOCK channel writes without waiting (#184): a
        // full queue is EWOULDBLOCK, never a wait and never a
        // silently dropped block. This is what makes an event
        // loop's wake pipe safe to write from the loop's own
        // thread: a pending wake already fills the queue, so the
        // redundant wake is refused, not queued behind itself.
        let write = if c.nonblock() { qio::qwrite_nonblocking } else { qio::qwrite };
        match file_of(c.qid().path) {
            QDATA0 => Ok(write(&pipe.q[1], buf).map_err(qerr)? as u64),
            QDATA1 => Ok(write(&pipe.q[0], buf).map_err(qerr)? as u64),
            _ => Err(ENOTSUP),
        }
    }

    /// Close a pipe's channel, as Plan 9's pipeclose: closing an open
    /// end hangs up the other queue and closes its own, and when both
    /// ends are closed the queues are reopened, so the pipe is reusable.
    /// The pipe is freed on its last channel's close.
    fn close(&self, c: &Chan) {
        let pipe_id = pipe_id_of(c.qid().path);
        let file = file_of(c.qid().path);
        let Some(pipe) = self.pipe(pipe_id) else {
            return;
        };
        let free = {
            let node = LockNode::new();
            let mut state = pipe.state.ilock(&node);
            if c.is_open() {
                // Closing either side hangs up the stream.
                match file {
                    QDATA0 => {
                        state.qref[0] -= 1;
                        if state.qref[0] == 0 {
                            qio::qhangup(&pipe.q[1], None);
                            qio::qclose(&pipe.q[0]);
                        }
                    }
                    QDATA1 => {
                        state.qref[1] -= 1;
                        if state.qref[1] == 0 {
                            qio::qhangup(&pipe.q[0], None);
                            qio::qclose(&pipe.q[1]);
                        }
                    }
                    _ => {}
                }
            }
            // If both sides are closed, they are reusable.
            if state.qref[0] == 0 && state.qref[1] == 0 {
                qio::qreopen(&pipe.q[0]);
                qio::qreopen(&pipe.q[1]);
            }
            state.refs -= 1;
            state.refs == 0
        };
        if free {
            // Drop it from the table; dropping the last Arc frees it,
            // and its queues close on drop.
            let node = LockNode::new();
            let mut pipes = PIPES.ilock(&node);
            if let Some(pos) = pipes.iter().position(|(id, _)| *id == pipe_id) {
                pipes.remove(pos);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chan::{ORDWR, OWRITE};
    use crate::dev::open_name;
    use crate::error::{EHUNGUP, EWOULDBLOCK, Error};
    use crate::pgrp::Pgrp;

    /// The two ends of a fresh pipe, opened: data and data1, as
    /// syspipe opens them.
    fn ends() -> (Arc<Chan>, Arc<Chan>) {
        let dir = PIPE.attach("").expect("attach");
        let d0 = PIPE.walk(&dir, &["data"]).expect("data");
        let d1 = PIPE.walk(&dir, &["data1"]).expect("data1");
        drop(dir);
        let d0 = PIPE.open(&d0, ORDWR).expect("open data");
        let d1 = PIPE.open(&d1, ORDWR).expect("open data1");
        (d0, d1)
    }

    #[test]
    fn roundtrip() {
        let (d0, d1) = ends();
        assert_eq!(PIPE.write(&d0, b"hello", 0).expect("write"), 5);
        let mut buf = [0u8; 8];
        assert_eq!(PIPE.read(&d1, &mut buf, 0).expect("read"), 5);
        assert_eq!(&buf[..5], b"hello");
        // And back the other way.
        assert_eq!(PIPE.write(&d1, b"back", 0).expect("write"), 4);
        assert_eq!(PIPE.read(&d0, &mut buf, 0).expect("read"), 4);
        assert_eq!(&buf[..4], b"back");
    }

    #[test]
    fn nonblocking_end_never_waits() {
        // An ONONBLOCK end (#184): empty read and full write are
        // EWOULDBLOCK, so a writer that is also the only reader
        // (an event loop waking itself) cannot deadlock against
        // its own queue; EOF still reads 0, and the blocking end
        // is unaffected.
        let (d0, d1) = ends();
        d0.set_nonblock(true);
        let mut buf = [0u8; 4];
        assert_eq!(PIPE.read(&d0, &mut buf, 0), Err(EWOULDBLOCK), "empty nonblocking read");
        // Saturate the queue with wake-sized writes: more than
        // PIPEQSIZE/4 succeed, then the next is refused, not
        // waited on and not dropped.
        let mut writes = 0usize;
        loop {
            match PIPE.write(&d0, b"wake", 0) {
                Ok(4) => writes += 1,
                Err(EWOULDBLOCK) => break,
                other => panic!("saturating write: {other:?}"),
            }
            assert!(writes <= PIPEQSIZE / 4 + 1, "queue grew past its limit");
        }
        assert!(writes > PIPEQSIZE / 4 - 1, "queue filled: {writes} writes");
        // Draining one block makes room for exactly more writes.
        assert_eq!(PIPE.read(&d1, &mut buf, 0).expect("drain"), 4);
        assert_eq!(PIPE.write(&d0, b"wake", 0).expect("write after drain"), 4);
        // The other direction still blocks-or-succeeds as before:
        // d1 is a blocking channel and its write queues at once.
        assert_eq!(PIPE.write(&d1, b"back", 0).expect("blocking write"), 4);
        assert_eq!(PIPE.read(&d0, &mut buf, 0).expect("nonblocking read"), 4);
        assert_eq!(&buf, b"back");
        // Closing the writer: queued data, then EOF 0 — never
        // EWOULDBLOCK once the end is gone.
        let (e0, e1) = ends();
        e1.set_nonblock(true);
        PIPE.write(&e0, b"last", 0).expect("write");
        drop(e0);
        assert_eq!(PIPE.read(&e1, &mut buf, 0).expect("last data"), 4);
        assert_eq!(PIPE.read(&e1, &mut buf, 0).expect("EOF"), 0);
    }

    #[test]
    fn closing_an_end_hangs_up_the_other() {
        let (d0, d1) = ends();
        // Close the read end: the writer's queue is hung up, so a write
        // errors, and the reader's queue is closed, so a read is EOF.
        drop(d1);
        assert_eq!(PIPE.write(&d0, b"x", 0), Err(EHUNGUP), "write on a hung-up pipe");
        let mut buf = [0u8; 8];
        assert_eq!(PIPE.read(&d0, &mut buf, 0).expect("read"), 0, "EOF");
    }

    #[test]
    fn closing_the_write_end_eofs_the_reader() {
        let (d0, d1) = ends();
        drop(d0);
        let mut buf = [0u8; 8];
        assert_eq!(PIPE.read(&d1, &mut buf, 0).expect("read"), 0, "EOF");
        assert_eq!(PIPE.write(&d1, b"x", 0), Err(EHUNGUP), "write on a hung-up pipe");
    }

    #[test]
    fn two_pipes_are_separate() {
        let (a0, a1) = ends();
        let (b0, b1) = ends();
        PIPE.write(&a0, b"a", 0).expect("write a");
        PIPE.write(&b0, b"b", 0).expect("write b");
        let mut buf = [0u8; 8];
        assert_eq!(PIPE.read(&a1, &mut buf, 0).expect("read a"), 1);
        assert_eq!(&buf[..1], b"a");
        assert_eq!(PIPE.read(&b1, &mut buf, 0).expect("read b"), 1);
        assert_eq!(&buf[..1], b"b");
    }

    #[test]
    fn names() {
        // A pipe's directory opens OREAD only, and its files are data
        // and data1; anything else doesn't exist.
        assert!(open_name("#|", OREAD, &Pgrp::new(), &crate::dev::root()).is_ok(), "the directory");
        let err = open_name("#|", OWRITE, &Pgrp::new(), &crate::dev::root())
            .err()
            .expect("a directory write");
        assert_eq!(err, Error::Str(EPERM), "a directory write");
        assert_eq!(
            open_name("#|/nope", OREAD, &Pgrp::new(), &crate::dev::root())
                .err()
                .expect("a missing name"),
            Error::Name("#|/nope".into(), ENONEXIST),
            "a missing name"
        );
        // Each open of #|/data is a new pipe: the two ends of one pipe
        // only come from the PIPE syscall.
        let a = open_name("#|/data", ORDWR, &Pgrp::new(), &crate::dev::root()).expect("data");
        let b = open_name("#|/data", ORDWR, &Pgrp::new(), &crate::dev::root()).expect("data again");
        assert_ne!(a.qid().path, b.qid().path, "a new pipe each time");
    }

    #[test]
    fn walk_dotdot() {
        let dir = PIPE.attach("").expect("attach");
        let d0 = PIPE.walk(&dir, &["data"]).expect("data");
        let back = PIPE.walk(&d0, &[".."]).expect("..");
        assert_eq!(back.qid().kind, QTDIR, "back at the directory");
        assert_eq!(back.qid().path, dir.qid().path, "the same pipe");
        assert_eq!(
            PIPE.walk(&dir, &[".."]).expect("..").qid().path,
            dir.qid().path,
            ".. at the root"
        );
    }
}
