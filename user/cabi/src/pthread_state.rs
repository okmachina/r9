//! The slot/key state machines behind the pthread ABI (#309),
//! extracted from pthread.rs so their interleavings can be host
//! tested: pthread.rs itself is aarch64-guest-only (its
//! trampolines install SP/TPIDR_EL0 in assembly), and the races
//! these transitions exist to close — a delayed reaper versus
//! slot reuse, a key delete versus a concurrent key_create — are
//! exactly the ones a guest loop cannot schedule deterministically.
//!
//! The rule both machines follow: whoever is cleaning a slot or a
//! key up holds it in an exclusive CLAIMED state for the whole
//! cleanup, and only publishes FREE once the old allocation /
//! values / destructor are fully retired. Publishing FREE first
//! lets a second creator claim the slot and install a new heap
//! stack (or a new key's values) that the first cleaner's delayed
//! free/clear then destroys.

use core::sync::atomic::{AtomicU32, Ordering};

/// A thread slot nobody owns; a creator may claim it.
pub(crate) const STATE_FREE: u32 = 0;
/// A created thread is running (or has not yet published exit).
pub(crate) const STATE_RUNNING: u32 = 1;
/// A joinable thread exited; its result/heap stack await a joiner
/// (or a detach) claiming the slot for cleanup.
pub(crate) const STATE_EXITED: u32 = 2;
/// One owner — creator initialising, joiner, or detached reaper —
/// holds the slot exclusively through cleanup/initialisation. The
/// slot is not nameable by id and not claimable while CLAIMED;
/// FREE is published only after the old heap stack is retired.
pub(crate) const STATE_CLAIMED: u32 = 3;

/// Claim a free slot for creation: FREE -> CLAIMED, exclusively.
pub(crate) fn claim_free(state: &AtomicU32) -> bool {
    state.compare_exchange(STATE_FREE, STATE_CLAIMED, Ordering::SeqCst, Ordering::SeqCst).is_ok()
}

/// Claim an exited slot for cleanup (join/detach reaping):
/// EXITED -> CLAIMED, exclusively. A second joiner/reaper loses
/// and must not touch the slot's result or heap stack.
pub(crate) fn claim_exited(state: &AtomicU32) -> bool {
    state.compare_exchange(STATE_EXITED, STATE_CLAIMED, Ordering::SeqCst, Ordering::SeqCst).is_ok()
}

/// Publish a claimed slot as running, just before the rfork that
/// starts its thread: from here the id names it and its exit may
/// publish EXITED/FREE at any moment.
pub(crate) fn publish_running(state: &AtomicU32) {
    state.store(STATE_RUNNING, Ordering::SeqCst);
}

/// Publish a claimed slot as free. The caller must already have
/// retired the previous thread's heap stack; after this store a
/// creator may claim the slot and install a new one, and nothing
/// of the old thread's may be touched again.
pub(crate) fn publish_free(state: &AtomicU32) {
    state.store(STATE_FREE, Ordering::SeqCst);
}

/// A pthread key index nobody owns.
pub(crate) const KEY_FREE: u32 = 0;
/// A live key: setspecific/getspecific accept it.
pub(crate) const KEY_ACTIVE: u32 = 1;
/// One owner is creating (destructor not yet stored) or deleting
/// (values/destructor not yet cleared) the key. The index is not
/// reusable and not usable while CLAIMED; FREE is published only
/// after cleanup, so a concurrent key_create cannot reuse the
/// index before the old values are gone.
pub(crate) const KEY_CLAIMED: u32 = 2;

/// Claim a free key index for creation: FREE -> CLAIMED. The
/// creator stores the destructor, then publishes ACTIVE.
pub(crate) fn claim_key_free(active: &AtomicU32) -> bool {
    active.compare_exchange(KEY_FREE, KEY_CLAIMED, Ordering::SeqCst, Ordering::SeqCst).is_ok()
}

/// Claim a live key for deletion: ACTIVE -> CLAIMED. A concurrent
/// delete loses; a concurrent create cannot take the index until
/// the deleter publishes FREE after clearing values/destructor.
pub(crate) fn claim_key_delete(active: &AtomicU32) -> bool {
    active.compare_exchange(KEY_ACTIVE, KEY_CLAIMED, Ordering::SeqCst, Ordering::SeqCst).is_ok()
}

pub(crate) fn publish_key(active: &AtomicU32, value: u32) {
    active.store(value, Ordering::SeqCst);
}

