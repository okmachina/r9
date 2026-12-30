extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ptr;
use core::result::Result;

use crate::chan::{Chan, Fds};
use crate::mcslock::Lock;
use crate::mem::{PhysAddr, VirtRange};
use crate::pagealloc::PageAllocError;
use crate::pgrp::Pgrp;
use crate::proctab::ProcInfo;
use crate::timer::Timer;

/// A kind of access to memory.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Access {
    Read,
    Write,
}

/// What a user page may be used for.  Text is read-only and executable,
/// rodata is read-only, and data is read-write, and neither is ever
/// executable, so no page is both writable and executable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Perm {
    Text,
    Rodata,
    Data,
}

/// Why MMU::put couldn't map a page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PutError {
    /// Something is already mapped at the address.
    AlreadyMapped,
    /// Memory for the page or its page tables couldn't be allocated.
    NoMemory,
}

/// The architecture's MMU, for port code.  Operations take the architecture's
/// per-process MMU state, rather than a Proc, so that the trait and Proc don't
/// depend on each other.  flush and flushva are placeholders, with no callers
/// yet.
pub trait MMU
where
    Self: 'static,
{
    /// Per-process MMU state (Plan 9's PMMU): a user address space.
    type Pmmu;

    /// The end of the user address space.
    const UADDRTOP: usize;

    /// The start of user text.
    const UTZERO: usize;

    /// The top of the user stack, and its size.
    const USTKTOP: usize;
    const USTKSIZE: usize;

    /// Create a new user address space, with nothing mapped.
    fn newpmmu() -> Result<Self::Pmmu, PageAllocError>;

    /// Whether user mode could make `access` to the page containing `va`, in
    /// the current address space.
    fn user_page_ok(va: usize, access: Access) -> bool;

    /// Map the 4KiB page at `pa` at `va`, with `perm`, in the current user
    /// address space.  Text is first made visible to instruction fetch, as
    /// Plan 9's putmmu does for pages marked PG_TXTFLUSH.
    fn put(va: usize, pa: PhysAddr, perm: Perm) -> Result<(), PutError>;

    /// Unmap the 4KiB page at `va` in the current user address space, and
    /// return it, or None if nothing was mapped there.  The caller now owns
    /// the page.
    fn unput(va: usize) -> Option<PhysAddr>;

    /// The physical address of the page containing `va` in `pmmu`'s address
    /// space, or None if nothing is mapped there, as Plan 9's getpa does for
    /// a process's address space.  A block mapping counts: the returned
    /// address is the page's base, and the offset within the page is the
    /// caller's to add.  This is how a device reaches another process's
    /// memory (its mem file) without switching to that process.
    fn translate(pmmu: &Self::Pmmu, va: usize) -> Option<PhysAddr>;

    /// A handle to the memory of the address space in `pmmu`, a
    /// process's own `PmmuSlot`, as a device reaches another
    /// process's address space.  The default is the generic
    /// `MemAccess`, which reads and writes page by page through
    /// `translate` and `kmap`; an architecture whose `kmap` can't
    /// reach another address space's pages (the host test one)
    /// overrides it with a direct copy.
    fn proc_mem(pmmu: &alloc::sync::Arc<PmmuSlot<Self::Pmmu>>) -> alloc::sync::Arc<dyn ProcMem>
    where
        Self: Sized,
    {
        alloc::sync::Arc::new(MemAccess::<Self>::new(pmmu))
    }

    /// Run `f` with the 4KiB page at `pa` mapped at the address it's given.
    fn kmap<R>(pa: PhysAddr, f: impl FnOnce(*mut u8) -> R) -> R;

    fn flush();
    fn flushva(ptr: *const ());

    /// Make `pmmu` the current user address space.
    ///
    /// # Safety
    ///
    /// Nothing may still refer to memory through the address space being
    /// replaced.
    unsafe fn switch(pmmu: &Self::Pmmu);

    /// Free `pmmu`'s page tables, and pass each page mapped in it to
    /// `free_leaf`, which frees it if the caller owns it.
    ///
    /// # Safety
    ///
    /// Nothing may still refer to memory through `pmmu`.
    unsafe fn release(pmmu: Self::Pmmu, free_leaf: impl FnMut(PhysAddr));
}

