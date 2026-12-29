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

use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::chan::{Chan, Fds};
use crate::dat::{KNAMELEN, ProcMem, QLock, Rendez, State, UserSegment, WaitQueue};
use crate::mcslock::{Lock, LockNode};
use crate::mem::VirtRange;
use crate::pgrp::Pgrp;

/// A process's note queue holds at most this many notes, as Plan 9's
/// NNOTE (portdat.h).
pub(crate) const NNOTE: usize = 5;

/// The normal priority, as Plan 9's PriNormal (portdat.h): a process's
/// base and current priority start here.
pub(crate) const PRI_NORMAL: i64 = 10;

/// What a debugger asked a process to do, as Plan 9's p->procctl
/// (Proc_stopme, Proc_exitme, Proc_traceme, Proc_tracesyscall in
/// portdat.h): stop itself at its next syscall return, exit, or stop
/// after its next syscall.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ProcCtl {
    /// Stop itself at its next syscall return, as Proc_stopme.
    Stop,
    /// Stop itself after its next syscall, as Proc_traceme.
    Trace,
    /// Stop itself after its next syscall, recording it, as
    /// Proc_tracesyscall.
    TraceSyscall,
    /// Exit at its next syscall return, as Proc_exitme.
    Exit,
}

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
    /// Its file descriptors, as Plan 9's p->fgrp, mirrored from
    /// the process: rfork without RFPROC can replace it, so it
    /// is behind a lock, as its environment is.
    fds: Lock<Arc<Fds>>,
    /// Its name space, as Plan 9's p->pgrp.
    pub pgrp: Arc<Pgrp>,
    /// Its environment, as Plan 9's p->egrp, mirrored from the
    /// process: rfork without RFPROC can replace it, so it is
    /// behind a lock, where pgrp is not yet.
    egrp: Lock<Arc<crate::devenv::Egrp>>,
    /// Its children's exits, as Plan 9's p->waitq.
    pub waitq: Arc<WaitQueue>,
    /// Its memory, as a device reaches it (its mem file), set when the
    /// process is made, after its address space exists.  See
    /// `ProcMem`: the handle points at the process's pmmu field, so it
    /// tracks an exec, and is only used within one syscall, while the
    /// process can't be reaped or exec'd.
    address_space: Lock<Option<Arc<dyn ProcMem>>>,
    /// Its notes, as Plan 9's p->note: the notes posted to it, in
    /// order, at most NNOTE.  A note is delivered at its next syscall
    /// return, and kills it (r9 has no notify handler).
    notes: Lock<VecDeque<Vec<u8>>>,
    /// Its note group id, as Plan 9's p->noteid: notes posted to this
    /// id reach it.  It starts as its pid.
    noteid: Lock<u64>,
    /// Whether it hangs on exit, as Plan 9's p->hang: r9 doesn't kill
    /// children when a parent exits, so this is stored and not yet
    /// used.
    hang: Lock<bool>,
    /// Whether it is not to be swapped out, as Plan 9's p->noswap:
    /// r9 has no swap, so this is stored and not yet used.
    noswap: Lock<bool>,
    /// Whether its memory is private, as Plan 9's p->privatemem:
    /// another process may not open its mem, note or ctl files while
    /// this is set.
    privatemem: Lock<bool>,
    /// Its mode, as Plan 9's p->procmode: the mode its /proc files
    /// take when the table's is 0.  It starts 0660, and a wstat of
    /// one of its files changes it.
    procmode: Lock<u32>,
    /// Its user, as Plan 9's p->user: the owner its /proc files
    /// show.  It starts as eve, the system user r9's processes are,
    /// and a wstat of one of its files changes it.
    user: Lock<String>,
    /// Its base priority, as Plan 9's p->basepri, and its priority, as
    /// p->priority.  The scheduler doesn't use them yet, so they are
    /// stored and shown, not scheduled by.
    basepri: Lock<i64>,
    priority: Lock<i64>,
    /// Whether its priority is fixed, as Plan 9's p->fixedpri.
    fixedpri: Lock<bool>,
    /// What its debugger asked it to do, as Plan 9's p->procctl:
    /// stop itself, exit, or trace.  The process takes it at its next
    /// syscall return.
    procctl: Lock<Option<ProcCtl>>,
    /// Its debugger, as Plan 9's p->pdbg: the process waiting for it
    /// to stop.  Only one debugger at a time.
    pdbg: Lock<Option<Arc<ProcInfo>>>,
    /// Where it sleeps while stopped, as Plan 9's sleep on p->stop,
    /// and where its debugger sleeps waiting for it to stop, as Plan
    /// 9's sleep on p->stopwait.
    stop: Rendez,
    stop_wait: Rendez,
    /// Whether its debugger started it, as Plan 9's p->resume.
    resume: AtomicBool,
    /// Its debugger lock, as Plan 9's p->debug: held while a debugger
    /// reads or writes its state, so a stop and an inspect don't
    /// interleave.  Take it before any field lock, never hold a field
    /// lock while taking it, and never hold it across a sleep.
    debug: QLock,
    /// Whether its trace flag is on, as Plan 9's p->trace.
    trace: AtomicBool,
    /// Its text channel, as Plan 9's p->seg[TSEG].image->c: the
    /// executable it was loaded from, opened OEXEC, for its text
    /// file.  None for a process loaded from an embedded image, which
    /// has no file.
    text_chan: Lock<Option<Arc<Chan>>>,
    /// Its profile counters, as Plan 9's p->profile: one per text
    /// segment, staying zero until the profiling clock is wired.
    profile: Lock<Vec<u64>>,
    /// The CPU it's wired to, as Plan 9's p->wired: -1 unwired.  r9
    /// is a uniprocessor, so only 0 is accepted, as a no-op.
    wired: Lock<i32>,
    /// Its syscall trace, as Plan 9's p->syscalltrace: the last
    /// syscall it made while tracing, shown by its syscall file.
    syscalltrace: Lock<Vec<u8>>,
    /// Whether its args were set by a ctl write, as Plan 9's
    /// p->setargs: the args file then reads as text followed by its
    /// arguments.
    setargs: Lock<bool>,
    /// What its status reports instead of its state name, as Plan 9's
    /// p->psstate: "Stopwait" while it waits for a process to stop,
    /// and nothing otherwise, so the state name shows.
    psstate: Lock<Option<String>>,
}

