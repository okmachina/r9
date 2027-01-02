//! Processes, and the scheduler, after Plan 9's port/proc.c.  Every switch
//! goes through the scheduler's context: a process switches to it to yield
//! or exit, and schedule, running there, re-queues or reaps it, then picks the
//! next.  So a process is reaped off its own stack, and re-queued only once
//! its context is saved.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ptr;
use core::sync::atomic::{AtomicPtr, AtomicU64, Ordering};
use core::time::Duration;

use crate::chan::{Fds, NOPEN, OREAD, OWRITE};
use crate::dat::{
    KNAMELEN, MAXWAIT, Proc, ProcArch, QLock, QState, Rendez, State, WaitQueue, Waitmsg,
};
use crate::dev::{open_name, root};
use crate::error::{EBADARG, EINUSE, ENOCHILD, ENOVMEM, EPROCDIED};
use crate::irq;
use crate::mcslock::LockNode;
use crate::pagealloc::{PageAllocError, free_physpage};
use crate::pgrp::Pgrp;
use crate::proctab::{ProcCtl, ProcInfo};
use crate::segment::copy_segments;
use crate::timer::{self, Mode, Timer};
use sys::{RFCENVG, RFCFDG, RFCNAMEG, RFENVG, RFFDG, RFMEM, RFNAMEG, RFNOMNT, RFNOWAIT, RFPROC};

static NEXT_PID: AtomicU64 = AtomicU64::new(1);

/// How many ticks a process runs before it can be preempted: 100 ms, as Plan
/// 9's HZ/10.
const QUANTUM: u64 = timer::HZ / 10;

/// The current process, for code that isn't generic over the architecture,
/// such as a device: Plan 9's up, as far as such code needs it, and sleep
/// and wakeup.  Each architecture that runs processes registers
/// Current::of::<A>() with init_current, as it does its clock with
/// clock::init.
pub struct Current {
    /// The current process's pid, or None if there's no current process.
    pub pid: fn() -> Option<u64>,
    /// sleep, for the architecture.
    pub sleep: fn(&Rendez, &dyn Fn() -> bool),
    /// wakeup, for the architecture.
    pub wakeup: fn(&Rendez) -> bool,
    /// qlock's wait, for the architecture.
    pub qlock: fn(&QLock),
    /// qunlock's hand-over, for the architecture.
    pub qunlock: fn(&QLock),
}

impl Current {
    /// `A`'s current process, sleep and wakeup, and qlock and qunlock.
    pub const fn of<A: ProcArch>() -> Current {
        Current {
            pid: up_pid::<A>,
            sleep: sleep_dyn::<A>,
            wakeup: wakeup::<A>,
            qlock: qlock::<A>,
            qunlock: qunlock::<A>,
        }
    }
}

fn sleep_dyn<A: ProcArch>(r: &Rendez, cond: &dyn Fn() -> bool) {
    sleep::<A>(r, cond)
}

#[cfg(not(test))]
static CURRENT: AtomicPtr<Current> = AtomicPtr::new(ptr::null_mut());

// Tests run in parallel threads, so each registers its own.
#[cfg(test)]
std::thread_local! {
    static CURRENT: AtomicPtr<Current> = const { AtomicPtr::new(ptr::null_mut()) };
}

/// Register the architecture's current process.
pub fn init_current(current: &'static Current) {
    let current = ptr::from_ref(current).cast_mut();
    core::cfg_select! {
        test => CURRENT.with(|c| c.store(current, Ordering::Release)),
        _ => CURRENT.store(current, Ordering::Release),
    }
}

fn registered() -> Option<&'static Current> {
    let current = core::cfg_select! {
        test => CURRENT.with(|c| c.load(Ordering::Acquire)),
        _ => CURRENT.load(Ordering::Acquire),
    };
    // SAFETY: CURRENT is null, or was set from a &'static Current by
    // init_current.
    unsafe { current.as_ref() }
}

/// The current process's pid, or None if there's none, or the architecture
/// hasn't registered its current process.
pub fn current_pid() -> Option<u64> {
    registered().and_then(|c| (c.pid)())
}

impl Rendez {
    /// Sleep here until `cond` holds, as sleep, through the architecture's
    /// registered Current, for code that isn't generic over it.
    pub fn sleep(&self, cond: impl Fn() -> bool) {
        let current = registered().expect("Rendez::sleep: no current process registered");
        (current.sleep)(self, &cond)
    }

    /// Wake the process asleep here, if there is one, as wakeup, and return
    /// whether there was.  Without a registered Current, nothing can have
    /// slept through it.  It doesn't allocate, so it can be called from an
    /// interrupt handler.
    pub fn wakeup(&self) -> bool {
        registered().is_some_and(|current| (current.wakeup)(self))
    }
}

impl QLock {
    /// Take the lock, waiting for it if it's held, as Plan 9's qlock.  Only
    /// a waiter needs the architecture's registered Current.
    pub fn qlock(&self) {
        if !self.canqlock() {
            let current = registered().expect("QLock::qlock: no current process registered");
            (current.qlock)(self)
        }
    }

    /// Take the lock if it's free, and return whether it was, as Plan 9's
    /// canqlock.
    pub fn canqlock(&self) -> bool {
        let node = LockNode::new();
        let mut s = self.state.ilock(&node);
        !core::mem::replace(&mut s.locked, true)
    }

    /// Give the lock up, to the first process waiting for it if there is
    /// one, as Plan 9's qunlock.  Only handing it over needs the
    /// architecture's registered Current.
    pub fn qunlock(&self) {
        let node = LockNode::new();
        let mut s = self.state.ilock(&node);
        assert!(s.locked, "qunlock: the lock isn't held");
        if s.head.is_null() {
            s.locked = false;
            return;
        }
        // The lock is taken again to take the waiter off: on one CPU, only
        // the holder hands the lock over, so the waiter is still first.  SMP
        // would need it taken off under this lock instead.
        drop(s);
        let current = registered().expect("QLock::qunlock: a waiter with no Current registered");
        (current.qunlock)(self)
    }
}

fn up_pid<A: ProcArch>() -> Option<u64> {
    // SAFETY: up is null, or the running process, which is alive while it
    // runs.
    unsafe { A::up().as_ref() }.map(|p| p.pid)
}

/// Why newproc failed.
#[derive(Debug, PartialEq)]
pub enum NewprocError {
    AddressSpace(PageAllocError),
    KernelStack(PageAllocError),
}

/// Create a process.  When it's first run, it calls `start`, as Plan 9's
/// kproc runs a function in a new process.  `start` loads the process's
/// program and enters user mode, and returns only if that fails.  Before
/// it runs, the process's standard files are open: the console on 0, OREAD,
/// and on 1 and 2, OWRITE, as Plan 9's opencons, and its current
/// directory is the name space root.
pub fn newproc<A: ProcArch>(start: fn()) -> Result<Box<Proc<A>>, NewprocError> {
    newproc_inner(start, None)
}

/// Kernel-only bootstrap of a private device file. This is a local
/// kernel resource, not a new IPC mechanism or a userspace grant API.
/// The caller owns the device admission: the file must not be attached
/// through the global device table. The newly created process receives
/// it at descriptor 3, write-only, and no other newproc receives it.
pub fn newproc_with_private_writer<A: ProcArch>(
    start: fn(),
    dev: &'static dyn crate::dev::Dev,
    path: u64,
) -> Result<Box<Proc<A>>, NewprocError> {
    newproc_inner(
        start,
        Some(crate::chan::Chan::opened(
            dev,
            crate::chan::Qid { path, kind: crate::chan::QTFILE },
            OWRITE,
            0,
        )),
    )
}

fn newproc_inner<A: ProcArch>(
    start: fn(),
    private_writer: Option<Arc<crate::chan::Chan>>,
) -> Result<Box<Proc<A>>, NewprocError> {
    // A new process starts in a new, empty name space, as Plan 9's
    // newproc gives it a new pgrp.
    let pgrp = Arc::new(Pgrp::new());
    // The standard files, as Plan 9's opencons: the console on 0, OREAD,
    // and on 1 and 2, OWRITE.  They're opened as #c/cons, which names the
    // device whatever's bound on /dev.
    let mut fds = [const { None }; NOPEN];
    for (slot, mode) in fds.iter_mut().zip([OREAD, OWRITE, OWRITE]) {
        *slot = Some(open_name("#c/cons", mode, &pgrp, &root()).expect(
            "newproc: opening #c/cons can't fail: attach has nothing to fail \
             it, cons is in the table, and 0660's group bits grant both modes",
        ));
    }
    fds[3] = private_writer;
    // And a new, empty environment, as Plan 9's newproc gives it a
    // new egrp.
    alloc::<A>(
        Some(start),
        None,
        Arc::new(Fds::new(fds)),
        pgrp,
        Arc::new(crate::devenv::Egrp::new()),
        |kstack| A::new_context(proc_start::<A>, kstack),
    )
}

