//! Four-level user page tables for the BSP boot address spaces.

use crate::{boot_mapping::with_frame, dat::Mach};
use core::arch::asm;
use port::dat::Perm;
use port::mem::{PAGE_SIZE_4K, PhysAddr};
use port::pagealloc::{PageAllocError, allocate_physpage, free_physpage};

const P: u64 = 1;
const RW: u64 = 1 << 1;
const U: u64 = 1 << 2;
const NX: u64 = 1 << 63;
const LARGE: u64 = 1 << 7;
const FRAME: u64 = 0x000f_ffff_ffff_f000;
const USER_TOP: usize = 1 << 47;
const USER_TABLE: u64 = P | RW | U;
const SHIFTS: [usize; 4] = [39, 30, 21, 12];
const SHARED_START: usize = 509;

pub(crate) fn read_cr3() -> u64 {
    let value: u64;
    // SAFETY: r9 runs at kernel privilege with paging enabled.
    unsafe { asm!("mov {}, cr3", out(reg) value, options(nostack, preserves_flags)) };
    value
}

fn table_index(va: usize, shift: usize) -> usize {
    (va >> shift) & 0x1ff
}

fn valid_user_page(va: usize) -> bool {
    va < USER_TOP && va.is_multiple_of(PAGE_SIZE_4K)
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MapError {
    InvalidAddress,
    AlreadyMapped,
    NoMemory,
}

/// Owns an independently allocated root and its lower-half page tables.
/// The upper mappings and the mapped data pages are not owned by this type.
#[must_use = "release the user root when it is no longer active"]
pub(crate) struct UserRoot(PhysAddr);

impl UserRoot {
    /// Start with an empty user half and the BSP's shared supervisor branches.
    ///
    /// # Safety
    /// The caller must satisfy the BSP temporary mapping slot contract.
    pub(crate) unsafe fn new(mach: &mut Mach) -> Result<Self, PageAllocError> {
        let shared = mach.boot_shared_entries();
        let root = allocate_physpage()?;
        // SAFETY: root is freshly allocated and owned; shared maps only
        // the mapping area, Mach and kernel, not the kernel's recursive slot.
        unsafe {
            with_frame(mach, root, |page| {
                page.write_bytes(0, PAGE_SIZE_4K);
                page.cast::<u64>().add(SHARED_START).copy_from_nonoverlapping(shared.as_ptr(), 3);
            });
        }
        Ok(Self(root))
    }

    pub(crate) fn frame(&self) -> PhysAddr {
        self.0
    }

    /// Map a caller-owned page in this root and invalidate a local translation
    /// if the root is active.
    ///
    /// # Safety
    /// Satisfy the BSP temporary mapping slot contract. The root must not be
    /// active on another CPU. A mapped frame must remain live until it is
    /// unmapped or the root is released.
    pub(crate) unsafe fn map(
        &mut self,
        mach: &mut Mach,
        va: usize,
        pa: PhysAddr,
        perm: Perm,
    ) -> Result<(), MapError> {
        if !valid_user_page(va) || pa.addr() & !FRAME != 0 {
            return Err(MapError::InvalidAddress);
        }
        let leaf = pa.addr()
            | P
            | U
            | match perm {
                Perm::Text => 0,
                Perm::Rodata => NX,
                Perm::Data => RW | NX,
            };
        let mut table = self.0;
        for (depth, shift) in SHIFTS.into_iter().enumerate() {
            let index = table_index(va, shift);
            // SAFETY: the root owns this table, and index fits in one page.
            let entry = unsafe { read_entry(mach, table, index) };
            if entry == 0 {
                // SAFETY: build only with fresh frames. This slot remains empty
                // until the whole suffix exists; an allocation error rolls back.
                unsafe {
                    let branch = build_branch(mach, va, &SHIFTS[depth + 1..], leaf)?;
                    with_frame(mach, table, |page| {
                        page.cast::<u64>().add(index).write_volatile(branch);
                    });
                }
                self.invalidate_if_active(va);
                return Ok(());
            }
            if shift == 12 {
                return Err(MapError::AlreadyMapped);
            }
            assert_eq!(entry & (P | U | LARGE), P | U);
            table = PhysAddr::new(entry & FRAME);
        }
        unreachable!("4 KiB mapping has a leaf")
    }

    /// Detach one 4 KiB leaf and return its frame after local invalidation.
    /// Empty intermediate tables remain owned by this root until release.
    ///
    /// # Safety
    /// Satisfy the BSP temporary mapping slot contract. The root must not be
    /// active on another CPU, and nothing may retain access through this VA.
    pub(crate) unsafe fn unmap(&mut self, mach: &mut Mach, va: usize) -> Option<PhysAddr> {
        if !valid_user_page(va) {
            return None;
        }
        let mut table = self.0;
        for &shift in &SHIFTS[..3] {
            // SAFETY: table is owned and stable, and index fits in one page.
            let entry = unsafe { read_entry(mach, table, table_index(va, shift)) };
            if entry == 0 {
                return None;
            }
            assert_eq!(entry & (P | U | LARGE), P | U);
            table = PhysAddr::new(entry & FRAME);
        }
        // SAFETY: this L1 table is exclusively owned and index fits. The
        // returned frame stays live while we invalidate the translation.
        let entry = unsafe {
            with_frame(mach, table, |page| {
                let slot = page.cast::<u64>().add(table_index(va, 12));
                let entry = slot.read_volatile();
                if entry != 0 {
                    assert_eq!(entry & (P | U), P | U);
                    slot.write_volatile(0);
                }
                entry
            })
        };
        if entry == 0 {
            return None;
        }
        self.invalidate_if_active(va);
        Some(PhysAddr::new(entry & FRAME))
    }

    fn invalidate_if_active(&self, va: usize) {
        if read_cr3() & FRAME == self.0.addr() {
            // SAFETY: kernel privilege and a validated canonical page address.
            // INVLPG does not dereference va. No other CPU uses this root.
            unsafe { asm!("invlpg [{0}]", in(reg) va, options(nostack, preserves_flags)) };
        }
    }

    /// Reclaim the owned tables and return each unmapped leaf to the caller.
    ///
    /// # Safety
    /// Satisfy the BSP temporary mapping slot contract. No CPU or pending
    /// user may access this root. The callback sees each leaf after detachment.
    pub(crate) unsafe fn release(self, mach: &mut Mach, mut leaf: impl FnMut(PhysAddr)) {
        assert_ne!(read_cr3() & FRAME, self.0.addr());
        // SAFETY: this inactive root owns only its lower-half branches.
        unsafe { drain(mach, self.0, 0, &mut leaf) };
    }
}

/// Build an unpublished suffix; unwind page allocation before returning an error.
///
/// # Safety
/// The caller must satisfy the BSP temporary mapping slot contract.
unsafe fn build_branch(
    mach: &mut Mach,
    va: usize,
    shifts: &[usize],
    leaf: u64,
) -> Result<u64, MapError> {
    let Some((&shift, next)) = shifts.split_first() else {
        return Ok(leaf);
    };
    let frame = allocate_physpage().map_err(|_| MapError::NoMemory)?;
    // SAFETY: new tables and their links are still unpublished.
    let child = match unsafe { build_branch(mach, va, next, leaf) } {
        Ok(child) => child,
        Err(error) => {
            free_physpage(frame).expect("free unpublished page table");
            return Err(error);
        }
    };
    // SAFETY: this frame is exclusively owned and table_index fits.
    unsafe {
        with_frame(mach, frame, |page| {
            page.write_bytes(0, PAGE_SIZE_4K);
            page.cast::<u64>().add(table_index(va, shift)).write_volatile(child);
        });
    }
    Ok(frame.addr() | USER_TABLE)
}

/// # Safety
/// This is an owned, inactive table in a tree with no shared user tables.
unsafe fn drain(mach: &mut Mach, table: PhysAddr, depth: usize, leaf: &mut impl FnMut(PhysAddr)) {
    let end = if depth == 0 { 256 } else { 512 };
    let mut start = 0;
    loop {
        // SAFETY: [start, end) stays in this owned table. Release the
        // temporary slot before descending or invoking the leaf callback.
        let next = unsafe {
            with_frame(mach, table, |page| {
                (start..end).find_map(|index| {
                    let slot = page.cast::<u64>().add(index);
                    let entry = slot.read_volatile();
                    (entry != 0).then(|| {
                        slot.write_volatile(0);
                        (index, entry)
                    })
                })
            })
        };
        let Some((index, entry)) = next else { break };
        start = index + 1;
        let frame = PhysAddr::new(entry & FRAME);
        if depth == SHIFTS.len() - 1 {
            assert_eq!(entry & (P | U), P | U);
            leaf(frame);
        } else {
            assert_eq!(entry & (P | U | LARGE), P | U);
            // SAFETY: this was an exclusive child and is now detached.
            unsafe { drain(mach, frame, depth + 1, leaf) };
        }
    }
    free_physpage(table).expect("free inactive user table");
}

/// # Safety
/// The caller owns slot access and the initialized table, and index is < 512.
unsafe fn read_entry(mach: &mut Mach, table: PhysAddr, index: usize) -> u64 {
    // SAFETY: the caller guarantees this read is within the table.
    unsafe { with_frame(mach, table, |page| page.cast::<u64>().add(index).read_volatile()) }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct UserPage {
    pub(crate) frame: PhysAddr,
    pub(crate) writable: bool,
    pub(crate) executable: bool,
}

/// Look up a 4 KiB user page, even in an inactive root. Returns the
/// physical page base, not an address adjusted by the virtual offset.
///
/// # Safety
/// Caller satisfies the BSP temporary slot contract of `with_frame`.
/// The root and each reachable lower-half child must refer to live,
/// initialized page-table RAM for the duration of the walk. The caller
/// must exclude changes to the traversed mappings.
pub(crate) unsafe fn lookup(mach: &mut Mach, root: PhysAddr, va: usize) -> Option<UserPage> {
    if va >= USER_TOP {
        return None;
    }
    let mut frame = root;
    let mut writable = true;
    let mut executable = true;
    for shift in SHIFTS {
        let index = table_index(va, shift);
        // SAFETY: node RAM is live and stable, and the slot is released
        // at the end of every iteration before we map the next table.
        let entry = unsafe { read_entry(mach, frame, index) };
        // This walker only supports 4 KiB leaves, and bit 7 at that level
        // is PAT rather than a large-page indicator.
        if entry & (P | U) != P | U || (shift != 12 && entry & LARGE != 0) {
            return None;
        }
        writable &= entry & RW != 0;
        executable &= entry & NX == 0;
        frame = PhysAddr::new(entry & FRAME);
    }
    Some(UserPage { frame, writable, executable })
}
