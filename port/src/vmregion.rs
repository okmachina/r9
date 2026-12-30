//! Private VM reservations, following Plan 9's segattach top-down hole
//! search and segdetach/segfree (port/segment.c and port/sysproc.c).
//! Unlike Plan 9's demand-paged segments, r9 initially commits data pages
//! explicitly. An uncommitted reservation has no user-accessible mapping.
//!
//! The reservations are metadata only; committed runs are ordinary
//! UserSegments, so the existing private fork and PMMU teardown work on
//! mapped pages, not on every address in a potentially huge reservation.
use alloc::vec::Vec;

use crate::dat::{MMU, Perm, ProcArch, PutError, UserSegment};
use crate::error::{EBADARG, ENOVMEM, ESOVERLAP};
use crate::mem::{PAGE_SIZE_4K, VirtRange};
use crate::pagealloc::usage_bytes;
use crate::proc::check_layout_mutable;
use crate::segment::{map_zeroed, unmap_and_free};

// Bound kernel metadata, not the amount of virtual address space reserved.
const MAX_REGIONS: usize = 64;
const MAX_RUNS: usize = 256;

fn overlaps(a: VirtRange, b: VirtRange) -> bool {
    a.start < b.end && b.start < a.end
}

fn contains(outer: VirtRange, inner: VirtRange) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

fn page_range(base: usize, len: usize) -> crate::Result<VirtRange> {
    if base == 0
        || len == 0
        || !base.is_multiple_of(PAGE_SIZE_4K)
        || !len.is_multiple_of(PAGE_SIZE_4K)
    {
        return Err(EBADARG);
    }
    let end = base.checked_add(len).ok_or(EBADARG)?;
    Ok(VirtRange::new(base, end))
}

/// Highest hole below the existing stack guard, as Plan 9's segattach.
/// Check full half-open interval overlap (including enclosing ranges) and
/// checked arithmetic; a reservation consumes no physical pages.
fn choose_gap<A: MMU>(
    regions: &[VirtRange],
    mapped: &[UserSegment],
    bss: VirtRange,
    len: usize,
) -> crate::Result<VirtRange> {
    if len == 0 || !len.is_multiple_of(PAGE_SIZE_4K) {
        return Err(EBADARG);
    }
    let mut top = A::USTKTOP - A::USTKSIZE - PAGE_SIZE_4K;
    let floor = bss.end.max(A::UTZERO).max(PAGE_SIZE_4K);
    loop {
        let base = top.checked_sub(len).ok_or(ENOVMEM)?;
        if base < floor {
            return Err(ENOVMEM);
        }
        let range = VirtRange::new(base, top);
        let collision = regions
            .iter()
            .copied()
            .chain(mapped.iter().map(|s| s.range))
            .filter(|&r| overlaps(r, range))
            .map(|r| r.start)
            .min();
        match collision {
            Some(next) => {
                debug_assert!(next < top);
                top = next;
            }
            None => return Ok(range),
        }
    }
}

/// The furthest ordinary bss growth can reach: no brk allocation over a
/// reservation, even if it has no committed pages yet.
pub(crate) fn brk_limit<A: MMU>(regions: &[VirtRange]) -> usize {
    regions.iter().map(|r| r.start).min().unwrap_or(A::USTKTOP - A::USTKSIZE - PAGE_SIZE_4K)
}

fn containing_region(regions: &[VirtRange], range: VirtRange) -> crate::Result<VirtRange> {
    regions.iter().copied().find(|&r| contains(r, range)).ok_or(EBADARG)
}

fn copy_vec<T: Copy>(v: &[T], extra: usize) -> crate::Result<Vec<T>> {
    let mut new = Vec::new();
    new.try_reserve_exact(v.len().checked_add(extra).ok_or(ENOVMEM)?).map_err(|_| ENOVMEM)?;
    new.extend_from_slice(v);
    Ok(new)
}

/// Prepare committed run metadata before mapping. Adjacent commits in the
/// same reservation join, so repeatedly committing consecutive pages does
/// not consume one metadata slot per page.
fn add_run(
    mapped: &[UserSegment],
    region: VirtRange,
    mut range: VirtRange,
) -> crate::Result<Vec<UserSegment>> {
    if mapped.iter().any(|s| overlaps(s.range, range)) {
        return Err(ESOVERLAP);
    }
    let mut next = copy_vec(mapped, 1)?;
    // The existing runs are coalesced; at most one touches each end.
    next.retain(|s| {
        if s.perm == Perm::Data && contains(region, s.range) {
            if s.range.end == range.start {
                range.start = s.range.start;
                return false;
            }
            if s.range.start == range.end {
                range.end = s.range.end;
                return false;
            }
        }
        true
    });
    if next.len() >= MAX_RUNS {
        return Err(ENOVMEM);
    }
    next.push(UserSegment { range, perm: Perm::Data });
    next.sort_unstable_by_key(|s| s.range.start);
    Ok(next)
}