/// A new process, with the address space `pmmu` (a new empty one if
/// None; an RFMEM child's is its parent's, shared), a kernel stack, the
/// descriptors `fds`, the name space `pgrp`, the environment
/// `egrp`, and the start function
/// `start`, if any.  Its first context is the one `context` makes on
/// its kernel stack.
fn alloc<A: ProcArch>(
    start: Option<fn()>,
    pmmu: Option<Arc<A::Pmmu>>,
    fds: Arc<Fds>,
    pgrp: Arc<Pgrp>,
    egrp: Arc<crate::devenv::Egrp>,
    context: impl FnOnce(&A::KStack) -> A::Label,
) -> Result<Box<Proc<A>>, NewprocError> {
    let space = match pmmu {
        Some(space) => space,
        None => Arc::new(A::newpmmu().map_err(NewprocError::AddressSpace)?),
    };
    let kstack = match A::kstack_alloc() {
        Ok(kstack) => kstack,
        Err(err) => {
            // Relinquish this ownership reference: the space is
            // released only by whichever relinquish is last, so
            // a shared one still belongs to its other processes
            // unless they are detaching at the same moment, in
            // which case exactly one caller releases it.
            // Nothing has used a new one.
            if let Some(space) = crate::dat::relinquish_space(space) {
                // SAFETY: nothing has used the new address space.
                unsafe { A::release(space, |_| {}) };
            }
            return Err(NewprocError::KernelStack(err));
        }
    };
    let label = context(&kstack);
    let pid = NEXT_PID.fetch_add(1, Ordering::Relaxed);
    // Its table entry, with the descriptors, name space and wait
    // queue it was made with, and the state it starts in, so a device
    // can find it from here on.
    let info =
        ProcInfo::new(pid, fds.clone(), pgrp.clone(), egrp.clone(), Arc::new(WaitQueue::new()));
    crate::proctab::register(info.clone());
    let waitq = info.waitq.clone();
    let p = Box::new(Proc {
        pid,
        start,
        pmmu: Arc::new(crate::dat::PmmuSlot::new(space)),
        kstack,
        label,
        segments: Vec::new(),
        vm_regions: Vec::new(),
        bss: None,
        fds: Some(fds),
        pgrp,
        egrp,
        dot: Some(root()),
        exit_status: Vec::new(),
        errstr: [0; sys::ERRMAX],
        state: State::Ready,
        fp: A::Fp::default(),
        user_tp: 0,
        quantum_end: 0,
        next: ptr::null_mut(),
        qnext: ptr::null_mut(),
        sleep: Rendez::new(),
        timer: Timer::new(Mode::Relative(Duration::from_millis(1)), |_| {}),
        trend: ptr::null(),
        word_wake_reason: 0,
        word_timeout_expired: false,
        text: [0; KNAMELEN],
        waitq,
        parent: None,
        info,
    });
    // Its memory handle, for a device reaching it (its mem file), as
    // Plan 9's proc gives devproc the process's address space.  It
    // holds the process's own slot, so it tracks an exec and fails
    // closed once reaped, without owning the space itself.
    p.info.set_address_space(A::proc_mem(&p.pmmu));
    Ok(p)
}

/// Make `child` a child of `parent`: its exit goes to `parent`'s wait queue,
/// and counts as one of `parent`'s living children until then, as Plan 9's
/// rfork counts nchild.
pub(crate) fn adopt<A: ProcArch>(parent: &Proc<A>, child: &mut Proc<A>) {
    let node = LockNode::new();
    parent.waitq.state.ilock(&node).nchild += 1;
    child.parent = Some(parent.waitq.clone());
}

/// The name space a child gets for `flags`, as Plan 9's sysrfork:
/// RFNAMEG makes a new group with a copy of the parent's mounts;
/// RFCNAMEG, a new empty one; and neither, the parent's own group,
/// shared.  A new group inherits noattach, and RFNOMNT sets it.
/// RFNOMNT makes a new empty group that may not attach or mount —
/// the rfork(2) man page's "a new name space group with no mounts",
/// so a child with RFNOMNT starts with an empty mount table.  Plan
/// 9's code only sets noattach on the group the child ends up with,
/// which would leave it sharing the parent's mounts; r9 takes the
/// man page's reading.
fn child_namespace<A: ProcArch>(parent: &Proc<A>, flags: u32) -> Arc<Pgrp> {
    let pgrp = if flags & RFNAMEG != 0 {
        parent.pgrp.copy()
    } else if flags & (RFCNAMEG | RFNOMNT) != 0 {
        Pgrp::new()
    } else {
        return parent.pgrp.clone();
    };
    if parent.pgrp.noattach() || flags & RFNOMNT != 0 {
        pgrp.set_noattach();
    }
    Arc::new(pgrp)
}

/// The environment a child gets for `flags`, as Plan 9's
/// sysrfork: RFENVG makes a new group with a copy of the
/// parent's variables, as envcpy does; RFCENVG, a new empty
/// one; and neither, the parent's own group, shared.
fn child_env<A: ProcArch>(parent: &Proc<A>, flags: u32) -> Arc<crate::devenv::Egrp> {
    if flags & RFENVG != 0 {
        Arc::new(parent.egrp.copy())
    } else if flags & RFCENVG != 0 {
        Arc::new(crate::devenv::Egrp::new())
    } else {
        parent.egrp.clone()
    }
}

/// Whether the current process may change its address space's layout:
/// its mappings, its segments/vm regions/bss metadata, or copy them
/// into a forked child.  While an RFMEM sibling shares the space
/// (more than one strong reference to it; the only clones are
/// siblings'), each process holds its own snapshot of that metadata,
/// so a layout change by one would leave the others describing
/// ranges that are unmapped, freed or differently owned.  Fail
/// closed with EINUSE until the last sibling execs or exits, when
/// the layout is the survivor's alone again.  Writing the memory
/// itself, another RFMEM child, and exec (which detaches) are not
/// layout changes and stay allowed.
pub(crate) fn check_layout_mutable<A: ProcArch>() -> crate::Result<()> {
    let up = A::up();
    assert!(!up.is_null(), "check_layout_mutable: no current process");
    // SAFETY: up is the running process, and only its own syscalls, one
    // at a time, replace its address space.
    if unsafe { &(*up).pmmu }.is_shared() {
        return Err(EINUSE);
    }
    Ok(())
}

/// rfork(flags), as Plan 9's sysrfork: with RFPROC, start a child that
/// returns from this call with 0, and return its pid; without, change the
/// current process.  RFFDG gives the child a copy of the descriptors, sharing
/// their channels; RFCFDG, none; and neither, the parent's own table, shared.
/// Without RFPROC, the same flags replace the current process's table.
/// RFNAMEG gives the child a new name space with a copy of the parent's
/// mounts; RFCNAMEG, a new empty one; RFNOMNT, a new empty one that may not
/// attach or mount; and none of them, the parent's own name space, shared.
/// Without RFPROC, RFNAMEG and RFCNAMEG replace the current process's name
/// space the same way, and RFNOMNT only sets noattach on its own group, as
/// Plan 9's code does.  RFENVG gives the child a copy of the
/// parent's environment; RFCENVG, a new empty one; and neither, the
/// parent's own group, shared.  Without RFPROC, the same flags
/// replace the current process's environment the same way.  The child
/// inherits a clone of the parent's current directory, as Plan 9's
/// rfork copies up->dot, and the two are independent from then on;
/// without RFPROC the current directory is unchanged.  RFREND and
/// RFNOTEG separate groups r9 doesn't have yet, so they're accepted.
/// RFMEM shares the parent's address space itself — the same
/// page-table root, reference-counted — so every mapping is common
/// and a write by either process is the other's.  The child's
/// segments, vm regions and bss are snapshots of the parent's
/// metadata, so while the space is shared its layout is immutable:
/// brk, vm-region reserve/commit/decommit/release and an ordinary
/// copy-fork from any sibling fail with EINUSE (see
/// `check_layout_mutable`), rather than leaving a sibling holding
/// stale ranges over unmapped or freed pages.  Another RFMEM child
/// is still allowed, as its snapshot is of that same immutable
/// layout, and exec detaches the exec'ing process into a space of
/// its own.  Without RFMEM the child's memory is a copy of the
/// parent's, made now.  Either way its FP state and thread pointer
/// are the parent's at the call, so a thread gives itself a
/// distinct stack and thread pointer before doing anything that
/// would disturb the parent's.
pub fn rfork<A: ProcArch>(flags: u32) -> crate::Result<u64> {
    let both = |a, b| flags & (a | b) == a | b;
    if both(RFFDG, RFCFDG) || both(RFNAMEG, RFCNAMEG) || both(RFENVG, RFCENVG) {
        return Err(EBADARG);
    }
    if flags & RFPROC == 0 && flags & (RFMEM | RFNOWAIT) != 0 {
        return Err(EBADARG);
    }
    let up = A::up();
    assert!(!up.is_null(), "rfork: no current process");
    // SAFETY: up is the running process, and only its own syscalls, one at a
    // time, change it.
    let parent = unsafe { &mut *up };
    let fds = if flags & RFFDG != 0 {
        Arc::new(parent.fds().copy())
    } else if flags & RFCFDG != 0 {
        Arc::new(Fds::empty())
    } else {
        parent.fds().clone()
    };
    if flags & RFPROC == 0 {
        parent.info.set_fds(fds.clone());
        parent.fds = Some(fds);
        if flags & (RFNAMEG | RFCNAMEG) != 0 {
            parent.pgrp = child_namespace(parent, flags);
        }
        if flags & RFNOMNT != 0 {
            parent.pgrp.set_noattach();
        }
        if flags & (RFENVG | RFCENVG) != 0 {
            parent.egrp = child_env(parent, flags);
            parent.info.set_egrp(parent.egrp.clone());
        }
        return Ok(0);
    }
    // An ordinary copy-fork reads this process's segment metadata to
    // copy its pages; while the space is shared that metadata is a
    // snapshot a sibling's layout could have diverged from, so it
    // fails closed like every other layout operation.  An RFMEM
    // child copies no pages and snapshots the immutable layout.
    if flags & RFMEM == 0 {
        check_layout_mutable::<A>()?;
    }
    let mut regions = Vec::new();
    regions.try_reserve_exact(parent.vm_regions.len()).map_err(|_| ENOVMEM)?;
    regions.extend_from_slice(&parent.vm_regions);
    let mut segments = Vec::new();
    segments.try_reserve_exact(parent.segments.len()).map_err(|_| ENOVMEM)?;
    segments.extend_from_slice(&parent.segments);
    let mut mirror = Vec::new();
    mirror.try_reserve_exact(segments.len()).map_err(|_| ENOVMEM)?;
    mirror.extend_from_slice(&segments);
    let pgrp = child_namespace(parent, flags);
    let egrp = child_env(parent, flags);
    let shared =
        (flags & RFMEM != 0).then(|| parent.pmmu.share().expect("a living parent's space"));
    let mut child =
        alloc::<A>(None, shared, fds, pgrp, egrp, |kstack| A::fork_context(&parent.kstack, kstack))
            .map_err(|_| ENOVMEM)?;
    if flags & RFMEM == 0
        && let Err(err) = parent
            .pmmu
            .with(|parent_space| {
                child.pmmu.with(|child_space| {
                    copy_segments::<A>(&parent.segments, parent.bss, parent_space, child_space)
                })
            })
            .flatten()
            .expect("living processes' spaces")
    {
        // SAFETY: the child has never run, and its address space isn't
        // switched in.
        unsafe { reap(*child) };
        return Err(err);
    }
    child.dot = Some(parent.dot().clone());
    child.segments = segments;
    child.vm_regions = regions;
    child.info.set_segments(mirror);
    child.bss = parent.bss;
    child.info.set_bss(parent.bss);
    child.text = parent.text;
    A::fp_save(&mut child.fp);
    child.user_tp = A::user_tp_read();
    if flags & RFNOWAIT == 0 {
        adopt(parent, &mut child);
    }
    let pid = child.pid;
    ready(child);
    Ok(pid)
}

