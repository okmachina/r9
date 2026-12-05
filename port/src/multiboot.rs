//! Multiboot 1 memory-map records, independent of their physical location.

use crate::mem::{PAGE_SIZE_4K, PhysRange};

fn record(input: &mut &[u8]) -> Option<(u64, u64, u32)> {
    // The size is the payload length, not including the size field itself.
    let size = u32::from_le_bytes(input.first_chunk::<4>().copied()?) as usize;
    let (entry, tail) = input.get(4..)?.split_at_checked(size)?;
    *input = tail;
    let base = u64::from_le_bytes(entry.first_chunk::<8>().copied()?);
    let len = u64::from_le_bytes(entry.get(8..16)?.try_into().ok()?);
    let kind = u32::from_le_bytes(entry.get(16..20)?.try_into().ok()?);
    Some((base, base.checked_add(len)?, kind))
}

/// Find one complete, page-aligned RAM window. Reject malformed maps and maps
/// where non-RAM overlaps the selected window, regardless of record order.
pub fn ram_window(map: &[u8], floor: u64, limit: u64) -> Option<PhysRange> {
    let page = PAGE_SIZE_4K as u64;
    let mut input = map;
    let mut window = None;
    while !input.is_empty() {
        let (base, end, kind) = record(&mut input)?;
        if kind != 1 || window.is_some() {
            continue;
        }
        if base.max(floor) >= end.min(limit) {
            continue;
        }
        let start = base.max(floor).checked_next_multiple_of(page)?;
        let end = end.min(limit) & !(page - 1);
        if start < end {
            window = Some(PhysRange::with_end(start, end));
        }
    }
    let window = window?;
    let mut input = map;
    while !input.is_empty() {
        let (base, end, kind) = record(&mut input)?;
        if kind != 1 && base < end && base < window.end.addr() && end > window.start.addr() {
            return None;
        }
    }
    Some(window)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(base: u64, len: u64, kind: u32, extension: &[u8]) -> Vec<u8> {
        let mut bytes = ((20 + extension.len()) as u32).to_le_bytes().to_vec();
        bytes.extend(base.to_le_bytes());
        bytes.extend(len.to_le_bytes());
        bytes.extend(kind.to_le_bytes());
        bytes.extend(extension);
        bytes
    }

    #[test]
    fn skips_non_ram_and_clips_to_full_pages() {
        let mut map = entry(0, 0x2000, 2, &[]);
        map.extend(entry(0x2000, 0xf001, 1, &[0, 0, 0, 0]));
        assert_eq!(ram_window(&map, 0x4001, 0xe001), Some(PhysRange::with_end(0x5000, 0xe000)));
    }

    #[test]
    fn rejects_reserved_overlap_even_before_ram_entry() {
        let mut map = entry(0x9fff, 2, 3, &[]);
        map.extend(entry(0x8000, 0x4000, 1, &[]));
        assert_eq!(ram_window(&map, 0x8000, 0x20000), None);
    }

    #[test]
    fn rejects_truncated_short_and_overflowing_records() {
        let valid = entry(0x8000, 0x4000, 1, &[]);
        assert_eq!(ram_window(&valid[..23], 0, 0x20000), None);
        let mut map = valid.clone();
        map.extend([0; 4]);
        assert_eq!(ram_window(&map, 0, 0x20000), None);
        let mut map = valid;
        map.extend(entry(u64::MAX - 3, 4, 2, &[]));
        assert_eq!(ram_window(&map, 0, 0x20000), None);
    }
}