/// What a process needs from the architecture, besides its MMU.
pub trait ProcArch: MMU + Sized + 'static {
    /// A saved kernel context, as swtch saves and restores.
    type Label;

    /// A kernel stack.
    type KStack;

    /// A process's FP/SIMD registers, saved while it isn't running.  Its
    /// default is the state a new process starts with.
    type Fp: Default;

    /// Allocate a kernel stack.
    fn kstack_alloc() -> Result<Self::KStack, PageAllocError>;

    /// Free a kernel stack.
    ///
    /// # Safety
    ///
    /// No context may be running on `stack`, or be switched to on it later.
    unsafe fn kstack_free(stack: Self::KStack);

    /// A context that, when switched to, starts running `entry` on `stack`.
    fn new_context(entry: extern "C" fn() -> !, stack: &Self::KStack) -> Self::Label;

    /// A context for a child forked from the current process in a syscall,
    /// as Plan 9's forkchild: the user registers saved on `parent`'s stack,
    /// copied onto `child`'s with the syscall's result 0, and a context that,
    /// switched to, returns to user mode through them.
    fn fork_context(parent: &Self::KStack, child: &Self::KStack) -> Self::Label;

    /// Enter the current process's program in user mode with `regs`, every
    /// other register zero, through a frame built at the top of its kernel
    /// stack, as Plan 9's execregs and the return from its sysexec.
    ///
    /// # Safety
    ///
    /// It must be called from the process's start function, or from its
    /// syscall, whose saved registers it replaces, holding nothing that
    /// needs releasing, such as a lock or a KMap, since the kernel stack
    /// above it is abandoned.  The program's text and stack must be mapped.
    unsafe fn enter_user(regs: &UserRegs) -> !;

    /// Save the current context in `save`, and resume the one in `next`.
    ///
    /// # Safety
    ///
    /// `save` must be valid for writes, and `next` must hold a context saved
    /// by swtch or made by new_context.
    unsafe fn swtch(save: *mut Self::Label, next: *const Self::Label);

    /// This CPU's current process (Plan 9's `up`), or null if there's none.
    fn up() -> *mut Proc<Self>;

    /// Set this CPU's current process.
    fn set_up(p: *mut Proc<Self>);

    /// This CPU's scheduler context (Plan 9's `m->sched`), which a process
    /// switches back to when it yields or exits.
    fn sched() -> *mut Self::Label;

    /// Save this CPU's FP/SIMD registers into `fp`.
    fn fp_save(fp: &mut Self::Fp);

    /// Load this CPU's FP/SIMD registers from `fp`.
    fn fp_restore(fp: &Self::Fp);

    /// Read the current user thread pointer. Like FP state, this is
    /// live while a process runs and saved in Proc while it is inactive.
    fn user_tp_read() -> u64;

    /// Install a user thread pointer; zero means no user TLS.
    fn user_tp_write(value: u64);

    /// Wait for an interrupt, with IRQs masked: a pending IRQ ends the wait
    /// anyway, and the caller unmasks to take it.
    fn idle();

    /// The run queue.  It's the architecture's to hold, since Proc is
    /// generic over it.
    fn run_queue() -> &'static Lock<RunQueue<Self>>;
}

/// Where a process is in its life.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    /// On the run queue.
    Ready,
    /// Running, or switched back to the scheduler to be re-queued.
    Running,
    /// Asleep on a Rendez, until a wakeup.
    Sleeping,
    /// Waiting for a QLock, until it's handed over, as Plan 9's Queueing.
    Queueing,
    /// Stopped by a debugger, as Plan 9's Stopped: it stays off the run
    /// queue until its debugger starts it.
    Stopped,
    /// Exited, to be reaped.
    Exited,
}

/// One process's current address space, behind a lock: the slot is
/// the process's own even when the space inside it is shared with
/// RFMEM siblings (each sibling has its own slot holding a clone of
/// the same `Arc`), so an exec replaces only this process's slot
/// contents and detaches it, and reaping clears the slot.  A
/// `MemAccess` handle clones the slot's `Arc` — never the inner
/// space's, so holding a handle adds no address-space ownership —
/// and holds the lock across each page's translate and copy, so
/// it tracks an exec, fails closed once the process is reaped,
/// and an exec or reap can't free a page mid-copy.
/// Holding a raw pointer to a process's `Arc` field instead would
/// be unsound: replacing the field invalidates a pointer derived
/// from a shared reference to it (Miri, both borrow models), even
/// though the field's address is stable.
pub struct PmmuSlot<P> {
    space: Lock<Option<Arc<P>>>,
}

impl<P> PmmuSlot<P> {
    pub fn new(space: Arc<P>) -> Self {
        PmmuSlot { space: Lock::new("pmmu", Some(space)) }
    }

    /// Run `f` on the current space, or None once the slot is
    /// cleared (the process reaped).  The lock is held throughout,
    /// so an exec or reap can't swap the space mid-use, and no
    /// inner `Arc` clone is made.
    pub fn with<R>(&self, f: impl FnOnce(&P) -> R) -> Option<R> {
        let node = crate::mcslock::LockNode::new();
        self.space.lock(&node).as_ref().map(|space| f(space))
    }

