//! Keyed wait/wake on a user word (#309): the rendezvous/futex-like
//! primitive user threads block on, behind the WORDWAIT/WORDWAKE
//! syscalls (see sys::WORDWAIT for the contract).
//!
//! Plan 9's `Rendez` admits exactly one sleeper and is a kernel
//! object identity, which is right for devices and SLEEP but wrong
//! for a pthread mutex or condition variable: many threads may wait
//! on one word, and the wait must atomically re-check the word's
//! value. So this queue is keyed by (address-space identity, user
//! word address) — see `PmmuSlot::space_id` for why that identity
//! cannot be reused under a live waiter — and holds every waiter
//! FIFO. The word is read and the waiter enqueued under the one
//! queue lock, and a wake removes waiters under the same lock, so
//! no wake can slip between the check and the sleep.
//!
//! A waiter is owned through its queue entry while it sleeps, as a
//! Rendez owns its sleeper. Whoever removes the entry — wordwake,
//! or the timeout timer in interrupt context — records the reason
//! in the process and awakens it; exactly one of them can remove
//! it, so exactly one awakens it. The timer is armed before the
//! entry is published (so an unrepresentable deadline is refused
//! with nothing queued), and an expiry in that window is latched
//! in the process under the queue lock, as tsleep's trend latches
//! its timeout: the waiter checks the latch under the same lock
//! before enqueueing, so the expiry is never discarded and the
//! waiter never sleeps past its deadline, whatever the caller's
//! IRQ state. Teardown needs no special case:
//! a sleeping waiter holds its own address space alive through its
//! slot, siblings execing away or exiting merely stop sharing it,
//! and the waiter stays keyed to the space it waited in. There is
//! no cancellation; a kill or note is delivered on wake, as for
//! every kernel sleep.

use alloc::vec::Vec;
use core::time::Duration;

use crate::dat::{Proc, ProcArch, State};
use crate::error::{EBADARG, ENOVMEM};
use crate::irq;
use crate::mcslock::{Lock, LockNode};
use crate::proc::awaken;
use crate::timer::{self, Mode, Timer};
use crate::uaccess::copy_from_user;

/// One sleeper: the space and word it waits on, and the process,
/// a `Proc<A>` from `Box::into_raw`, untyped as a Rendez's sleeper
/// is, since the queue is not generic over the architecture.
struct Entry {
    space: usize,
    addr: usize,
    proc: *mut (),
}

/// Every wordwait sleeper, oldest first.
struct Queue {
    entries: Vec<Entry>,
}

impl Queue {
    const fn new() -> Queue {
        Queue { entries: Vec::new() }
    }

    /// Remove and return the oldest waiter on (`space`, `addr`),
    /// if there is one. A waiter in another space at the same
    /// virtual address is a different key and stays queued.
    fn take_wake(&mut self, space: usize, addr: usize) -> Option<*mut ()> {
        let i = self.entries.iter().position(|e| e.space == space && e.addr == addr)?;
        Some(self.entries.remove(i).proc)
    }

    /// Remove the waiter `proc`, wherever it waits: its timeout.
    /// Whether it was still queued (a wordwake may have taken it
    /// first, in which case the timeout must not awaken it again).
    fn take_proc(&mut self, proc: *mut ()) -> bool {
        match self.entries.iter().position(|e| e.proc == proc) {
            Some(i) => {
                self.entries.remove(i);
                true
            }
            None => false,
        }
    }
}

static QUEUE: Lock<Queue> = Lock::new("wordwait", Queue::new());

/// The caller's address-space identity. A living process always
/// has a space; its slot is cleared only when it is reaped.
fn space_id<A: ProcArch>(up: *mut Proc<A>) -> usize {
    // SAFETY: up is the running process, and only its own syscalls
    // replace its space.
    unsafe { &(*up).pmmu }.space_id().expect("wordwait: a living process has a space")
}

