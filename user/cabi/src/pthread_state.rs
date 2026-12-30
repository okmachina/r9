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

use core::sync::atomic::{AtomicU8, AtomicU32, Ordering};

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

/// What a detached-reap attempt did with one slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReapOutcome {
    /// The slot was not EXITED; nothing was claimed.
    NotExited,
    /// The slot was claimed, found detached, retired, and
    /// published FREE.
    Reaped,
    /// The slot was claimed but is not detached (a joinable
    /// thread, possibly a replacement generation the reaper's
    /// stale observation never saw); it was restored to EXITED
    /// untouched for its joiner.
    Restored,
}

/// Reap one slot if it holds an exited detached thread, running
/// `retire` (freeing the heap stack) under the exclusive claim.
///
/// Eligibility is decided *under* the claim, never before it: a
/// reaper that reads EXITED+detached, is preempted while another
/// reaper retires that generation and a creator reuses the slot
/// for a joinable thread that then exits, must not claim and
/// free the replacement. Claiming first and validating the
/// detached flag under the claim makes the stale observation
/// harmless — the replacement is restored to EXITED untouched.
pub(crate) fn reap_if_detached(
    state: &AtomicU32,
    detached: &AtomicU32,
    retire: impl FnOnce(),
) -> ReapOutcome {
    if !claim_exited(state) {
        return ReapOutcome::NotExited;
    }
    if detached.load(Ordering::SeqCst) == 0 {
        state.store(STATE_EXITED, Ordering::SeqCst);
        return ReapOutcome::Restored;
    }
    retire();
    publish_free(state);
    ReapOutcome::Reaped
}

/// What a join attempt concluded. `Claimed` leaves the slot in
/// STATE_CLAIMED for the joiner to read the result, retire the
/// heap stack and publish FREE.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JoinOutcome {
    Claimed,
    /// No such (still unjoined) thread: FREE, or a replacement
    /// generation reused the slot.
    NoSuchThread,
    /// The thread is detached and cannot be joined.
    Detached,
}

/// Drive a join of generation `wanted` to its exclusive claim,
/// waiting out RUNNING and transient CLAIMED states through
/// `wait(state)` (the kernel wordwait in pthread.rs; every
/// CLAIMED owner publishes and wakes, so the wait resolves).
///
/// CLAIMED is not disappearance: a detached reaper claims every
/// EXITED slot before validating detached under the claim, so a
/// joinable slot is transiently CLAIMED during an unrelated
/// pthread_create's reap scan, and a join arriving then — or
/// losing its EXITED->CLAIMED CAS to that reaper, which then
/// restores EXITED — must retry, not return ESRCH. Generation
/// and detached are rechecked under the successful claim; a
/// detached flag set between the wait and the claim restores
/// EXITED for the reaper and reports Detached. `before_claim`
/// is a test hook for the lost-CAS interleaving; production
/// passes a no-op.
pub(crate) fn join_claim(
    state: &AtomicU32,
    generation: &AtomicU32,
    wanted: u32,
    detached: &AtomicU32,
    mut wait: impl FnMut(u32),
    mut before_claim: impl FnMut(),
) -> JoinOutcome {
    loop {
        match state.load(Ordering::SeqCst) {
            STATE_CLAIMED => wait(STATE_CLAIMED),
            STATE_RUNNING => {
                if generation.load(Ordering::SeqCst) != wanted {
                    return JoinOutcome::NoSuchThread;
                }
                if detached.load(Ordering::SeqCst) != 0 {
                    return JoinOutcome::Detached;
                }
                wait(STATE_RUNNING);
            }
            STATE_EXITED => {
                if generation.load(Ordering::SeqCst) != wanted {
                    return JoinOutcome::NoSuchThread;
                }
                if detached.load(Ordering::SeqCst) != 0 {
                    return JoinOutcome::Detached;
                }
                before_claim();
                if !claim_exited(state) {
                    // Lost the CAS to a reaper (which restores a
                    // joinable slot to EXITED) or another joiner:
                    // re-observe rather than report disappearance.
                    continue;
                }
                if generation.load(Ordering::SeqCst) != wanted {
                    state.store(STATE_EXITED, Ordering::SeqCst);
                    return JoinOutcome::NoSuchThread;
                }
                if detached.load(Ordering::SeqCst) != 0 {
                    state.store(STATE_EXITED, Ordering::SeqCst);
                    return JoinOutcome::Detached;
                }
                return JoinOutcome::Claimed;
            }
            _ => return JoinOutcome::NoSuchThread,
        }
    }
}

/// What a detach attempt concluded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DetachOutcome {
    Detached,
    NoSuchThread,
    AlreadyDetached,
}

