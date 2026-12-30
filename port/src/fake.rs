//! A fake architecture for host tests.  It records the address spaces and
//! kernel stacks it hands out and takes back, has user memory with per-page
//! permissions, and a console that records what's written to it.  Tests run in
//! parallel threads, so its state is per thread.

use crate::console::{self, Uart};
use crate::dat::RunQueue;
use crate::dat::{Access, MMU, Perm, Proc, ProcArch, ProcMem, PutError, UserRegs};
use crate::mcslock::Lock;
use crate::mem::{PAGE_SIZE_4K, PhysAddr};
use crate::pagealloc::PageAllocError;
use std::cell::{Cell, RefCell};

pub(crate) struct Fake;

/// The fake's user address space ends here, above any address the host's
/// heap uses.
pub(crate) const UADDRTOP: usize = 1 << 47;

/// The fake's user stack is just below UADDRTOP.
pub(crate) const USTKTOP: usize = UADDRTOP;

thread_local! {
    static SPACES: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    static STACKS: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    static NEXT: Cell<u32> = const { Cell::new(1) };
    /// Set to make kstack_alloc fail.
    pub(crate) static NO_STACKS: Cell<bool> = const { Cell::new(false) };
    /// The user pages: each page's base, and the access it allows (Read
    /// allows reading only, Write allows both).
    static PAGES: RefCell<Vec<(usize, Access)>> = const { RefCell::new(Vec::new()) };
    static CONS_OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    /// Whether IRQs were masked as each byte was written to the console.
    static CONS_MASKED: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
    /// The fake live user thread pointer.
    static USER_TP: Cell<u64> = const { Cell::new(0) };
    /// The current process, set by set_up.
    static UP: Cell<*mut Proc<Fake>> = const { Cell::new(core::ptr::null_mut()) };
    static RUN_QUEUE: &'static Lock<RunQueue<Fake>> = Box::leak(Box::new(Lock::new("run_queue", RunQueue::new())));
    /// What put has mapped and unput hasn't unmapped: each page's address,
    /// physical page and permission.
    static MAPPED: RefCell<Vec<(usize, PhysAddr, Perm)>> = const { RefCell::new(Vec::new()) };
}

/// The pages put has mapped, in the order it mapped them.
pub(crate) fn mapped() -> Vec<(usize, PhysAddr, Perm)> {
    MAPPED.with(|m| m.borrow().clone())
}

/// A UART that appends to the writing thread's CONS_OUT.
struct FakeUart;

impl Uart for FakeUart {
    fn putb(&self, b: u8) {
        CONS_OUT.with(|o| o.borrow_mut().push(b));
        CONS_MASKED.with(|m| m.borrow_mut().push(crate::irq::tests::is_masked()));
    }
}

/// Make the console FakeUart, and clear this thread's output.  The console is
/// shared by every thread, but each thread's output is its own.
pub(crate) fn fake_cons() {
    console::set_uart(Box::leak(Box::new(FakeUart)));
    CONS_OUT.with(|o| o.borrow_mut().clear());
    CONS_MASKED.with(|m| m.borrow_mut().clear());
}

/// Whether IRQs were masked as each byte was written to the console, since
/// the last call.
pub(crate) fn cons_masked() -> Vec<bool> {
    CONS_MASKED.with(|m| core::mem::take(&mut *m.borrow_mut()))
}

/// What this thread has written to the console since the last call.
pub(crate) fn cons_output() -> Vec<u8> {
    CONS_OUT.with(|o| core::mem::take(&mut *o.borrow_mut()))
}

fn next() -> u32 {
    NEXT.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    })
}

/// The address spaces and kernel stacks currently held.
pub(crate) fn held() -> (usize, usize) {
    (SPACES.with(|s| s.borrow().len()), STACKS.with(|s| s.borrow().len()))
}

#[repr(C, align(4096))]
pub(crate) struct Mem(pub(crate) [u8; 3 * PAGE_SIZE_4K]);

impl Mem {
    pub(crate) fn base(&self) -> usize {
        self.0.as_ptr().addr()
    }
}

/// A page of user memory.
#[derive(Clone)]
#[repr(C, align(4096))]
pub(crate) struct Page(pub(crate) [u8; PAGE_SIZE_4K]);