/// Prepare splits before decommit; only the original mapped intersections
/// will be unmapped. Decommitting an already reserved hole is harmless.
fn remove_runs(mapped: &[UserSegment], cut: VirtRange) -> crate::Result<Vec<UserSegment>> {
    let mut next = Vec::new();
    // A single interval removal can increase the number of disjoint runs
    // by at most one. Everything is prepared before touching page tables.
    next.try_reserve_exact(mapped.len().checked_add(1).ok_or(ENOVMEM)?).map_err(|_| ENOVMEM)?;
    for &s in mapped {
        if !overlaps(s.range, cut) {
            next.push(s);
            continue;
        }
        if s.range.start < cut.start {
            next.push(UserSegment {
                range: VirtRange::new(s.range.start, cut.start),
                perm: s.perm,
            });
        }
        if s.range.end > cut.end {
            next.push(UserSegment { range: VirtRange::new(cut.end, s.range.end), perm: s.perm });
        }
    }
    if next.len() > MAX_RUNS {
        return Err(ENOVMEM);
    }
    Ok(next)
}

fn current<A: ProcArch>() -> *mut crate::dat::Proc<A> {
    let up = A::up();
    assert!(!up.is_null(), "vm region: no current process");
    up
}

pub(crate) fn reserve<A: ProcArch>(len: usize) -> crate::Result<u64> {
    // The layout is immutable while an RFMEM sibling shares the
    // address space; see check_layout_mutable.
    check_layout_mutable::<A>()?;
    let up = current::<A>();
    // SAFETY: only this running process changes its VM metadata, in its
    // own syscalls. A new reservation touches no page tables.
    unsafe {
        let bss = (*up).bss.ok_or(EBADARG)?;
        let regions = &mut (*up).vm_regions;
        if regions.len() >= MAX_REGIONS {
            return Err(ENOVMEM);
        }
        let range = choose_gap::<A>(regions, &(*up).segments, bss, len)?;
        regions.try_reserve(1).map_err(|_| ENOVMEM)?;
        regions.push(range);
        Ok(range.start as u64)
    }
}

pub(crate) fn commit<A: ProcArch>(base: usize, len: usize) -> crate::Result<u64> {
    // The layout is immutable while an RFMEM sibling shares the
    // address space; see check_layout_mutable.
    check_layout_mutable::<A>()?;
    let range = page_range(base, len)?;
    let up = current::<A>();
    // SAFETY: current process's metadata is its own. Prepare both copies
    // before mapping and hold no reference into Proc during MMU changes.
    let next = unsafe {
        let region = containing_region(&(*up).vm_regions, range)?;
        add_run(&(*up).segments, region, range)?
    };
    let mirror = copy_vec(&next, 0)?;
    let (used, total) = usage_bytes();
    if len > total - used {
        return Err(ENOVMEM);
    }
    map_zeroed::<A>(range).map_err(|err| match err {
        PutError::AlreadyMapped => ESOVERLAP,
        PutError::NoMemory => ENOVMEM,
    })?;
    // SAFETY: current process, and all metadata allocations already made.
    unsafe {
        (*up).info.set_segments(mirror);
        (*up).segments = next;
    }
    Ok(0)
}

pub(crate) fn decommit<A: ProcArch>(base: usize, len: usize) -> crate::Result<u64> {
    // The layout is immutable while an RFMEM sibling shares the
    // address space; see check_layout_mutable.
    check_layout_mutable::<A>()?;
    let range = page_range(base, len)?;
    let up = current::<A>();
    // SAFETY: the running process owns the reservation and mapped runs.
    let next = unsafe {
        containing_region(&(*up).vm_regions, range)?;
        remove_runs(&(*up).segments, range)?
    };
    let mirror = copy_vec(&next, 0)?;
    // Unmap ONLY the intersections with recorded mappings. Never walk a
    // huge merely reserved interval one page at a time. Unmap cannot fail.
    let old = unsafe { core::mem::replace(&mut (*up).segments, next) };
    for s in old {
        if overlaps(s.range, range) {
            unmap_and_free::<A>(VirtRange::new(
                s.range.start.max(range.start),
                s.range.end.min(range.end),
            ));
        }
    }
    // SAFETY: current process; update the mirror only after unmapping.
    unsafe { (*up).info.set_segments(mirror) };
    Ok(0)
}