    /// A clone of the inner space's `Arc`, for an RFMEM child to
    /// put in a slot of its own.  None once cleared.
    pub fn share(&self) -> Option<Arc<P>> {
        let node = crate::mcslock::LockNode::new();
        self.space.lock(&node).clone()
    }

    /// Whether another slot (an RFMEM sibling's) holds the same
    /// space.  Both slots are locked, in address order so two
    /// opposite comparisons can't deadlock, and no inner `Arc`
    /// is cloned: a temporary clone would defeat the exactly-one
    /// last-release rule in `relinquish_space`.
    pub fn same_space(&self, other: &Self) -> bool {
        if core::ptr::eq(self, other) {
            return self.with(|_| ()).is_some();
        }
        let (first, second) = if (self as *const Self) < (other as *const Self) {
            (self, other)
        } else {
            (other, self)
        };
        let first_node = crate::mcslock::LockNode::new();
        let first_space = first.space.lock(&first_node);
        let second_node = crate::mcslock::LockNode::new();
        let second_space = second.space.lock(&second_node);
        match (&*first_space, &*second_space) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    /// Whether the space is shared with an RFMEM sibling: more
    /// than one strong reference, and the only clones are
    /// siblings' slots (handles clone the slot, not the space).
    pub fn is_shared(&self) -> bool {
        let node = crate::mcslock::LockNode::new();
        self.space.lock(&node).as_ref().is_some_and(|space| Arc::strong_count(space) > 1)
    }

    /// Put `space` in the slot (exec), returning the old space for
    /// the caller to relinquish with `relinquish_space`.
    pub fn replace(&self, space: Arc<P>) -> Option<Arc<P>> {
        let node = crate::mcslock::LockNode::new();
        self.space.lock(&node).replace(space)
    }

    /// An identity for the current space, for keying word waits
    /// (#309): the inner allocation's address, read under the slot
    /// lock without cloning the `Arc` (a clone would break the
    /// exactly-one last-release rule and `is_shared`). The identity
    /// cannot be reused while a waiter naming it exists, because
    /// the waiter's own slot holds the space alive; a wake from a
    /// different space therefore never matches, even at the same
    /// virtual address after exec/reap. None once cleared.
    pub fn space_id(&self) -> Option<usize> {
        let node = crate::mcslock::LockNode::new();
        self.space.lock(&node).as_ref().map(|space| Arc::as_ptr(space).addr())
    }

    /// Empty the slot (reap), returning the space for the caller
    /// to relinquish with `relinquish_space`.  Handles made
    /// from this slot fail closed from here on.
    pub fn clear(&self) -> Option<Arc<P>> {
        let node = crate::mcslock::LockNode::new();
        self.space.lock(&node).take()
    }
}

/// Relinquish one ownership reference to an address space,
/// returning the space itself to exactly one caller: the one
/// whose relinquish drops the last reference.  Every ownership
/// reference — each RFMEM sibling's slot, and the reference
/// `alloc` holds while creating a process — must be given up
/// through here, never merely dropped and never with
/// `Arc::try_unwrap`: two siblings detaching concurrently can
/// both see `try_unwrap` fail (each still counted by the other)
/// and then both drop, so nobody releases the page tables and
/// leaves.  `Arc::into_inner` instead hands the inner value to
/// exactly one of the relinquishing callers.  The guarantee
/// rests on there being no other clones: handles clone the
/// slot, and `same_space` compares without cloning.
pub(crate) fn relinquish_space<P>(space: Arc<P>) -> Option<P> {
    Arc::into_inner(space)
}

/// A process's memory, as a device reaches another process's address space
/// (its mem file), without switching to that process.  Reading or writing
/// outside the process's segments is the caller's to refuse.
pub trait ProcMem: Send + Sync {
    /// Copy from `addr` in the process's address space into `buf`, returning
    /// whether the whole read was within mapped memory.
    fn read_mem(&self, addr: usize, buf: &mut [u8]) -> bool;
    /// Copy `buf` into the process's address space at `addr`, returning
    /// whether the whole write was within mapped memory.  A write flushes
    /// the instruction cache for the pages it touches, so text stays
    /// coherent; see `MemAccess`.
    fn write_mem(&self, addr: usize, buf: &[u8]) -> bool;
}

/// A `ProcMem` for an MMU, reading and writing page by page through
/// `translate` and `kmap`, as Plan 9's procctlmemio does through fixfault.
///
/// It holds the process's own `PmmuSlot`, so it tracks an exec,
/// which replaces the slot's contents and detaches an RFMEM
/// sibling into keeping the old space: the handle then names the
/// new image, never the freed allocation or the sibling's memory,
/// and once the process is reaped and the slot cleared it fails
/// closed.  See `PmmuSlot` for why the slot, not a pointer to a
/// process field.
pub struct MemAccess<M: MMU> {
    pmmu: Arc<PmmuSlot<M::Pmmu>>,
}

impl<M: MMU> MemAccess<M> {
    /// A handle to the address space in `pmmu`, a process's slot.
    pub fn new(pmmu: &Arc<PmmuSlot<M::Pmmu>>) -> Self {
        MemAccess { pmmu: pmmu.clone() }
    }
}

impl<M: MMU> ProcMem for MemAccess<M> {
    fn read_mem(&self, addr: usize, buf: &mut [u8]) -> bool {
        let mut done = 0;
        while done < buf.len() {
            let va = addr + done;
            let off = va & 0xfff;
            let n = (crate::mem::PAGE_SIZE_4K - off).min(buf.len() - done);
            // Translate and copy under the slot lock, as one step:
            // releasing it between the two would let a concurrent
            // exec or reap replace or clear the slot and free the
            // translated page (or hand it to another process)
            // before the copy, so the copy would read freed or
            // reused memory.  Holding the lock makes exec/reap
            // wait for this page; they proceed between pages, so
            // a multi-page read can still span an exec, page by
            // page.  Cloning the inner `Arc` instead would keep
            // the space alive but break exec/reap's exactly-one
            // last release (`relinquish_space` would hand the
            // space to nobody once the clone was merely dropped,
            // leaking the page tables), and would make
            // `is_shared` report a sibling that isn't there.
            let copied = self.pmmu.with(|space| {
                let pa = M::translate(space, va)?;
                M::kmap(pa, |base| {
                    // SAFETY: kmap maps the page at base, and n stays
                    // within it (off + n <= PAGE_SIZE_4K).  The slot
                    // lock held by `with` keeps the page mapped in
                    // this space for the whole copy.
                    let src = unsafe { base.add(off) };
                    unsafe { ptr::copy_nonoverlapping(src, buf.as_mut_ptr().add(done), n) };
                });
                Some(())
            });
            if copied.flatten().is_none() {
                return false;
            }
            done += n;
        }
        true
    }

