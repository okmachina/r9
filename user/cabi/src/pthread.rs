//! Real pthread C ABI on RFMEM (#309), replacing the single-thread
//! C++ shim (#214). This is r9 runtime glue, not upstream Ladybird
//! code, so it is Rust: the C++→Rust preference assessment is that
//! translating our own shim helps (one heap, one startup, atomics
//! checked by the compiler) and no upstream file is touched.
//!
//! A thread is an RFMEM process sharing this address space. Its
//! stack and thread control block (TCB, pointed to by TPIDR_EL0)
//! are allocated before the rfork, because the shared layout is
//! immutable while siblings live: a bounded static pool covers the
//! common case with no allocation at all, and an explicit larger
//! stack size is heap-allocated before sharing (which can fail
//! EAGAIN while other threads live and the heap cannot grow —
//! honestly, rather than by growing the shared layout). The child
//! switches SP and installs its TCB in assembly before any
//! compiled code runs, reusing the #301 trampoline pattern.
//!
//! Blocking is the kernel wordwait/wordwake pair: mutex and
//! condition-variable words, the join state word, pthread_once and
//! __cxa_guard_* all sleep on it, so no wake is lost between a
//! check and a sleep. Cancellation is not implemented and fails
//! closed ENOSYS; there are no cleanup handlers, no signals, and
//! no ELF TLS — pthread keys are the TLS surface, plus the
//! per-thread errno in the TCB. A thread is rfork'd RFNOWAIT, so
//! its exit never enters the creator's Plan 9 AWAIT queue:
//! pthread_join reads TCB state, and an ordinary fork/await after
//! joins still gets the real child. A foreign nonzero TP (static
//! ELF TLS, manually set) is never dereferenced: errno falls back
//! to the static storage and pthread_create from such a thread
//! fails ENOSYS, since its TCB cannot be installed without
//! breaking the foreign TLS. Slot/key cleanup holds an exclusive
//! CLAIMED state through the whole cleanup (pthread_state.rs,
//! host-tested there); FREE is published only once the old heap
//! stack / key values are retired.

use crate::pthread_state::{
    DetachOutcome, JoinOutcome, KEY_ACTIVE, KEY_FREE, RWLOCK_WRITER, ReapOutcome, STATE_CLAIMED,
    STATE_EXITED, STATE_FREE, STATE_RUNNING, claim_free, claim_key_delete, claim_key_free,
    cond_wait_outcome, detach_slot, join_claim, key_is_active, load_thread_name, publish_free,
    publish_key, publish_running, reap_if_detached, rwlock_release_read, rwlock_release_write,
    rwlock_try_read, rwlock_try_write, store_thread_name,
};
use core::alloc::Layout;
use core::cell::UnsafeCell;
use core::ffi::{c_char, c_int, c_long, c_ulong, c_void};
use core::ptr;
use core::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};

const EPERM: c_int = 1;
const ESRCH: c_int = 3;
const EAGAIN: c_int = 11;
const EBUSY: c_int = 16;
const EINVAL: c_int = 22;
const EDEADLK: c_int = 35;
const ENOSYS: c_int = 38;
const ETIMEDOUT: c_int = 110;
const ERANGE: c_int = 34;

const MUTEX_MAGIC: u32 = 0x7239_6d78; // "r9mx"
const COND_MAGIC: u32 = 0x7239_6376; // "r9cv"
const RWLOCK_MAGIC: u32 = 0x7239_7277; // "r9rw"
const TCB_MAGIC: u64 = 0x7239_7463_6200_0001; // "r9tcb" + version

const MAX_THREADS: usize = 8;
const POOL_STACK: usize = 128 * 1024;
const MAX_KEYS: usize = 32;
const MAIN_ID: u64 = 1;

unsafe extern "C" {
    fn __errno_location() -> *mut c_int;
}

/// Per-thread state, pointed to by TPIDR_EL0 in a created thread.
/// native.rs's __errno_location reaches errno by offset (16)
/// without linking this module into programs that use no threads,
/// after validating the TP against the registered TCB addresses
/// (never by dereferencing it); the asserts below pin the layout
/// both sides rely on. `id` is atomic and `errno` an UnsafeCell:
/// both are written through shared references (creator before the
/// thread starts, the owning thread for errno), so neither may be
/// a plain field behind `&self`.
#[repr(C)]
struct Tcb {
    magic: u64,
    id: AtomicU64,
    errno: UnsafeCell<c_int>,
    detached: AtomicU32,
    start: AtomicUsize,
    arg: AtomicUsize,
    result: AtomicUsize,
    heap_stack: AtomicUsize,
    heap_stack_size: AtomicUsize,
    keys: [AtomicUsize; MAX_KEYS],
    name: [AtomicU8; 16],
}

impl Tcb {
    const fn new() -> Tcb {
        Tcb {
            magic: TCB_MAGIC,
            id: AtomicU64::new(0),
            errno: UnsafeCell::new(0),
            detached: AtomicU32::new(0),
            start: AtomicUsize::new(0),
            arg: AtomicUsize::new(0),
            result: AtomicUsize::new(0),
            heap_stack: AtomicUsize::new(0),
            heap_stack_size: AtomicUsize::new(0),
            keys: [const { AtomicUsize::new(0) }; MAX_KEYS],
            name: [const { AtomicU8::new(0) }; 16],
        }
    }

    fn id(&self) -> u64 {
        self.id.load(Ordering::SeqCst)
    }
}

// SAFETY: every field is atomic except magic (written only by
// the const initializer, read thereafter) and errno, whose cell
// is touched only by the owning thread through its TP — or by a
// creator resetting it while the slot is CLAIMED and the thread
// has not started, which excludes the owner by construction.
unsafe impl Sync for Tcb {}

// The TCB layout native.rs relies on by offset: magic at 0, the
// AtomicU64 id at 8 (one 8-byte word), errno at 16 (one c_int).
const _: () = assert!(core::mem::offset_of!(Tcb, magic) == 0);
const _: () = assert!(core::mem::offset_of!(Tcb, id) == 8);
const _: () = assert!(core::mem::size_of::<AtomicU64>() == 8);
const _: () = assert!(core::mem::offset_of!(Tcb, errno) == 16);
const _: () = assert!(core::mem::size_of::<UnsafeCell<c_int>>() == 4);
const _: () = assert!(core::mem::align_of::<Tcb>() >= 8);

#[repr(C, align(16))]
struct Slot {
    state: AtomicU32,
    generation: AtomicU32,
    tcb: Tcb,
    stack: UnsafeCell<[u8; POOL_STACK]>,
}

// SAFETY: the stack bytes are written only through the owning
// thread's SP; every other field is atomic or set before the
// thread starts and read after it exits.
unsafe impl Sync for Slot {}

impl Slot {
    const fn new() -> Slot {
        Slot {
            state: AtomicU32::new(STATE_FREE),
            generation: AtomicU32::new(0),
            tcb: Tcb::new(),
            stack: UnsafeCell::new([0; POOL_STACK]),
        }
    }
}

