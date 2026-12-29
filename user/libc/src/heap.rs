//! Reclaiming user heap, after Plan 9 libpool/poolalloc, trim, blockmerge
//! and poolfree (sys/src/libc/port/pool.c). The C2Rust starting point and
//! adaptation are documented in docs/user-heap.md.
//!
//! Free-list metadata lives inside the free regions themselves. Instead of
//! Plan 9's tree of size lists and tail boundary tags, use an address-ordered
//! list with best-fit search. Address order gives both coalescing neighbours
//! without a tail word, including neighbouring sbrk arenas. We do not move
//! live allocations or allocate bookkeeping from the heap itself.

use core::alloc::Layout;
use core::mem::size_of;
use core::ptr::{self, NonNull};

pub(crate) const ALIGN: usize = 16;
const WORD: usize = size_of::<*mut Block>();

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct Block {
    span: usize,
    requested: usize,
    next: *mut Block,
}

const HEADER: usize = size_of::<Block>();
const MIN_BLOCK: usize = ((HEADER + WORD).next_multiple_of(ALIGN) + 1).next_multiple_of(ALIGN);

pub(crate) fn align_up(n: usize, align: usize) -> Option<usize> {
    debug_assert!(align.is_power_of_two());
    n.checked_add(align - 1).map(|n| n & !(align - 1))
}

pub(crate) struct Heap {
    free: *mut Block,
}

impl Heap {
    pub(crate) const fn new() -> Self {
        Self { free: ptr::null_mut() }
    }

    /// Worst-case bytes to supply one aligned allocation in a new arena.
    pub(crate) fn arena_size(layout: Layout) -> Option<usize> {
        let align = layout.align().max(ALIGN);
        let need =
            HEADER.checked_add(WORD)?.checked_add(align - 1)?.checked_add(layout.size().max(1))?;
        align_up(need, ALIGN)
    }

    fn placement(base: usize, layout: Layout) -> Option<(usize, usize)> {
        let payload = align_up(base.checked_add(HEADER + WORD)?, layout.align().max(ALIGN))?;
        let used = align_up(payload.checked_sub(base)?.checked_add(layout.size().max(1))?, ALIGN)?;
        Some((payload, used))
    }

    /// Add writable memory to the pool.
    ///
    /// # Safety
    /// The region is exclusively owned by this heap, aligned to ALIGN,
    /// at least MIN_BLOCK bytes, with length a multiple of ALIGN. It must
    /// not overlap a previous region and remain mapped for the heap lifetime.
    pub(crate) unsafe fn add_region(&mut self, base: *mut u8, len: usize) {
        debug_assert_eq!(base.addr() % ALIGN, 0);
        debug_assert!(len >= MIN_BLOCK && len.is_multiple_of(ALIGN));
        let block = base.cast::<Block>();
        // SAFETY: the supplied region has room and alignment for a header.
        unsafe { block.write(Block { span: len, requested: 0, next: ptr::null_mut() }) };
        // SAFETY: the new region is a disjoint free block.
        unsafe { self.insert(block) };
    }

    /// Insert a free block and coalesce adjoining free neighbours.
    ///
    /// # Safety
    /// block is an exclusively owned, initialized free block disjoint
    /// from all current entries. Called under the allocator's lock.
    unsafe fn insert(&mut self, block: *mut Block) {
        let mut prev: *mut Block = ptr::null_mut();
        let mut cur = self.free;
        // SAFETY: the list contains valid initialized disjoint block headers.
        unsafe {
            while !cur.is_null() && cur.addr() < block.addr() {
                prev = cur;
                cur = (*cur).next;
            }
            (*block).next = cur;
            if !cur.is_null() && block.addr() + (*block).span == cur.addr() {
                // Both regions came from this heap with checked sizes.
                (*block).span += (*cur).span;
                (*block).next = (*cur).next;
            }
            if prev.is_null() {
                self.free = block;
            } else if prev.addr() + (*prev).span == block.addr() {
                (*prev).span += (*block).span;
                (*prev).next = (*block).next;
            } else {
                (*prev).next = block;
            }
        }
    }