    fn write_mem(&self, addr: usize, buf: &[u8]) -> bool {
        let mut done = 0;
        while done < buf.len() {
            let va = addr + done;
            let off = va & 0xfff;
            let n = (crate::mem::PAGE_SIZE_4K - off).min(buf.len() - done);
            // As in read_mem: translate and copy under the slot
            // lock, so a concurrent exec/reap can't free or reuse
            // the translated page before the write lands in it.
            let copied = self.pmmu.with(|space| {
                let pa = M::translate(space, va)?;
                M::kmap(pa, |base| {
                    // SAFETY: as in read_mem, the write stays within
                    // the page, and the slot lock keeps it mapped.
                    let dst = unsafe { base.add(off) };
                    unsafe { ptr::copy_nonoverlapping(buf.as_ptr().add(done), dst, n) };
                    // The write doesn't know the page's permission, and a text
                    // page must stay coherent for instruction fetch, as Plan 9's
                    // procctlmemio flushes the icache after a write (it converts
                    // text to data first; r9 never shares text pages, so no
                    // conversion is needed, only the flush).  Flush through the
                    // kmap address, which is valid in the current address space;
                    // the target's user address is not.
                    M::flushva(dst as *const ());
                });
                Some(())
            });
            if copied.flatten().is_none() {
                return false;
            }
            done += n;
        }
        true
    }
}

/// A process.  See port::proc for its lifecycle.
pub struct Proc<A: ProcArch> {
    pub pid: u64,
    /// Run in the process's own context, with its address space active, to
    /// load its program and enter user mode.  It returns only on failure.
    /// None for a forked process, which starts in its parent's rfork, as
    /// Plan 9's kpfun is only a kernel process's.
    pub(crate) start: Option<fn()>,
    /// Its address space, in a slot of its own: an RFMEM child
    /// shares the parent's exact page-table root (the same inner
    /// `Arc` in a new slot), so the root and its leaf pages are
    /// released only when the last process sharing them reaps or
    /// execs.  See `PmmuSlot`.
    pub(crate) pmmu: Arc<PmmuSlot<A::Pmmu>>,
    pub(crate) kstack: A::KStack,
    pub(crate) label: A::Label,
    /// Its text, rodata, data and stack, as Plan 9's seg[]: every page of
    /// each is mapped.
    pub(crate) segments: Vec<UserSegment>,
    /// Private reserved VM intervals; only committed runs appear in segments.
    pub(crate) vm_regions: Vec<VirtRange>,
    /// The bss, which brk_ grows and shrinks (Plan 9's BSEG): every page from
    /// its start, rounded up, to its end is mapped.  None until it's set.
    pub(crate) bss: Option<VirtRange>,
    /// The process's file descriptors, as Plan 9's up->fgrp, which it may
    /// share with other processes.  newproc opens the console on 0, 1 and 2.
    /// None once it has exited, so pexit can let them go without allocating.
    pub(crate) fds: Option<Arc<Fds>>,
    /// The process's name space, as Plan 9's up->pgrp, which it may
    /// share with other processes.  newproc starts with an empty one.
    pub(crate) pgrp: Arc<Pgrp>,
    /// The process's environment, as Plan 9's up->egrp, which it may
    /// share with other processes.  newproc starts with an empty one.
    pub(crate) egrp: Arc<crate::devenv::Egrp>,
    /// The process's current directory, as Plan 9's up->dot: the
    /// channel a relative name walks from, unopened, as namec's
    /// Achdir gives it.  newproc starts at the name space root, an
    /// rfork child inherits a clone of its parent's, and exec keeps
    /// it.  None once it has exited, so pexit can let it go without
    /// allocating, as with fds: dropping it may block, as a mounted
    /// tree's clunk is an RPC, so it is dropped there, not in reap.
    pub(crate) dot: Option<Arc<Chan>>,
    /// Set by pexit.  Empty means success, as in Plan 9.
    pub(crate) exit_status: Vec<u8>,
    /// The error string of the last syscall that failed, NUL-terminated, as
    /// Plan 9's syserrstr.  errstr swaps it with the caller's buffer.
    pub(crate) errstr: [u8; sys::ERRMAX],
    pub(crate) state: State,
    /// Its FP/SIMD registers, while it isn't running.
    pub(crate) fp: A::Fp,
    /// The user thread pointer while the process is not running.
    pub(crate) user_tp: u64,
    /// The tick at which its quantum runs out, set when it's dispatched.
    pub(crate) quantum_end: u64,
    /// The next process on the run queue.
    pub(crate) next: *mut Proc<A>,
    /// The next process waiting for the QLock it waits for, as Plan 9's
    /// qnext.
    pub(crate) qnext: *mut Proc<A>,
    /// The process's own Rendez, for SLEEP, as Plan 9's up->sleep.
    pub(crate) sleep: Rendez,
    /// Its tsleep's timeout, as Plan 9's up->t: added and removed on every
    /// tsleep, and removed before the process is reaped.
    pub(crate) timer: Timer,
    /// The Rendez its tsleep's timeout should wake, cleared when the timeout
    /// fires, as Plan 9's up->trend.
    pub(crate) trend: *const Rendez,
    /// Why a wordwait (#309) last returned: 0 woken by wordwake,
    /// 1 its timeout expired. Written by whoever removes the
    /// waiter from the wait queue, before awakening it.
    pub(crate) word_wake_reason: u64,
    /// A wordwait timeout that fired before its waiter was
    /// published on the wait queue, latched by the timer callback
    /// under the queue lock (as trend latches a tsleep timeout):
    /// the waiter checks it under the same lock before enqueueing,
    /// so an early expiry is never discarded. Reset by word_wait
    /// before it arms the timer.
    pub(crate) word_timeout_expired: bool,
    /// Program name, NUL-terminated
    pub(crate) text: [u8; KNAMELEN],
    /// Its children's exits, which its children share.
    pub(crate) waitq: Arc<WaitQueue>,
    /// Its parent's wait queue, which its exit goes to, or None for a
    /// process the kernel started.
    pub(crate) parent: Option<Arc<WaitQueue>>,
    /// Its entry in the process table, as Plan 9's proctab holds it:
    /// what a device needs of it, mirrored as it changes.
    pub(crate) info: Arc<ProcInfo>,
}

/// The longest name the kernel holds in a fixed array, with its NUL, as
/// Plan 9's KNAMELEN.
pub const KNAMELEN: usize = 28;

/// A child's exit, as Plan 9's Waitmsg: its pid, and its message, empty if
/// it succeeded.
#[derive(Clone, Debug, PartialEq)]
pub struct Waitmsg {
    pub pid: u64,
    pub msg: Vec<u8>,
}

/// The most exits a wait queue holds, as Plan 9's pexit bounds a parent's
/// waitq: past it, an exit is dropped, so a parent that never waits can't
/// collect them without limit.
pub(crate) const MAXWAIT: usize = 128;

/// A process's children's exits, as Plan 9's waitq, nchild and waitr: shared,
/// through an Arc, by the process and each child it starts, which queues its
/// exit here, so there's no process table to find a parent in.  Once its
/// process has exited, nothing more is queued, and it goes when its last
/// child does.
pub struct WaitQueue {
    /// Taken with ilock, since a waiter's sleep checks it with IRQs masked.
    pub(crate) state: Lock<WaitState>,
    /// Where the process waits for an exit.
    pub(crate) waitr: Rendez,
    /// Held while the process waits, as Plan 9's qwaitr: one waiter at a
    /// time.
    pub(crate) qwaitr: QLock,
}

pub(crate) struct WaitState {
    /// Its children's exits, newest first, as Plan 9's waitq.
    pub(crate) exits: VecDeque<Waitmsg>,
    /// How many of its children are still alive, as Plan 9's nchild.
    pub(crate) nchild: usize,
    /// Whether its process is alive, as Plan 9's pexit checks its parent is.
    pub(crate) alive: bool,
}

impl WaitQueue {
    pub(crate) fn new() -> WaitQueue {
        WaitQueue {
            state: Lock::new("waitq", WaitState { exits: VecDeque::new(), nchild: 0, alive: true }),
            waitr: Rendez::new(),
            qwaitr: QLock::new(),
        }
    }
}

impl<A: ProcArch> Proc<A> {
    /// The process's kernel stack.
    pub fn kstack(&self) -> &A::KStack {
        &self.kstack
    }