/// Queue `p` to run.
pub fn ready<A: ProcArch>(mut p: Box<Proc<A>>) {
    p.set_state(State::Ready);
    let node = LockNode::new();
    A::run_queue().ilock(&node).push(p);
}

/// Run ready processes until none is ready or asleep, or until the process
/// `stop` exits, in the caller's context, which becomes this CPU's scheduler
/// context, and return each one's pid and exit status, in the order they
/// exited.  With nothing ready but something asleep, wait for the interrupt
/// that wakes it.  A process that outlives the one waited for — a server a
/// shell started in the background — doesn't hold the wait up: stopping at
/// its exit is how a program is run to completion without waiting for
/// every process in the system.
pub fn schedule<A: ProcArch>(stop: Option<u64>) -> Vec<(u64, Vec<u8>)> {
    let mut exits = Vec::new();
    loop {
        // A process switches back from inside an exception, which masks
        // IRQs, so save this context's state, and restore it only once the
        // process is re-queued or handed to its Rendez: an IRQ in between
        // could wake a process the scheduler still holds.  Checking for work
        // and waiting with IRQs masked means a wakeup between the two isn't
        // lost.
        let saved = irq::mask();
        let node = LockNode::new();
        let mut q = A::run_queue().ilock(&node);
        let (next, asleep) = (q.pop(), q.asleep);
        drop(q);
        let Some(p) = next else {
            if asleep == 0 {
                irq::restore(saved);
                return exits;
            }
            A::idle();
            irq::restore(saved);
            continue;
        };
        let exited = dispatch(p);
        irq::restore(saved);
        // Reaping a whole address space can take a while, and an exited
        // process is on no Rendez, so it's done with IRQs unmasked.
        if let Some(p) = exited {
            let pid = p.pid;
            // SAFETY: p has exited, so nothing runs on its stack or in its
            // address space.
            exits.push((pid, unsafe { reap(*p) }));
            if stop == Some(pid) {
                return exits;
            }
        }
    }
}

/// Run `p` until it switches back, then re-queue it, or hand it to the
/// Rendez it sleeps on, or return it if it exited.
fn dispatch<A: ProcArch>(mut p: Box<Proc<A>>) -> Option<Box<Proc<A>>> {
    p.set_state(State::Running);
    p.quantum_end = timer::ticks() + QUANTUM;
    // SAFETY: nothing here refers to memory through the address space being
    // replaced.
    p.pmmu.with(|space| unsafe { A::switch(space) }).expect("a living process's space");
    // The kernel doesn't use the FP/SIMD registers, so they hold a process's
    // own until the scheduler loads the next one's.
    A::fp_restore(&p.fp);
    A::user_tp_write(p.user_tp);
    // While it runs, the process is reached only through up, so the Box gives
    // way to its raw pointer until it switches back.
    let up = Box::into_raw(p);
    A::set_up(up);
    // SAFETY: the scheduler context is this CPU's, and up's label was made by
    // new_context or saved by swtch.
    unsafe { A::swtch(A::sched(), &raw const (*up).label) };
    A::set_up(ptr::null_mut());
    // SAFETY: up is from Box::into_raw, and the process has switched back, so
    // nothing else refers to it.
    let mut p = unsafe { Box::from_raw(up) };
    if p.state != State::Exited {
        A::fp_save(&mut p.fp);
        p.user_tp = A::user_tp_read();
    }
    // No user context is active on the scheduler.
    A::user_tp_write(0);
    match p.state {
        State::Running => ready(p),
        State::Sleeping | State::Queueing | State::Stopped => {
            // The Rendez it sleeps on, or the QLock it waits for, or
            // the stop it is held on, already holds its pointer, and
            // owns it from here.
            let node = LockNode::new();
            A::run_queue().ilock(&node).asleep += 1;
            Box::leak(p);
        }
        State::Exited => return Some(p),
        State::Ready => panic!("schedule: process {} came back ready", p.pid),
    }
    None
}

/// Run `p` until it exits, and return its exit status.  Nothing else may be
/// ready, so only `p` runs; a process it leaves behind asleep — a server it
/// started in the background — doesn't hold the return up.
pub fn run<A: ProcArch>(p: Box<Proc<A>>) -> Vec<u8> {
    let node = LockNode::new();
    assert!(A::run_queue().ilock(&node).is_empty(), "run: other processes are ready");
    let pid = p.pid;
    ready(p);
    let exits = schedule::<A>(Some(pid));
    exits.into_iter().find(|&(p, _)| p == pid).map(|(_, status)| status).expect("run: no exit")
}

/// Give up the CPU, staying ready, as Plan 9's sched does for a running
/// process.
pub fn yield_now<A: ProcArch>() {
    let up = A::up();
    assert!(!up.is_null(), "yield_now: no current process");
    // SAFETY: up is the running process, set by schedule, which resumes it
    // here.
    unsafe { A::swtch(&mut (*up).label, A::sched()) };
}

/// Sleep on `r` until `cond` holds, as Plan 9's sleep.  `cond` is checked
/// with `r` locked, so a wakeup after it's made true can't be missed, and
/// again each time the process is woken.  IRQs stay masked until the process
/// is back in the scheduler, which takes ownership of it before anything can
/// wake it.
pub fn sleep<A: ProcArch>(r: &Rendez, cond: impl Fn() -> bool) {
    sleep_as::<A>(r, State::Sleeping, cond)
}

/// Sleep on `r` until `cond` holds, in `state`, as `sleep` does in
/// Sleeping.  A stopped process sleeps in Stopped, as Plan 9's
/// procstop puts it in Stopped while its debugger holds it.
fn sleep_as<A: ProcArch>(r: &Rendez, state: State, cond: impl Fn() -> bool) {
    assert!(!irq::in_interrupt(), "sleep in interrupt context");
    irq::masked(|| {
        loop {
            let node = LockNode::new();
            let mut sleeper = r.sleeper.ilock(&node);
            if cond() {
                return;
            }
            assert!(sleeper.is_null(), "sleep: another process is asleep here");
            let up = A::up();
            assert!(!up.is_null(), "sleep: no current process");
            // SAFETY: up is the running process, set by schedule, which
            // resumes it here once it's woken.  It's marked asleep before
            // it's published on r, so a wakeup never sees it running.
            unsafe { (*up).set_state(state) };
            *sleeper = up.cast();
            drop(sleeper);
            // SAFETY: as above.
            unsafe { A::swtch(&mut (*up).label, A::sched()) };
        }
    })
}

/// Wake the process asleep on `r`, if there is one, as Plan 9's wakeup, and
/// return whether there was.  It doesn't allocate, so it can be called from
/// an interrupt handler.
pub fn wakeup<A: ProcArch>(r: &Rendez) -> bool {
    let node = LockNode::new();
    let p = core::mem::replace(&mut *r.sleeper.ilock(&node), ptr::null_mut());
    if p.is_null() {
        return false;
    }
    // SAFETY: the Rendez owned p, a Proc<A> from Box::into_raw, as sleep
    // stored it, and has just given it up.
    unsafe { awaken::<A>(p.cast()) };
    true
}

/// Make `p`, asleep or waiting for a QLock, ready.
///
/// # Safety
///
/// `p` is a Proc<A> from Box::into_raw, which the Rendez or QLock that owned
/// it has given up.
pub(crate) unsafe fn awaken<A: ProcArch>(p: *mut Proc<A>) {
    // SAFETY: the caller's guarantee.
    let mut p = unsafe { Box::from_raw(p) };
    p.set_state(State::Ready);
    let node = LockNode::new();
    let mut q = A::run_queue().ilock(&node);
    // The scheduler counted p before it unmasked IRQs, and on one CPU nothing
    // can wake p before that.  SMP would need the Rendez's or QLock's lock
    // held across the switch instead.
    q.asleep -= 1;
    q.push(p);
}

/// Wait for `q`, held by another process, as Plan 9's qlock: queued, last,
/// unless it was given up first.  The process wakes holding it, as qunlock
/// hands it over.  IRQs stay masked until the process is back in the
/// scheduler, which takes ownership of it before anything can hand it the
/// lock, as in sleep.
pub(crate) fn qlock<A: ProcArch>(q: &QLock) {
    assert!(!irq::in_interrupt(), "qlock in interrupt context");
    irq::masked(|| {
        let node = LockNode::new();
        let mut s = q.state.ilock(&node);
        if !s.locked {
            s.locked = true;
            return;
        }
        let up = A::up();
        assert!(!up.is_null(), "qlock: no current process");
        // SAFETY: up is the running process, set by schedule, which resumes
        // it here once it's handed the lock.  It's marked waiting before
        // it's published on q, so a qunlock never sees it running.
        unsafe {
            (*up).set_state(State::Queueing);
            enqueue(&mut s, up);
        }
        drop(s);
        // SAFETY: as above.
        unsafe { A::swtch(&mut (*up).label, A::sched()) };
    })
}

/// Put `p` last on `s`'s queue.
///
/// # Safety
///
/// `p` is a Proc<A> from Box::into_raw, on no other queue, and so are the
/// processes queued on `s`.
unsafe fn enqueue<A: ProcArch>(s: &mut QState, p: *mut Proc<A>) {
    // SAFETY: the caller's guarantee.
    unsafe {
        (*p).qnext = ptr::null_mut();
        match s.tail.cast::<Proc<A>>() {
            tail if tail.is_null() => s.head = p.cast(),
            tail => (*tail).qnext = p,
        }
    }
    s.tail = p.cast();
}

/// Hand `q` to the first process waiting for it, as Plan 9's qunlock, or if
/// none is, give it up.
pub(crate) fn qunlock<A: ProcArch>(q: &QLock) {
    let node = LockNode::new();
    let mut s = q.state.ilock(&node);
    let p = s.head.cast::<Proc<A>>();
    if p.is_null() {
        s.locked = false;
        return;
    }
    // SAFETY: the queued processes are Proc<A>s from Box::into_raw, which q
    // owns, as qlock queued them.
    s.head = unsafe { (*p).qnext }.cast();
    if s.head.is_null() {
        s.tail = ptr::null_mut();
    }
    drop(s);
    // SAFETY: q owned p, and has just given it up.
    unsafe { awaken::<A>(p) };
}

