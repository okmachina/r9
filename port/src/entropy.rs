//! Native boot-seeded randomness. The platform must supply 256 bits from a
//! trusted bootloader/hardware source, not a clock, PID or fixed test seed.
//! One process-independent ChaCha20 stream, serialized in the kernel. No
//! reseed or snapshot/rollback protection yet; cap lifetime output and fail
//! closed rather than silently reuse a seed/counter.

use rand_chacha::{
    ChaCha20Rng,
    rand_core::{RngCore, SeedableRng},
};

use crate::error::ENOTSUP;
use crate::mcslock::{Lock, LockNode};

pub const MAX_READ: usize = 4096;
const BOOT_BUDGET: u64 = 1 << 30;

struct Generator {
    rng: ChaCha20Rng,
    remaining: u64,
}

impl Generator {
    fn from_boot_seed(seed: &[u8; 32]) -> Option<Self> {
        // An all-zero placeholder (or already-scrubbed handoff) is not entropy.
        seed.iter()
            .any(|&b| b != 0)
            .then(|| Self { rng: ChaCha20Rng::from_seed(*seed), remaining: BOOT_BUDGET })
    }

    fn read(&mut self, buf: &mut [u8]) -> crate::Result<usize> {
        let n = buf.len().min(MAX_READ);
        if n as u64 > self.remaining {
            return Err(ENOTSUP);
        }
        self.rng.fill_bytes(&mut buf[..n]);
        self.remaining -= n as u64;
        Ok(n)
    }
}

// Architecture registration is once, before any userspace can run.
static RNG: Lock<Option<Generator>> = Lock::new("entropy", None);

/// Consumes and clears the bootloader handoff. Only call during boot.
pub fn init(seed: &mut [u8; 32]) {
    let node = LockNode::new();
    let mut rng = RNG.lock(&node);
    assert!(rng.is_none(), "entropy already initialized");
    *rng = Generator::from_boot_seed(seed);
    for byte in seed {
        // SAFETY: byte is an exclusively borrowed, valid byte.
        unsafe { core::ptr::write_volatile(byte, 0) };
    }
}

pub fn available() -> bool {
    let node = LockNode::new();
    RNG.lock(&node).as_ref().is_some_and(|rng| rng.remaining != 0)
}

pub fn read(buf: &mut [u8]) -> crate::Result<usize> {
    if buf.is_empty() {
        return Ok(0);
    }
    let node = LockNode::new();
    RNG.lock(&node).as_mut().ok_or(ENOTSUP)?.read(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unseeded_and_zero_seed_fail_closed() {
        assert!(Generator::from_boot_seed(&[0; 32]).is_none());
        let mut dest = [0x55; 32];
        assert_eq!(read(&mut dest), Err(ENOTSUP));
        assert_eq!(dest, [0x55; 32]);
        assert_eq!(read(&mut []), Ok(0));
    }

    #[test]
    fn bounded_reads_and_exhaustion_leave_destination_untouched() {
        // Deterministic unit-test seed ONLY, never installed in the native RNG.
        let mut g = Generator::from_boot_seed(&[7; 32]).unwrap();
        let mut b = [0xab; MAX_READ + 1];
        assert_eq!(g.read(&mut b), Ok(MAX_READ));
        assert_eq!(b[MAX_READ], 0xab);
        assert_eq!(g.remaining, BOOT_BUDGET - MAX_READ as u64);
        g.remaining = 3;
        let mut dest = [0x55; 4];
        assert_eq!(g.read(&mut dest), Err(ENOTSUP));
        assert_eq!(dest, [0x55; 4]);
        assert_eq!(g.read(&mut dest[..3]), Ok(3));
        assert_eq!(g.read(&mut dest), Err(ENOTSUP));
    }

    #[test]
    fn upstream_chacha_known_answer_and_sequential_reads() {
        // RFC 8439's all-zero key/counter block is a standard ChaCha vector.
        // The live constructor rejects it; exercise the upstream RNG directly.
        let mut rng = ChaCha20Rng::from_seed([0; 32]);
        let mut bytes = [0; 64];
        rng.fill_bytes(&mut bytes);
        assert_eq!(
            &bytes[..16],
            &[
                0x76, 0xb8, 0xe0, 0xad, 0xa0, 0xf1, 0x3d, 0x90, 0x40, 0x5d, 0x6a, 0xe5, 0x53, 0x86,
                0xbd, 0x28
            ]
        );
        let mut g1 = Generator::from_boot_seed(&[9; 32]).unwrap();
        let mut g2 = Generator::from_boot_seed(&[9; 32]).unwrap();
        let mut whole = [0; 64];
        let mut split = [0; 64];
        g1.read(&mut whole).unwrap();
        g2.read(&mut split[..32]).unwrap();
        g2.read(&mut split[32..]).unwrap();
        assert_eq!(whole, split);
    }
}