    /// The process's segments, but for its bss.
    pub fn segments(&self) -> &[UserSegment] {
        &self.segments
    }

    /// The process's bss, if it's set.
    pub fn bss(&self) -> Option<VirtRange> {
        self.bss
    }

    /// The process's file descriptors.
    pub(crate) fn fds(&self) -> &Arc<Fds> {
        self.fds.as_ref().expect("a process that has exited has no descriptors")
    }

    /// The process's current directory.
    pub(crate) fn dot(&self) -> &Arc<Chan> {
        self.dot.as_ref().expect("a process that has exited has no current directory")
    }

    /// Set where it is in its life, and mirror it in its table entry,
    /// as the scheduler does whenever it moves a process.
    pub(crate) fn set_state(&mut self, state: State) {
        self.state = state;
        self.info.set_state(state);
    }
}

/// What a program starts with: its pc and stack pointer, and argc and argv,
/// which each architecture puts in its own registers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UserRegs {
    pub pc: usize,
    pub sp: usize,
    pub argc: usize,
    pub argv: usize,
}

/// A segment of a process's memory, as Plan 9's Segment: whole pages, all
/// mapped with `perm`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UserSegment {
    pub range: VirtRange,
    pub perm: Perm,
}

/// Ready processes, first in first out, linked through Proc::next.  Each is a
/// Box the queue owns, held as the raw pointer Box::into_raw gave it, so
/// queueing never allocates.
pub struct RunQueue<A: ProcArch> {
    head: *mut Proc<A>,
    tail: *mut Proc<A>,
    /// How many processes are asleep or waiting for a QLock, so the
    /// scheduler can tell nothing to run yet from nothing left.
    pub(crate) asleep: usize,
}