    /// Find the smallest usable block, split off a sufficiently large tail,
    /// and store the original header pointer immediately before aligned data.
    pub(crate) fn allocate(&mut self, layout: Layout) -> Option<NonNull<u8>> {
        let mut prev: *mut Block = ptr::null_mut();
        let mut cur = self.free;
        let mut best: Option<(*mut Block, *mut Block, usize, usize, usize)> = None;
        // SAFETY: free-list headers are initialized and held exclusively
        // under &mut self. No allocator calls take place in this search.
        unsafe {
            while !cur.is_null() {
                let span = (*cur).span;
                if let Some((payload, used)) = Self::placement(cur.addr(), layout)
                    && used <= span
                    && best.is_none_or(|(_, _, _, _, old)| span < old)
                {
                    best = Some((prev, cur, payload, used, span));
                    if used == span {
                        break;
                    }
                }
                prev = cur;
                cur = (*cur).next;
            }
            let (prev, block, payload, used, span) = best?;
            let next = (*block).next;
            let mut replacement = next;
            let mut allocation_span = span;
            if span - used >= MIN_BLOCK {
                // The split is aligned and wholly inside the free region.
                let tail = ptr::with_exposed_provenance_mut::<Block>(block.addr() + used);
                tail.write(Block { span: span - used, requested: 0, next });
                replacement = tail;
                allocation_span = used;
            }
            if prev.is_null() {
                self.free = replacement;
            } else {
                (*prev).next = replacement;
            }
            block.write(Block {
                span: allocation_span,
                requested: layout.size(),
                next: ptr::null_mut(),
            });
            // A pointer-sized word before the aligned payload identifies
            // its block, even when leading alignment padding is present.
            ptr::with_exposed_provenance_mut::<*mut Block>(payload - WORD).write(block);
            NonNull::new(ptr::with_exposed_provenance_mut(payload))
        }
    }

    /// # Safety
    /// data came from this heap, still allocated and exclusively owned.
    unsafe fn block(data: NonNull<u8>) -> *mut Block {
        // SAFETY: every allocation stores this word immediately before data.
        unsafe {
            ptr::with_exposed_provenance_mut::<*mut Block>(data.as_ptr().addr() - WORD).read()
        }
    }

    /// # Safety
    /// data is a live allocation from this heap.
    pub(crate) unsafe fn requested(data: NonNull<u8>) -> usize {
        // SAFETY: caller guarantees live allocation and header.
        unsafe { (*Self::block(data)).requested }
    }