/// Detach generation `wanted`, waiting out transient CLAIMED
/// states like join_claim: a reaper's temporary inspection of
/// an exited joinable slot must not make a valid detach return
/// ESRCH. An EXITED slot is claimed exclusively while the flag
/// is set and then restored to EXITED for the caller's reap
/// scan; losing that CAS retries. A RUNNING slot just takes
/// the flag — its exit publishes FREE if it observes it, or
/// EXITED for the reap scan if the flag lands after the exit
/// read. Hooks as in join_claim.
pub(crate) fn detach_slot(
    state: &AtomicU32,
    generation: &AtomicU32,
    wanted: u32,
    detached: &AtomicU32,
    mut wait: impl FnMut(u32),
    mut before_claim: impl FnMut(),
) -> DetachOutcome {
    loop {
        match state.load(Ordering::SeqCst) {
            STATE_CLAIMED => wait(STATE_CLAIMED),
            STATE_RUNNING => {
                if generation.load(Ordering::SeqCst) != wanted {
                    return DetachOutcome::NoSuchThread;
                }
                return if detached.swap(1, Ordering::SeqCst) != 0 {
                    DetachOutcome::AlreadyDetached
                } else {
                    DetachOutcome::Detached
                };
            }
            STATE_EXITED => {
                if generation.load(Ordering::SeqCst) != wanted {
                    return DetachOutcome::NoSuchThread;
                }
                before_claim();
                if !claim_exited(state) {
                    continue;
                }
                let outcome = if generation.load(Ordering::SeqCst) != wanted {
                    DetachOutcome::NoSuchThread
                } else if detached.swap(1, Ordering::SeqCst) != 0 {
                    DetachOutcome::AlreadyDetached
                } else {
                    DetachOutcome::Detached
                };
                state.store(STATE_EXITED, Ordering::SeqCst);
                return outcome;
            }
            _ => return DetachOutcome::NoSuchThread,
        }
    }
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

/// Store a thread name into its 16-byte TCB field, reading the
/// source through `byte_at` (a NUL-terminated C string in
/// pthread.rs). At most 15 bytes are stored and byte 15 is kept
/// zero at all times — zeroed first, never written again — so a
/// concurrent getter's snapshot always contains a NUL within the
/// field, however it tears against this store. (Writing the 16th
/// source byte and then zeroing it would let a preempted setter
/// leave all 16 bytes nonzero for a getter to overrun.)
pub(crate) fn store_thread_name(dst: &[AtomicU8; 16], byte_at: impl Fn(usize) -> u8) {
    dst[15].store(0, Ordering::SeqCst);
    for (i, slot) in dst[..15].iter().enumerate() {
        let b = byte_at(i);
        slot.store(b, Ordering::SeqCst);
        if b == 0 {
            break;
        }
    }
}

/// Snapshot a thread name and its length (excluding the NUL).
/// The length is at most 15 even on a torn snapshot, so callers
/// copying `name[..len]` plus a terminator stay in bounds.
pub(crate) fn load_thread_name(src: &[AtomicU8; 16]) -> ([u8; 16], usize) {
    let name: [u8; 16] = core::array::from_fn(|i| src[i].load(Ordering::SeqCst));
    let len = name[..15].iter().position(|&b| b == 0).unwrap_or(15);
    (name, len)
}

/// Read/write lock state (#184, for AK::RWLock in the pinned
/// LibCore EventLoop closure): the high bit is the writer, the
/// low bits count readers. Writer and readers exclude each
/// other by construction — a writer claim is a CAS from exactly
/// zero, a reader claim only increments a writer-free count —
/// so no interleaving admits both. New readers may barge ahead
/// of a waiting writer (reader preference, as POSIX permits);
/// a writer under a continuous stream of readers can starve,
/// which pthread.rs documents rather than hides.
pub(crate) const RWLOCK_WRITER: u32 = 1 << 31;
pub(crate) const RWLOCK_READERS: u32 = RWLOCK_WRITER - 1;

/// Take a read hold if no writer holds the lock and the reader
/// count cannot overflow into the writer bit.
pub(crate) fn rwlock_try_read(state: &AtomicU32) -> bool {
    loop {
        let current = state.load(Ordering::SeqCst);
        if current & RWLOCK_WRITER != 0 || current == RWLOCK_READERS {
            return false;
        }
        if state.compare_exchange(current, current + 1, Ordering::SeqCst, Ordering::SeqCst).is_ok()
        {
            return true;
        }
    }
}

/// Take the write hold only from a completely unheld lock.
pub(crate) fn rwlock_try_write(state: &AtomicU32) -> bool {
    state.compare_exchange(0, RWLOCK_WRITER, Ordering::SeqCst, Ordering::SeqCst).is_ok()
}

/// Release one read hold, returning the readers remaining, or
/// None when no reader hold exists to release (unheld, or a
/// writer holds it — a reader unlock then is the caller's bug,
/// never a decrement of the writer bit).
pub(crate) fn rwlock_release_read(state: &AtomicU32) -> Option<u32> {
    loop {
        let current = state.load(Ordering::SeqCst);
        if current & RWLOCK_WRITER != 0 || current == 0 {
            return None;
        }
        if state.compare_exchange(current, current - 1, Ordering::SeqCst, Ordering::SeqCst).is_ok()
        {
            return Some(current - 1);
        }
    }
}

/// Release the write hold; false when no writer holds it.
pub(crate) fn rwlock_release_write(state: &AtomicU32) -> bool {
    state.compare_exchange(RWLOCK_WRITER, 0, Ordering::SeqCst, Ordering::SeqCst).is_ok()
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
    fn stale_reaper_observation_cannot_claim_a_replacement_thread() {
        // Generation 1: a detached thread exited. A delayed
        // reaper observes EXITED+detached, then is preempted
        // before claiming (the stale observation).
        let state = AtomicU32::new(STATE_EXITED);
        let detached = AtomicU32::new(1);
        let heap_stack = AtomicUsize::new(0x1000);
        assert_eq!(state.load(Ordering::SeqCst), STATE_EXITED);
        assert_eq!(detached.load(Ordering::SeqCst), 1);
        // Another reaper retires generation 1 properly.
        assert_eq!(
            reap_if_detached(&state, &detached, || {
                heap_stack.store(0, Ordering::SeqCst);
            }),
            ReapOutcome::Reaped
        );
        // A creator reuses the slot for a joinable large-stack
        // thread, which runs and exits.
        assert!(claim_free(&state), "creator reuses the slot");
        detached.store(0, Ordering::SeqCst);
        heap_stack.store(0x2000, Ordering::SeqCst);
        publish_running(&state);
        state.store(STATE_EXITED, Ordering::SeqCst);
        // The delayed reaper resumes on its stale observation. It
        // must not retire the replacement: eligibility is
        // revalidated under the claim and the slot is restored
        // EXITED, heap stack intact, for its joiner.
        let mut retired = false;
        assert_eq!(reap_if_detached(&state, &detached, || retired = true), ReapOutcome::Restored);
        assert!(!retired, "stale reaper retired the replacement thread");
        assert_eq!(heap_stack.load(Ordering::SeqCst), 0x2000, "replacement stack freed");
        assert_eq!(state.load(Ordering::SeqCst), STATE_EXITED, "slot not restored");
        assert!(claim_exited(&state), "joiner can still claim the exited slot");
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
    fn join_arriving_during_reaper_claim_retries_not_esrch() {
        // An exited joinable thread; an unrelated create's reap
        // scan has transiently claimed it to validate detached.
        let state = AtomicU32::new(STATE_EXITED);
        let generation = AtomicU32::new(7);
        let detached = AtomicU32::new(0);
        assert!(claim_exited(&state), "reaper claims for inspection");
        // The join waits out CLAIMED; the reaper finds it
        // joinable and restores EXITED (waking waiters).
        let outcome = join_claim(
            &state,
            &generation,
            7,
            &detached,
            |waited| {
                assert_eq!(waited, STATE_CLAIMED);
                state.store(STATE_EXITED, Ordering::SeqCst);
            },
            || {},
        );
        assert_eq!(outcome, JoinOutcome::Claimed, "valid join must not see ESRCH");
        assert_eq!(state.load(Ordering::SeqCst), STATE_CLAIMED, "joiner holds the claim");
    }

    #[test]
    fn join_losing_claim_cas_to_reaper_retries() {
        // The join observes EXITED, but the reaper wins the
        // EXITED->CLAIMED CAS first and later restores EXITED.
        let state = AtomicU32::new(STATE_EXITED);
        let generation = AtomicU32::new(3);
        let detached = AtomicU32::new(0);
        let mut raced = false;
        let outcome = join_claim(
            &state,
            &generation,
            3,
            &detached,
            |waited| {
                assert_eq!(waited, STATE_CLAIMED);
                state.store(STATE_EXITED, Ordering::SeqCst);
            },
            || {
                if !raced {
                    raced = true;
                    assert!(claim_exited(&state), "reaper wins the CAS");
                }
            },
        );
        assert!(raced);
        assert_eq!(outcome, JoinOutcome::Claimed, "lost CAS is not disappearance");
    }

    #[test]
    fn join_still_rejects_detached_replacement_and_free() {
        let generation = AtomicU32::new(5);
        let detached = AtomicU32::new(1);
        let state = AtomicU32::new(STATE_EXITED);
        assert_eq!(
            join_claim(&state, &generation, 5, &detached, |_| panic!("no wait"), || {}),
            JoinOutcome::Detached
        );
        detached.store(0, Ordering::SeqCst);
        state.store(STATE_RUNNING, Ordering::SeqCst);
        assert_eq!(
            join_claim(&state, &generation, 4, &detached, |_| panic!("no wait"), || {}),
            JoinOutcome::NoSuchThread,
            "replacement generation is not the wanted thread"
        );
        state.store(STATE_FREE, Ordering::SeqCst);
        assert_eq!(
            join_claim(&state, &generation, 5, &detached, |_| panic!("no wait"), || {}),
            JoinOutcome::NoSuchThread,
            "already joined/reaped"
        );
    }

    #[test]
    fn detach_arriving_during_reaper_claim_retries_not_esrch() {
        let state = AtomicU32::new(STATE_EXITED);
        let generation = AtomicU32::new(9);
        let detached = AtomicU32::new(0);
        assert!(claim_exited(&state), "reaper claims for inspection");
        let outcome = detach_slot(
            &state,
            &generation,
            9,
            &detached,
            |waited| {
                assert_eq!(waited, STATE_CLAIMED);
                state.store(STATE_EXITED, Ordering::SeqCst);
            },
            || {},
        );
        assert_eq!(outcome, DetachOutcome::Detached);
        assert_eq!(detached.load(Ordering::SeqCst), 1);
        assert_eq!(state.load(Ordering::SeqCst), STATE_EXITED, "restored for reap scan");
        // And the reap scan now collects it.
        assert_eq!(reap_if_detached(&state, &detached, || {}), ReapOutcome::Reaped);
        // Double detach and stale generation still fail.
        let state = AtomicU32::new(STATE_RUNNING);
        assert_eq!(
            detach_slot(&state, &generation, 9, &detached, |_| panic!("no wait"), || {}),
            DetachOutcome::AlreadyDetached
        );
        detached.store(0, Ordering::SeqCst);
        assert_eq!(
            detach_slot(&state, &generation, 8, &detached, |_| panic!("no wait"), || {}),
            DetachOutcome::NoSuchThread
        );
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
    fn thread_name_is_always_nul_terminated_within_the_field() {
        let dst: [AtomicU8; 16] = [const { AtomicU8::new(0) }; 16];
        // A long name is truncated to 15 bytes; byte 15 stays
        // zero throughout, so a concurrent getter can never see
        // 16 nonzero bytes.
        let long = b"a-very-long-thread-name";
        store_thread_name(&dst, |i| long[i]);
        assert_eq!(dst[15].load(Ordering::SeqCst), 0, "byte 15 must stay zero");
        let (name, len) = load_thread_name(&dst);
        assert_eq!(len, 15);
        assert_eq!(&name[..len], b"a-very-long-thr");
        // A short name overwrites with its NUL.
        let short = b"hi\0";
        store_thread_name(&dst, |i| short[i]);
        let (name, len) = load_thread_name(&dst);
        assert_eq!((len, &name[..len]), (2, b"hi".as_slice()));
        // Even a torn snapshot with every byte nonzero (a setter
        // preempted mid-store under the old scheme) loads with a
        // bounded length.
        for slot in &dst {
            slot.store(b'x', Ordering::SeqCst);
        }
        let (_, len) = load_thread_name(&dst);
        assert_eq!(len, 15, "torn snapshot length must stay in bounds");
    }

    #[test]
    fn rwlock_writer_and_readers_exclude_each_other() {
        let state = AtomicU32::new(0);
        // Readers share; a writer cannot barge in over them.
        assert!(rwlock_try_read(&state));
        assert!(rwlock_try_read(&state));
        assert!(!rwlock_try_write(&state), "writer over readers");
        assert_eq!(rwlock_release_read(&state), Some(1));
        assert!(!rwlock_try_write(&state), "writer over last reader");
        assert_eq!(rwlock_release_read(&state), Some(0));
        assert_eq!(rwlock_release_read(&state), None, "release with no hold");
        // Writer excludes readers and other writers.
        assert!(rwlock_try_write(&state));
        assert!(!rwlock_try_read(&state), "reader over writer");
        assert!(!rwlock_try_write(&state), "second writer");
        assert_eq!(
            rwlock_release_read(&state),
            None,
            "reader release must not decrement the writer bit"
        );
        assert_eq!(state.load(Ordering::SeqCst), RWLOCK_WRITER);
        assert!(rwlock_release_write(&state));
        assert!(!rwlock_release_write(&state), "double writer release");
        // Reader count cannot overflow into the writer bit.
        state.store(RWLOCK_READERS, Ordering::SeqCst);
        assert!(!rwlock_try_read(&state), "reader count overflow");
        assert_eq!(state.load(Ordering::SeqCst), RWLOCK_READERS);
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