/// Sleep on `r` until `cond` holds or `d` has passed, as Plan 9's tsleep:
/// the process's own timer wakes it at the deadline.  A process can't exit
/// while it's here, so the timer is always removed before it's reaped.
pub fn tsleep<A: ProcArch>(r: &Rendez, cond: impl Fn() -> bool, d: Duration) {
    try_tsleep::<A>(r, cond, d).expect("kernel sleep deadline is outside the clock range");
}

/// The fallible relative variant for a duration supplied by userspace.
pub fn try_tsleep<A: ProcArch>(
    r: &Rendez,
    cond: impl Fn() -> bool,
    d: Duration,
) -> crate::Result<()> {
    sleep_with_timer::<A>(r, cond, Mode::Relative(d))
}

/// Wait until an already-validated absolute deadline, or the condition.
/// A deadline that has passed between the scan and the arm returns promptly.
pub fn tsleep_until<A: ProcArch>(
    r: &Rendez,
    cond: impl Fn() -> bool,
    deadline: u64,
) -> crate::Result<()> {
    if crate::clock::now().ok_or(crate::error::ENOTSUP)? >= deadline {
        return Ok(());
    }
    sleep_with_timer::<A>(r, cond, Mode::Absolute(deadline))
}

fn sleep_with_timer<A: ProcArch>(
    r: &Rendez,
    cond: impl Fn() -> bool,
    mode: Mode,
) -> crate::Result<()> {
    let up = A::up();
    assert!(!up.is_null(), "tsleep: no current process");
    // SAFETY: up is the running process, set by schedule, which resumes it
    // here.  trend and timer are the process's own: while trend is set, the
    // process is asleep, and only its own timer's twakeup touches them.
    unsafe {
        (*up).trend = r;
        (*up).timer = Timer::with_arg(mode, twakeup::<A>, up as *mut ());
        // SAFETY: the process can't exit before the timer's removed, so the
        // timer is removed before up is freed.
        if let Err(err) = timer::add_unowned(&(*up).timer) {
            (*up).trend = ptr::null();
            return Err(err);
        }
        // SAFETY: as above.
        sleep::<A>(r, || (*up).trend.is_null() || cond());
        timer::remove(&(*up).timer);
        // The timer can no longer dereference the caller's Rendez.
        (*up).trend = ptr::null();
    }
    Ok(())
}

/// Wake the process the timer `arg` is set to wake, as Plan 9's twakeup:
/// clear its trend, so its sleep's condition holds, then wake it.  Runs in
/// interrupt context, when the timer fires.
pub(crate) fn twakeup<A: ProcArch>(arg: *mut ()) {
    // SAFETY: arg is the process its own tsleep set, and while its trend is
    // set it's asleep, so it's alive, and only its own timer reads and
    // clears its trend.
    unsafe {
        let up = arg as *mut Proc<A>;
        let trend = (*up).trend;
        (*up).trend = ptr::null();
        if !trend.is_null() {
            wakeup::<A>(&*trend);
        }
    }
}

/// Whether the running process has used its quantum while another is ready,
/// as Plan 9's hzsched decides.
pub fn preempt_due<A: ProcArch>() -> bool {
    let up = A::up();
    // SAFETY: up is null or the running process, set by schedule.
    let Some(up) = (unsafe { up.as_ref() }) else {
        return false;
    };
    let node = LockNode::new();
    timer::ticks() >= up.quantum_end && !A::run_queue().ilock(&node).is_empty()
}

/// Close the current process's files, its text channel and its
/// current directory, as Plan 9's pexit closes the fd group, the
/// text image and up->dot.  A device close may
/// block — a mount's clunk is an RPC — so it has to happen here, in the
/// exiting process's context: the table and the text channel are dropped
/// with the process in reap, where there is no current process to sleep
/// as, and the first program exec'd from a mount and exited panics the
/// kernel there.
fn close_on_exit<A: ProcArch>(up: &mut Proc<A>) {
    // Its text channel: the executable it was loaded from, kept for its
    // text file.  Drop it outside the lock that guards it, so a blocking
    // close doesn't run with it held.
    drop(up.info.take_text_chan());
    // Its current directory: unopened, but a directory on a mounted
    // tree all the same, so dropping the last reference clunks its
    // fid, an RPC that may block, here rather than in reap.
    drop(up.dot.take());
    // Its descriptors: the table is shared through an Arc when one
    // rforks without RFFDG, and the last to let it go closes its files.
    // This process and its table entry are the only holders when the
    // count is at most 2 — one, when it replaced its table without
    // forking — so this is the last let-go; otherwise the table lives
    // on for the process that shares it, and that process closes it
    // when it exits.
    if let Some(fds) = up.fds.take()
        && Arc::strong_count(&fds) <= 2
    {
        fds.close();
    }
}

/// Exit the current process with `status`, switching back to the scheduler
/// context, which reaps it.  As Plan 9's pexit does, its files are closed,
/// then its parent, if it has one, is told.
pub fn pexit<A: ProcArch>(status: &[u8]) -> ! {
    let up = A::up();
    assert!(!up.is_null(), "pexit: no current process");
    // SAFETY: up is the running process, set by schedule.
    unsafe {
        // Release a debugger waiting for it to stop, as Plan 9's pexit
        // does: wake it from the stop wait, so its procstopwait returns
        // Eprocdied instead of hanging, and clear the debugger.
        if (*up).info.pdbg().is_some() {
            (*up).info.stop_wait_rendez().wakeup();
            (*up).info.set_pdbg(None);
        }
        close_on_exit::<A>(&mut *up);
        tell_parent::<A>(&*up, status);
        (*up).exit_status = status.to_vec();
        (*up).set_state(State::Exited);
        A::swtch(&mut (*up).label, A::sched());
    }
    unreachable!("pexit: an exited process was resumed")
}

/// Tell `p`'s parent that `p` has exited with `status`, as Plan 9's pexit:
/// unless the parent has exited too, it has one living child fewer, and,
/// unless it already holds MAXWAIT, `p`'s exit goes on the front of its wait
/// queue, newest first, and wakes it.  The message is empty for success,
/// else `p`'s text, pid and status, truncated to ERRMAX - 1 bytes.  And
/// `p`'s own children's exits are no longer queued, as `p` won't wait for
/// them.
fn tell_parent<A: ProcArch>(p: &Proc<A>, status: &[u8]) {
    let node = LockNode::new();
    p.waitq.state.ilock(&node).alive = false;
    let Some(parent) = &p.parent else {
        return;
    };
    let mut msg = Vec::new();
    if !status.is_empty() {
        let text = p.text.split(|&b| b == 0).next().unwrap_or_default();
        msg.extend_from_slice(text);
        msg.extend_from_slice(alloc::format!(" {}: ", p.pid).as_bytes());
        msg.extend_from_slice(status);
        // As snprint does, cut it to fit ERRMAX with its NUL, but not in the
        // middle of a UTF-8 character: back up over its continuation bytes.
        if msg.len() > sys::ERRMAX - 1 {
            let mut cut = sys::ERRMAX - 1;
            while cut > 0 && msg[cut] & 0xc0 == 0x80 {
                cut -= 1;
            }
            msg.truncate(cut);
        }
    }
    let mut state = parent.state.ilock(&node);
    if !state.alive {
        return;
    }
    state.nchild -= 1;
    if state.exits.len() < MAXWAIT {
        state.exits.push_front(Waitmsg { pid: p.pid, msg });
        drop(state);
        wakeup::<A>(&parent.waitr);
    }
}

/// Wait for one of the current process's children to exit, and return its
/// exit, as Plan 9's pwait: the newest first.  A second waiter is Einuse, as
/// pwait's canqlock, and a process with no living children and no exits
/// queued is Enochild.
pub fn pwait<A: ProcArch>() -> crate::Result<Waitmsg> {
    let up = A::up();
    assert!(!up.is_null(), "pwait: no current process");
    // SAFETY: up is the running process, set by schedule, and its wait queue
    // lives as long as it does.
    let q = unsafe { &*(*up).waitq };
    wait_on(q)
}

/// Wait for one of the children whose exits `q` holds, and return its
/// exit, as pwait does for the current process's own: the newest first.
/// A second waiter is Einuse, and no living children and no exits queued
/// is Enochild.  It sleeps through the registered Current, so a device
/// can wait on another process's children too, as devproc's wait file
/// does.  The waiter is the current process, whatever process's
/// children it waits for.
pub(crate) fn wait_on(q: &WaitQueue) -> crate::Result<Waitmsg> {
    if !q.qwaitr.canqlock() {
        return Err(EINUSE);
    }
    {
        let node = LockNode::new();
        let state = q.state.ilock(&node);
        if state.nchild == 0 && state.exits.is_empty() {
            drop(state);
            q.qwaitr.qunlock();
            return Err(ENOCHILD);
        }
    }
    // An exit already queued is taken without sleeping, as sleep does
    // when its condition holds, so no current process need be
    // registered.  Otherwise the sleep re-checks the condition before
    // it publishes the sleeper, so an exit queued in between is seen.
    let node = LockNode::new();
    if let Some(w) = q.state.ilock(&node).exits.pop_front() {
        q.qwaitr.qunlock();
        return Ok(w);
    }
    q.waitr.sleep(|| {
        let node = LockNode::new();
        !q.state.ilock(&node).exits.is_empty()
    });
    let node = LockNode::new();
    let w = q.state.ilock(&node).exits.pop_front().expect("wait_on: woken with no exit queued");
    q.qwaitr.qunlock();
    Ok(w)
}

/// Stop the current process until its debugger starts it, as Plan 9's
/// procstop does when a process's procctl is Stop, Trace or
/// TraceSyscall.  The state is set to Stopped before its debugger is
/// woken, so the debugger, which waits for the state, can't miss it;
/// then the process sleeps on its stop until its debugger sets resume.
/// Its debugger is woken and released here, as Plan 9's procstop
/// wakes p->pdbg and clears it: the debugger is no longer waiting.
/// On waking it clears resume and returns, and its caller re-checks
/// what it was asked to do.
pub(crate) fn stop_self<A: ProcArch>() {
    let up = A::up();
    assert!(!up.is_null(), "stop_self: no current process");
    // SAFETY: up is the running process, set by schedule.
    let info = unsafe { (*up).info.clone() };
    unsafe { (*up).set_state(State::Stopped) };
    info.stop_wait_rendez().wakeup();
    info.set_pdbg(None);
    sleep_as::<A>(info.stop_rendez(), State::Stopped, || info.resume());
    info.set_resume(false);
}