static SLOTS: [Slot; MAX_THREADS] = [const { Slot::new() }; MAX_THREADS];
static MAIN_TCB: Tcb = Tcb::new();

/// The stack an exiting thread switches to before publishing its
/// final state, so its pool stack can be reused the moment the
/// state is visible. The exit trampoline is register-only after
/// the switch and never writes this stack, so one shared exit
/// stack serves every exiting thread.
#[repr(C, align(16))]
struct ExitStack([u8; 4096]);
static EXIT_STACK: ExitStack = ExitStack([0; 4096]);

fn get_tp() -> u64 {
    let value;
    // SAFETY: EL0 may read its own thread pointer register.
    unsafe {
        core::arch::asm!("mrs {value}, tpidr_el0", value = out(reg) value, options(nomem, nostack, preserves_flags));
    }
    value
}

fn set_tp(value: u64) {
    // SAFETY: the caller owns this thread's TP; see pthread_create
    // for when the main thread's is installed.
    unsafe {
        core::arch::asm!("msr tpidr_el0, {value}", value = in(reg) value, options(nomem, nostack, preserves_flags));
    }
}

/// Whether `tp` names one of our TCBs, by address equality
/// against the main TCB and the slot pool only. A foreign TP is
/// never dereferenced: static ELF TLS or a manually set value
/// need not point at mapped TCB storage.
fn known_tcb(tp: u64) -> Option<&'static Tcb> {
    if tp == (&raw const MAIN_TCB).addr() as u64 {
        return Some(&MAIN_TCB);
    }
    SLOTS.iter().find(|slot| (&raw const slot.tcb).addr() as u64 == tp).map(|slot| &slot.tcb)
}

/// This thread's TCB, or None for the main thread before its TCB
/// is installed (TP 0) and for foreign TP values, which are not
/// ours to interpret.
fn current_tcb() -> Option<&'static Tcb> {
    let tp = get_tp();
    if tp == 0 {
        return None;
    }
    let tcb = known_tcb(tp)?;
    // The address is one of our statics, so reading the magic is
    // safe; it stays as a layout/version check, not as the
    // validation itself.
    debug_assert_eq!(tcb.magic, TCB_MAGIC);
    Some(tcb)
}

/// A nonzero TP that is not one of our TCBs: static ELF TLS or a
/// manually set value. Such a thread has no TCB we may install
/// over its TP, so pthread_create from it fails ENOSYS.
fn foreign_tp() -> bool {
    let tp = get_tp();
    tp != 0 && known_tcb(tp).is_none()
}

fn self_id() -> u64 {
    current_tcb().map_or(MAIN_ID, |tcb| tcb.id())
}

/// The TCB for `id`, if it names a live or exited-but-unjoined
/// created thread. The generation in the id stops a stale id from
/// naming a reused slot.
fn slot_for(id: u64) -> Option<&'static Slot> {
    let index = (id & 0xff).checked_sub(2)? as usize;
    let generation = (id >> 8) as u32;
    let slot = SLOTS.get(index)?;
    // FREE names nobody; CLAIMED is exclusively owned by a
    // creator initialising it or a joiner/reaper cleaning it up,
    // and is not nameable until it publishes RUNNING (a stale id
    // must not observe a slot mid-initialisation, before its
    // generation/id are the new thread's).
    let state = slot.state.load(Ordering::SeqCst);
    if slot.generation.load(Ordering::SeqCst) != generation
        || state == STATE_FREE
        || state == STATE_CLAIMED
    {
        return None;
    }
    Some(slot)
}

/// The slot an id's index names, whatever its state: join and
/// detach resolve through this and let the state machine
/// (join_claim/detach_slot) wait out transient CLAIMED states —
/// a reaper inspecting an exited joinable slot — instead of
/// treating the inspection as disappearance. Generation is
/// validated inside those loops, under the claim where it
/// matters; slot_for above remains for name lookup, where a
/// transient ESRCH is acceptable.
fn slot_by_id(id: u64) -> Option<&'static Slot> {
    let index = (id & 0xff).checked_sub(2)? as usize;
    SLOTS.get(index)
}

fn wait_word(word: &AtomicU32, expected: u32, timeout_ms: i64) -> i64 {
    // SAFETY: word is a live, aligned u32 in this address space.
    unsafe { libc::word_wait(word.as_ptr(), expected, timeout_ms) }
}

fn wake_word(word: &AtomicU32, n: u32) {
    // SAFETY: as wait_word.
    unsafe { libc::word_wake(word.as_ptr(), n) };
}

/// Free a slot's heap stack, if it has one. Only called once the
/// thread that ran on it has published its final state from the
/// exit stack, or before it ever started.
fn free_heap_stack(tcb: &Tcb) {
    let ptr = tcb.heap_stack.swap(0, Ordering::SeqCst);
    let size = tcb.heap_stack_size.swap(0, Ordering::SeqCst);
    if ptr != 0 {
        // SAFETY: allocated by pthread_create with this layout and
        // no longer in use, as above.
        unsafe {
            libc::heap_release(
                ptr::NonNull::new(ptr::with_exposed_provenance_mut(ptr)).expect("nonzero"),
            );
        }
        let _ = size;
    }
}

/// Reap exited detached slots (a detach that raced the exit can
/// leave one): claim the slot exclusively (EXITED -> CLAIMED),
/// validate detached under the claim, retire its heap stack
/// under the claim, and only then publish FREE. Publishing FREE
/// first would let a creator claim the slot and install a new
/// heap stack that this reaper, resumed after a preemption,
/// would then free from under the new thread; validating
/// detached before the claim would let a stale observation
/// claim a replacement joinable thread instead. Both
/// interleavings are host-tested in pthread_state.rs.
fn reap_detached() {
    for slot in &SLOTS {
        let outcome = reap_if_detached(&slot.state, &slot.tcb.detached, || {
            free_heap_stack(&slot.tcb);
        });
        if outcome != ReapOutcome::NotExited {
            // Reaped publishes FREE, Restored republishes EXITED:
            // either way a waiter on the state word (a joiner
            // that saw CLAIMED) must re-check.
            wake_word(&slot.state, u32::MAX);
        }
    }
}

