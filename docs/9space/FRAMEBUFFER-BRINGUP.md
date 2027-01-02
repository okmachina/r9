# Native framebuffer scanout: initial aarch64 witness

Part of #422 / 9space Epic 1 (#418). Based on the accepted presentation
reader contract (#420/#477) and #419 device audit. This is the first
opt-in **actual scanout** fixture, not yet a userspace window manager,
external framebuffer service, authenticated presenter, or a general
display driver. The fixture is enabled only for the native QEMU std
smoke, and independently as the `framebuffer-smoke` kernel feature
(which implies semihosting, so not suitable for ordinary hardware boot).
Regular boot and all other architecture smoke lanes remain unchanged.

## Port lineage

Plan 9 upstream `plan9foundation/plan9` commit
`ed1a9c21e3297d7497a48053d33683375c75fbb4`:

- `sys/src/9/bcm/vcore.c`: `Fbinfo`, `fbinit`, channel 1, coherent
  request and reply, physical/virtual extent, width alignment, returned
  pitch/base/size, and mapping of the actual VideoCore buffer.
  SHA256 `dd109b7b55ca273cee22d2878bb94c2e302e9e2a9f3ccf72731fd56a64257576`.
- `sys/src/9/bcm/screen.c`: `screeninit` uses `fbinit` and selects
  RGB16 for the 16-bit default. SHA256
  `5d631dcb19888201fc21754deda07415603a13fe5310feb4aa4c64b2ff251ab5`.
  The libmemdraw console/cursor/window portions are not ported here; #421
  owns the draw foundation.

Following C2RUST.md, pulled the real source and complete recursive
headers (14 files total including screen's draw/memdraw/cursor headers).
With clang/libclang 18.1.8, ran the repository anonymous-member fixer
(27 members: 2 in bcm/dat.h and 25 in portdat.h, including the two
documented collision cases) on vcore.c. In scratch only, removed the
nonstandard `register` storage qualifier from two actual `extern`
declarations for clang (neither used in fbinit). Parsed under
`--target=armv7-none-eabi -fno-builtin -Wno-unknown-pragmas` with actual
`arm/include` and `sys/include`. C2Rust 0.22.1 successfully transpiled
the entire vcore.c (1155 lines, including Fbinfo/fbdefault/fbinit;
SHA256 `eaff54587e48fc1cd7c225b2009cdfa0faff517814e4daec52637dba26eb9d51`).
No raw translation or fabricated headers are checked into r9.

The idiomatic Rust slice adapts the translated ten-word frame request
to the existing r9 mailbox lock and uncached DMA page and checks the
legacy channel-1 response. New safe glue validates the actual returned
geometry, RGB pixel order, pitch, overflow, bounded extent and ownership
before mapping. Use a 320×240 aligned extent, 16 bpp, zero offsets;
request physical and virtual dimensions equal, reject other formats.
Check the reserved VideoCore memory through a correctly framed,
response-validated property request. The page-rounded mapping must lie
within it and outside every DT memory region; do not map firmware data
over the ARM allocator's free or owned pages. The actual buffer base
may include low-DRAM bus alias bits, which are normalized only before
ownership validation. Explicit barriers bracket volatile DMA requests
and scanout writes. Total polling is bounded; failed queries/unsupported
geometry are explicit errors.

No new service IPC is introduced: this is a kernel device proof only.
The next integration must expose resource files over the agreed scoped
JetStream 9P reader/presenter contract, not an address, pointer, global
handle or second service bus. Physical RGB565 presentation conversion
remains distinct from app-neutral premultiplied sRGB RGBA8888. Input,
other physical modes/architectures, hardware hotplug, independent
untrusted authority (#299), devdraw/libdraw (#421) and Rio await later
slices. Do not claim a general device from a test-only framebuffer.

## Verified evidence

The boot fixture writes four RGB565 color regions and a black border
to the actual firmware-allocated scanout buffer. Both native std smoke
lanes require its success marker alongside every existing assertion.
The separate QEMU capture process waits for that marker and asks QMP
`screendump` for the live display. It independently verifies each of
76,800 RGB triplets at the display device (RGB565 left-shifted expansion,
matching QEMU bcm2835_fb implementation), then losslessly encodes those
same bytes to PNG. It does not synthesize a screenshot or copy a
guest-produced offscreen bitmap. The temporary capture-only QEMU process
is terminated after its asserted scanout; its termination is NOT boot
success, which the full seeded/unseeded smoke invocations prove
independently.

The CI artifact archive and exact-head native PR Artifact publisher
include a separate `aarch64-framebuffer` lane. The host-side PNG
validation tests use synthetic bytes only to exercise rejection and
lossless conversion; these are not evidence. The actual QMP screenshot
is required, and missing/corrupt scanout fails the native smoke job.
No test or existing timeout is weakened. QMP is host emulator test
control, not an r9 application IPC mechanism.

## Completed RGBA8888 frame admission and RGB565 presentation

The next device-only slice is hand-written r9 code (no upstream Plan 9
C equivalent for the agreed v1 reader contract). The private sink accepts
only a completed 320×240 frame with a strictly increasing nonzero
generation, exact `RGBA8888` format, checked `width * 4` stride and exact
byte extent. It checks all premultiplied pixel invariants before the first
store. On malformed input the current generation and display are
unchanged. This is full-frame only, no clipping, damage rectangles,
window policy, or libmemdraw duplication. The surface reader and authority
are still separate later work; this in-kernel fixture is not 9P conformance.

Scanout is RGB565 over an opaque black matte. Premultiplied source RGB
already represents the fragment's contribution over black; quantize it
without multiplying alpha a second time. The actual QMP pixel oracle now
includes opaque, half-alpha, quarter-alpha, and zero-alpha red bands,
contrasting opaque green/blue/white, and a black border. The guest first
presents a different complete generation and reads back its first pixel,
then presents the fixture and rejects stale/zero generations, invalid
stride/geometry/format, short extent and a malformed last pixel. The
first pixel would visibly change if a malformed write started before
validation; the guest reads it back and checks generation did not advance.
QMP independently verifies every final scanout pixel.