/// Wait for `target` to stop, as Plan 9's procstopwait does.  `ctl` is
/// the procctl to set on it (Stop, Trace or TraceSyscall), or None to
/// only wait for it to stop.  The debugger is `dbg`, the process
/// waiting: it is recorded as the target's pdbg, and only one debugger
/// may wait at a time, so a second returns Einuse.  A target that is
/// already stopped returns at once, without setting pdbg or procctl.
/// Returns Eprocdied if the target died or was reaped while waiting.
/// The debugger's debug lock on the target is the caller's to hold
/// across this, and to drop before sleeping, as Plan 9 drops p->debug
/// in procstopwait: this takes and releases no lock itself.  The
/// target's pdbg is released when it stops (by stop_self) or dies (by
/// pexit), so a later stop can wait again.  While waiting, the
/// debugger's status reads "Stopwait", as Plan 9's does.
pub(crate) fn procstopwait(
    dbg: &Arc<ProcInfo>,
    target: &Arc<ProcInfo>,
    ctl: Option<ProcCtl>,
) -> Result<(), &'static str> {
    if target.pdbg().is_some() {
        return Err(EINUSE);
    }
    if target.state() == State::Stopped {
        return Ok(());
    }
    if target.state() == State::Exited || crate::proctab::by_pid(target.pid).is_none() {
        return Err(EPROCDIED);
    }
    if let Some(ctl) = ctl {
        target.set_procctl(Some(ctl));
    }
    target.set_pdbg(Some(dbg.clone()));
    dbg.set_psstate(Some("Stopwait".into()));
    target.stop_wait_rendez().sleep(|| {
        target.state() == State::Stopped
            || target.state() == State::Exited
            || crate::proctab::by_pid(target.pid).is_none()
    });
    dbg.set_psstate(None);
    if target.state() == State::Stopped {
        return Ok(());
    }
    target.set_pdbg(None);
    Err(EPROCDIED)
}

/// Start a stopped `target`, as Plan 9's ready does for a stopped
/// process: set resume, then wake it from its stop, so it continues
/// from where it stopped.  Resume is set before the wakeup, so a
/// process that hasn't slept yet sees it and returns at once.  The
/// target's pdbg is cleared: the debugger is done with it.
pub(crate) fn start_stopped(target: &Arc<ProcInfo>) {
    target.set_resume(true);
    target.stop_rendez().wakeup();
    target.set_pdbg(None);
}

/// Deliver what a debugger, a kill, or a note asked of the current
/// process, at its syscall return, as Plan 9's noted does.  A procctl
/// Stop, Trace or TraceSyscall stops it until its debugger starts it;
/// a procctl Exit, a kill, or a pending note exits it, with the note's
/// text as its status (or "sys: killed"); anything else returns, and
/// the syscall's result is returned to user mode.  `nr` and `args` are
/// the syscall just made, recorded as its syscall trace when it stops
/// for TraceSyscall.  A stop is re-checked on waking, so a kill or a
/// note that arrived while it was stopped is delivered then.
pub(crate) fn deliver<A: ProcArch>(nr: u64, args: [u64; 6]) {
    loop {
        let up = A::up();
        // SAFETY: up is null, or the running process, set by schedule.
        let Some(p) = (unsafe { up.as_ref() }) else {
            return;
        };
        match p.info.take_procctl() {
            Some(ProcCtl::Stop) | Some(ProcCtl::Trace) => {
                stop_self::<A>();
                continue;
            }
            Some(ProcCtl::TraceSyscall) => {
                p.info.set_syscalltrace(
                    alloc::format!(
                        "{nr} {:#x} {:#x} {:#x} {:#x} {:#x} {:#x}",
                        args[0],
                        args[1],
                        args[2],
                        args[3],
                        args[4],
                        args[5]
                    )
                    .into_bytes(),
                );
                stop_self::<A>();
                continue;
            }
            Some(ProcCtl::Exit) => {
                pexit::<A>(b"sys: killed");
            }
            None => {}
        }
        if p.info.kill_requested() {
            pexit::<A>(b"sys: killed");
        }
        if let Some(note) = p.info.take_note() {
            pexit::<A>(&note);
        }
        return;
    }
}

/// The first context of every process, in its address space: run its start
/// function.
extern "C" fn proc_start<A: ProcArch>() -> ! {
    // SAFETY: schedule set up before switching here.
    let start = unsafe { (*A::up()).start }.expect("proc_start: a process with no start function");
    start();
    pexit::<A>(b"start returned")
}

