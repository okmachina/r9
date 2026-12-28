//! Cleaned from Plan 9 tcp.c (plan9foundation/plan9 ed1a9c21e3):
//! seq_lt/seq_le, addreseq/getreseq, tcptrim, tcprxmit/tcptimeout.
//! Translated with c2rust 0.22.1 after the real-header anonymous-member
//! fixer, then reduced to owned Rust data and the external client path.
//! No C ABI, duplicate Conv, raw pointers or Plan 9 queue allocation.

use alloc::{collections::VecDeque, vec::Vec};

/// TCP's modular 32-bit sequence comparison, valid inside a half-space.
pub(crate) fn before(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) < 0
}

pub(crate) fn acknowledged(una: u32, next: u32, ack: u32) -> bool {
    !before(ack, una) && !before(next, ack)
}

/// Stop-and-wait subset of tcprxmit: resend only the still-unacknowledged
/// part of the single in-flight segment. The caller owns sequence state.
pub(crate) fn remaining(start: u32, una: u32, data: &[u8]) -> Option<(u32, &[u8])> {
    let n = una.wrapping_sub(start) as usize;
    (n < data.len()).then(|| (una, &data[n..]))
}

/// Bounded receive reassembly after addreseq/getreseq and tcptrim.
/// Keep a sorted queue of future segments, retain data only within the
/// receive budget, trim duplicate prefixes, and consume FIN in sequence.
#[derive(Default)]
pub(crate) struct Reassembly {
    queued: Vec<Segment>,
    bytes: usize,
}

struct Segment {
    seq: u32,
    bytes: Vec<u8>,
    fin: bool,
}

impl Reassembly {
    const SEGMENTS: usize = 128;

    pub(crate) fn available(&self, received: usize, max: usize) -> usize {
        max.saturating_sub(received.saturating_add(self.bytes))
    }

    pub(crate) fn clear(&mut self) {
        self.queued.clear();
        self.bytes = 0;
    }

    /// True when an in-sequence FIN has been consumed. Reassembly is capped
    /// by both packet count and receive space, as the original addreseq.
    pub(crate) fn receive(
        &mut self,
        next: &mut u32,
        out: &mut VecDeque<u8>,
        max: usize,
        seq: u32,
        data: &[u8],
        fin: bool,
    ) -> bool {
        let mut part = Segment { seq, bytes: data.to_vec(), fin };
        if !trim(&mut part, *next) {
            return false;
        }
        if part.seq != *next {
            let distance = part.seq.wrapping_sub(*next) as usize;
            let space = self.available(out.len(), max);
            if distance >= max.saturating_sub(out.len())
                || part.bytes.len() > space
                || distance.saturating_add(part.bytes.len()) > max.saturating_sub(out.len())
                || self.queued.len() >= Self::SEGMENTS
                || self.queued.iter().any(|q| {
                    q.seq == part.seq && q.bytes.len() == part.bytes.len() && q.fin == part.fin
                })
            {
                return false;
            }
            let index = self.queued.partition_point(|q| before(q.seq, part.seq));
            self.bytes += part.bytes.len();
            self.queued.insert(index, part);
            return false;
        }
        // The hole-filling segment may overlap queued bytes; deliver the
        // contiguous prefix first, then trim/drain the newly adjacent entries.
        if consume(part, next, out, max) {
            self.clear();
            return true;
        }
        while self.queued.first().is_some_and(|p| !before(*next, p.seq)) {
            let mut part = self.queued.remove(0);
            self.bytes -= part.bytes.len();
            if trim(&mut part, *next) && consume(part, next, out, max) {
                self.clear();
                return true;
            }
        }
        if self.bytes.saturating_add(out.len()) > max {
            self.clear();
        }
        false
    }
}

fn trim(part: &mut Segment, next: u32) -> bool {
    if before(part.seq, next) {
        let old = next.wrapping_sub(part.seq) as usize;
        if old > part.bytes.len() {
            return false;
        }
        part.bytes.drain(..old);
        part.seq = next;
    }
    !part.bytes.is_empty() || part.fin
}

fn consume(part: Segment, next: &mut u32, out: &mut VecDeque<u8>, max: usize) -> bool {
    let n = part.bytes.len().min(max.saturating_sub(out.len()));
    out.extend(&part.bytes[..n]);
    *next = next.wrapping_add(n as u32);
    if part.fin && n == part.bytes.len() {
        *next = next.wrapping_add(1);
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ack_and_retransmission_wrap() {
        assert!(before(u32::MAX, 1));
        assert!(acknowledged(u32::MAX - 1, 3, 0));
        assert!(!acknowledged(u32::MAX - 1, 3, 4));
        assert!(!acknowledged(u32::MAX - 1, 3, u32::MAX - 2));
        assert_eq!(remaining(u32::MAX - 1, 0, b"abcd"), Some((0, &b"cd"[..])));
        assert_eq!(remaining(u32::MAX - 1, 2, b"abcd"), None);
    }

    #[test]
    fn out_of_order_duplicate_overlap_and_fin() {
        let mut r = Reassembly::default();
        let mut out = VecDeque::new();
        let mut next = u32::MAX - 1;
        assert!(!r.receive(&mut next, &mut out, 32, 1, b"de", true));
        assert!(!r.receive(&mut next, &mut out, 32, 1, b"de", true));
        assert!(r.receive(&mut next, &mut out, 32, u32::MAX - 1, b"abcd", false));
        assert_eq!(out.into_iter().collect::<Vec<_>>(), b"abcde");
        assert_eq!(next, 4);
        assert_eq!(r.bytes, 0);
    }

    #[test]
    fn receive_window_bounds_and_no_premature_fin() {
        let mut r = Reassembly::default();
        let mut out = VecDeque::new();
        let mut next = 100;
        assert!(!r.receive(&mut next, &mut out, 4, 110, b"x", true));
        assert_eq!(r.bytes, 0);
        assert!(!r.receive(&mut next, &mut out, 4, 100, b"abcdef", true));
        assert_eq!(next, 104);
        out.clear();
        assert!(r.receive(&mut next, &mut out, 4, 100, b"abcdef", true));
        assert_eq!(out.into_iter().collect::<Vec<_>>(), b"ef");
        assert_eq!(next, 107);
    }
}
