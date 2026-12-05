//! The process table, as Plan 9's proctab: every live process, so a
//! device can find one by pid.  Plan 9 keeps its processes in a fixed
//! array of slots, and devproc walks it; r9's processes are owned by
//! the run queue, a Rendez or a QLock, and no one place holds them all,
//! so this is the place: each process registers here when it's made,
//! and leaves when it's reaped.  A process's entry holds what a device
//! needs of it without knowing the architecture: its pid and slot, its
//! text and state, its arguments and segments, its descriptors, name
//! space and wait queue, and whether it's been asked to die.  The
//! process itself holds the same Arc, and mirrors its text, state,
//! arguments, segments and bss into the entry as they change, so what
//! the table shows is what the process is.

use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::chan::Fds;
use crate::dat::{KNAMELEN, State, UserSegment, WaitQueue};
use crate::mcslock::{Lock, LockNode};
use crate::mem::VirtRange;
use crate::pgrp::Pgrp;

static NEXT_SLOT: AtomicU64 = AtomicU64::new(0);

/// The table, as Plan 9's proctab: the live processes, in registration
/// order.  A slot is a process's index here, as Plan 9's is its index
/// in the array, but it never moves: a reaped process leaves a hole
/// only in that its entry is gone, and a new one takes the next slot.
#[cfg(not(test))]
static PROCS: Lock<Vec<Arc<ProcInfo>>> = Lock::new("proctab", Vec::new());

// Tests run in parallel threads, so each has its own table, as the
// run queue is per thread too.
#[cfg(test)]
std::thread_local! {
    static PROCS: Lock<Vec<Arc<ProcInfo>>> = const { Lock::new("proctab", Vec::new()) };
}

/// Run `f` on the table.
fn with_procs<R>(f: impl FnOnce(&Lock<Vec<Arc<ProcInfo>>>) -> R) -> R {
    core::cfg_select! {
        test => PROCS.with(f),
        _ => f(&PROCS),
    }
}

/// A process's entry in the table, as Plan 9's Proc is for devproc:
/// what a device needs of a process, without the architecture.  The
/// process mirrors its own fields here as they change; a reader takes
/// the entry's locks, never the process.
pub struct ProcInfo {
    /// The process's pid, as Plan 9's p->pid.
    pub pid: u64,
    /// The process's slot, as Plan 9's slot, for its qid: assigned in
    /// registration order, and never reused, so a qid's slot still
    /// names its process after others are reaped.
    pub slot: u64,
    /// Its program name, as Plan 9's p->text, mirrored from the
    /// process.
    text: Lock<[u8; KNAMELEN]>,
    /// Where it is in its life, as Plan 9's p->state, mirrored from
    /// the process.
    state: Lock<State>,
    /// Whether it's been asked to die, as Plan 9's procctl for a
    /// kill: set by a ctl write, read by the process at its next
    /// syscall return.
    kill: AtomicBool,
    /// Its arguments, as Plan 9's p->args, set when it execs.
    args: Lock<Vec<Vec<u8>>>,
    /// Its segments, as Plan 9's p->seg, mirrored from the process.
    segments: Lock<Vec<UserSegment>>,
    /// Its bss, as Plan 9's BSEG, mirrored from the process.
    bss: Lock<Option<VirtRange>>,
    /// Its file descriptors, as Plan 9's p->fgrp.
    pub fds: Arc<Fds>,
    /// Its name space, as Plan 9's p->pgrp.
    pub pgrp: Arc<Pgrp>,
    /// Its children's exits, as Plan 9's p->waitq.
    pub waitq: Arc<WaitQueue>,
}

impl ProcInfo {
    /// A new entry for a process, with the descriptors, name space and
    /// wait queue it was made with, and what it starts with: no text,
    /// Ready, no segments and no bss, as a process starts.
    pub(crate) fn new(
        pid: u64,
        fds: Arc<Fds>,
        pgrp: Arc<Pgrp>,
        waitq: Arc<WaitQueue>,
    ) -> Arc<Self> {
        Arc::new(ProcInfo {
            pid,
            slot: NEXT_SLOT.fetch_add(1, Ordering::Relaxed),
            text: Lock::new("proctab text", [0; KNAMELEN]),
            state: Lock::new("proctab state", State::Ready),
            kill: AtomicBool::new(false),
            args: Lock::new("proctab args", Vec::new()),
            segments: Lock::new("proctab segments", Vec::new()),
            bss: Lock::new("proctab bss", None),
            fds,
            pgrp,
            waitq,
        })
    }

    /// Its program name, as the process last mirrored it.
    pub(crate) fn text(&self) -> [u8; KNAMELEN] {
        let node = LockNode::new();
        *self.text.ilock(&node)
    }

    /// Mirror its program name, as exec does.
    pub(crate) fn set_text(&self, text: [u8; KNAMELEN]) {
        let node = LockNode::new();
        *self.text.ilock(&node) = text;
    }

    /// Where it is in its life, as the process last mirrored it.
    pub(crate) fn state(&self) -> State {
        let node = LockNode::new();
        *self.state.ilock(&node)
    }

    /// Mirror where it is in its life, as the scheduler does.
    pub(crate) fn set_state(&self, state: State) {
        let node = LockNode::new();
        *self.state.ilock(&node) = state;
    }

    /// Whether it's been asked to die.
    pub(crate) fn kill_requested(&self) -> bool {
        self.kill.load(Ordering::Relaxed)
    }