/// wordwait(addr, expected, timeout_ms): sleep while the aligned
/// u32 at `addr` equals `expected`. Returns 0 woken or value
/// changed, 1 on timeout; see sys::WORDWAIT. The caller has
/// validated `addr` readable; a bad address kills there, as for
/// every syscall.
pub fn word_wait<A: ProcArch>(addr: usize, expected: u32, timeout_ms: i64) -> crate::Result<u64> {
    if timeout_ms < -1 {
        return Err(EBADARG);
    }
    let up = A::up();
    assert!(!up.is_null(), "wordwait: no current process");
    let space = space_id::<A>(up);
    // Arm the timeout before sleeping, as tsleep does, so an
    // unrepresentable deadline is refused with nothing queued.
    // The timer is the process's own; trend stays null, so a
    // tsleep timeout can never be confused with this one, and the
    // callback removes this waiter from the queue itself — or, if
    // it fires before the waiter is published, latches the expiry
    // in word_timeout_expired for sleep_on_word to observe under
    // the queue lock. Reset the latch before arming, so a stale
    // latch from a previous wait (a timer that fired after a
    // wordwake, before removal) cannot leak into this one.
    // SAFETY: up is the running process, as below.
    unsafe {
        (*up).word_timeout_expired = false;
        (*up).word_wake_reason = 0;
    }
    if timeout_ms > 0 {
        // SAFETY: up is the running process; it cannot exit before
        // the timer is removed below, on every return path.
        unsafe {
            (*up).timer = Timer::with_arg(
                Mode::Relative(Duration::from_millis(timeout_ms as u64)),
                word_timeout::<A>,
                up.cast(),
            );
            timer::add_unowned(&(*up).timer)?;
        }
    }
    let result = sleep_on_word::<A>(up, space, addr, expected, timeout_ms);
    if timeout_ms > 0 {
        // SAFETY: as above; after this the timer cannot fire into
        // a process that has moved on.
        unsafe { timer::remove(&(*up).timer) };
    }
    result
}

/// The sleep itself, with any timeout already armed.
fn sleep_on_word<A: ProcArch>(
    up: *mut Proc<A>,
    space: usize,
    addr: usize,
    expected: u32,
    timeout_ms: i64,
) -> crate::Result<u64> {
    assert!(!irq::in_interrupt(), "wordwait in interrupt context");
    irq::masked(|| {
        let node = LockNode::new();
        let mut queue = QUEUE.ilock(&node);
        // Read the word under the queue lock: a wordwake after
        // this point must take the lock, find this waiter queued
        // (or the value already changed), and so cannot be lost.
        // The copy validates again; the range was validated by
        // the syscall, in this same address space, and nothing
        // can unmap it while this process runs.
        let mut word = [0u8; 4];
        copy_from_user::<A>(&mut word, addr);
        if u32::from_ne_bytes(word) != expected {
            return Ok(0);
        }
        if timeout_ms == 0 {
            return Ok(1);
        }
        // The timer may already have fired, before this waiter
        // was published: its callback latched the expiry under
        // this same queue lock, so observing it here (and only
        // enqueueing when it is clear) is one protected
        // transition — either the callback ran first and we
        // return the timeout now, or we enqueue first and the
        // callback removes the entry itself.
        // SAFETY: up is the running process; the latch is written
        // only by its own timer callback under the queue lock we
        // hold, and by word_wait before arming.
        if unsafe { (*up).word_timeout_expired } {
            return Ok(1);
        }
        queue.entries.try_reserve(1).map_err(|_| ENOVMEM)?;
        // SAFETY: up is the running process, marked asleep before
        // it is published on the queue, so a wake never sees it
        // running; schedule resumes it here once it is woken, and
        // IRQs stay masked until the scheduler owns it.
        unsafe { (*up).set_state(State::Sleeping) };
        queue.entries.push(Entry { space, addr, proc: up.cast() });
        drop(queue);
        // SAFETY: as above.
        unsafe { A::swtch(&mut (*up).label, A::sched()) };
        // SAFETY: whoever removed the entry recorded the reason
        // before awakening this process.
        Ok(unsafe { (*up).word_wake_reason })
    })
}

/// wordwake(addr, n): wake at most `n` waiters on `addr` in the
/// caller's space, oldest first; return how many woke.
pub fn word_wake<A: ProcArch>(addr: usize, n: u32) -> u64 {
    let up = A::up();
    assert!(!up.is_null(), "wordwake: no current process");
    let space = space_id::<A>(up);
    let mut woke = 0u64;
    while woke < u64::from(n) {
        let node = LockNode::new();
        let proc = QUEUE.ilock(&node).take_wake(space, addr);
        let Some(proc) = proc else { break };
        let proc = proc.cast::<Proc<A>>();
        // SAFETY: the queue owned proc and has just given it up;
        // record the reason before it can run again.
        unsafe {
            (*proc).word_wake_reason = 0;
            awaken::<A>(proc);
        }
        woke += 1;
    }
    woke
}

