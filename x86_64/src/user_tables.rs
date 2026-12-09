//! Four-level user page-table lookups for the BSP boot address spaces.

use crate::{boot_mapping::with_frame, dat::Mach};
use port::mem::PhysAddr;

pub(crate) const P: u64 = 1;
pub(crate) const RW: u64 = 1 << 1;
pub(crate) const U: u64 = 1 << 2;
pub(crate) const NX: u64 = 1 << 63;
const LARGE: u64 = 1 << 7;
const FRAME: u64 = 0x000f_ffff_ffff_f000;
const USER_TOP: usize = 1 << 47;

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
    for shift in [39, 30, 21, 12] {
        let index = (va >> shift) & 0x1ff;
        // SAFETY: node RAM is live and stable, and the slot is released
        // at the end of every iteration before we map the next table.
        let entry = unsafe {
            with_frame(mach, frame, |page| page.cast::<u64>().add(index).read_volatile())
        };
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