/// `n` pages of user memory, read-write, with nothing mapped after them.
pub(crate) fn user_pages(n: usize) -> Box<[Page]> {
    let mem = vec![Page([0; PAGE_SIZE_4K]); n].into_boxed_slice();
    let base = mem.as_ptr().addr();
    assert!(base + n * PAGE_SIZE_4K <= UADDRTOP);
    PAGES.with(|p| {
        *p.borrow_mut() = (0..n).map(|i| (base + i * PAGE_SIZE_4K, Access::Write)).collect()
    });
    mem
}

/// Three pages of user memory: read-write, read-only, then unmapped.
pub(crate) fn user_mem() -> Box<Mem> {
    let mem = Box::new(Mem([0; 3 * PAGE_SIZE_4K]));
    let base = mem.base();
    assert!(base + mem.0.len() <= UADDRTOP);
    PAGES.with(|p| {
        *p.borrow_mut() = vec![(base, Access::Write), (base + PAGE_SIZE_4K, Access::Read)]
    });
    mem
}

/// A `ProcMem` for the Fake, copying directly between the host memory at
/// the VA and the buffer: the Fake's user memory is host memory whose
/// address is the VA, and its kmap is unreachable, so the default
/// `MemAccess` (translate + kmap) would panic in host tests.  The slot
/// holds a `u32` id for the Fake, ignored here: the Fake's PAGES map is
/// global, not per-pmmu, so this reaches the same pages whatever process
/// the id names.
struct FakeProcMem;

impl ProcMem for FakeProcMem {
    fn read_mem(&self, addr: usize, buf: &mut [u8]) -> bool {
        let mut done = 0;
        while done < buf.len() {
            let va = addr + done;
            if !Fake::user_page_ok(va, Access::Read) {
                return false;
            }
            let off = va & (PAGE_SIZE_4K - 1);
            let n = (PAGE_SIZE_4K - off).min(buf.len() - done);
            // SAFETY: the page is in the Fake's user memory, which is host
            // memory at the VA, and off + n stays within the page.
            unsafe {
                core::ptr::copy_nonoverlapping(va as *const u8, buf.as_mut_ptr().add(done), n)
            };
            done += n;
        }
        true
    }

    fn write_mem(&self, addr: usize, buf: &[u8]) -> bool {
        let mut done = 0;
        while done < buf.len() {
            let va = addr + done;
            if !Fake::user_page_ok(va, Access::Write) {
                return false;
            }
            let off = va & (PAGE_SIZE_4K - 1);
            let n = (PAGE_SIZE_4K - off).min(buf.len() - done);
            // SAFETY: as in read_mem, the write stays within the page.  No
            // icache flush: this is host memory, and the Fake's flushva is
            // a no-op.
            unsafe { core::ptr::copy_nonoverlapping(buf.as_ptr().add(done), va as *mut u8, n) };
            done += n;
        }
        true
    }
}

impl MMU for Fake {
    type Pmmu = u32;

    const UADDRTOP: usize = UADDRTOP;
    const UTZERO: usize = 0x10000;
    const USTKTOP: usize = USTKTOP;
    const USTKSIZE: usize = 64 * 1024;

    fn newpmmu() -> Result<u32, PageAllocError> {
        let id = next();
        SPACES.with(|s| s.borrow_mut().push(id));
        Ok(id)
    }

    fn user_page_ok(va: usize, access: Access) -> bool {
        let base = va & !(PAGE_SIZE_4K - 1);
        PAGES.with(|p| {
            p.borrow()
                .iter()
                .any(|&(b, a)| b == base && (access == Access::Read || a == Access::Write))
        })
    }

    fn put(va: usize, pa: PhysAddr, perm: Perm) -> Result<(), PutError> {
        MAPPED.with(|m| {
            let mut m = m.borrow_mut();
            if m.iter().any(|&(v, _, _)| v == va) {
                return Err(PutError::AlreadyMapped);
            }
            m.push((va, pa, perm));
            Ok(())
        })
    }

    fn unput(va: usize) -> Option<PhysAddr> {
        MAPPED.with(|m| {
            let mut m = m.borrow_mut();
            let i = m.iter().position(|&(v, _, _)| v == va)?;
            Some(m.remove(i).1)
        })
    }

