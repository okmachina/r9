# Native input bring-up: i8042 keyboard and pointer witnesses

Part of #488, #423 and Epic 1 (#418). This is actual x86-64 q35
keyboard hardware input, initially a bounded **polled** witness. The
x86-64 kernel's current trap path has no external IRQ dispatch/EOI or
PIC/IOAPIC routing; claiming IRQ delivery before that exists would be
false. Ordinary boot remains unchanged. Pointer hardware follows in the second section. Interrupt routing,
portable devmouse/devdraw (#486), kernel-to-service admission,
and client-scoped input/focus (#420/#423) are separate later slices.
There is no global userspace keyboard device, text injection into the
serial console, or new IPC interface. #299 remains the authority gate.

## Port provenance

Plan 9 `plan9foundation/plan9` commit
`ed1a9c21e3297d7497a48053d33683375c75fbb4`, `sys/src/9/pc/kbd.c`:
`outready`/`inready`, `kbdinit`, status/data source from
`i8042intr`, and translated set-one make/break and prefix processing in
`kbdputsc`. `kbdinit` requests controller translation, while the original
character tables map scan codes into console/compose runes. r9 keeps
physical key identities and release events rather than porting the text
composition state or global keyboard queue. The i8042 controller
configuration/command sequence uses the upstream register meanings with
new checked bounded glue for the real q35 fixture. Explicitly select
keyboard set two and controller translation to set one, check ACK and
bounded RESEND, and leave both controller IRQ enables off until real
IRQ routing lands. The Pause sequence and PrintScreen synthetic shift
handling are explicit typed decoding rather than legacy global modifier
side effects. No machine reset or non-keyboard command path is included.

Fetched the actual source and all ten recursive headers from the same
pin, verified every Git blob hash against the pinned trees. Original
source and header SHA-256s:

| File | SHA-256 |
| --- | --- |
| `sys/src/9/pc/kbd.c` | `7841895089780d4f8199eb782dc59a7357b2c83331c91e98fe2c15e4cd8f41f5` |
| `386/include/u.h` | `34690f61055b455103a2298ced87b9fa7e269795bf018aabfdf280640a3a5c4f` |
| `sys/include/fcall.h` | `a7c400e417cfe2b84bb243c1a11a000565cd53340aaf3827a0467f5f982de2a3` |
| `sys/src/9/pc/dat.h` | `0c2110a0043299152fd9a9f36ba2a4e914198145c5c6b7b7f562a6fa3f1d9614` |
| `sys/src/9/pc/fns.h` | `e8a0c000426e5f85b2c13bd07134e54e3cf31debc52c2f73baf4303b3548a999` |
| `sys/src/9/pc/io.h` | `f53f636f658d94947b04646ddcaee323db3757e3f52a91233bcd29bc6a445dd1` |
| `sys/src/9/pc/mem.h` | `01e23fdd85c437f1ce555f38e6453fccaaa6fc450fad83ddcc7cbc141aa5c7d2` |
| `sys/src/9/port/error.h` | `f1abf2715fd84c469bd321f0103e736faf527ec74fa3968e0f07eb10002c08d1` |
| `sys/src/9/port/lib.h` | `51d5ba2831743dc5d61d9f87276213997ecd9ebd8105d1765f6db45f3c7a17b0` |
| `sys/src/9/port/portdat.h` | `1e20fb9be1177afc8596aafc4dfe7701375f6added3260d628e7166dfd500acd` |
| `sys/src/9/port/portfns.h` | `14674f79d1c05bbaa4d8168c2b7d689e7c90667347b4d40d9e8a069553819929` |

In scratch, escaped 72 literal control characters in C character
literals without changing their value (clang otherwise interprets the
raw CR characters as line endings). Ran the repository anonymous-member
fixer using libclang 18.1.8: 4 members in pc/dat.h, 2 in pc/io.h, 25 in
portdat.h (31 total, including the documented Lock/QLock collisions).
Clang 18.1.8 parsed the complete source with `--target=i386-unknown-none
-fno-builtin -Wno-unknown-pragmas -I386/include -Isys/include`, then
C2Rust 0.22.1 transpiled the complete `kbd.c` to 2,281 lines of Rust,
SHA-256 `e83cbb98b177c9a6e67bc3e1733a0e4bd86f77cfa2a5b758296bbebcaa956126`.
The raw translation and scratch adaptations are not committed.

## Native proof and limitations

The opt-in `input-smoke` kernel feature claims the controller privately
while BSP interrupts are masked. Every poll is bounded; controller status
is checked before data is consumed, parity/timeout/auxiliary source are
rejected, and typed commands/physical key kinds, transitions and prefix
states preserve the actual byte meanings. The driver never treats an
unsupported/reserved byte or malformed prefix as a key. Repeated make
codes remain make events; software repeat policy, Unicode maps, focus,
button/coordinate maps and security revocation are not implemented here.

The CI x86-64 lane first performs its existing ordinary boot smoke, then
builds a second opt-in kernel and boots real q35 with QMP host control.
The test waits for controller initialization, injects actual QEMU keyboard
events for A, left Shift and Up (press/release), and waits for each typed
guest event and the existing native userspace boot continuation. The
guest observes 8 actual translated set-one bytes and independently
asserts the six expected events. A second boot injects the wrong actual
key (B) and requires the guest to reject it without publishing success.
No serial injection or host-side guest keyboard implementation is used.
QMP is host emulator control, not application IPC. No visual behavior
is changed; this is a nonvisual kernel-only input witness. Ordinary boot,
all other architecture checks and existing screenshot evidence stay intact.

## Standard PS/2 pointer packet witness

The next bounded slice uses pinned Plan 9 `sys/src/9/pc/mouse.c`
(`ps2mouseputc`, `ps2mouse`, `resetmouse`) and the auxiliary-command path
in `pc/kbd.c`, at the same commit. Source SHA-256
`2d96eef430ce0df9c5c72e281fba163873a113b299eaab645ce2ad8a9d2b833e`.
In addition to the keyboard's ten headers, fetched the real `draw.h`,
`memdraw.h`, `cursor.h`, and `pc/screen.h`, matching their pinned Git
blobs. SHA-256s of the four additional headers:

| File | SHA-256 |
| --- | --- |
| `sys/include/draw.h` | `928010bab17b0f498f0b0fdbbb90b04be67adce3eb737bd62b8ae28c8efb4383` |
| `sys/include/memdraw.h` | `1799564ae212427b75867595a34df2b8c63bffedb726918e163f0f826e8cfaa9` |
| `sys/include/cursor.h` | `214ec7a551e21afaf23d938326531b3344fd0529f13d17b3f92e410c62d807a8` |
| `sys/src/9/pc/screen.h` | `a74571b9d4214ec67862057c12d00510df545d9199d9869b8c301235a1c639ec` |

With clang/libclang 18.1.8 and the same i386 target, the anonymous
member fixer handled 34 members (the previous 31 plus 3 in screen.h).
C2Rust 0.22.1 translated the full 1,363-line mouse source to Rust,
SHA-256 `98c788fcecfe59d253c64b173422a16258854d4cc747b87ecd6eb09e5a89a323`.
No translation artifacts or stub headers are committed.

After the keyboard witness, enable real AUX port with interrupts still
disabled, use typed PS/2 mouse commands for defaults, streaming and
reporting via i8042's `0xd4` route, and accept only ACKs from the auxiliary
source (bounded RESEND). A typed three-state parser decodes standard
three-byte packets, rejects bad sync/overflow headers and incomplete
packets never emit events. Sign-extend the device's 9-bit deltas; invert
Y as Plan 9 does for top-left screen coordinates. Emit physical left,
right and middle button states separately, without upstream Shift-to-
middle remapping, wheel extensions, acceleration, or global cursor state.

Test real QMP relative motion in both directions on each axis and left
button down/up, asserting the actual typed guest events followed by
native userspace boot continuation. Separate negative boot injects the
wrong real pointer delta, requires rejection with no pointer success
marker, alongside the separate keyboard negative boot. Host unit tests
exercise signed/partial packets, invalid header and overflow rejection.
Still polling only: interrupt delivery, device hotplug, routing and
focus are not claimed.