/// rfork(RFPROC|RFMEM|RFNOWAIT) for a thread, in assembly: the
/// child must not run compiled code on the parent's stack or
/// with the parent's TP for even one instruction, so the syscall
/// is made here and SP/TPIDR_EL0 are switched before branching
/// to `entry` with `arg` in x0 and no return address. The parent
/// returns the pid, or -1. Reuses the #301 trampoline pattern.
/// RFNOWAIT is load-bearing: without it the kernel queues every
/// thread's exit in the creator's ordinary Plan 9 AWAIT queue,
/// which pthread_join never consumes — a later fork/await would
/// return a pthread's pid/status, and repeated threads could
/// fill MAXWAIT and lose real process exits.
///
/// # Safety
/// `child_sp` is the aligned top of a stack nothing else uses,
/// `child_tp` points at the child's TCB, and `entry` never
/// returns.
#[unsafe(naked)]
unsafe extern "C" fn thread_rfork(
    child_sp: usize,
    child_tp: u64,
    entry: extern "C" fn(usize) -> !,
    arg: usize,
) -> i64 {
    core::arch::naked_asm!(
        "stp x19, x20, [sp, #-48]!",
        "stp x21, x22, [sp, #16]",
        "mov x19, x0",
        "mov x20, x1",
        "mov x21, x2",
        "mov x22, x3",
        "mov x0, {flags}",
        "mov x8, {rfork}",
        "svc #0",
        "cbnz x0, 1f",
        "mov sp, x19",
        "msr tpidr_el0, x20",
        "mov x0, x22",
        "mov x30, xzr",
        "br x21",
        "1:",
        "ldp x21, x22, [sp, #16]",
        "ldp x19, x20, [sp], #48",
        "ret",
        flags = const (libc::RFPROC | libc::RFMEM | libc::RFNOWAIT) as u64,
        rfork = const sys::RFORK,
    );
}

/// Publish `final_state` on `state` and exit this process,
/// register-only on the shared exit stack: once the state is
/// visible the pool stack and TCB may be reused, so nothing here
/// may touch them. Wakes every waiter on the state word (a
/// joiner) before exiting.
///
/// # Safety
/// `state` is a slot's state word; this never returns.
#[unsafe(naked)]
unsafe extern "C" fn publish_and_exit(
    state: *const AtomicU32,
    final_state: u32,
    exit_sp: usize,
) -> ! {
    core::arch::naked_asm!(
        "mov x19, x0",
        "mov w20, w1",
        "mov sp, x2",
        "str w20, [x19]",
        "dmb ish",
        "mov x0, x19",
        "mov w1, #-1",
        "mov x8, {wordwake}",
        "svc #0",
        "mov x0, xzr",
        "mov x8, {exits}",
        "svc #0",
        "2: b 2b",
        wordwake = const sys::WORDWAKE,
        exits = const sys::EXITS,
    );
}

fn exit_stack_top() -> usize {
    (&raw const EXIT_STACK).addr() + 4096
}

/// Run key destructors for this thread, as pthread_exit requires:
/// repeat while destructors set new values, bounded.
fn run_key_destructors(tcb: &Tcb) {
    for _ in 0..4 {
        let mut any = false;
        for (key, value) in tcb.keys.iter().enumerate() {
            let v = value.swap(0, Ordering::SeqCst);
            if v != 0 {
                any = true;
                let dtor = KEY_DESTRUCTORS[key].load(Ordering::SeqCst);
                if dtor != 0 {
                    // SAFETY: stored by pthread_key_create as a
                    // destructor function pointer.
                    let f: extern "C" fn(*mut c_void) = unsafe { core::mem::transmute(dtor) };
                    f(ptr::with_exposed_provenance_mut(v));
                }
            }
        }
        if !any {
            break;
        }
    }
}

/// Exit this thread with `result`: destructors, then publish the
/// final state from the exit stack and exit the process. The main
/// thread exits its process; RFMEM siblings keep running in the
/// shared space, as POSIX requires of pthread_exit in main.
fn exit_thread(result: usize) -> ! {
    let Some(tcb) = current_tcb() else {
        // No TCB installed. With TP == 0 this is the main thread
        // before its first pthread_create, and it may still hold
        // key values: pthread_setspecific falls back to MAIN_TCB
        // there, so its destructors must run. With a foreign TP,
        // setspecific was refused (EINVAL) and there is no TCB of
        // ours to destruct — fail closed and just exit.
        if get_tp() == 0 {
            run_key_destructors(&MAIN_TCB);
        }
        libc::exits("");
    };
    if tcb.id() == MAIN_ID {
        run_key_destructors(tcb);
        libc::exits("");
    }
    run_key_destructors(tcb);
    tcb.result.store(result, Ordering::SeqCst);
    core::sync::atomic::fence(Ordering::SeqCst);
    let slot = slot_for(tcb.id()).expect("a created thread's slot");
    let final_state =
        if tcb.detached.load(Ordering::SeqCst) != 0 { STATE_FREE } else { STATE_EXITED };
    // SAFETY: slot.state outlives the thread; the trampoline
    // switches to the exit stack before publishing, so reuse of
    // the pool stack/TCB after publication cannot race it.
    unsafe { publish_and_exit(&slot.state, final_state, exit_stack_top()) }
}

/// A created thread's first compiled code, on its own stack with
/// its TCB installed.
extern "C" fn thread_start(slot_addr: usize) -> ! {
    let slot = ptr::with_exposed_provenance::<Slot>(slot_addr);
    // SAFETY: pthread_create stored start/arg in this slot before
    // the rfork, and the slot is this thread's until it exits.
    let (start, arg) = unsafe {
        ((*slot).tcb.start.load(Ordering::SeqCst), (*slot).tcb.arg.load(Ordering::SeqCst))
    };
    // SAFETY: start was the caller's start routine.
    let f: extern "C" fn(*mut c_void) -> *mut c_void = unsafe { core::mem::transmute(start) };
    let result = f(ptr::with_exposed_provenance_mut(arg));
    exit_thread(result.addr())
}

#[repr(C)]
struct Attr {
    stack_size: usize,
    detached: c_int,
}

#[unsafe(no_mangle)]
extern "C" fn pthread_self() -> c_ulong {
    self_id()
}

#[unsafe(no_mangle)]
extern "C" fn pthread_equal(a: c_ulong, b: c_ulong) -> c_int {
    c_int::from(a == b)
}