impl<A: ProcArch> RunQueue<A> {
    pub const fn new() -> Self {
        RunQueue { head: ptr::null_mut(), tail: ptr::null_mut(), asleep: 0 }
    }

    pub(crate) fn push(&mut self, p: Box<Proc<A>>) {
        let p = Box::into_raw(p);
        // An empty queue is a case of its own: pointing tail at the last
        // link, starting at head, would make the queue refer to itself, which
        // a static can't be built with.
        // SAFETY: p is from Box::into_raw, and so is tail, if it's not null.
        unsafe {
            (*p).next = ptr::null_mut();
            match self.tail.as_mut() {
                Some(tail) => tail.next = p,
                None => self.head = p,
            }
        }
        self.tail = p;
    }

    pub(crate) fn pop(&mut self) -> Option<Box<Proc<A>>> {
        if self.head.is_null() {
            return None;
        }
        // SAFETY: head is from Box::into_raw, and is taken off the queue
        // before it's turned back into a Box, so it's owned once.
        let p = unsafe { Box::from_raw(self.head) };
        self.head = p.next;
        if self.head.is_null() {
            self.tail = ptr::null_mut();
        }
        Some(p)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.head.is_null()
    }
}

impl<A: ProcArch> Default for RunQueue<A> {
    fn default() -> Self {
        Self::new()
    }
}

/// Where a process waits to be woken, as Plan 9's Rendez: the one process
/// asleep here, or null.  While it sleeps, the process is owned through this
/// pointer, from Box::into_raw, as the run queue owns a ready one.  It's a
/// Proc<A> for the one architecture the kernel runs, untyped so that code
/// that isn't generic over the architecture, such as a device, can hold a
/// Rendez.
pub struct Rendez {
    pub(crate) sleeper: Lock<*mut ()>,
}

impl Rendez {
    pub const fn new() -> Self {
        Rendez { sleeper: Lock::new("rendez", ptr::null_mut()) }
    }
}

/// A lock a process sleeps on while another holds it, as Plan 9's QLock:
/// the processes waiting for it queue, first in first out, and qunlock hands
/// it to the first.  While it waits, a process is owned through the queue,
/// as through a Rendez, and untyped for the same reason.
pub struct QLock {
    pub(crate) state: Lock<QState>,
}

