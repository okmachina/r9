// Native memory backend for pinned LibGC's Rust core. The kernel reserves
// sparse address space, then explicitly maps zeroed pages on commit.
use core::{ops::Range, ptr::NonNull};
use std::sync::Mutex;

const PAGE: usize = 4096;

struct Reservation {
    span: Range<usize>,
    committed: Vec<Range<usize>>,
}

static RESERVED: Mutex<Vec<Reservation>> = Mutex::new(Vec::new());

fn rounded_size(size: usize) -> Option<usize> {
    size.checked_add(PAGE - 1).map(|n| n & !(PAGE - 1)).filter(|&n| n != 0)
}

pub fn reserve_zeroed(size: usize) -> Option<NonNull<u8>> {
    let len = rounded_size(size)?;
    let base = usize::try_from(r9_native::vmreserve(len)).ok()?;
    let pointer = NonNull::new(core::ptr::with_exposed_provenance_mut(base))?;
    let end = base.checked_add(len).expect("native reservation end");
    RESERVED.lock().unwrap().push(Reservation { span: base..end, committed: Vec::new() });
    Some(pointer)
}

pub unsafe fn release(address: NonNull<u8>, size: usize) {
    let base = address.addr().get();
    let len = rounded_size(size).expect("nonempty reservation");
    let mut reservations = RESERVED.lock().unwrap();
    let index = reservations
        .iter()
        .position(|r| r.span.start == base && r.span.end == base + len)
        .expect("whole tracked reservation");
    // SAFETY: caller owns the entire reservation and no one uses it.
    assert_eq!(unsafe { r9_native::vmrelease(base, len) }, 0);
    reservations.swap_remove(index);
}

// The upstream metadata tables can request overlapping page-rounded ranges.
// Native vmcommit rejects overlaps; commit only holes, preserving all bytes
// of prior mappings. The lock serializes metadata updates.
pub unsafe fn commit_reserved_zeroed(address: NonNull<u8>, size: usize) {
    if size == 0 {
        return;
    }
    let raw = address.addr().get();
    let start = raw & !(PAGE - 1);
    let end = raw.checked_add(size).and_then(rounded_size).expect("metadata end");
    let mut reservations = RESERVED.lock().unwrap();
    let reservation = reservations
        .iter_mut()
        .find(|r| r.span.start <= start && end <= r.span.end)
        .expect("tracked metadata reservation");
    let mut cursor = start;
    for range in &reservation.committed {
        if range.end <= cursor {
            continue;
        }
        if range.start >= end {
            break;
        }
        if cursor < range.start {
            assert_eq!(r9_native::vmcommit(cursor, range.start - cursor), 0);
        }
        cursor = cursor.max(range.end);
    }
    if cursor < end {
        assert_eq!(r9_native::vmcommit(cursor, end - cursor), 0);
    }
    let mut merged = start..end;
    reservation.committed.retain(|range| {
        if range.end < merged.start || merged.end < range.start {
            return true;
        }
        merged.start = merged.start.min(range.start);
        merged.end = merged.end.max(range.end);
        false
    });
    reservation.committed.push(merged);
    reservation.committed.sort_unstable_by_key(|r| r.start);
}

pub unsafe fn commit(address: NonNull<u8>, size: usize) {
    assert_eq!(r9_native::vmcommit(address.addr().get(), size), 0, "commit heap chunk");
}

pub unsafe fn populate(_address: NonNull<u8>, _size: usize) {
    // Native commit eagerly allocates and zeroes all the pages.
}

pub fn discard_granularity() -> usize {
    PAGE
}

pub unsafe fn discard(address: NonNull<u8>, size: usize) {
    // SAFETY: caller owns unused, committed, whole GC blocks.
    assert_eq!(unsafe { r9_native::vmdecommit(address.addr().get(), size) }, 0);
}

pub unsafe fn reuse(address: NonNull<u8>, size: usize) {
    // SAFETY: caller passes whole blocks previously discarded.
    unsafe { commit(address, size) };
}