/// # Safety
/// `thread` is writable or null-checked here; `start` is a valid
/// start routine; `attr` is null or a valid attribute object.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_create(
    thread: *mut c_ulong,
    attr: *const Attr,
    start: Option<extern "C" fn(*mut c_void) -> *mut c_void>,
    arg: *mut c_void,
) -> c_int {
    let Some(start) = start else { return EINVAL };
    if thread.is_null() {
        return EINVAL;
    }
    let (stack_size, detached) = if attr.is_null() {
        (0, false)
    } else {
        // SAFETY: caller supplied a valid attr.
        unsafe { ((*attr).stack_size, (*attr).detached != 0) }
    };
    if stack_size != 0 && stack_size < 16 * 1024 {
        return EINVAL;
    }
    // A foreign nonzero TP (static ELF TLS, manually set) cannot
    // have a TCB installed over it without breaking that TLS, and
    // this thread would have no identity of its own: fail closed
    // ENOSYS rather than pretending it is the main thread. The TP
    // is compared by address only, never dereferenced.
    if foreign_tp() {
        return ENOSYS;
    }
    // Install the main thread's TCB on first use, so its errno and
    // keys are its own from here on.
    if get_tp() == 0 {
        // Preserve the main thread's errno across the switch from
        // the static storage to its TCB field.
        // SAFETY: __errno_location names this thread's errno.
        let saved_errno = unsafe { *__errno_location() };
        MAIN_TCB.id.store(MAIN_ID, Ordering::SeqCst);
        // Register before installing, so __errno_location finds
        // the TCB known the moment the TP names it.
        crate::native::register_known_tcb((&raw const MAIN_TCB).addr());
        set_tp((&raw const MAIN_TCB).addr() as u64);
        // SAFETY: as above, now the TCB field.
        unsafe { *__errno_location() = saved_errno };
    }
    reap_detached();
    // Claim a free slot exclusively (FREE -> CLAIMED) for the
    // whole initialisation; it publishes RUNNING only once the
    // TCB is the new thread's, just before the rfork.
    let mut claimed = None;
    for (index, slot) in SLOTS.iter().enumerate() {
        if claim_free(&slot.state) {
            claimed = Some((index, slot));
            break;
        }
    }
    let Some((index, slot)) = claimed else { return EAGAIN };
    // A previous detached thread's heap stack is freed by whoever
    // reuses the slot, under this claim; it published FREE from
    // the exit stack, register-only, so nothing of it can race
    // the free, and no second creator can claim the slot until
    // this one publishes RUNNING or FREE.
    free_heap_stack(&slot.tcb);
    let generation = slot.generation.fetch_add(1, Ordering::SeqCst) + 1;
    let id = (u64::from(generation) << 8) | (index as u64 + 2);
    // Stack: pool by default, heap before sharing if a larger one
    // was asked for.
    let stack_top = if stack_size > POOL_STACK {
        let Ok(layout) = Layout::from_size_align(stack_size, 16) else {
            publish_free(&slot.state);
            wake_word(&slot.state, u32::MAX);
            return EINVAL;
        };
        match libc::heap_allocate(layout) {
            Some(p) => {
                slot.tcb.heap_stack.store(p.as_ptr().addr(), Ordering::SeqCst);
                slot.tcb.heap_stack_size.store(stack_size, Ordering::SeqCst);
                p.as_ptr().addr() + stack_size
            }
            None => {
                publish_free(&slot.state);
                wake_word(&slot.state, u32::MAX);
                return EAGAIN;
            }
        }
    } else {
        slot.stack.get().addr() + POOL_STACK
    };
    // Initialise the TCB before sharing, under the claim. Errno
    // resets on slot reuse: a new thread starts with errno 0, not
    // its predecessor's.
    slot.tcb.id.store(id, Ordering::SeqCst);
    // SAFETY: the slot is CLAIMED and the thread has not started,
    // so no owner can touch this errno cell concurrently.
    unsafe { *slot.tcb.errno.get() = 0 };
    slot.tcb.detached.store(u32::from(detached), Ordering::SeqCst);
    slot.tcb.start.store(start as usize, Ordering::SeqCst);
    slot.tcb.arg.store(arg.addr(), Ordering::SeqCst);
    slot.tcb.result.store(0, Ordering::SeqCst);
    for key in &slot.tcb.keys {
        key.store(0, Ordering::SeqCst);
    }
    for b in &slot.tcb.name {
        b.store(0, Ordering::SeqCst);
    }
    // SAFETY: thread is writable, checked above.
    unsafe { *thread = id };
    // Register the TCB before any TP can name it, then publish
    // RUNNING: from here the id names the slot and the thread may
    // exit (publishing EXITED/FREE) as soon as it is rfork'd.
    crate::native::register_known_tcb((&raw const slot.tcb).addr());
    core::sync::atomic::fence(Ordering::SeqCst);
    publish_running(&slot.state);
    // A join/detach may be waiting out this slot's CLAIMED
    // initialisation; wake it to re-observe (and reject the
    // replacement generation) rather than sleep through.
    wake_word(&slot.state, u32::MAX);
    // SAFETY: stack_top is this slot's stack top, the TCB is
    // initialised, and thread_start never returns.
    let pid = unsafe {
        thread_rfork(
            stack_top & !15,
            (&raw const slot.tcb).addr() as u64,
            thread_start,
            (&raw const *slot).addr(),
        )
    };
    if pid < 0 {
        // No thread started; reclaim the slot exclusively before
        // retiring its heap stack and publishing FREE. (A joiner
        // racing the failed create may claim EXITED only, never
        // RUNNING, so this claim cannot lose to one; a detach may
        // have set the flag, which the next create overwrites.)
        if slot
            .state
            .compare_exchange(STATE_RUNNING, STATE_CLAIMED, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            free_heap_stack(&slot.tcb);
            publish_free(&slot.state);
            wake_word(&slot.state, u32::MAX);
        }
        return EAGAIN;
    }
    0
}

/// # Safety
/// `retval` is null or writable.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_join(thread: c_ulong, retval: *mut *mut c_void) -> c_int {
    if thread == self_id() {
        return EDEADLK;
    }
    let Some(slot) = slot_by_id(thread) else { return ESRCH };
    // One retry loop over lookup/wait/claim (join_claim): a
    // reaper transiently claiming this exited joinable slot
    // during an unrelated create, or winning the claim CAS and
    // restoring EXITED, retries instead of returning ESRCH for
    // a perfectly valid join. Generation and detached are
    // rechecked under the successful claim.
    match join_claim(
        &slot.state,
        &slot.generation,
        (thread >> 8) as u32,
        &slot.tcb.detached,
        |state| {
            wait_word(&slot.state, state, -1);
        },
        || {},
    ) {
        JoinOutcome::Claimed => {}
        JoinOutcome::NoSuchThread => {
            wake_word(&slot.state, u32::MAX);
            return ESRCH;
        }
        JoinOutcome::Detached => {
            wake_word(&slot.state, u32::MAX);
            return EINVAL;
        }
    }
    if !retval.is_null() {
        // SAFETY: caller supplied writable retval.
        unsafe {
            *retval = ptr::with_exposed_provenance_mut(slot.tcb.result.load(Ordering::SeqCst));
        }
    }
    free_heap_stack(&slot.tcb);
    publish_free(&slot.state);
    wake_word(&slot.state, u32::MAX);
    0
}

#[unsafe(no_mangle)]
extern "C" fn pthread_detach(thread: c_ulong) -> c_int {
    let Some(slot) = slot_by_id(thread) else { return ESRCH };
    // As join: a reaper's transient CLAIMED inspection of an
    // exited joinable slot is waited out, not reported ESRCH.
    let outcome = detach_slot(
        &slot.state,
        &slot.generation,
        (thread >> 8) as u32,
        &slot.tcb.detached,
        |state| {
            wait_word(&slot.state, state, -1);
        },
        || {},
    );
    wake_word(&slot.state, u32::MAX);
    match outcome {
        DetachOutcome::Detached => {
            // If it already exited, reap it now; if the exit
            // races us, reap_detached at the next create
            // collects it.
            reap_detached();
            0
        }
        DetachOutcome::NoSuchThread => ESRCH,
        DetachOutcome::AlreadyDetached => EINVAL,
    }
}

#[unsafe(no_mangle)]
extern "C" fn pthread_exit(result: *mut c_void) -> ! {
    exit_thread(result.addr())
}