    fn translate(_pmmu: &u32, va: usize) -> Option<PhysAddr> {
        // The Fake's user memory is host memory whose address is the VA, so
        // the pa is only a placeholder: what matters is whether the page is
        // mapped at all.
        let base = va & !(PAGE_SIZE_4K - 1);
        MAPPED.with(|m| m.borrow().iter().find(|&&(v, _, _)| v == base).map(|&(_, pa, _)| pa))
    }

    fn proc_mem(
        _pmmu: &alloc::sync::Arc<crate::dat::PmmuSlot<u32>>,
    ) -> alloc::sync::Arc<dyn ProcMem> {
        alloc::sync::Arc::new(FakeProcMem)
    }

    fn kmap<R>(_pa: PhysAddr, _f: impl FnOnce(*mut u8) -> R) -> R {
        unreachable!("host tests have no physical pages to map")
    }

    fn flush() {}
    fn flushva(_ptr: *const ()) {}

    unsafe fn switch(_pmmu: &u32) {}

    unsafe fn release(pmmu: u32, _free_leaf: impl FnMut(PhysAddr)) {
        SPACES.with(|s| s.borrow_mut().retain(|&id| id != pmmu));
    }
}

impl ProcArch for Fake {
    type Label = ();
    type KStack = u32;

    fn kstack_alloc() -> Result<u32, PageAllocError> {
        if NO_STACKS.with(Cell::get) {
            return Err(PageAllocError::OutOfSpace);
        }
        let id = next();
        STACKS.with(|s| s.borrow_mut().push(id));
        Ok(id)
    }

    unsafe fn kstack_free(stack: u32) {
        STACKS.with(|s| s.borrow_mut().retain(|&id| id != stack));
    }

    fn new_context(_entry: extern "C" fn() -> !, _stack: &u32) {}

    fn fork_context(_parent: &u32, _child: &u32) {}

    unsafe fn enter_user(_regs: &UserRegs) -> ! {
        unreachable!("host tests don't enter user mode")
    }

    unsafe fn swtch(_save: *mut (), _next: *const ()) {
        unreachable!("host tests don't switch contexts")
    }

    fn up() -> *mut Proc<Fake> {
        UP.with(Cell::get)
    }

    fn set_up(p: *mut Proc<Fake>) {
        UP.with(|up| up.set(p));
    }

    fn sched() -> *mut () {
        core::ptr::null_mut()
    }

    type Fp = ();

    fn fp_save(_fp: &mut ()) {}

    fn fp_restore(_fp: &()) {}

    fn user_tp_read() -> u64 {
        USER_TP.with(Cell::get)
    }

    fn user_tp_write(value: u64) {
        USER_TP.with(|tp| tp.set(value));
    }

    fn idle() {
        unreachable!("host tests don't idle")
    }

    fn run_queue() -> &'static Lock<RunQueue<Fake>> {
        RUN_QUEUE.with(|q| *q)
    }
}

// A wakeup-driven Current for a thread that blocks in a queue: its
// sleep parks on a condition variable until a wakeup signals it, as
// a real scheduler's sleep does, and its wakeup signals the parked
// thread. Waiters are keyed by the Rendez being slept on, so the
// waking thread, which must register a Current too, signals the
// sleeper on the same Rendez. A 5-second timeout keeps a stuck test
// from hanging the suite.
use std::collections::HashMap;
use std::sync::{Arc, Condvar, LazyLock, Mutex};

use crate::dat::{QLock, Rendez};
use crate::proc::Current;

struct TestWaiter {
    state: Mutex<WaiterState>,
    condvar: Condvar,
}

struct WaiterState {
    signaled: bool,
    parked: bool,
}

// Keyed by the Rendez's address, as a usize: a raw pointer to a
// Rendez is not Send, so it can't be a key in a shared map.
static WAITERS: LazyLock<Mutex<HashMap<usize, Arc<TestWaiter>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn waiter_for(r: &Rendez) -> Arc<TestWaiter> {
    let mut map = WAITERS.lock().unwrap();
    map.entry(r as *const Rendez as usize)
        .or_insert_with(|| {
            Arc::new(TestWaiter {
                state: Mutex::new(WaiterState { signaled: false, parked: false }),
                condvar: Condvar::new(),
            })
        })
        .clone()
}

/// The Current a test thread registers when it blocks in a queue,
/// as the qio tests do.
pub(crate) static TEST_CURRENT: Current = Current {
    pid: || Some(1),
    sleep: test_sleep,
    wakeup: test_wakeup,
    qlock: test_qlock,
    qunlock: test_qunlock,
};