/// Free everything an exited process holds, and return its exit status.
/// Its address space and every page in it are freed only if no RFMEM
/// sibling still shares them.  It leaves the process table, so its
/// pid names nothing from here on.
///
/// # Safety
///
/// Nothing may still run on `p`'s kernel stack, or refer to memory through its
/// address space.
pub(crate) unsafe fn reap<A: ProcArch>(p: Proc<A>) -> Vec<u8> {
    let Proc { pid, pmmu, kstack, exit_status, .. } = p;
    crate::proctab::unregister(pid);
    // Clear the slot first: any mem handle still naming this
    // process fails closed from here, never reaching the space
    // being released or a sibling's.
    let space = pmmu.clear();
    // SAFETY: the caller guarantees nothing uses the address space or the
    // stack.
    unsafe {
        if let Some(space) = space
            && let Some(space) = crate::dat::relinquish_space(space)
        {
            A::release(space, |pa| free_physpage(pa).expect("reap: couldn't free a process page"));
        }
        A::kstack_free(kstack);
    }
    exit_status
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chan::QTFILE;
    use crate::dat::ProcArch;
    use crate::fake::{Fake, NO_STACKS, held};
    use alloc::sync::Arc;
    use std::cell::Cell;

    fn start() {}

    /// A 1 kHz clock for tsleep's timeout, recording whether it's armed.
    static CLOCK: crate::clock::Ops =
        crate::clock::Ops { now: || 0, frequency: || 1000, set_timer: |when| ARMED.set(when) };
    thread_local! {
        static ARMED: Cell<Option<u64>> = const { Cell::new(None) };
    }

    #[test]
    fn reaping_frees_what_newproc_took() {
        let p = newproc::<Fake>(start).expect("newproc failed");
        assert_eq!(held(), (1, 1));
        let q = newproc::<Fake>(start).expect("newproc failed");
        assert_ne!(p.pid, q.pid);
        assert_eq!(held(), (2, 2));

        let mut p = p;
        p.exit_status = b"bye".to_vec();
        // SAFETY: nothing runs in the fake process.
        assert_eq!(unsafe { reap(*p) }, b"bye");
        // SAFETY: as above.
        unsafe { reap(*q) };
        assert_eq!(held(), (0, 0));
    }

    #[test]
    fn newproc_opens_the_console_on_the_standard_fds() {
        let p = newproc::<Fake>(start).expect("newproc failed");
        // The console channel on 0, OREAD, and on 1 and 2, OWRITE.
        let fds = p.fds().with(|fds| fds.clone());
        for (slot, mode) in fds[..3].iter().zip([OREAD, OWRITE, OWRITE]) {
            let c = slot.as_ref().expect("a standard fd");
            assert_eq!(c.qid().path, 1, "the channel's qid path");
            assert_eq!(c.qid().kind, QTFILE, "the channel's qid kind");
            assert_eq!(c.mode(), mode, "the channel's mode");
        }
        // The fds are real channels: reap frees the process's references,
        // and the channel kept across it is left with only the caller's Arc.
        let keep = fds[0].clone().expect("fd 0");
        drop(fds);
        assert_eq!(Arc::strong_count(&keep), 2);
        // SAFETY: nothing runs in the fake process.
        unsafe { reap(*p) };
        assert_eq!(Arc::strong_count(&keep), 1);
        assert_eq!(held(), (0, 0));
    }

    #[test]
    fn private_bootstrap_writer_is_not_in_other_new_processes() {
        use crate::chan::Chan;
        struct PrivateWriter;
        static WRITER: PrivateWriter = PrivateWriter;
        static CLOSED: AtomicU64 = AtomicU64::new(0);
        impl crate::dev::Dev for PrivateWriter {
            fn dc(&self) -> char {
                'F'
            }
            fn attach(&self, _: &str) -> crate::Result<Arc<Chan>> {
                Err(EBADARG)
            }
            fn walk(&self, _: &Arc<Chan>, _: &[&str]) -> crate::Result<Arc<Chan>> {
                Err(EBADARG)
            }
            fn open(&self, _: &Arc<Chan>, _: u32) -> crate::Result<Arc<Chan>> {
                Err(EBADARG)
            }
            fn read(&self, _: &Arc<Chan>, _: &mut [u8], _: u64) -> crate::Result<u64> {
                Err(EBADARG)
            }
            fn write(&self, _: &Arc<Chan>, buf: &[u8], _: u64) -> crate::Result<u64> {
                Ok(buf.len() as u64)
            }
            fn close(&self, _: &Chan) {
                CLOSED.fetch_add(1, Ordering::Relaxed);
            }
        }
        let mut p = newproc_with_private_writer::<Fake>(start, &WRITER, 17).unwrap();
        let q = newproc::<Fake>(start).unwrap();
        let granted = p.fds().with(|fds| {
            assert!(crate::chan::fdtochan(fds, 3, Some(OREAD)).is_err());
            crate::chan::fdtochan(fds, 3, Some(OWRITE)).unwrap()
        });
        assert_eq!(granted.qid().path, 17);
        assert!(q.fds().with(|fds| fds[3].is_none()));
        assert!(open_name("#F", OWRITE, &q.pgrp, &root()).is_err());
        close_on_exit(&mut p);
        assert_eq!(CLOSED.load(Ordering::Relaxed), 0);
        drop(granted);
        assert_eq!(CLOSED.load(Ordering::Relaxed), 1);
        // SAFETY: neither fake process runs.
        unsafe {
            reap(*p);
            reap(*q);
        }
        assert_eq!(held(), (0, 0));
    }

    /// Exiting closes the files it holds, in its own context, and reaping
    /// it then closes nothing more: the files and the text channel are
    /// dropped with the process in reap, where there is no current process
    /// to sleep as, so a program exec'd from a mount — whose text channel
    /// is a mount channel, and whose close is a clunk RPC — panicked the
    /// kernel there.
    #[test]
    fn exit_closes_its_files_and_text() {
        let mut p = newproc::<Fake>(start).expect("newproc failed");
        // A channel on fd 0 and as its text, kept across the exit so its
        // references can be counted.
        let keep = p.fds().with(|fds| fds[0].clone()).expect("fd 0");
        p.info.set_text_chan(Some(keep.clone()));
        // And as its current directory, which a chdir to a mounted
        // tree would leave holding a fid to clunk.
        p.dot = Some(keep.clone());
        assert_eq!(Arc::strong_count(&keep), 4, "fd 0, the text, dot, and the keeper");
        close_on_exit(&mut *p);
        // The exit path closed them: only the keeper is left, and the
        // text channel is gone.
        assert_eq!(Arc::strong_count(&keep), 1, "only the keeper is left");
        assert!(p.info.text_chan().is_none(), "the text channel is gone");
        assert!(p.dot.is_none(), "the current directory is gone");
        // Reaping it then closes nothing more.
        // SAFETY: nothing runs in the fake process.
        unsafe { reap(*p) };
        assert_eq!(Arc::strong_count(&keep), 1, "reap closed nothing");
    }

    /// Take the next ready process.
    fn next() -> Option<Box<Proc<Fake>>> {
        let node = LockNode::new();
        Fake::run_queue().ilock(&node).pop()
    }

    #[test]
    fn the_run_queue_is_first_in_first_out() {
        let procs: Vec<_> = (0..3).map(|_| newproc::<Fake>(start).unwrap()).collect();
        let pids: Vec<_> = procs.iter().map(|p| p.pid).collect();
        procs.into_iter().for_each(ready);
        let order: Vec<_> = core::iter::from_fn(next)
            .map(|p| {
                let pid = p.pid;
                // SAFETY: nothing runs in the fake process.
                unsafe { reap(*p) };
                pid
            })
            .collect();
        assert_eq!(order, pids);
        assert_eq!(held(), (0, 0));
    }

    #[test]
    fn preemption_is_due_after_the_quantum_with_another_ready() {
        let mut p = newproc::<Fake>(start).unwrap();
        assert!(!preempt_due::<Fake>(), "nothing is running");
        Fake::set_up(&mut *p);
        p.quantum_end = timer::ticks();
        assert!(!preempt_due::<Fake>(), "nothing else is ready");
        ready(newproc::<Fake>(start).unwrap());
        assert!(preempt_due::<Fake>());
        p.quantum_end = timer::ticks() + 1;
        assert!(!preempt_due::<Fake>(), "the quantum isn't used");
        Fake::set_up(ptr::null_mut());
        // SAFETY: nothing runs in the fake processes.
        unsafe {
            reap(*next().unwrap());
            reap(*p);
        }
        assert_eq!(held(), (0, 0));
    }

    #[test]
    fn sleep_with_its_condition_holding_doesnt_switch() {
        static R: Rendez = Rendez::new();
        let mut p = newproc::<Fake>(start).unwrap();
        Fake::set_up(&mut *p);
        // The fake can't switch, so sleeping would panic.
        sleep::<Fake>(&R, || true);
        Fake::set_up(ptr::null_mut());
        // SAFETY: nothing runs in the fake process.
        unsafe { reap(*p) };
    }

    #[test]
    fn wakeup_with_no_sleeper_wakes_nothing() {
        static R: Rendez = Rendez::new();
        assert!(!wakeup::<Fake>(&R));
    }

    #[test]
    fn tsleep_whose_condition_holds_leaves_no_timer_queued() {
        crate::clock::init(&CLOCK);
        static R: Rendez = Rendez::new();
        let mut p = newproc::<Fake>(start).unwrap();
        Fake::set_up(&mut *p);
        // The fake can't switch, so the condition must already hold: tsleep
        // returns without sleeping, and leaves its timeout unqueued.
        tsleep::<Fake>(&R, || true, Duration::from_millis(10));
        assert_eq!(ARMED.with(|a| a.get()), None, "tsleep's timer is still queued");
        Fake::set_up(ptr::null_mut());
        // SAFETY: nothing runs in the fake process.
        unsafe { reap(*p) };
    }

    #[test]
    fn rejected_sleep_leaves_no_timer_or_dangling_rendez() {
        crate::clock::init(&CLOCK);
        let r = Rendez::new();
        let mut p = newproc::<Fake>(start).unwrap();
        Fake::set_up(&mut *p);
        // Fake cannot switch: rejection must occur before sleeping.
        assert_eq!(try_tsleep::<Fake>(&r, || false, Duration::MAX), Err(EBADARG));
        assert!(p.trend.is_null());
        assert_eq!(ARMED.with(|a| a.get()), None);
        try_tsleep::<Fake>(&r, || true, Duration::from_millis(10)).unwrap();
        assert!(p.trend.is_null());
        assert_eq!(ARMED.with(|a| a.get()), None);
        tsleep_until::<Fake>(&r, || false, 0).unwrap();
        Fake::set_up(ptr::null_mut());
        // SAFETY: nothing runs in the fake process.
        unsafe { reap(*p) };
    }

    #[test]
    fn newproc_without_a_kernel_stack_frees_its_address_space() {
        NO_STACKS.with(|n| n.set(true));
        let err = newproc::<Fake>(start).err();
        NO_STACKS.with(|n| n.set(false));
        assert_eq!(err, Some(NewprocError::KernelStack(PageAllocError::OutOfSpace)));
        assert_eq!(held(), (0, 0));
    }

    /// A parent and a child of it, with the child's text set, as exec sets
    /// it.
    fn family() -> (Box<Proc<Fake>>, Box<Proc<Fake>>) {
        let parent = newproc::<Fake>(start).expect("newproc failed");
        let mut child = newproc::<Fake>(start).expect("newproc failed");
        adopt(&parent, &mut child);
        crate::str::kstrcpy(&mut child.text, "factor");
        (parent, child)
    }

    fn state<A: ProcArch>(p: &Proc<A>) -> (Vec<Waitmsg>, usize) {
        let node = LockNode::new();
        let s = p.waitq.state.ilock(&node);
        (s.exits.iter().cloned().collect(), s.nchild)
    }

    /// Reap the fake processes.
    fn reap_all(ps: impl IntoIterator<Item = Box<Proc<Fake>>>) {
        for p in ps {
            // SAFETY: nothing runs in the fake processes.
            unsafe { reap(*p) };
        }
    }

    #[test]
    fn a_childs_exit_reaches_its_parent() {
        let (parent, child) = family();
        let (_, n) = state(&parent);
        assert_eq!(n, 1, "a living child");
        tell_parent(&child, b"no factors");
        let msg = alloc::format!("factor {}: no factors", child.pid).into_bytes();
        assert_eq!(state(&parent), (vec![Waitmsg { pid: child.pid, msg }], 0));

        // Success is an empty message, and the newest exit is first.
        let mut second = newproc::<Fake>(start).expect("newproc failed");
        adopt(&parent, &mut second);
        tell_parent(&second, b"");
        let (exits, _) = state(&parent);
        assert_eq!(exits[0], Waitmsg { pid: second.pid, msg: Vec::new() }, "newest first");
        reap_all([parent, child, second]);
    }

    #[test]
    fn a_long_message_is_truncated() {
        let (parent, child) = family();
        tell_parent(&child, &[b'x'; sys::ERRMAX]);
        let (exits, _) = state(&parent);
        assert_eq!(exits[0].msg.len(), sys::ERRMAX - 1);
        reap_all([parent, child]);
    }

    #[test]
    fn a_message_isnt_cut_mid_character() {
        let (parent, child) = family();
        // "factor N: " then a's to one byte short of the cut, then a
        // two-byte character across it.
        let prefix = alloc::format!("factor {}: ", child.pid).len();
        let mut status = vec![b'a'; sys::ERRMAX - 2 - prefix];
        status.extend_from_slice("é".as_bytes());
        tell_parent(&child, &status);
        let (exits, _) = state(&parent);
        assert_eq!(exits[0].msg.len(), sys::ERRMAX - 2, "the whole é dropped");
        reap_all([parent, child]);
    }

    #[test]
    fn past_maxwait_an_exit_is_dropped() {
        let (parent, child) = family();
        {
            let node = LockNode::new();
            let mut s = parent.waitq.state.ilock(&node);
            for pid in 0..MAXWAIT as u64 {
                s.exits.push_back(Waitmsg { pid, msg: Vec::new() });
            }
        }
        tell_parent(&child, b"");
        let (exits, n) = state(&parent);
        assert_eq!(exits.len(), MAXWAIT, "not queued");
        assert_eq!(n, 0, "but no longer living");
        reap_all([parent, child]);
    }

    #[test]
    fn a_parent_that_has_exited_hears_nothing() {
        let (parent, child) = family();
        tell_parent(&parent, b"");
        tell_parent(&child, b"late");
        assert_eq!(state(&parent), (vec![], 1), "nothing queued, and nchild as it was");
        reap_all([parent, child]);
    }

    #[test]
    fn pwait_takes_the_newest_exit() {
        let (mut parent, child) = family();
        tell_parent(&child, b"");
        Fake::set_up(&mut *parent);
        // The fake can't switch, so an exit must already be queued.
        assert_eq!(pwait::<Fake>(), Ok(Waitmsg { pid: child.pid, msg: Vec::new() }));
        assert_eq!(pwait::<Fake>(), Err(ENOCHILD), "no living children, nothing queued");
        Fake::set_up(ptr::null_mut());
        reap_all([parent, child]);
    }

    #[test]
    fn a_second_waiter_is_einuse() {
        let (mut parent, child) = family();
        assert!(parent.waitq.qwaitr.canqlock(), "the first waiter");
        Fake::set_up(&mut *parent);
        assert_eq!(pwait::<Fake>(), Err(EINUSE));
        Fake::set_up(ptr::null_mut());
        parent.waitq.qwaitr.qunlock();
        reap_all([parent, child]);
    }

    #[test]
    fn enochild_gives_up_qwaitr() {
        let mut p = newproc::<Fake>(start).unwrap();
        Fake::set_up(&mut *p);
        assert_eq!(pwait::<Fake>(), Err(ENOCHILD));
        assert!(p.waitq.qwaitr.canqlock(), "qwaitr was given up");
        Fake::set_up(ptr::null_mut());
        // SAFETY: nothing runs in the fake process.
        unsafe { reap(*p) };
    }

    /// Queue `p` on `q` as qlock does once the lock is held, and count it
    /// asleep as the scheduler does once it has switched back.
    fn queue(q: &QLock, mut p: Box<Proc<Fake>>) -> u64 {
        let pid = p.pid;
        p.set_state(State::Queueing);
        let node = LockNode::new();
        // SAFETY: p is from Box::into_raw, on no other queue.
        unsafe { enqueue(&mut q.state.ilock(&node), Box::into_raw(p)) };
        Fake::run_queue().ilock(&node).asleep += 1;
        pid
    }

    #[test]
    fn qunlock_hands_the_lock_to_its_waiters_in_order() {
        static Q: QLock = QLock::new();
        assert!(Q.canqlock(), "a free lock");
        assert!(!Q.canqlock(), "a held one");
        let pids = [(); 2].map(|_| queue(&Q, newproc::<Fake>(start).unwrap()));
        for pid in pids {
            qunlock::<Fake>(&Q);
            assert!(!Q.canqlock(), "handed over, still held");
            let p = next().expect("the waiter, readied");
            assert_eq!((p.pid, p.state), (pid, State::Ready), "first in, first out");
            // SAFETY: nothing runs in the fake process.
            unsafe { reap(*p) };
        }
        assert_eq!(Fake::run_queue().ilock(&LockNode::new()).asleep, 0);
        qunlock::<Fake>(&Q);
        assert!(Q.canqlock(), "given up, with no waiters");
        Q.qunlock();
        assert_eq!(held(), (0, 0));
    }

    /// rfork(flags) from `parent`, as the current process.
    fn rfork_from(parent: &mut Proc<Fake>, flags: u32) -> crate::Result<u64> {
        Fake::set_up(parent);
        let r = rfork::<Fake>(flags);
        Fake::set_up(ptr::null_mut());
        r
    }

    #[test]
    fn rfork_checks_its_flags_as_plan_9s() {
        use sys::{RFCENVG, RFCFDG, RFCNAMEG, RFENVG, RFMEM, RFNAMEG};
        let mut p = newproc::<Fake>(start).unwrap();
        for (flags, why) in [
            (RFFDG | RFCFDG, "both FDGs"),
            (RFNAMEG | RFCNAMEG, "both NAMEGs"),
            (RFENVG | RFCENVG, "both ENVGs"),
            (RFMEM, "RFMEM without RFPROC"),
            (RFNOWAIT, "RFNOWAIT without RFPROC"),
        ] {
            assert_eq!(rfork_from(&mut p, flags), Err(EBADARG), "{why}");
        }
        assert!(next().is_none(), "no child");
        reap_all([p]);
    }

    #[test]
    fn rfork_without_rfproc_changes_the_callers_descriptors() {
        let mut p = newproc::<Fake>(start).unwrap();
        let before = p.fds().clone();
        assert_eq!(rfork_from(&mut p, RFFDG), Ok(0));
        assert!(!Arc::ptr_eq(p.fds(), &before), "a copy");
        assert!(p.fds().with(|fds| fds[1].is_some()), "with the same files");
        assert_eq!(rfork_from(&mut p, RFCFDG), Ok(0));
        assert!(p.fds().with(|fds| fds.iter().all(Option::is_none)), "an empty table");
        drop(before);
        reap_all([p]);
    }

    #[test]
    fn rfork_starts_a_child() {
        let mut p = newproc::<Fake>(start).unwrap();
        crate::str::kstrcpy(&mut p.text, "sh");

        // RFFDG: a copy of the table, sharing its channels, and a child.
        let pid = rfork_from(&mut p, RFPROC | RFFDG).expect("rfork");
        let child = next().expect("the child, ready");
        assert_eq!(child.pid, pid);
        assert!(!Arc::ptr_eq(child.fds(), p.fds()), "its own table");
        let (c1, p1) = (child.fds().with(|f| f[1].clone()), p.fds().with(|f| f[1].clone()));
        assert!(Arc::ptr_eq(&c1.unwrap(), &p1.unwrap()), "sharing the channels");
        assert_eq!(child.text, p.text, "the parent's text");
        assert_eq!(state(&p).1, 1, "a living child");
        assert!(child.parent.is_some());

        // Neither FDG: the parent's own table.  RFCFDG: an empty one.
        rfork_from(&mut p, RFPROC).expect("rfork");
        let shared = next().expect("the child");
        assert!(Arc::ptr_eq(shared.fds(), p.fds()), "the same table");
        rfork_from(&mut p, RFPROC | RFCFDG).expect("rfork");
        let empty = next().expect("the child");
        assert!(empty.fds().with(|fds| fds.iter().all(Option::is_none)), "an empty table");

        // RFNOWAIT: no parent.
        rfork_from(&mut p, RFPROC | RFNOWAIT).expect("rfork");
        let orphan = next().expect("the child");
        assert!(orphan.parent.is_none());
        assert_eq!(state(&p).1, 3, "not counted");
        reap_all([child, shared, empty, orphan, p]);
        assert_eq!(held(), (0, 0));
    }

    #[test]
    fn rfork_captures_live_user_tp() {
        let mut parent = newproc::<Fake>(start).unwrap();
        assert_eq!(parent.user_tp, 0);
        // The saved slot is deliberately stale: rfork must capture
        // the live register, not the last scheduler snapshot.
        parent.user_tp = 17;
        Fake::user_tp_write(0x1234);
        rfork_from(&mut parent, RFPROC).expect("rfork");
        let child = next().expect("the child");
        assert_eq!(child.user_tp, 0x1234);
        assert_eq!(Fake::user_tp_read(), 0x1234);
        Fake::user_tp_write(0);
        reap_all([child, parent]);
        assert_eq!(held(), (0, 0));
    }

    #[test]
    fn rfork_rfmem_shares_the_address_space() {
        let mut p = newproc::<Fake>(start).unwrap();
        let pid = rfork_from(&mut p, RFPROC | RFFDG | RFMEM).expect("rfork RFMEM");
        let child = next().expect("the child, ready");
        assert_eq!(child.pid, pid);
        assert!(child.pmmu.same_space(&p.pmmu), "the same address space");
        assert_eq!(held().0, 1, "one address space for both");
        // Reaping the child must not release the shared space: the
        // parent still runs in it.
        // SAFETY: nothing runs in the fake child.
        unsafe { reap(*child) };
        assert_eq!(held().0, 1, "the parent keeps the address space");
        // Without RFMEM the child gets its own space, as before.
        rfork_from(&mut p, RFPROC).expect("rfork copy");
        let copy = next().expect("the copying child");
        assert!(!copy.pmmu.same_space(&p.pmmu), "its own address space");
        assert_eq!(held().0, 2);
        reap_all([copy, p]);
        assert_eq!(held(), (0, 0), "the last reference releases each space");
    }

    /// While an RFMEM sibling shares the address space, its layout is
    /// immutable from either process: brk, every vm-region operation
    /// and an ordinary copy-fork fail with EINUSE, so no sibling is
    /// left holding stale metadata over unmapped pages.  Another
    /// RFMEM child is allowed, and once the sibling is gone the
    /// survivor's layout is its own again.
    #[test]
    fn rfmem_layout_is_immutable_while_shared() {
        use crate::mem::{PAGE_SIZE_4K, VirtRange};
        let mut p = newproc::<Fake>(start).unwrap();
        // A bss and a reservation with a committed run, as an exec'd
        // program that reserved VM would hold.
        let bss = VirtRange::new(0x20000, 0x20000 + PAGE_SIZE_4K);
        let region = VirtRange::new(0x40000, 0x40000 + 2 * PAGE_SIZE_4K);
        p.bss = Some(bss);
        p.vm_regions = vec![region];
        p.segments = vec![crate::dat::UserSegment {
            range: VirtRange::new(region.start, region.start + PAGE_SIZE_4K),
            perm: crate::dat::Perm::Data,
        }];
        rfork_from(&mut p, RFPROC | RFFDG | RFMEM).expect("rfork RFMEM");
        let mut child = next().expect("the RFMEM child");

        // Every layout change, from the parent and then the child.
        for who in [&mut *p, &mut *child] {
            Fake::set_up(who);
            let brk = |addr: usize| {
                crate::syscall::syscall::<Fake>(sys::BRK_, [addr as u64, 0, 0, 0, 0, 0])
            };
            assert_eq!(brk(bss.end + PAGE_SIZE_4K), u64::MAX, "brk grow while shared");
            assert_eq!(brk(bss.start), u64::MAX, "brk shrink while shared");
            assert_eq!(brk(0), bss.start as u64, "asking where the bss starts is no change");
            assert_eq!(crate::vmregion::reserve::<Fake>(PAGE_SIZE_4K), Err(EINUSE), "reserve");
            assert_eq!(
                crate::vmregion::commit::<Fake>(region.start + PAGE_SIZE_4K, PAGE_SIZE_4K),
                Err(EINUSE),
                "commit"
            );
            assert_eq!(
                crate::vmregion::decommit::<Fake>(region.start, PAGE_SIZE_4K),
                Err(EINUSE),
                "decommit"
            );
            assert_eq!(
                crate::vmregion::release::<Fake>(region.start, 2 * PAGE_SIZE_4K),
                Err(EINUSE),
                "release"
            );
            Fake::set_up(ptr::null_mut());
            assert_eq!(rfork_from(who, RFPROC | RFFDG), Err(EINUSE), "copy-fork while shared");
            assert!(next().is_none(), "the rejected copy-fork made no child");
        }
        // Nothing moved: both snapshots still describe the layout.
        assert_eq!(p.bss, Some(bss));
        assert_eq!(child.bss, Some(bss));
        assert_eq!(p.vm_regions, vec![region]);
        assert_eq!(child.vm_regions, vec![region]);
        assert_eq!(p.segments.len(), 1);
        assert_eq!(child.segments.len(), 1);

        // Another RFMEM thread is allowed: it snapshots the same
        // immutable layout.
        rfork_from(&mut p, RFPROC | RFMEM).expect("a second RFMEM child");
        let second = next().expect("the second child");
        assert!(second.pmmu.same_space(&p.pmmu));
        // SAFETY: nothing runs in the fake child.
        unsafe { reap(*second) };

        // Child exits first: the parent's layout is mutable again.
        // SAFETY: nothing runs in the fake child.
        unsafe { reap(*child) };
        Fake::set_up(&mut *p);
        assert_eq!(
            crate::vmregion::decommit::<Fake>(region.start, PAGE_SIZE_4K),
            Ok(0),
            "decommit once unshared"
        );
        assert_eq!(
            crate::vmregion::release::<Fake>(region.start, 2 * PAGE_SIZE_4K),
            Ok(0),
            "release once unshared"
        );
        Fake::set_up(ptr::null_mut());
        // The Fake maps no pages, so leave the bss empty for the copy.
        p.bss = Some(VirtRange::new(bss.start, bss.start));
        rfork_from(&mut p, RFPROC).expect("copy-fork once unshared");
        let copy = next().expect("the copying child");
        reap_all([copy, p]);
        assert_eq!(held(), (0, 0));
    }

    /// Parent exits first: reaping it must not release the shared
    /// space from under the RFMEM child, whose layout stays
    /// immutable until it is the last reference, and is released
    /// when it goes.
    #[test]
    fn rfmem_parent_exiting_first_keeps_the_childs_space() {
        let mut p = newproc::<Fake>(start).unwrap();
        rfork_from(&mut p, RFPROC | RFMEM).expect("rfork RFMEM");
        let mut child = next().expect("the RFMEM child");
        // SAFETY: nothing runs in the fake parent.
        unsafe { reap(*p) };
        assert_eq!(held().0, 1, "the child keeps the address space");
        // Now the sole owner: its layout is mutable, and a copy-fork
        // copies from metadata that is no longer a stale snapshot.
        Fake::set_up(&mut *child);
        assert_eq!(check_layout_mutable::<Fake>(), Ok(()));
        Fake::set_up(ptr::null_mut());
        rfork_from(&mut child, RFPROC).expect("copy-fork as sole owner");
        let copy = next().expect("the copying child");
        reap_all([copy, child]);
        assert_eq!(held(), (0, 0), "the last reference releases each space");
    }

    #[test]
    fn rfork_namespace_flags() {
        use crate::chan::{Chan, QTDIR, Qid};
        use crate::devcons::CONS;
        use sys::{MBEFORE, RFCNAMEG, RFNAMEG, RFNOMNT};
        let mut p = newproc::<Fake>(start).unwrap();
        let from = Chan::new(&CONS, Qid { path: 0, kind: QTDIR });
        let to = Chan::new(&CONS, Qid { path: 1, kind: QTDIR });
        p.pgrp.bind(&from, to, MBEFORE, None).expect("bind");
        assert_eq!(p.pgrp.mount_count(), 2, "the bind and the old node");

        // Neither flag: the parent's own name space, shared.
        rfork_from(&mut p, RFPROC).expect("rfork");
        let shared = next().expect("the child");
        assert!(Arc::ptr_eq(&shared.pgrp, &p.pgrp), "the same group");

        // RFNAMEG: a new group with a copy of the parent's mounts.
        rfork_from(&mut p, RFPROC | RFNAMEG).expect("rfork");
        let copied = next().expect("the child");
        assert!(!Arc::ptr_eq(&copied.pgrp, &p.pgrp), "its own group");
        assert_eq!(copied.pgrp.mount_count(), 2, "the copy");
        copied.pgrp.unmount(&from, None).expect("unmount");
        assert_eq!(p.pgrp.mount_count(), 2, "the parent keeps its mounts");

        // RFCNAMEG: a new, empty group.
        rfork_from(&mut p, RFPROC | RFCNAMEG).expect("rfork");
        let cleared = next().expect("the child");
        assert!(!Arc::ptr_eq(&cleared.pgrp, &p.pgrp), "its own group");
        assert_eq!(cleared.pgrp.mount_count(), 0, "empty");
        assert!(!cleared.pgrp.noattach(), "may still mount");

        // RFNOMNT: a new, empty group that may not attach or mount.
        rfork_from(&mut p, RFPROC | RFNOMNT).expect("rfork");
        let nomnt = next().expect("the child");
        assert!(!Arc::ptr_eq(&nomnt.pgrp, &p.pgrp), "its own group");
        assert_eq!(nomnt.pgrp.mount_count(), 0, "empty");
        assert!(nomnt.pgrp.noattach(), "may not mount");
        reap_all([shared, copied, cleared, nomnt, p]);
        assert_eq!(held(), (0, 0));
    }

    #[test]
    fn rfork_without_rfproc_changes_the_callers_namespace() {
        use crate::chan::{Chan, QTDIR, Qid};
        use crate::devcons::CONS;
        use sys::{MBEFORE, RFCNAMEG, RFNAMEG, RFNOMNT};
        let mut p = newproc::<Fake>(start).unwrap();
        let from = Chan::new(&CONS, Qid { path: 0, kind: QTDIR });
        let to = Chan::new(&CONS, Qid { path: 1, kind: QTDIR });
        p.pgrp.bind(&from, to, MBEFORE, None).expect("bind");
        assert_eq!(rfork_from(&mut p, RFNAMEG), Ok(0));
        assert_eq!(p.pgrp.mount_count(), 2, "a copy of the mounts");
        assert_eq!(rfork_from(&mut p, RFCNAMEG), Ok(0));
        assert_eq!(p.pgrp.mount_count(), 0, "an empty group");
        assert_eq!(rfork_from(&mut p, RFNOMNT), Ok(0));
        assert_eq!(p.pgrp.mount_count(), 0, "the mounts are untouched");
        assert!(p.pgrp.noattach(), "may not mount");
        reap_all([p]);
        assert_eq!(held(), (0, 0));
    }

    #[test]
    fn rfork_env_flags() {
        use crate::chan::{Chan, QTDIR, Qid};
        use crate::dev::Dev;
        use crate::devenv::ENV;
        use sys::{RFCENVG, RFENVG};
        let mut p = newproc::<Fake>(start).unwrap();
        // A variable in the parent's environment, through the
        // device, as a process sets one in /env.
        let root = Chan::new(&ENV, Qid { path: 0, kind: QTDIR }).with_egrp(p.egrp.clone());
        let x = ENV.create(&root, "x", OWRITE, 0o666).expect("create x");
        ENV.write(&x, b"one", 0).expect("a write");
        drop(x);
        drop(root);
        assert!(Arc::ptr_eq(&p.info.egrp(), &p.egrp), "the table mirrors it");

        // Neither flag: the parent's own group, shared, so a
        // write through the child's is the parent's.
        rfork_from(&mut p, RFPROC).expect("rfork");
        let shared = next().expect("the child");
        assert!(Arc::ptr_eq(&shared.egrp, &p.egrp), "the same group");
        assert_eq!(shared.egrp.get("x").as_deref(), Some(b"one".as_slice()));

        // RFENVG: a new group with a copy of the variables.
        rfork_from(&mut p, RFPROC | RFENVG).expect("rfork");
        let copied = next().expect("the child");
        assert!(!Arc::ptr_eq(&copied.egrp, &p.egrp), "its own group");
        assert_eq!(copied.egrp.get("x").as_deref(), Some(b"one".as_slice()), "the copy");

        // RFCENVG: a new, empty group.
        rfork_from(&mut p, RFPROC | RFCENVG).expect("rfork");
        let cleared = next().expect("the child");
        assert!(!Arc::ptr_eq(&cleared.egrp, &p.egrp), "its own group");
        assert_eq!(cleared.egrp.get("x"), None, "empty");

        // Without RFPROC, RFENVG replaces the caller's group
        // with a copy, and RFCENVG with an empty one, and the
        // table mirrors each, so #e shows the new group.
        let before = p.egrp.clone();
        assert_eq!(rfork_from(&mut p, RFENVG), Ok(0));
        assert!(!Arc::ptr_eq(&p.egrp, &before), "a copy");
        assert_eq!(p.egrp.get("x").as_deref(), Some(b"one".as_slice()), "with the variables");
        assert!(Arc::ptr_eq(&p.info.egrp(), &p.egrp), "mirrored");
        assert_eq!(rfork_from(&mut p, RFCENVG), Ok(0));
        assert_eq!(p.egrp.get("x"), None, "empty");
        assert!(Arc::ptr_eq(&p.info.egrp(), &p.egrp), "mirrored");
        assert_eq!(before.get("x").as_deref(), Some(b"one".as_slice()), "the old group kept");
        reap_all([shared, copied, cleared, p]);
        assert_eq!(held(), (0, 0));
    }

    #[test]
    fn a_child_inherits_its_parents_current_directory() {
        use crate::dev::walk_name;
        let mut p = newproc::<Fake>(start).unwrap();
        // A new process stands at the root.
        assert_eq!((p.dot().dev().dc(), p.dot().qid().path), ('/', 0), "the root");
        // Standing in /dev, as a chdir there leaves it, its child
        // stands there too, on a clone of the channel.
        p.dot = Some(walk_name("/dev", &p.pgrp, &root(), true).expect("/dev"));
        rfork_from(&mut p, RFPROC).expect("rfork");
        let mut child = next().expect("the child");
        assert!(Arc::ptr_eq(child.dot(), p.dot()), "the parent's directory");
        assert_eq!((child.dot().dev().dc(), child.dot().qid().path), ('c', 0), "/dev");
        // And the two are independent from then on: the child's chdir
        // to /bin leaves the parent in /dev.
        child.dot = Some(walk_name("/bin", &child.pgrp, &root(), true).expect("/bin"));
        assert_eq!(p.dot().dev().dc(), 'c', "the parent still in /dev");
        // Without RFPROC, rfork leaves the caller's directory alone.
        assert_eq!(rfork_from(&mut p, RFFDG), Ok(0));
        assert_eq!(p.dot().dev().dc(), 'c', "unchanged");
        reap_all([child, p]);
        assert_eq!(held(), (0, 0));
    }

    #[test]
    fn rfork_out_of_pages_frees_the_child() {
        let _mem = crate::fake::user_mem();
        let mut p = newproc::<Fake>(start).unwrap();
        let base = _mem.base();
        p.segments = vec![crate::dat::UserSegment {
            range: crate::mem::VirtRange::new(base, base + crate::mem::PAGE_SIZE_4K),
            perm: crate::dat::Perm::Data,
        }];
        // The host page allocator has nothing free.
        assert_eq!(rfork_from(&mut p, RFPROC | RFFDG), Err(ENOVMEM));
        assert!(next().is_none(), "no child");
        assert_eq!(state(&p).1, 0, "no child counted");
        reap_all([p]);
        assert_eq!(held(), (0, 0), "its address space and stack freed");
    }
}