#[unsafe(no_mangle)]
extern "C" fn pthread_cancel(_thread: c_ulong) -> c_int {
    ENOSYS // no cancellation; fail closed, never pretend
}

/// # Safety
/// `attr` is writable or null-checked here.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_attr_init(attr: *mut Attr) -> c_int {
    if attr.is_null() {
        return EINVAL;
    }
    // SAFETY: caller supplied writable attr.
    unsafe {
        (*attr).stack_size = 0;
        (*attr).detached = 0;
    }
    0
}

/// # Safety
/// `attr` is a valid attribute object or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_attr_destroy(attr: *mut Attr) -> c_int {
    if attr.is_null() { EINVAL } else { 0 }
}

/// # Safety
/// `attr` is a valid attribute object or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_attr_setstacksize(attr: *mut Attr, size: usize) -> c_int {
    if attr.is_null() {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe { (*attr).stack_size = size };
    0
}

/// # Safety
/// `attr`/`size` are valid or null-checked here.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_attr_getstacksize(attr: *const Attr, size: *mut usize) -> c_int {
    if attr.is_null() || size.is_null() {
        return EINVAL;
    }
    // SAFETY: caller supplied valid pointers.
    unsafe { *size = (*attr).stack_size };
    0
}

/// # Safety
/// `attr` is a valid attribute object or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_attr_setdetachstate(attr: *mut Attr, state: c_int) -> c_int {
    if attr.is_null() || (state != 0 && state != 1) {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe { (*attr).detached = state };
    0
}

/// # Safety
/// `attr`/`state` are valid or null-checked here.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_attr_getdetachstate(attr: *const Attr, state: *mut c_int) -> c_int {
    if attr.is_null() || state.is_null() {
        return EINVAL;
    }
    // SAFETY: caller supplied valid pointers.
    unsafe { *state = (*attr).detached };
    0
}

fn tcb_for(id: u64) -> Option<&'static Tcb> {
    if id == MAIN_ID {
        return Some(&MAIN_TCB);
    }
    slot_for(id).map(|slot| &slot.tcb)
}

/// # Safety
/// `name` is a valid C string or null-checked here.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_setname_np(thread: c_ulong, name: *const c_char) -> c_int {
    if name.is_null() {
        return EINVAL;
    }
    let Some(tcb) = tcb_for(thread) else { return ESRCH };
    // At most 15 bytes, byte 15 always zero (store_thread_name):
    // a concurrent getter can never snapshot 16 nonzero bytes.
    // SAFETY: name is NUL-terminated; reads stop at the NUL or
    // after 15 bytes, whichever comes first.
    store_thread_name(&tcb.name, |i| unsafe { *name.add(i) });
    0
}

/// # Safety
/// `buf` is writable for `len` bytes or null-checked here.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_getname_np(thread: c_ulong, buf: *mut c_char, len: usize) -> c_int {
    if buf.is_null() || len == 0 {
        return EINVAL;
    }
    let Some(tcb) = tcb_for(thread) else { return ESRCH };
    // Bounded even on a torn snapshot (load_thread_name): n <= 15.
    let (name, n) = load_thread_name(&tcb.name);
    if len <= n {
        return ERANGE;
    }
    for (i, &b) in name[..n].iter().enumerate() {
        // SAFETY: len > n, so buf has room through the NUL.
        unsafe { *buf.add(i) = b };
    }
    // SAFETY: as above.
    unsafe { *buf.add(n) = 0 };
    0
}

// --- Keys (TLS) -----------------------------------------------------

/// Per-key state (KEY_FREE/KEY_ACTIVE/KEY_CLAIMED, pthread_state.rs).
static KEY_STATES: [AtomicU32; MAX_KEYS] = [const { AtomicU32::new(KEY_FREE) }; MAX_KEYS];
static KEY_DESTRUCTORS: [AtomicUsize; MAX_KEYS] = [const { AtomicUsize::new(0) }; MAX_KEYS];

/// # Safety
/// `key` is writable or null-checked here.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_key_create(
    key: *mut c_ulong,
    destructor: Option<extern "C" fn(*mut c_void)>,
) -> c_int {
    if key.is_null() {
        return EINVAL;
    }
    for (i, state) in KEY_STATES.iter().enumerate() {
        // Claim the index (FREE -> CLAIMED) while the destructor
        // is stored, then publish ACTIVE: the key is never usable
        // with a stale destructor, and a deleting key (also
        // CLAIMED) cannot be reused until its cleanup publishes
        // FREE.
        if claim_key_free(state) {
            KEY_DESTRUCTORS[i].store(destructor.map_or(0, |f| f as usize), Ordering::SeqCst);
            publish_key(state, KEY_ACTIVE);
            // SAFETY: caller supplied writable key.
            unsafe { *key = i as c_ulong };
            return 0;
        }
    }
    EAGAIN
}

#[unsafe(no_mangle)]
extern "C" fn pthread_key_delete(key: c_ulong) -> c_int {
    let Some(state) = KEY_STATES.get(key as usize) else { return EINVAL };
    // Claim the key exclusively (ACTIVE -> CLAIMED) for the whole
    // cleanup; publish FREE only after values and destructor are
    // cleared. Freeing first would let a concurrent key_create
    // reuse the index and install new values/destructor that this
    // delete then clears from under it.
    if !claim_key_delete(state) {
        return EINVAL;
    }
    // Values become NULL in every thread, as POSIX requires, so a
    // reused key cannot observe a previous key's values.
    MAIN_TCB.keys[key as usize].store(0, Ordering::SeqCst);
    for slot in &SLOTS {
        slot.tcb.keys[key as usize].store(0, Ordering::SeqCst);
    }
    KEY_DESTRUCTORS[key as usize].store(0, Ordering::SeqCst);
    publish_key(state, KEY_FREE);
    0
}

#[unsafe(no_mangle)]
extern "C" fn pthread_setspecific(key: c_ulong, value: *const c_void) -> c_int {
    if KEY_STATES.get(key as usize).is_none_or(|s| !key_is_active(s)) {
        return EINVAL;
    }
    if foreign_tp() {
        return EINVAL; // no TCB of its own; not the main thread's
    }
    let tcb = current_tcb().unwrap_or(&MAIN_TCB);
    tcb.keys[key as usize].store(value.addr(), Ordering::SeqCst);
    0
}

#[unsafe(no_mangle)]
extern "C" fn pthread_getspecific(key: c_ulong) -> *mut c_void {
    if KEY_STATES.get(key as usize).is_none_or(|s| !key_is_active(s)) || foreign_tp() {
        return ptr::null_mut();
    }
    let tcb = current_tcb().unwrap_or(&MAIN_TCB);
    ptr::with_exposed_provenance_mut(tcb.keys[key as usize].load(Ordering::SeqCst))
}

// --- Once -----------------------------------------------------------