pub(crate) fn key_is_active(active: &AtomicU32) -> bool {
    active.load(Ordering::SeqCst) == KEY_ACTIVE
}

/// What a condition wait reports for a wordwait result `r`
/// (0 woken/value changed, 1 timeout, -1 error) and whether the
/// cond sequence moved while waiting. A syscall error is an
/// error (EIO), never a successful wake; a timeout that raced a
/// signal is a wake, as POSIX allows either but success is the
/// useful one once the sequence has moved.
pub(crate) fn cond_wait_outcome(r: i64, seq_changed: bool) -> i32 {
    const ETIMEDOUT: i32 = 110;
    const EIO: i32 = 5;
    match r {
        0 => 0,
        1 if seq_changed => 0,
        1 => ETIMEDOUT,
        _ => EIO,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::sync::atomic::AtomicUsize;

    #[test]
    fn delayed_reaper_cannot_free_a_reused_slots_stack() {
        // A detached large-stack thread exited; its heap stack
        // pointer is still in the slot for the reaper to retire.
        let state = AtomicU32::new(STATE_EXITED);
        let heap_stack = AtomicUsize::new(0x1000);
        // The reaper claims the slot, then is preempted before
        // freeing (the deterministic delay): no creator may claim
        // the slot in the window, however long it lasts.
        assert!(claim_exited(&state), "reaper claims the exited slot");
        assert!(!claim_free(&state), "creator cannot reuse a claimed slot");
        assert!(!claim_exited(&state), "second reaper cannot claim it either");
        // Cleanup happens under the claim, and only then is FREE
        // published.
        assert_eq!(heap_stack.swap(0, Ordering::SeqCst), 0x1000, "old stack retired");
        publish_free(&state);
        // Now a creator claims it and installs a new heap stack;
        // the old reaper has nothing left to free, so the new
        // stack survives.
        assert!(claim_free(&state), "creator claims the freed slot");
        heap_stack.store(0x2000, Ordering::SeqCst);
        publish_running(&state);
        assert_eq!(heap_stack.load(Ordering::SeqCst), 0x2000, "new stack untouched");
    }

    #[test]
    fn creator_claim_excludes_joiners_and_reapers_until_running() {
        let state = AtomicU32::new(STATE_FREE);
        assert!(claim_free(&state));
        assert!(!claim_free(&state), "second creator loses");
        assert!(!claim_exited(&state), "no cleanup claim while initialising");
        publish_running(&state);
        assert!(!claim_free(&state), "running slot is not claimable");
        assert!(!claim_exited(&state), "running slot is not exited");
    }

    #[test]
    fn key_delete_claim_blocks_reuse_until_values_cleared() {
        let active = AtomicU32::new(KEY_FREE);
        let value = AtomicUsize::new(0);
        // Create: claimed while the destructor is stored, then
        // active; the key is unusable in between.
        assert!(claim_key_free(&active));
        assert!(!key_is_active(&active), "creating key is not yet usable");
        publish_key(&active, KEY_ACTIVE);
        value.store(55, Ordering::SeqCst);
        // Delete: claimed for the whole cleanup. A concurrent
        // create cannot reuse the index, a concurrent delete
        // loses, and the key reads inactive, until values and
        // destructor are cleared and FREE is published.
        assert!(claim_key_delete(&active));
        assert!(!claim_key_free(&active), "create cannot reuse a deleting key");
        assert!(!claim_key_delete(&active), "second delete loses");
        assert!(!key_is_active(&active), "deleting key is not usable");
        value.store(0, Ordering::SeqCst);
        publish_key(&active, KEY_FREE);
        // Only now may the index be reused, and it starts clean.
        assert!(claim_key_free(&active), "index reusable after cleanup");
        publish_key(&active, KEY_ACTIVE);
        assert_eq!(value.load(Ordering::SeqCst), 0, "reused key sees no old value");
    }

    #[test]
    fn cond_wait_error_is_never_a_successful_wake() {
        assert_eq!(cond_wait_outcome(0, false), 0, "woken");
        assert_eq!(cond_wait_outcome(0, true), 0, "value changed");
        assert_eq!(cond_wait_outcome(1, true), 0, "timeout raced a signal");
        assert_eq!(cond_wait_outcome(1, false), 110, "plain timeout");
        assert_eq!(cond_wait_outcome(-1, false), 5, "syscall error propagates");
        assert_eq!(cond_wait_outcome(-1, true), 5, "error even if signalled");
        assert_eq!(cond_wait_outcome(2, false), 5, "unexpected result is an error");
    }
}