    /// # Safety
    /// data is a live allocation from this heap and no references to it
    /// will be used after this call.
    pub(crate) unsafe fn release(&mut self, data: NonNull<u8>) {
        // SAFETY: caller guarantees this is a live allocation.
        let block = unsafe { Self::block(data) };
        unsafe {
            (*block).requested = 0;
            (*block).next = ptr::null_mut();
            self.insert(block);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::MaybeUninit;

    #[repr(align(4096))]
    struct Arena([MaybeUninit<u8>; 16384]);

    fn heap(arena: &mut Arena) -> Heap {
        let mut heap = Heap::new();
        let ptr = arena.0.as_mut_ptr().cast::<u8>();
        // Expose provenance for the address-based arena offsets.
        let base = ptr.expose_provenance();
        unsafe {
            heap.add_region(ptr::with_exposed_provenance_mut(base), arena.0.len());
        }
        heap
    }

    #[test]
    fn alignment_split_and_reuse() {
        let mut arena = Arena([MaybeUninit::uninit(); 16384]);
        let mut heap = heap(&mut arena);
        let small = Layout::from_size_align(41, 16).unwrap();
        let a = heap.allocate(small).unwrap();
        let b = heap.allocate(Layout::from_size_align(511, 4096).unwrap()).unwrap();
        assert_eq!(b.as_ptr().addr() % 4096, 0);
        assert_ne!(a, b);
        unsafe {
            a.as_ptr().write_bytes(0xa5, 41);
            b.as_ptr().write_bytes(0x5a, 511);
            assert_eq!(Heap::requested(b), 511);
            heap.release(a);
            assert_eq!(heap.allocate(small), Some(a));
            assert_eq!(b.as_ptr().read(), 0x5a);
            heap.release(a);
            heap.release(b);
        }
        assert!(!heap.free.is_null());
        assert_eq!(unsafe { (*heap.free).span }, arena.0.len());
    }

    #[test]
    fn adjacent_regions_and_both_neighbours_coalesce() {
        let mut arena = Arena([MaybeUninit::uninit(); 16384]);
        let base = arena.0.as_mut_ptr().cast::<u8>().expose_provenance();
        let mut h = Heap::new();
        // Add out-of-order adjacent arenas, matching sequential sbrk
        // arenas while exercising both coalescing directions.
        unsafe {
            for offset in [4096, 8192, 0, 12288] {
                h.add_region(ptr::with_exposed_provenance_mut(base + offset), 4096);
            }
        }
        assert_eq!(unsafe { (*h.free).span }, 16384);
        let layout = Layout::from_size_align(4000, 16).unwrap();
        let a = h.allocate(layout).unwrap();
        let b = h.allocate(layout).unwrap();
        let c = h.allocate(layout).unwrap();
        unsafe {
            h.release(a);
            h.release(c);
            h.release(b);
        }
        assert_eq!(unsafe { (*h.free).span }, 16384);
        assert!(unsafe { (*h.free).next }.is_null());
        assert!(h.allocate(Layout::from_size_align(16000, 16).unwrap()).is_some());
    }

    #[test]
    fn impossible_size_does_not_consume_live_blocks() {
        let mut arena = Arena([MaybeUninit::uninit(); 16384]);
        let mut heap = heap(&mut arena);
        let live = heap.allocate(Layout::from_size_align(256, 32).unwrap()).unwrap();
        unsafe { live.as_ptr().write_bytes(0xca, 256) };
        let before = heap.free;
        assert!(heap.allocate(Layout::from_size_align(65536, 16).unwrap()).is_none());
        assert_eq!(heap.free, before);
        assert_eq!(unsafe { live.as_ptr().add(255).read() }, 0xca);
        assert_eq!(unsafe { Heap::requested(live) }, 256);
        assert!(align_up(usize::MAX, 16).is_none());
        assert!(
            Heap::arena_size(Layout::from_size_align(256, 4096).unwrap()).unwrap() >= 256 + 4096
        );
        let zero = heap.allocate(Layout::from_size_align(0, 16).unwrap()).unwrap();
        assert_ne!(zero, live);
        unsafe {
            heap.release(zero);
            heap.release(live);
        }
        assert_eq!(unsafe { (*heap.free).span }, 16384);
    }

    #[test]
    fn many_splits_and_frees_preserve_payloads() {
        let mut arena = Arena([MaybeUninit::uninit(); 16384]);
        let mut h = heap(&mut arena);
        let mut live: [Option<(NonNull<u8>, usize, u8)>; 48] = [None; 48];
        for round in 0..800usize {
            let i = (round * 19) % live.len();
            if let Some((p, size, value)) = live[i].take() {
                let p: NonNull<u8> = p;
                unsafe {
                    for j in 0..size {
                        assert_eq!(p.as_ptr().add(j).read(), value);
                    }
                    h.release(p);
                }
            }
            let size = round % 173 + 1;
            let align = 1 << (round % 7 + 4);
            if let Some(p) = h.allocate(Layout::from_size_align(size, align).unwrap()) {
                assert_eq!(p.as_ptr().addr() % align, 0);
                unsafe { p.as_ptr().write_bytes(round as u8, size) };
                live[i] = Some((p, size, round as u8));
            }
        }
        for (p, size, value) in live.into_iter().flatten() {
            unsafe {
                for j in 0..size {
                    assert_eq!(p.as_ptr().add(j).read(), value);
                }
                h.release(p);
            }
        }
        assert_eq!(unsafe { (*h.free).span }, 16384);
        assert!(unsafe { (*h.free).next }.is_null());
    }
}