/// # Safety
/// `once` points at a pthread_once_t (one u32 state word, zeroed
/// by PTHREAD_ONCE_INIT); `init` is a valid routine.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_once(once: *mut AtomicU32, init: Option<extern "C" fn()>) -> c_int {
    let (Some(once), Some(init)) = (unsafe { once.as_ref() }, init) else {
        return EINVAL;
    };
    loop {
        match once.load(Ordering::SeqCst) {
            2 => return 0,
            0 => {
                if once.compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
                    init();
                    once.store(2, Ordering::SeqCst);
                    wake_word(once, u32::MAX);
                    return 0;
                }
            }
            _ => {
                wait_word(once, 1, -1);
            }
        }
    }
}

// --- Mutex ----------------------------------------------------------

#[repr(C)]
struct Mutex {
    magic: u32,
    kind: c_int,
    owner: AtomicU64,
    count: AtomicU32,
    wait: AtomicU32,
}

#[repr(C)]
struct MutexAttr {
    kind: c_int,
}

const MUTEX_NORMAL: c_int = 0;
const MUTEX_RECURSIVE: c_int = 1;
const MUTEX_ERRORCHECK: c_int = 2;

fn valid_mutex(m: *const Mutex) -> Option<&'static Mutex> {
    // SAFETY: caller passes a pthread_mutex_t or null; the magic
    // is read only after the null check, and the object outlives
    // the call by the pthread contract.
    let m = unsafe { m.as_ref() }?;
    (m.magic == MUTEX_MAGIC).then_some(m)
}

/// # Safety
/// `mutex` is writable; `attr` is null or valid.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutex_init(mutex: *mut Mutex, attr: *const MutexAttr) -> c_int {
    if mutex.is_null() {
        return EINVAL;
    }
    let kind = if attr.is_null() {
        MUTEX_NORMAL
    } else {
        // SAFETY: caller supplied valid attr.
        unsafe { (*attr).kind }
    };
    if !(MUTEX_NORMAL..=MUTEX_ERRORCHECK).contains(&kind) {
        return EINVAL;
    }
    // SAFETY: caller supplied writable mutex storage.
    unsafe {
        ptr::write(
            mutex,
            Mutex {
                magic: MUTEX_MAGIC,
                kind,
                owner: AtomicU64::new(0),
                count: AtomicU32::new(0),
                wait: AtomicU32::new(0),
            },
        );
    }
    0
}

/// # Safety
/// `mutex` is a valid mutex or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutex_destroy(mutex: *mut Mutex) -> c_int {
    let Some(m) = valid_mutex(mutex) else { return EINVAL };
    if m.owner.load(Ordering::SeqCst) != 0 {
        return EBUSY;
    }
    // SAFETY: as above.
    unsafe { (*mutex).magic = 0 };
    0
}

fn mutex_lock_inner(m: &Mutex, try_only: bool) -> c_int {
    let me = self_id();
    loop {
        // Snapshot the wait word before trying to acquire: an
        // unlock after the snapshot bumps it, so the wait below
        // returns at once instead of sleeping through the wake.
        let seq = m.wait.load(Ordering::SeqCst);
        if m.owner.compare_exchange(0, me, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
            m.count.store(1, Ordering::SeqCst);
            return 0;
        }
        if m.owner.load(Ordering::SeqCst) == me {
            if m.kind == MUTEX_RECURSIVE {
                m.count.fetch_add(1, Ordering::SeqCst);
                return 0;
            }
            // ERRORCHECK reports EDEADLK; NORMAL relock is
            // undefined in POSIX and EDEADLK is the honest
            // fail-closed answer, as the single-thread shim had.
            // trylock of a held mutex is EBUSY either way.
            return if try_only { EBUSY } else { EDEADLK };
        }
        if try_only {
            return EBUSY;
        }
        wait_word(&m.wait, seq, -1);
    }
}

/// # Safety
/// `mutex` is a valid mutex or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutex_lock(mutex: *mut Mutex) -> c_int {
    let Some(m) = valid_mutex(mutex) else { return EINVAL };
    mutex_lock_inner(m, false)
}

/// # Safety
/// `mutex` is a valid mutex or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutex_trylock(mutex: *mut Mutex) -> c_int {
    let Some(m) = valid_mutex(mutex) else { return EINVAL };
    mutex_lock_inner(m, true)
}

/// # Safety
/// `mutex` is a valid mutex or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutex_unlock(mutex: *mut Mutex) -> c_int {
    let Some(m) = valid_mutex(mutex) else { return EINVAL };
    if m.owner.load(Ordering::SeqCst) != self_id() || m.count.load(Ordering::SeqCst) == 0 {
        return EPERM;
    }
    if m.count.fetch_sub(1, Ordering::SeqCst) == 1 {
        m.owner.store(0, Ordering::SeqCst);
        m.wait.fetch_add(1, Ordering::SeqCst);
        wake_word(&m.wait, 1);
    }
    0
}

/// # Safety
/// `attr` is writable or null-checked here.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutexattr_init(attr: *mut MutexAttr) -> c_int {
    if attr.is_null() {
        return EINVAL;
    }
    // SAFETY: caller supplied writable attr.
    unsafe { (*attr).kind = MUTEX_NORMAL };
    0
}

/// # Safety
/// `attr` is valid or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutexattr_destroy(attr: *mut MutexAttr) -> c_int {
    if attr.is_null() { EINVAL } else { 0 }
}

/// # Safety
/// `attr` is valid or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutexattr_settype(attr: *mut MutexAttr, kind: c_int) -> c_int {
    if attr.is_null() || !(MUTEX_NORMAL..=MUTEX_ERRORCHECK).contains(&kind) {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe { (*attr).kind = kind };
    0
}

/// # Safety
/// `attr`/`kind` are valid or null-checked here.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_mutexattr_gettype(attr: *const MutexAttr, kind: *mut c_int) -> c_int {
    if attr.is_null() || kind.is_null() {
        return EINVAL;
    }
    // SAFETY: caller supplied valid pointers.
    unsafe { *kind = (*attr).kind };
    0
}

// --- Condition variables --------------------------------------------

#[repr(C)]
struct Cond {
    magic: u32,
    clock: c_int,
    seq: AtomicU32,
    pad: u32,
}

#[repr(C)]
struct CondAttr {
    clock: c_int,
}

const CLOCK_REALTIME: c_int = 0;
const CLOCK_MONOTONIC: c_int = 1;

fn valid_cond(c: *const Cond) -> Option<&'static Cond> {
    // SAFETY: as valid_mutex.
    let c = unsafe { c.as_ref() }?;
    (c.magic == COND_MAGIC).then_some(c)
}

/// # Safety
/// `cond` is writable; `attr` is null or valid.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_cond_init(cond: *mut Cond, attr: *const CondAttr) -> c_int {
    if cond.is_null() {
        return EINVAL;
    }
    let clock = if attr.is_null() {
        CLOCK_REALTIME
    } else {
        // SAFETY: caller supplied valid attr.
        unsafe { (*attr).clock }
    };
    if clock != CLOCK_REALTIME && clock != CLOCK_MONOTONIC {
        return EINVAL;
    }
    // SAFETY: caller supplied writable cond storage.
    unsafe {
        ptr::write(cond, Cond { magic: COND_MAGIC, clock, seq: AtomicU32::new(0), pad: 0 });
    }
    0
}

