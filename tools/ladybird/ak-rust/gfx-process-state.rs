// In-process owner for the pinned LibGfx RustProcessState path identity.
// Exactly one instance belongs to each native probe executable; not a
// compositor resource ID and never transported across a process boundary.
use core::sync::atomic::{AtomicU64, Ordering};

static NEXT_PATH_IDENTITY: AtomicU64 = AtomicU64::new(1);

#[unsafe(no_mangle)]
pub extern "C" fn ladybird_gfx_process_next_path_identity() -> u64 {
    NEXT_PATH_IDENTITY
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| value.checked_add(1))
        .expect("native path identity exhausted")
}

// Native process-local owner for the matching upstream RustProcessState.cpp
// structural epoch counter. Same relaxed, monotonically increasing sequence;
// exhaustion fails closed. This is NOT a peer identity or authorization.
static NEXT_STRUCTURAL_EPOCH: AtomicU64 = AtomicU64::new(1);

#[unsafe(no_mangle)]
pub extern "C" fn ladybird_gfx_process_next_structural_epoch() -> u64 {
    NEXT_STRUCTURAL_EPOCH
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| value.checked_add(1))
        .expect("native visual structural epoch exhausted")
}