/// A wordwait timeout, in interrupt context: if the waiter is
/// still queued, take it off and awaken it with reason 1. If it
/// is not queued, latch the expiry under the queue lock instead
/// of discarding it: either the waiter has not been published
/// yet (sleep_on_word observes the latch under the same lock and
/// returns the timeout without sleeping) or a wordwake took it
/// first (the latch is stale and the next word_wait resets it
/// before arming). Allocates nothing.
fn word_timeout<A: ProcArch>(arg: *mut ()) {
    let node = LockNode::new();
    let mut queue = QUEUE.ilock(&node);
    if !queue.take_proc(arg) {
        // SAFETY: arg is the process whose own timer this is; it
        // cannot exit before removing the timer, which it does
        // only after word_wait returns, so it is alive here. The
        // latch is written under the queue lock, as
        // sleep_on_word reads it.
        unsafe { (*arg.cast::<Proc<A>>()).word_timeout_expired = true };
        return;
    }
    drop(queue);
    let proc = arg.cast::<Proc<A>>();
    // SAFETY: the queue owned proc and has just given it up, as in
    // word_wake; the process cannot have exited, since it removes
    // this timer before returning from wordwait.
    unsafe {
        (*proc).word_wake_reason = 1;
        awaken::<A>(proc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::ptr;

    fn entry(space: usize, addr: usize, id: usize) -> Entry {
        Entry { space, addr, proc: ptr::with_exposed_provenance_mut(id) }
    }

    #[test]
    fn wake_is_fifo_and_bounded() {
        let mut q = Queue::new();
        q.entries.push(entry(1, 0x1000, 11));
        q.entries.push(entry(1, 0x2000, 22));
        q.entries.push(entry(1, 0x1000, 33));
        // Oldest waiter on the word first; the other word's waiter
        // is untouched and keeps its place.
        assert_eq!(q.take_wake(1, 0x1000).map(|p| p.addr()), Some(11));
        assert_eq!(q.take_wake(1, 0x1000).map(|p| p.addr()), Some(33));
        assert_eq!(q.take_wake(1, 0x1000), None);
        assert_eq!(q.take_wake(1, 0x2000).map(|p| p.addr()), Some(22));
    }

    #[test]
    fn wake_never_crosses_spaces_at_the_same_address() {
        let mut q = Queue::new();
        // Two spaces reusing one virtual address (exec/reap reuse):
        // a wake in either takes only its own waiter.
        q.entries.push(entry(7, 0x1000, 11));
        q.entries.push(entry(9, 0x1000, 22));
        assert_eq!(q.take_wake(9, 0x1000).map(|p| p.addr()), Some(22));
        assert_eq!(q.take_wake(9, 0x1000), None, "space 7's waiter is not space 9's");
        assert_eq!(q.take_wake(7, 0x1000).map(|p| p.addr()), Some(11));
    }

    #[test]
    fn timeout_removes_only_its_own_waiter_once() {
        let mut q = Queue::new();
        q.entries.push(entry(1, 0x1000, 11));
        q.entries.push(entry(1, 0x1000, 22));
        // A wordwake took 11 first; its late timeout finds nothing
        // and must not awaken it a second time, while 22's timeout
        // still removes exactly 22.
        assert_eq!(q.take_wake(1, 0x1000).map(|p| p.addr()), Some(11));
        assert!(!q.take_proc(ptr::with_exposed_provenance_mut(11)));
        assert!(q.take_proc(ptr::with_exposed_provenance_mut(22)));
        assert!(!q.take_proc(ptr::with_exposed_provenance_mut(22)));
        assert!(q.entries.is_empty());
    }

    #[test]
    fn timeout_before_enqueue_is_latched_not_discarded() {
        use crate::dat::ProcArch;
        use crate::fake::{Fake, user_mem};
        use crate::proc::{newproc, reap};
        // The timer is armed before the waiter is published, so
        // it can fire in between: the callback must latch the
        // expiry, and the waiter must observe it under the queue
        // lock and return the timeout without ever enqueueing
        // (the fake cannot switch, so a sleep here would not
        // return). The word still equals the expected value, so
        // only the latch can produce the timeout.
        let mut mem = user_mem();
        let base = mem.base();
        mem.0[0..4].copy_from_slice(&7u32.to_ne_bytes());
        let mut p = newproc::<Fake>(|| {}).expect("newproc failed");
        Fake::set_up(&mut *p);
        let up = Fake::up();
        // SAFETY: up is the fake current process just set up.
        unsafe { (*up).word_timeout_expired = false };
        word_timeout::<Fake>(up.cast());
        // SAFETY: as above; the callback latched, not discarded.
        assert!(unsafe { (*up).word_timeout_expired }, "early expiry latched");
        assert_eq!(
            sleep_on_word::<Fake>(up, 1, base, 7, 1000),
            Ok(1),
            "latched expiry returns the timeout without sleeping"
        );
        let node = LockNode::new();
        assert!(
            QUEUE.ilock(&node).entries.iter().all(|e| e.proc != up.cast()),
            "the timed-out waiter never enqueued"
        );
        Fake::set_up(ptr::null_mut());
        // SAFETY: nothing runs in the fake process.
        unsafe { reap(*p) };
    }
}