/// # Safety
/// `cond` is a valid cond or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_cond_destroy(cond: *mut Cond) -> c_int {
    if valid_cond(cond).is_none() {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe { (*cond).magic = 0 };
    0
}

/// # Safety
/// `cond` is a valid cond or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_cond_signal(cond: *mut Cond) -> c_int {
    let Some(c) = valid_cond(cond) else { return EINVAL };
    c.seq.fetch_add(1, Ordering::SeqCst);
    wake_word(&c.seq, 1);
    0
}

/// # Safety
/// `cond` is a valid cond or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_cond_broadcast(cond: *mut Cond) -> c_int {
    let Some(c) = valid_cond(cond) else { return EINVAL };
    c.seq.fetch_add(1, Ordering::SeqCst);
    wake_word(&c.seq, u32::MAX);
    0
}

/// Wait on `c` with `m` held, releasing it fully (recursive count
/// included) and reacquiring with the same count on every path,
/// error included. `timeout_ms` -1 waits indefinitely. Returns 0
/// signalled, ETIMEDOUT, or EIO when the kernel wait itself
/// failed — a wordwait error is never reported as a wake.
fn cond_wait_inner(c: &Cond, m: &Mutex, timeout_ms: i64) -> c_int {
    // Snapshot the sequence while holding the mutex: a signal
    // after this point bumps it, so the kernel wait returns at
    // once even if the signal lands before we sleep.
    let seq = c.seq.load(Ordering::SeqCst);
    let count = m.count.load(Ordering::SeqCst);
    m.count.store(0, Ordering::SeqCst);
    m.owner.store(0, Ordering::SeqCst);
    m.wait.fetch_add(1, Ordering::SeqCst);
    wake_word(&m.wait, 1);
    let r = wait_word(&c.seq, seq, timeout_ms);
    // Reacquire, restoring the recursive count.
    let me = self_id();
    loop {
        let mseq = m.wait.load(Ordering::SeqCst);
        if m.owner.compare_exchange(0, me, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
            break;
        }
        wait_word(&m.wait, mseq, -1);
    }
    m.count.store(count, Ordering::SeqCst);
    cond_wait_outcome(r, c.seq.load(Ordering::SeqCst) != seq)
}

/// # Safety
/// `cond`/`mutex` are valid or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_cond_wait(cond: *mut Cond, mutex: *mut Mutex) -> c_int {
    let (Some(c), Some(m)) = (valid_cond(cond), valid_mutex(mutex)) else {
        return EINVAL;
    };
    if m.owner.load(Ordering::SeqCst) != self_id() {
        return EPERM;
    }
    cond_wait_inner(c, m, -1)
}

#[repr(C)]
struct Timespec {
    tv_sec: c_long,
    tv_nsec: c_long,
}

/// # Safety
/// `cond`/`mutex`/`deadline` are valid or null-checked here.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_cond_timedwait(
    cond: *mut Cond,
    mutex: *mut Mutex,
    deadline: *const Timespec,
) -> c_int {
    let (Some(c), Some(m)) = (valid_cond(cond), valid_mutex(mutex)) else {
        return EINVAL;
    };
    if deadline.is_null() {
        return EINVAL;
    }
    // SAFETY: caller supplied a valid timespec.
    let deadline = unsafe { &*deadline };
    if !(0..1_000_000_000).contains(&deadline.tv_nsec) {
        return EINVAL;
    }
    if m.owner.load(Ordering::SeqCst) != self_id() {
        return EPERM;
    }
    // The default cond clock is CLOCK_REALTIME, which r9 cannot
    // read yet (no RTC): fail closed ENOSYS with the mutex still
    // held at its full count, never ETIMEDOUT for a deadline that
    // was never shown to elapse, and never substitute MONOTONIC.
    if c.clock != CLOCK_MONOTONIC {
        return ENOSYS;
    }
    // Wait in a loop against the absolute deadline: rounding the
    // remaining time down to whole milliseconds would return
    // ETIMEDOUT before the deadline, so round up and re-check.
    loop {
        let Ok((sec, nsec)) = libc::monotonic_clock() else {
            return ENOSYS;
        };
        let remaining_ns = (deadline.tv_sec as i128 - sec as i128) * 1_000_000_000
            + (deadline.tv_nsec as i128 - nsec as i128);
        if remaining_ns <= 0 {
            // Still release and reacquire, as a timed-out wait
            // must, before reporting the elapsed deadline.
            return cond_wait_inner(c, m, 0);
        }
        let timeout_ms = ((remaining_ns + 999_999) / 1_000_000).min(i64::MAX as i128) as i64;
        let r = cond_wait_inner(c, m, timeout_ms);
        // Signalled (0) or a kernel-wait error (EIO) returns at
        // once; only ETIMEDOUT loops, to re-check the absolute
        // deadline before reporting it.
        if r != ETIMEDOUT {
            return r;
        }
    }
}

/// # Safety
/// `attr` is writable or null-checked here.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_condattr_init(attr: *mut CondAttr) -> c_int {
    if attr.is_null() {
        return EINVAL;
    }
    // SAFETY: caller supplied writable attr.
    unsafe { (*attr).clock = CLOCK_REALTIME };
    0
}

/// # Safety
/// `attr` is valid or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_condattr_destroy(attr: *mut CondAttr) -> c_int {
    if attr.is_null() { EINVAL } else { 0 }
}

/// # Safety
/// `attr` is valid or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_condattr_setclock(attr: *mut CondAttr, clock: c_int) -> c_int {
    if attr.is_null() || (clock != CLOCK_REALTIME && clock != CLOCK_MONOTONIC) {
        return EINVAL;
    }
    // SAFETY: as above.
    unsafe { (*attr).clock = clock };
    0
}

/// # Safety
/// `attr`/`clock` are valid or null-checked here.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_condattr_getclock(attr: *const CondAttr, clock: *mut c_int) -> c_int {
    if attr.is_null() || clock.is_null() {
        return EINVAL;
    }
    // SAFETY: caller supplied valid pointers.
    unsafe { *clock = (*attr).clock };
    0
}

// --- Read/write locks -------------------------------------------------
//
// For AK::RWLock (RWLockPOSIX.cpp), which the pinned LibCore
// EventLoop closure needs (#184): WeakEventLoopReference holds a
// read lock across deferred_invoke while revoke takes the write
// lock, and the Unix implementation's per-thread registry is
// RWLock-guarded. The state word and its transitions live in
// pthread_state.rs (host-tested there); blocking is the same
// wordwait/wordwake pair as mutexes, on a sequence word bumped
// by every release that could admit a waiter. Reader preference:
// a new reader may barge ahead of a waiting writer, so a writer
// can starve under a continuous reader stream — documented in
// pthread.h, not hidden. The writer's identity is recorded so a
// recursive write (or a read by the writer, which POSIX leaves
// undefined) fails EDEADLK instead of deadlocking, and a writer
// unlock by another thread fails EPERM; reader identity is not
// tracked, so unlocking a read hold one does not own is the
// caller's undefined behaviour, as with a NORMAL mutex.

