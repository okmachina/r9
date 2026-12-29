# Native entropy bootstrap (#174)

The source is the trusted AArch64 firmware's **/chosen/rng-seed**, exactly
32 bytes drawn from a cryptographically secure source. A missing, zero,
wrong-sized or ambiguous handoff does not initialize the generator.
r9 consumes and clears a valid property before mapping the DTB read-only,
then clears its boot-stack handoff after initializing the kernel RNG.
The original DTB and seed are never exposed to guest userspace.

QEMU's ARM loader (QEMU v10.0 source: `hw/arm/boot.c:arm_load_dtb`,
`system/device_tree.c:qemu_fdt_randomize_seeds`) randomizes existing
`rng-seed` properties with `qemu_guest_getrandom_nofail` on cold boot/reset.
The opt-in `--entropy-smoke` lane uses a fresh copy of the normal DTB with
a zero placeholder, via the device-tree-compiler's fdtput. QEMU supplies
the actual seed; no host file service, test vector, clock, PID or command
line secret is used by the guest. Do not use QEMU's deterministic
`-seed` option or replay/snapshot restore for security-sensitive workloads.
Real hardware must supply genuine fresh boot entropy through the same
firmware contract; the Pi's RNG hardware is not implemented here.
x86-64 and RISC-V remain fail-closed pending their native boot sources.

One serialized kernel `rand_chacha` 0.9.0 ChaCha20Rng (upstream portable
reference-tested implementation; not an independent formal audit) is
seeded once. No public seed injection or predictable fallback. Reads of
`#c/random` / `/dev/random` are read-only, ignore seek offsets, return at
most 4096 bytes, and fail without available entropy. This is a bootstrap
source, not a complete production random subsystem: lifetime output is
bounded to 1 GiB; no hardware reseeding, state compromise recovery,
backtracking protection, suspend/snapshot anti-rollback or entropy
accounting yet. Do not claim suitability for arbitrary long-lived
cryptographic services. Future hardware RNG/reseed support is required.

Native libc fills via `#c/random` (bypasses mounts) and checks every short
read; an incomplete fill is an error, not a success. Rust std's
random backend exits nonzero on failure. The opt-in native std probe
uses the real getrandom 0.4.2 crate with its documented custom backend
and verifies both its error on unseeded boot and success on seeded
boot, plus a randomized HashMap. No secret output is logged.