fn test_sleep(r: &Rendez, cond: &dyn Fn() -> bool) {
    let waiter = waiter_for(r);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut state = waiter.state.lock().unwrap();
    // A wakeup that arrived before parking, or a condition that
    // already holds, means there is nothing to wait for.
    if state.signaled || cond() {
        state.signaled = false;
        return;
    }
    state.parked = true;
    // Tell a thread waiting for this sleeper to park that it has.
    waiter.condvar.notify_all();
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        let (new_state, timeout) = waiter.condvar.wait_timeout(state, remaining).unwrap();
        state = new_state;
        if state.signaled {
            state.signaled = false;
            state.parked = false;
            return;
        }
        // A timeout is a failure, not a chance to re-check the
        // condition: the wakeup never fired, and returning here
        // would let the test pass without one.
        assert!(!timeout.timed_out(), "sleep timed out: the queue never woke the sleeper");
        if cond() {
            state.parked = false;
            return;
        }
        // A spurious wakeup: loop and park again.
    }
}

fn test_wakeup(r: &Rendez) -> bool {
    let waiter = waiter_for(r);
    let mut state = waiter.state.lock().unwrap();
    let was_parked = state.parked;
    state.signaled = true;
    waiter.condvar.notify_all();
    was_parked
}

fn test_qlock(q: &QLock) {
    while !q.canqlock() {
        std::thread::yield_now();
    }
}

fn test_qunlock(q: &QLock) {
    q.qunlock();
}

/// Wait until a thread has parked on `r`, so the test can act
/// knowing the other thread is blocked. A 5-second timeout keeps a
/// stuck test from hanging the suite.
pub(crate) fn wait_parked(r: &Rendez) {
    let waiter = waiter_for(r);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut state = waiter.state.lock().unwrap();
    while !state.parked {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        let (new_state, timeout) = waiter.condvar.wait_timeout(state, remaining).unwrap();
        state = new_state;
        assert!(!timeout.timed_out(), "wait_parked timed out: the thread never parked");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_mem_copies_page_by_page() {
        // Three pages: read-write, read-only, then unmapped.
        let mem = user_mem();
        let base = mem.base();
        let pmmu = alloc::sync::Arc::new(crate::dat::PmmuSlot::new(alloc::sync::Arc::new(1u32)));
        let pm = Fake::proc_mem(&pmmu);

        assert!(pm.write_mem(base, b"hello"));
        let mut buf = [0; 5];
        assert!(pm.read_mem(base, &mut buf));
        assert_eq!(&buf, b"hello");

        // A write that crosses into the read-only page fails.
        assert!(!pm.write_mem(base + PAGE_SIZE_4K - 2, b"abcd"));
        // The read-only page itself can't be written, but can be read.
        assert!(!pm.write_mem(base + PAGE_SIZE_4K, b"no"));
        assert!(pm.read_mem(base + PAGE_SIZE_4K, &mut buf));
        assert_eq!(buf, [0; 5]);
        // A read that crosses into the unmapped page fails, as does any
        // access to the unmapped page.
        assert!(!pm.read_mem(base + 2 * PAGE_SIZE_4K - 2, &mut [0; 4]));
        assert!(!pm.read_mem(base + 2 * PAGE_SIZE_4K, &mut buf));
        assert!(!pm.write_mem(base + 2 * PAGE_SIZE_4K, b"no"));
        // An empty copy is within mapped memory, vacuously.
        assert!(pm.read_mem(base, &mut []));
        assert!(pm.write_mem(base, &[]));
    }

    #[test]
    fn translate_reports_mapped_pages() {
        let mem = user_mem();
        let base = mem.base();
        let pmmu = 1u32;
        let pa = PhysAddr::new(0x1234_0000);

        assert_eq!(Fake::translate(&pmmu, base), None);
        Fake::put(base, pa, Perm::Data).expect("couldn't map");
        assert_eq!(Fake::translate(&pmmu, base), Some(pa));
        assert_eq!(Fake::translate(&pmmu, base + 0x123), Some(pa));
        assert_eq!(Fake::translate(&pmmu, base + PAGE_SIZE_4K), None);
        assert_eq!(Fake::unput(base), Some(pa));
        assert_eq!(Fake::translate(&pmmu, base), None);
    }
}