#[repr(C)]
struct RwLock {
    magic: u32,
    state: AtomicU32,
    owner: AtomicU64,
    wait: AtomicU32,
    pad: u32,
}

#[repr(C)]
struct RwLockAttr {
    pshared: c_int,
}

const PTHREAD_PROCESS_PRIVATE: c_int = 0;

fn valid_rwlock(lock: *const RwLock) -> Option<&'static RwLock> {
    // SAFETY: as valid_mutex.
    let lock = unsafe { lock.as_ref() }?;
    (lock.magic == RWLOCK_MAGIC).then_some(lock)
}

fn rwlock_wake_waiters(lock: &RwLock) {
    lock.wait.fetch_add(1, Ordering::SeqCst);
    wake_word(&lock.wait, u32::MAX);
}

/// # Safety
/// `lock` is writable; `attr` is null or valid.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_rwlock_init(lock: *mut RwLock, attr: *const RwLockAttr) -> c_int {
    if lock.is_null() {
        return EINVAL;
    }
    if !attr.is_null() {
        // SAFETY: caller supplied valid attr.
        if unsafe { (*attr).pshared } != PTHREAD_PROCESS_PRIVATE {
            // No process-shared locks: threads share one address
            // space, separate processes do not share this object.
            return ENOSYS;
        }
    }
    // SAFETY: caller supplied writable lock storage.
    unsafe {
        ptr::write(
            lock,
            RwLock {
                magic: RWLOCK_MAGIC,
                state: AtomicU32::new(0),
                owner: AtomicU64::new(0),
                wait: AtomicU32::new(0),
                pad: 0,
            },
        );
    }
    0
}

/// # Safety
/// `lock` is a valid rwlock or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_rwlock_destroy(lock: *mut RwLock) -> c_int {
    let Some(l) = valid_rwlock(lock) else { return EINVAL };
    if l.state.load(Ordering::SeqCst) != 0 {
        return EBUSY;
    }
    // SAFETY: as above.
    unsafe { (*lock).magic = 0 };
    0
}

fn rwlock_read_inner(lock: &RwLock, try_only: bool) -> c_int {
    if lock.state.load(Ordering::SeqCst) & RWLOCK_WRITER != 0
        && lock.owner.load(Ordering::SeqCst) == self_id()
    {
        return if try_only { EBUSY } else { EDEADLK };
    }
    loop {
        let seq = lock.wait.load(Ordering::SeqCst);
        if rwlock_try_read(&lock.state) {
            return 0;
        }
        if try_only {
            return EBUSY;
        }
        wait_word(&lock.wait, seq, -1);
    }
}

/// # Safety
/// `lock` is a valid rwlock or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_rwlock_rdlock(lock: *mut RwLock) -> c_int {
    let Some(l) = valid_rwlock(lock) else { return EINVAL };
    rwlock_read_inner(l, false)
}

/// # Safety
/// `lock` is a valid rwlock or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_rwlock_tryrdlock(lock: *mut RwLock) -> c_int {
    let Some(l) = valid_rwlock(lock) else { return EINVAL };
    rwlock_read_inner(l, true)
}

fn rwlock_write_inner(lock: &RwLock, try_only: bool) -> c_int {
    let me = self_id();
    loop {
        let seq = lock.wait.load(Ordering::SeqCst);
        if rwlock_try_write(&lock.state) {
            lock.owner.store(me, Ordering::SeqCst);
            return 0;
        }
        if lock.state.load(Ordering::SeqCst) & RWLOCK_WRITER != 0
            && lock.owner.load(Ordering::SeqCst) == me
        {
            return if try_only { EBUSY } else { EDEADLK };
        }
        if try_only {
            return EBUSY;
        }
        wait_word(&lock.wait, seq, -1);
    }
}

/// # Safety
/// `lock` is a valid rwlock or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_rwlock_wrlock(lock: *mut RwLock) -> c_int {
    let Some(l) = valid_rwlock(lock) else { return EINVAL };
    rwlock_write_inner(l, false)
}

/// # Safety
/// `lock` is a valid rwlock or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_rwlock_trywrlock(lock: *mut RwLock) -> c_int {
    let Some(l) = valid_rwlock(lock) else { return EINVAL };
    rwlock_write_inner(l, true)
}

/// # Safety
/// `lock` is a valid rwlock or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_rwlock_unlock(lock: *mut RwLock) -> c_int {
    let Some(l) = valid_rwlock(lock) else { return EINVAL };
    if l.state.load(Ordering::SeqCst) & RWLOCK_WRITER != 0 {
        if l.owner.load(Ordering::SeqCst) != self_id() {
            return EPERM;
        }
        l.owner.store(0, Ordering::SeqCst);
        if !rwlock_release_write(&l.state) {
            return EPERM;
        }
        rwlock_wake_waiters(l);
        return 0;
    }
    match rwlock_release_read(&l.state) {
        // Last reader out admits a waiting writer.
        Some(0) => {
            rwlock_wake_waiters(l);
            0
        }
        Some(_) => 0,
        None => EPERM,
    }
}

/// # Safety
/// `attr` is writable or null-checked here.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_rwlockattr_init(attr: *mut RwLockAttr) -> c_int {
    if attr.is_null() {
        return EINVAL;
    }
    // SAFETY: caller supplied writable attr.
    unsafe { (*attr).pshared = PTHREAD_PROCESS_PRIVATE };
    0
}

/// # Safety
/// `attr` is valid or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_rwlockattr_destroy(attr: *mut RwLockAttr) -> c_int {
    if attr.is_null() { EINVAL } else { 0 }
}

/// # Safety
/// `attr` is valid or null.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_rwlockattr_setpshared(attr: *mut RwLockAttr, pshared: c_int) -> c_int {
    if attr.is_null() || pshared != PTHREAD_PROCESS_PRIVATE {
        return if attr.is_null() { EINVAL } else { ENOSYS };
    }
    // SAFETY: as above.
    unsafe { (*attr).pshared = pshared };
    0
}

/// # Safety
/// `attr`/`pshared` are valid or null-checked here.
#[unsafe(no_mangle)]
unsafe extern "C" fn pthread_rwlockattr_getpshared(
    attr: *const RwLockAttr,
    pshared: *mut c_int,
) -> c_int {
    if attr.is_null() || pshared.is_null() {
        return EINVAL;
    }
    // SAFETY: caller supplied valid pointers.
    unsafe { *pshared = (*attr).pshared };
    0
}

// LibCore QoS FFI (upstream ThreadQoS.cpp calls this; upstream
// implements it in Rust). r9 has no QoS classes, so fail closed
// ENOSYS; ThreadPOSIX.cpp already ignores the result. Moved from
// the deleted C++ shim.
#[unsafe(no_mangle)]
extern "C" fn core_set_current_thread_qos(_qos: u8, _priority: c_int) -> c_int {
    ENOSYS
}