pub(crate) struct QState {
    pub(crate) locked: bool,
    /// The waiting processes, Proc<A>s from Box::into_raw, linked through
    /// qnext, or null.
    pub(crate) head: *mut (),
    pub(crate) tail: *mut (),
}

impl QLock {
    pub const fn new() -> Self {
        let state = QState { locked: false, head: ptr::null_mut(), tail: ptr::null_mut() };
        QLock { state: Lock::new("qlock", state) }
    }
}

impl Default for QLock {
    fn default() -> Self {
        Self::new()
    }
}

impl Default for Rendez {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pagealloc::PageAllocError;

    /// An MMU whose address spaces are one byte each: every page of
    /// space `id` reads as `id`, so a handle naming the wrong space
    /// (a freed one, or an RFMEM sibling's) is visible in the byte.
    struct Spaces;

    std::thread_local! {
        static PAGE: core::cell::RefCell<[u8; crate::mem::PAGE_SIZE_4K]> =
            const { core::cell::RefCell::new([0; crate::mem::PAGE_SIZE_4K]) };
    }

    /// A one-shot gate a test can arm to pause a copy inside
    /// `kmap`: the copy announces itself on the sender, then waits
    /// for a release on the receiver.  Only copies of spaces 7 and
    /// 9 engage it, so the other test's spaces (1–3) never trip it
    /// when tests run in parallel.
    static COPY_GATE: std::sync::Mutex<
        Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>,
    > = std::sync::Mutex::new(None);

    impl MMU for Spaces {
        type Pmmu = u8;

        const UADDRTOP: usize = 0x1_0000_0000;
        const UTZERO: usize = 0x10000;
        const USTKTOP: usize = 0x1_0000_0000;
        const USTKSIZE: usize = 64 * 1024;

        fn newpmmu() -> Result<u8, PageAllocError> {
            Ok(0)
        }

        fn user_page_ok(_va: usize, _access: Access) -> bool {
            true
        }

        fn put(_va: usize, _pa: PhysAddr, _perm: Perm) -> Result<(), PutError> {
            Ok(())
        }

        fn unput(_va: usize) -> Option<PhysAddr> {
            None
        }

        fn translate(pmmu: &u8, _va: usize) -> Option<PhysAddr> {
            Some(PhysAddr::new(u64::from(*pmmu)))
        }

        fn kmap<R>(pa: PhysAddr, f: impl FnOnce(*mut u8) -> R) -> R {
            if matches!(pa.addr(), 7 | 9)
                && let Some((announce, release)) = COPY_GATE.lock().unwrap().take()
            {
                announce.send(()).unwrap();
                release.recv().unwrap();
            }
            PAGE.with(|page| {
                let mut page = page.borrow_mut();
                page.fill(pa.addr() as u8);
                f(page.as_mut_ptr())
            })
        }

        fn flush() {}
        fn flushva(_ptr: *const ()) {}

        unsafe fn switch(_pmmu: &u8) {}

        unsafe fn release(_pmmu: u8, _free_leaf: impl FnMut(PhysAddr)) {}
    }

    #[test]
    fn mem_handle_tracks_exec_replacing_the_address_space() {
        // A process's slot, and the /proc mem handle made from it
        // when the process was created.  The handle clones the
        // slot, not the space, so it adds no ownership: the
        // space's strong count is the slot's alone.
        let slot = Arc::new(PmmuSlot::new(Arc::new(1u8)));
        let mem = Spaces::proc_mem(&slot);
        assert!(!slot.is_shared(), "a handle is not an owner");
        let mut buf = [0; 1];
        assert!(mem.read_mem(0x10000, &mut buf));
        assert_eq!(buf, [1], "the space it was made for");

        // An RFMEM sibling shares the space through a slot of its
        // own; then the process execs, replacing its slot's
        // contents and detaching.  The handle must name the new
        // image, not the sibling's (still live) space, and the
        // sibling's slot still names the old one.
        let sibling = PmmuSlot::new(slot.share().expect("a space to share"));
        assert!(slot.same_space(&sibling) && slot.is_shared());
        let old = slot.replace(Arc::new(2u8)).expect("the old space");
        assert_eq!(*old, 1);
        assert!(!slot.same_space(&sibling) && !slot.is_shared());
        assert!(mem.read_mem(0x10000, &mut buf));
        assert_eq!(buf, [2], "after exec, the new space, not the sibling's");
        drop(old);
        drop(sibling);

        // Exec again with no sibling: the old space is freed, and
        // the handle must not dangle into its allocation.
        drop(slot.replace(Arc::new(3u8)));
        assert!(mem.read_mem(0x10000, &mut buf));
        assert_eq!(buf, [3], "after exec freed the old space");
        assert!(mem.write_mem(0x10000, b"x"));

        // Reaped: the slot is cleared and the handle fails closed
        // rather than naming freed or reused memory.
        drop(slot.clear());
        assert!(!mem.read_mem(0x10000, &mut buf), "reaped: no space");
        assert!(!mem.write_mem(0x10000, b"x"), "reaped: no space");
    }