pub(crate) fn release<A: ProcArch>(base: usize, len: usize) -> crate::Result<u64> {
    // The layout is immutable while an RFMEM sibling shares the
    // address space; see check_layout_mutable.
    check_layout_mutable::<A>()?;
    let range = page_range(base, len)?;
    let up = current::<A>();
    // SAFETY: current process, no other syscall changes its VM metadata.
    let region = unsafe { (*up).vm_regions.iter().position(|&r| r == range).ok_or(EBADARG)? };
    // A full release needs no allocation and therefore can reclaim memory
    // even if the kernel heap is exhausted. Commits never coalesce across
    // reservation boundaries, so no split is needed.
    let mut i = 0;
    while let Some(s) = unsafe {
        let segments = &(*up).segments;
        segments.get(i).copied()
    } {
        if overlaps(s.range, range) {
            assert!(contains(range, s.range), "VM run crosses reservation boundary");
            unmap_and_free::<A>(s.range);
            unsafe {
                (*up).segments.remove(i);
            }
        } else {
            i += 1;
        }
    }
    // SAFETY: same process; all committed pages of range have been unmapped.
    unsafe {
        (*up).info.remove_vm_segments(range);
        (*up).vm_regions.remove(region);
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{Fake, USTKTOP};
    const P: usize = PAGE_SIZE_4K;
    const TOP: usize = USTKTOP - <Fake as MMU>::USTKSIZE - P;
    fn range(base: usize, pages: usize) -> VirtRange {
        VirtRange::new(base, base + pages * P)
    }
    fn data(range: VirtRange) -> UserSegment {
        UserSegment { range, perm: Perm::Data }
    }

    #[test]
    fn reservations_choose_holes_top_down_and_stop_above_bss() {
        let bss = range(0x10000, 1);
        let a = choose_gap::<Fake>(&[], &[], bss, 2 * P).unwrap();
        assert_eq!(a, range(TOP - 2 * P, 2));
        let b = choose_gap::<Fake>(&[a], &[], bss, P).unwrap();
        assert_eq!(b, range(TOP - 3 * P, 1));
        assert_eq!(brk_limit::<Fake>(&[a, b]), b.start);
        assert_eq!(choose_gap::<Fake>(&[a, b], &[], bss, 1), Err(EBADARG));
        assert_eq!(choose_gap::<Fake>(&[], &[], bss, usize::MAX & !(P - 1)), Err(ENOVMEM));
        assert_eq!(choose_gap::<Fake>(&[], &[], range(TOP - P, 1), P), Err(ENOVMEM));
        let m = data(range(TOP - 4 * P, 1));
        assert_eq!(choose_gap::<Fake>(&[a, b], &[m], bss, P).unwrap(), range(TOP - 5 * P, 1));
    }

    #[test]
    fn page_ranges_and_containment_reject_invalid_arithmetic() {
        assert_eq!(page_range(0, P), Err(EBADARG));
        assert_eq!(page_range(P, 0), Err(EBADARG));
        assert_eq!(page_range(P + 1, P), Err(EBADARG));
        assert_eq!(page_range(usize::MAX & !(P - 1), P), Err(EBADARG));
        let a = range(0x20000, 2);
        assert_eq!(containing_region(&[a], range(a.start, 3)), Err(EBADARG));
        assert_eq!(containing_region(&[a], range(a.start + P, 1)), Ok(a));
        assert!(overlaps(range(a.start - P, 4), a));
        assert!(!overlaps(range(a.end, 1), a));
    }

    #[test]
    fn commit_coalesces_and_rejects_overlapping_runs() {
        let r = range(0x30000, 5);
        let left = data(range(r.start, 1));
        let right = data(range(r.start + 2 * P, 1));
        let m = add_run(&[left, right], r, range(r.start + P, 1)).unwrap();
        assert_eq!(m, vec![data(range(r.start, 3))]);
        assert_eq!(add_run(&m, r, range(r.start + P, 1)), Err(ESOVERLAP));
        let adjacent = range(r.end, 2);
        let m = add_run(&[data(range(r.end - P, 1))], adjacent, range(r.end, 1)).unwrap();
        assert_eq!(m.len(), 2, "never coalesce across separate reservations");
    }

    #[test]
    fn decommit_splits_runs_without_touching_other_segments() {
        let r = range(0x40000, 5);
        let other = data(range(0x10000, 1));
        let m = remove_runs(&[other, data(r)], range(r.start + P, 2)).unwrap();
        assert_eq!(m, vec![other, data(range(r.start, 1)), data(range(r.start + 3 * P, 2))]);
        assert_eq!(remove_runs(&m, r).unwrap(), vec![other]);
        assert_eq!(remove_runs(&m, range(r.start + P, 2)).unwrap(), m);
    }

    #[test]
    fn metadata_limits_reject_new_runs_and_splits_before_mapping() {
        let mut mapped = Vec::new();
        for i in 0..MAX_RUNS {
            mapped.push(data(range(0x100000 + i * 4 * P, 3)));
        }
        let fresh = range(0x100000 + MAX_RUNS * 4 * P, 1);
        assert_eq!(add_run(&mapped, fresh, fresh), Err(ENOVMEM));
        let middle = range(mapped[0].range.start + P, 1);
        assert_eq!(remove_runs(&mapped, middle), Err(ENOVMEM));
        assert_eq!(mapped.len(), MAX_RUNS);
        assert_eq!(mapped[0].range.size(), 3 * P);
    }
}