    /// Ask it to die, as a ctl kill does.
    pub(crate) fn request_kill(&self) {
        self.kill.store(true, Ordering::Relaxed);
    }

    /// Its arguments, as exec last set them.
    pub(crate) fn args(&self) -> Vec<Vec<u8>> {
        let node = LockNode::new();
        self.args.ilock(&node).clone()
    }

    /// Set its arguments, as exec does.
    pub(crate) fn set_args(&self, args: Vec<Vec<u8>>) {
        let node = LockNode::new();
        *self.args.ilock(&node) = args;
    }

    /// Its segments, as the process last mirrored them.
    pub(crate) fn segments(&self) -> Vec<UserSegment> {
        let node = LockNode::new();
        self.segments.ilock(&node).clone()
    }

    /// Mirror its segments, as exec and rfork do.
    pub(crate) fn set_segments(&self, segments: Vec<UserSegment>) {
        let node = LockNode::new();
        *self.segments.ilock(&node) = segments;
    }

    /// Its bss, as the process last mirrored it.
    pub(crate) fn bss(&self) -> Option<VirtRange> {
        let node = LockNode::new();
        *self.bss.ilock(&node)
    }

    /// Mirror its bss, as exec and brk_ do.
    pub(crate) fn set_bss(&self, bss: Option<VirtRange>) {
        let node = LockNode::new();
        *self.bss.ilock(&node) = bss;
    }
}

/// Register `info`, as Plan 9's proctab takes a new process.
pub(crate) fn register(info: Arc<ProcInfo>) {
    with_procs(|procs| {
        let node = LockNode::new();
        procs.ilock(&node).push(info);
    });
}

/// Take `pid` out of the table, as reaping does, and return whether it
/// was there.
pub(crate) fn unregister(pid: u64) -> bool {
    with_procs(|procs| {
        let node = LockNode::new();
        let mut procs = procs.ilock(&node);
        match procs.iter().position(|info| info.pid == pid) {
            Some(i) => {
                procs.remove(i);
                true
            }
            None => false,
        }
    })
}

/// The entry for `pid`, or None, as Plan 9's procindex finds a slot.
pub(crate) fn by_pid(pid: u64) -> Option<Arc<ProcInfo>> {
    with_procs(|procs| {
        let node = LockNode::new();
        procs.ilock(&node).iter().find(|info| info.pid == pid).cloned()
    })
}

/// The entry in `slot`, or None, as Plan 9's proctab takes a slot.
pub(crate) fn by_slot(slot: u64) -> Option<Arc<ProcInfo>> {
    with_procs(|procs| {
        let node = LockNode::new();
        procs.ilock(&node).iter().find(|info| info.slot == slot).cloned()
    })
}

/// Every live process, in registration order, as Plan 9's procgen
/// walks the table.
pub(crate) fn all() -> Vec<Arc<ProcInfo>> {
    with_procs(|procs| {
        let node = LockNode::new();
        procs.ilock(&node).clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dat::{Perm, State};
    use crate::mem::VirtRange;

    /// An entry for a process that never ran, with no files, in an
    /// empty name space, and no children.
    fn info(pid: u64) -> Arc<ProcInfo> {
        ProcInfo::new(
            pid,
            Arc::new(Fds::empty()),
            Arc::new(Pgrp::new()),
            Arc::new(WaitQueue::new()),
        )
    }

    #[test]
    fn registration_is_by_pid_and_slot() {
        let a = info(10);
        let b = info(20);
        assert_ne!(a.slot, b.slot, "a slot each");
        register(a.clone());
        register(b.clone());
        assert!(Arc::ptr_eq(&by_pid(10).expect("pid 10"), &a));
        assert!(Arc::ptr_eq(&by_pid(20).expect("pid 20"), &b));
        assert!(Arc::ptr_eq(&by_slot(a.slot).expect("a's slot"), &a));
        assert!(by_pid(30).is_none(), "no such pid");
        assert!(by_slot(u64::MAX).is_none(), "no such slot");
        assert_eq!(all().len(), 2, "both, in order");
        assert!(unregister(10), "taken out");
        assert!(!unregister(10), "already gone");
        assert!(by_pid(10).is_none());
        assert_eq!(all().len(), 1, "only b left");
        assert!(Arc::ptr_eq(&all()[0], &b));
        assert!(unregister(20));
        assert!(all().is_empty());
    }

    #[test]
    fn mirroring() {
        let info = info(1);
        let mut text = [0; KNAMELEN];
        text[..4].copy_from_slice(b"sh\0\0");
        info.set_text(text);
        assert_eq!(info.text(), text);
        info.set_state(State::Running);
        assert_eq!(info.state(), State::Running);
        info.set_args(vec![b"sh".to_vec(), b"-c".to_vec()]);
        assert_eq!(info.args(), vec![b"sh".to_vec(), b"-c".to_vec()]);
        let seg = UserSegment { range: VirtRange::new(0x10000, 0x11000), perm: Perm::Text };
        info.set_segments(vec![seg]);
        assert_eq!(info.segments(), vec![seg]);
        info.set_bss(Some(VirtRange::new(0x20000, 0x21000)));
        assert_eq!(info.bss(), Some(VirtRange::new(0x20000, 0x21000)));
        assert!(!info.kill_requested());
        info.request_kill();
        assert!(info.kill_requested());
    }
}