    #[test]
    fn mem_copy_holds_the_slot_against_exec_and_reap() {
        use std::sync::mpsc;

        // Arm the copy gate; returns the channels to observe the
        // copy pausing inside kmap and to release it.
        fn arm() -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
            let (announce_tx, announce_rx) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel();
            *COPY_GATE.lock().unwrap() = Some((announce_tx, release_rx));
            (announce_rx, release_tx)
        }

        // Read vs exec: while the copy is paused after translate,
        // replacing the slot's space must wait — if it didn't, it
        // could free the translated page before the copy reads it.
        let slot = Arc::new(PmmuSlot::new(Arc::new(7u8)));
        let mem = Spaces::proc_mem(&slot);
        let (announced, release) = arm();
        let reader = {
            let mem = mem.clone();
            std::thread::spawn(move || {
                let mut buf = [0; 1];
                (mem.read_mem(0x10000, &mut buf), buf)
            })
        };
        announced.recv().unwrap();
        // Deterministic, no wall clock: while the copy is gated
        // inside kmap the slot lock itself must be held, so a
        // try_lock fails.  The old translate-then-copy code had
        // released it by now and this would succeed.
        assert!(
            slot.space.try_lock(&crate::mcslock::LockNode::new()).is_none(),
            "exec could replace the space mid-copy"
        );
        let (done_tx, done_rx) = mpsc::channel();
        let replacer = {
            let slot = slot.clone();
            std::thread::spawn(move || {
                let old = slot.replace(Arc::new(8u8)).expect("the old space");
                done_tx.send(*old).unwrap();
            })
        };
        release.send(()).unwrap();
        let (ok, buf) = reader.join().unwrap();
        assert!(ok && buf == [7], "the copy read the space it translated");
        assert_eq!(done_rx.recv().unwrap(), 7, "exec proceeded after the copy");
        replacer.join().unwrap();
        let mut buf = [0; 1];
        assert!(mem.read_mem(0x10000, &mut buf) && buf == [8], "then the new space");

        // Write vs reap: clearing the slot must likewise wait for
        // the write's copy, then the handle fails closed.
        let slot = Arc::new(PmmuSlot::new(Arc::new(9u8)));
        let mem = Spaces::proc_mem(&slot);
        let (announced, release) = arm();
        let writer = {
            let mem = mem.clone();
            std::thread::spawn(move || mem.write_mem(0x10000, b"z"))
        };
        announced.recv().unwrap();
        assert!(
            slot.space.try_lock(&crate::mcslock::LockNode::new()).is_none(),
            "reap could clear the slot mid-copy"
        );
        let (done_tx, done_rx) = mpsc::channel();
        let clearer = {
            let slot = slot.clone();
            std::thread::spawn(move || {
                let old = slot.clear().expect("the space");
                done_tx.send(*old).unwrap();
            })
        };
        release.send(()).unwrap();
        assert!(writer.join().unwrap(), "the write landed in the space it translated");
        assert_eq!(done_rx.recv().unwrap(), 9, "reap proceeded after the copy");
        clearer.join().unwrap();
        assert!(!mem.read_mem(0x10000, &mut buf), "reaped: no space");
    }

    #[test]
    fn relinquishing_a_shared_space_releases_it_exactly_once() {
        use std::sync::Barrier;
        use std::sync::atomic::{AtomicUsize, Ordering};

        // Two RFMEM siblings detaching at the same moment: each
        // relinquishes its ownership reference, and exactly one
        // must be handed the space to release.  With
        // Arc::try_unwrap both could fail and the release count
        // would stay at zero — the page tables would leak.
        let releases = Arc::new(AtomicUsize::new(0));
        let space = Arc::new(11u8);
        let siblings = [space.clone(), space];
        let barrier = Arc::new(Barrier::new(siblings.len()));
        let threads: Vec<_> = siblings
            .into_iter()
            .map(|sibling| {
                let barrier = barrier.clone();
                let releases = releases.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    if let Some(space) = relinquish_space(sibling) {
                        assert_eq!(space, 11);
                        releases.fetch_add(1, Ordering::SeqCst);
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(releases.load(Ordering::SeqCst), 1, "exactly one last release");

        // Sequentially, the first sibling to detach gets nothing
        // and the last gets the space.
        let space = Arc::new(12u8);
        assert_eq!(relinquish_space(space.clone()), None);
        assert_eq!(relinquish_space(space), Some(12));
    }
}