impl ProcInfo {
    /// A new entry for a process, with the descriptors, name space and
    /// wait queue it was made with, and what it starts with: no text,
    /// Ready, no segments and no bss, as a process starts.  Its note
    /// group id is its pid, its priorities are PriNormal, its mode is
    /// 0660, and it is unwired, untraced and unnoted.
    pub(crate) fn new(
        pid: u64,
        fds: Arc<Fds>,
        pgrp: Arc<Pgrp>,
        egrp: Arc<crate::devenv::Egrp>,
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
            fds: Lock::new("proctab fds", fds),
            pgrp,
            egrp: Lock::new("proctab egrp", egrp),
            waitq,
            address_space: Lock::new("proctab address space", None),
            notes: Lock::new("proctab notes", VecDeque::new()),
            noteid: Lock::new("proctab noteid", pid),
            hang: Lock::new("proctab hang", false),
            noswap: Lock::new("proctab noswap", false),
            privatemem: Lock::new("proctab privatemem", false),
            procmode: Lock::new("proctab procmode", 0o660),
            user: Lock::new("proctab user", "eve".into()),
            basepri: Lock::new("proctab basepri", PRI_NORMAL),
            priority: Lock::new("proctab priority", PRI_NORMAL),
            fixedpri: Lock::new("proctab fixedpri", false),
            procctl: Lock::new("proctab procctl", None),
            pdbg: Lock::new("proctab pdbg", None),
            stop: Rendez::new(),
            stop_wait: Rendez::new(),
            resume: AtomicBool::new(false),
            debug: QLock::new(),
            trace: AtomicBool::new(false),
            text_chan: Lock::new("proctab text chan", None),
            profile: Lock::new("proctab profile", Vec::new()),
            wired: Lock::new("proctab wired", -1),
            syscalltrace: Lock::new("proctab syscalltrace", Vec::new()),
            setargs: Lock::new("proctab setargs", false),
            psstate: Lock::new("proctab psstate", None),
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

    /// Forget every committed run in a released private VM reservation.
    /// Release never needs to allocate metadata to reclaim memory.
    pub(crate) fn remove_vm_segments(&self, range: VirtRange) {
        let node = LockNode::new();
        self.segments
            .ilock(&node)
            .retain(|s| !(range.start <= s.range.start && s.range.end <= range.end));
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

    /// Its environment, as the process last mirrored it: what a
    /// plain #e attach shows, as envgrp gives the current
    /// process's group.
    pub(crate) fn egrp(&self) -> Arc<crate::devenv::Egrp> {
        let node = LockNode::new();
        self.egrp.ilock(&node).clone()
    }

    /// Mirror its environment, as rfork without RFPROC does when
    /// it replaces the caller's group.
    pub(crate) fn set_egrp(&self, egrp: Arc<crate::devenv::Egrp>) {
        let node = LockNode::new();
        *self.egrp.ilock(&node) = egrp;
    }

    /// Its descriptors, as the process last mirrored them: what
    /// #d shows the current process, as dupgen reads up->fgrp,
    /// and what devproc's fd file lists.
    pub(crate) fn fds(&self) -> Arc<Fds> {
        let node = LockNode::new();
        self.fds.ilock(&node).clone()
    }

    /// Mirror its descriptors, as rfork without RFPROC does
    /// when it replaces the caller's table.
    pub(crate) fn set_fds(&self, fds: Arc<Fds>) {
        let node = LockNode::new();
        *self.fds.ilock(&node) = fds;
    }

    /// Its memory handle, as a device reaches it, or None until the
    /// process is made with one.
    pub(crate) fn address_space(&self) -> Option<Arc<dyn ProcMem>> {
        let node = LockNode::new();
        self.address_space.ilock(&node).clone()
    }

    /// Set its memory handle, as the process is made, after its
    /// address space exists.
    pub(crate) fn set_address_space(&self, mem: Arc<dyn ProcMem>) {
        let node = LockNode::new();
        *self.address_space.ilock(&node) = Some(mem);
    }

    /// Post a note to it, as Plan 9's postnote does, and return
    /// whether it was queued: false if its queue is full (NNOTE) or
    /// it has already exited.
    pub(crate) fn post_note(&self, msg: Vec<u8>) -> bool {
        if self.state() == State::Exited {
            return false;
        }
        let node = LockNode::new();
        let mut notes = self.notes.ilock(&node);
        if notes.len() >= NNOTE {
            return false;
        }
        notes.push_back(msg);
        true
    }

    /// Take its first pending note, as Plan 9's noted does, or None
    /// if it has none.
    pub(crate) fn take_note(&self) -> Option<Vec<u8>> {
        let node = LockNode::new();
        self.notes.ilock(&node).pop_front()
    }

    /// How many notes are pending on it, as Plan 9's p->nnote.
    #[cfg(test)]
    pub(crate) fn note_count(&self) -> usize {
        let node = LockNode::new();
        self.notes.ilock(&node).len()
    }

    /// Its note group id, as Plan 9's p->noteid.
    pub(crate) fn noteid(&self) -> u64 {
        let node = LockNode::new();
        *self.noteid.ilock(&node)
    }

    /// Set its note group id, as a noteid write does.
    pub(crate) fn set_noteid(&self, id: u64) {
        let node = LockNode::new();
        *self.noteid.ilock(&node) = id;
    }

    /// Whether it hangs on exit, as Plan 9's p->hang.
    #[cfg(test)]
    pub(crate) fn hang(&self) -> bool {
        let node = LockNode::new();
        *self.hang.ilock(&node)
    }

    /// Set whether it hangs on exit, as a ctl hang or nohang does.
    pub(crate) fn set_hang(&self, hang: bool) {
        let node = LockNode::new();
        *self.hang.ilock(&node) = hang;
    }

    /// Whether it is not to be swapped out, as Plan 9's p->noswap.
    #[cfg(test)]
    pub(crate) fn noswap(&self) -> bool {
        let node = LockNode::new();
        *self.noswap.ilock(&node)
    }

    /// Set whether it is not to be swapped out, as a ctl noswap does.
    pub(crate) fn set_noswap(&self, noswap: bool) {
        let node = LockNode::new();
        *self.noswap.ilock(&node) = noswap;
    }

    /// Whether its memory is private, as Plan 9's p->privatemem.
    pub(crate) fn privatemem(&self) -> bool {
        let node = LockNode::new();
        *self.privatemem.ilock(&node)
    }

    /// Set whether its memory is private, as a ctl private does.
    pub(crate) fn set_privatemem(&self, private: bool) {
        let node = LockNode::new();
        *self.privatemem.ilock(&node) = private;
    }

    /// Its mode, as Plan 9's p->procmode.
    pub(crate) fn procmode(&self) -> u32 {
        let node = LockNode::new();
        *self.procmode.ilock(&node)
    }

    /// Set its mode, as a wstat of one of its files does.
    pub(crate) fn set_procmode(&self, mode: u32) {
        let node = LockNode::new();
        *self.procmode.ilock(&node) = mode;
    }

    /// Its user, as Plan 9's p->user.
    pub(crate) fn user(&self) -> String {
        let node = LockNode::new();
        self.user.ilock(&node).clone()
    }

    /// Set its user, as a wstat of one of its files does.
    pub(crate) fn set_user(&self, user: String) {
        let node = LockNode::new();
        *self.user.ilock(&node) = user;
    }

    /// Its base priority, as Plan 9's p->basepri.
    pub(crate) fn basepri(&self) -> i64 {
        let node = LockNode::new();
        *self.basepri.ilock(&node)
    }

    /// Its priority, as Plan 9's p->priority.
    pub(crate) fn priority(&self) -> i64 {
        let node = LockNode::new();
        *self.priority.ilock(&node)
    }

    /// Set its base and current priority, as a ctl pri does.
    pub(crate) fn set_priority(&self, pri: i64) {
        let node = LockNode::new();
        *self.basepri.ilock(&node) = pri;
        *self.priority.ilock(&node) = pri;
    }

    /// Whether its priority is fixed, as Plan 9's p->fixedpri.
    #[cfg(test)]
    pub(crate) fn fixedpri(&self) -> bool {
        let node = LockNode::new();
        *self.fixedpri.ilock(&node)
    }

    /// Set whether its priority is fixed, as a ctl fixedpri does.
    pub(crate) fn set_fixedpri(&self, fixed: bool) {
        let node = LockNode::new();
        *self.fixedpri.ilock(&node) = fixed;
    }

    /// What its debugger asked it to do, as Plan 9's p->procctl, or
    /// None if nothing is pending.
    #[cfg(test)]
    pub(crate) fn procctl(&self) -> Option<ProcCtl> {
        let node = LockNode::new();
        *self.procctl.ilock(&node)
    }

    /// Set what its debugger asked it to do, as a ctl stop or start
    /// does.
    pub(crate) fn set_procctl(&self, ctl: Option<ProcCtl>) {
        let node = LockNode::new();
        *self.procctl.ilock(&node) = ctl;
    }

    /// Take what its debugger asked it to do, as the process does at
    /// its next syscall return, clearing it.
    pub(crate) fn take_procctl(&self) -> Option<ProcCtl> {
        let node = LockNode::new();
        self.procctl.ilock(&node).take()
    }

    /// Its debugger, as Plan 9's p->pdbg, or None if no debugger is
    /// waiting for it to stop.
    pub(crate) fn pdbg(&self) -> Option<Arc<ProcInfo>> {
        let node = LockNode::new();
        self.pdbg.ilock(&node).clone()
    }

    /// Set its debugger, as a procstopwait does.
    pub(crate) fn set_pdbg(&self, dbg: Option<Arc<ProcInfo>>) {
        let node = LockNode::new();
        *self.pdbg.ilock(&node) = dbg;
    }

    /// Where it sleeps while stopped, as Plan 9's p->stop.
    pub(crate) fn stop_rendez(&self) -> &Rendez {
        &self.stop
    }

    /// Where its debugger sleeps waiting for it to stop, as Plan 9's
    /// p->stopwait.
    pub(crate) fn stop_wait_rendez(&self) -> &Rendez {
        &self.stop_wait
    }

    /// Whether its debugger started it, as Plan 9's p->resume.
    pub(crate) fn resume(&self) -> bool {
        self.resume.load(Ordering::Relaxed)
    }

    /// Set whether its debugger started it, as a ctl start does.
    pub(crate) fn set_resume(&self, resume: bool) {
        self.resume.store(resume, Ordering::Relaxed);
    }

    /// Its debugger lock, as Plan 9's p->debug.  Take it before any
    /// field lock, never hold a field lock while taking it, and never
    /// hold it across a sleep.
    pub(crate) fn debug_lock(&self) -> &QLock {
        &self.debug
    }

    /// Whether its trace flag is on, as Plan 9's p->trace.
    pub(crate) fn trace(&self) -> bool {
        self.trace.load(Ordering::Relaxed)
    }

    /// Set whether its trace flag is on, as a ctl trace does.
    pub(crate) fn set_trace(&self, trace: bool) {
        self.trace.store(trace, Ordering::Relaxed);
    }

    /// Its text channel, as Plan 9's p->seg[TSEG].image->c, or None
    /// for a process loaded from an embedded image.
    pub(crate) fn text_chan(&self) -> Option<Arc<Chan>> {
        let node = LockNode::new();
        self.text_chan.ilock(&node).clone()
    }

    /// Set its text channel, as exec does.
    pub(crate) fn set_text_chan(&self, chan: Option<Arc<Chan>>) {
        let node = LockNode::new();
        *self.text_chan.ilock(&node) = chan;
    }

    /// Take its text channel, leaving None, as pexit does when it closes
    /// the executable's channel in the exiting process's context: the
    /// channel is dropped by the caller, outside this lock, so a device's
    /// close doesn't run with it held.
    pub(crate) fn take_text_chan(&self) -> Option<Arc<Chan>> {
        let node = LockNode::new();
        core::mem::take(&mut *self.text_chan.ilock(&node))
    }

    /// Its profile counters, as Plan 9's p->profile.
    pub(crate) fn profile(&self) -> Vec<u64> {
        let node = LockNode::new();
        self.profile.ilock(&node).clone()
    }

    /// Set its profile counters, as a ctl profile does.
    pub(crate) fn set_profile(&self, profile: Vec<u64>) {
        let node = LockNode::new();
        *self.profile.ilock(&node) = profile;
    }

    /// The CPU it's wired to, as Plan 9's p->wired: -1 unwired.
    #[cfg(test)]
    pub(crate) fn wired(&self) -> i32 {
        let node = LockNode::new();
        *self.wired.ilock(&node)
    }

    /// Set the CPU it's wired to, as a ctl wired does.
    pub(crate) fn set_wired(&self, cpu: i32) {
        let node = LockNode::new();
        *self.wired.ilock(&node) = cpu;
    }

    /// Its syscall trace, as Plan 9's p->syscalltrace.
    pub(crate) fn syscalltrace(&self) -> Vec<u8> {
        let node = LockNode::new();
        self.syscalltrace.ilock(&node).clone()
    }

    /// Set its syscall trace, as a traced syscall does.
    pub(crate) fn set_syscalltrace(&self, trace: Vec<u8>) {
        let node = LockNode::new();
        *self.syscalltrace.ilock(&node) = trace;
    }

    /// Whether its args were set by a ctl write, as Plan 9's
    /// p->setargs.
    pub(crate) fn setargs(&self) -> bool {
        let node = LockNode::new();
        *self.setargs.ilock(&node)
    }

    /// Set whether its args were set by a ctl write, as an args
    /// write does.
    pub(crate) fn set_setargs(&self, set: bool) {
        let node = LockNode::new();
        *self.setargs.ilock(&node) = set;
    }

    /// What its status reports instead of its state name, as Plan 9's
    /// p->psstate, or None to show the state name.
    pub(crate) fn psstate(&self) -> Option<String> {
        let node = LockNode::new();
        self.psstate.ilock(&node).clone()
    }

    /// Set what its status reports, as a procstopwait does for its
    /// debugger ("Stopwait"), and clear it when the wait is over.
    pub(crate) fn set_psstate(&self, state: Option<String>) {
        let node = LockNode::new();
        *self.psstate.ilock(&node) = state;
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
    fn make_info(pid: u64) -> Arc<ProcInfo> {
        ProcInfo::new(
            pid,
            Arc::new(Fds::empty()),
            Arc::new(Pgrp::new()),
            Arc::new(crate::devenv::Egrp::new()),
            Arc::new(WaitQueue::new()),
        )
    }

    #[test]
    fn registration_is_by_pid_and_slot() {
        let a = make_info(10);
        let b = make_info(20);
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
        let info = make_info(1);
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

    #[test]
    fn notes_queue_and_deliver_in_order() {
        let info = make_info(1);
        assert_eq!(info.note_count(), 0);
        assert!(info.post_note(b"sys: killed".to_vec()));
        assert!(info.post_note(b"second".to_vec()));
        assert_eq!(info.note_count(), 2);
        assert_eq!(info.take_note().as_deref(), Some(b"sys: killed".as_slice()));
        assert_eq!(info.take_note().as_deref(), Some(b"second".as_slice()));
        assert_eq!(info.take_note(), None);
        // The queue holds at most NNOTE.
        for _ in 0..NNOTE {
            assert!(info.post_note(b"n".to_vec()));
        }
        assert!(!info.post_note(b"one too many".to_vec()));
        assert_eq!(info.note_count(), NNOTE);
        // An exited process takes no notes.
        let dead = make_info(2);
        dead.set_state(State::Exited);
        assert!(!dead.post_note(b"late".to_vec()));
    }

    #[test]
    fn procctl_and_debug_state() {
        let info = make_info(1);
        assert_eq!(info.noteid(), 1, "noteid starts as its pid");
        info.set_noteid(7);
        assert_eq!(info.noteid(), 7);
        assert_eq!(info.basepri(), PRI_NORMAL);
        assert_eq!(info.priority(), PRI_NORMAL);
        info.set_priority(13);
        assert_eq!(info.basepri(), 13);
        assert_eq!(info.priority(), 13);
        assert!(!info.fixedpri());
        info.set_fixedpri(true);
        assert!(info.fixedpri());
        assert_eq!(info.procctl(), None);
        info.set_procctl(Some(ProcCtl::Stop));
        assert_eq!(info.procctl(), Some(ProcCtl::Stop));
        assert_eq!(info.take_procctl(), Some(ProcCtl::Stop));
        assert_eq!(info.procctl(), None, "taken, so cleared");
        assert_eq!(info.procmode(), 0o660);
        assert_eq!(info.wired(), -1, "unwired");
        info.set_wired(0);
        assert_eq!(info.wired(), 0);
        assert!(!info.trace());
        info.set_trace(true);
        assert!(info.trace());
        assert!(!info.hang());
        info.set_hang(true);
        assert!(info.hang());
        assert!(!info.privatemem());
        info.set_privatemem(true);
        assert!(info.privatemem());
        assert!(!info.setargs());
        info.set_setargs(true);
        assert!(info.setargs());
    }
}
