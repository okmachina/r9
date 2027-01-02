# 9space implementation plan and milestones

Status: planned; no implementation progress is implied by this document. Parent [#80](https://github.com/okmachina/r9/issues/80); coordinate Ladybird work with [#88](https://github.com/okmachina/r9/issues/88), [#240](https://github.com/okmachina/r9/issues/240), [#245](https://github.com/okmachina/r9/issues/245), [#299](https://github.com/okmachina/r9/issues/299). No dates or owners assigned without coordination. The existing #324 RISC-V native user entry gap must not be papered over.

## Dependency and delivery sequence

```mermaid
flowchart TD
  M0[M0: contract and audit] --> M1[M1: native display and input]
  M1 --> M2[M2: libdraw / libframe and classic Rio]
  M2 --> M3[M3: Acme and Plumber]
  M2 --> M4[M4: shared Ladybird surface and workspace]
  M3 --> M4
  M4 --> M5[M5: Canvas and typed links]
  M4 --> M6[M6: 9UX native desktop and UI tree]
  M5 --> M7[M7: scoped agent workflow]
  M6 --> M7
  M4 --> M8[M8: remote sessions]
  M7 --> M9[M9: release acceptance]
  M8 --> M9
```

M0–M4 are the first MVP, independently reviewable vertical slices. M5–M8 can branch after their dependencies are reviewed; coordinate claims in issues before implementing. M9 is the showcase from the tutorial, not a promise of feature-complete desktop or Ladybird.

## Milestone checklist

| ID | Deliverable | Acceptance evidence | Depends on |
|---|---|---|---|
| M0 | Audit and interface RFD | Pinned source provenance; documented device and 9P file contracts; reviewed authority model; inventory of open gaps (#299/#324) | — |
| M1 | Native display and input | Guest framebuffer with deterministic pixel oracle; independent mouse/keyboard process fixtures; clipping, bounds, teardown; exact-head PNG | M0 |
| M2 | libdraw, libmemdraw, libframe and classic Rio | Two independent native rc windows: draw, resize, overlap, focus, type, close, nested Rio; file compatibility tests; independent screenshot | M1 |
| M3 | Native Acme and Plumber | Open/edit/Put file; execute tag, route a plumb message, jump to diagnostics; guest tests against real independent processes; screenshot | M2 |
| M4 | 9space workspace MVP + Ladybird view | rc + Acme + genuine restricted Ladybird frame side by side; switch Tile/Spatial/Focus and back without process or window ID change; real interactive surface adapter or report input gap | M2/M3, #88/#245/#299 |
| M5 | Canvas and typed links | Drag/route validated port connection; file saved → test service → reload, no shell injection; reject incompatible types, cycles, unbounded events; guest PNG | M4 |
| M6 | 9/UX-style desktop and controls | Native file browser, association via Plumber, typed clipboard, drag/drop, global app menu, 9P UI control read/activate and scoped accessibility; actual guest screenshots | M4 |
| M7 | Agent review workflow | Capture delegated frame; agent fixture/service reads approved screenshot; proposed diff, explicit approval, actual patch under scoped authority; unauthorised capture/input/write denied; visual verification | M5/M6 |
| M8 | Remote sessions | Real second guest/host authenticates, imports one window, detaches/reattaches live workspace, verifies same live process; revocation/replay/side-channel denial; no global screen/control access | M4, #299 |
| M9 | 9space release candidate | Reproduce tutorial against native r9; tests, screenshots, provenance and known limitations; runnable architecture matrix | M7/M8 |

### M0 — source and contract review
- Inspect upstream `plan9foundation/plan9` (`sys/src/cmd/rio`, `sys/src/cmd/acme`, `sys/src/cmd/plumb`, `sys/src/libdraw`, `sys/src/libmemdraw`, `sys/src/libframe`, corresponding headers/man pages); pin actual commit and record checksums. Inspect the 9/UX MIT project and protocol docs; pin separately. Record their licenses and attribution. Do not use Plan9port's X11 Rio as native reference.
- Inventory actual r9 framebuffer, pointer, keyboard, file/namespace, process, input and per-client authority primitives for aarch64, x86-64 and riscv64. Audit genuine Skia and fontsrv and Ladybird frame contracts, avoid duplicate rendering or IPC.
- Define and agree Rio legacy file behavior, native display transport, window surface lifetimes, focus/seat model, layout extensions, auth/lease and event/flush semantics. Separate trusted-only local development from secure admission. #299 is a gate for untrusted clients, not a TODO to bypass.

### M1/M2 — classic graphical userspace first
- Device display/input and real native libdraw transport; reuse existing font service and Skia where semantic comparison proves equivalence; start software raster with clipping, image draw, text, color/alpha and allocation tests. Preserve exact masks/channel formats, no pretend implementation. Port libframe and input libraries against actual headers. Port Rio core, virtual console, window filesystem, input routing and recursion. Test per-window isolation and actual frame presentation instead of offscreen PNG only.
- C2Rust per [C2RUST.md](../../C2RUST.md): real C + recursive real includes, libclang anonymous member normalization, translation in scratch, one subsystem/PR, idiomatic Rust types/ownership/errors, minimized unsafe, no raw C2Rust output or blanket lint allows, record exceptions. Integrate existing r9 types and native 9P primitives. No fake headers. Keep C++ Skia pinned native if rewriting creates upstream divergence; acknowledge translate-vs-vendor choices.

### M3/M4 — usable native developer workspace
- Acme native file server (body/tag/addr/data/event/ctl) and behaviour; independent clients drive editing; Plumber rule parsing, delivery and lifecycle; route paths from rc/Acme. Do not replace with a web editor.
- Add Rust workspace state, stable IDs, layout trees, focus/seat, pane/surface membership, saved layouts and restore semantics. Test idempotence, clipping, geometry constraints, transitions and generation/teardown across modes. Native Ladybird view adapter consumes validated completed frame generations over private 9P and routes allowed input; distinguish restricted HTML from fully interactive browsing. Reuse existing compositor #245 rather than reimplementing its protocol. If input/native rendering is still missing, honestly show the gap.

### M5/M6 — programmable desktop
- Canvas pan/zoom and movement, visual port endpoints and routed edges; negotiate a versioned typed file contract supporting event/state, bounded messages, cycle policy, backpressure, disconnect, cancel and authorization. Start with simple file-saved/test/reload workflow. No arbitrary command execution through guessed messages.
- Port 9/UX native controls, UI tree, desktop, associations and resources after compatibility audit. Typed drag/drop and clipboard scoped to intended target; native legacy applications work beside modern libux. Prove file-controlled UI and physical input yield same state and policy; focus and keyboard accessibility; track resource file ownership.

### M7/M8 — agent and distributed workspaces
- Scoped capabilities: delegated surface capture/input, named file tree edits; diff review service and application by user; deny capture of other windows or unrelated writes, no trusted mock service substituting for real isolation. Demonstrate a controlled deterministic agent client before claiming full agent integrations.
- Authenticate second host; remote window import/attach sessions and separate view vs input vs clipboard authority. Frame stream slow-reader bounds and retained-generation lifetime; disconnect, reconnect, revocation, duplicate attach, edge-case cancellation, process survival. Do not claim remote process migration. Only after measured correctness consider damage compression or GPU.

## Verification and coordination

- Every implementation PR records upstream pin, exact scope, actual native test, known gaps, and independent reviewer; no self-approval/merge. Claim issues before work and coordinate existing Muse/Dot changes. Do not land conflicting changes to the compositor or font server unreviewed.
- `cargo xtask test`, `cargo xtask dist --arch <arch>`, `cargo xtask clippy --arch <arch>` for aarch64, x86-64, riscv64; clean fmt/check, no warnings. Keep earlier all-architecture boot smoke, and native shell/input lanes where available. Report blockers rather than treating type-check as guest runtime coverage; #324 tracks RISC-V native user execution gap.
- Actual native guest communication between separate processes over JetStream 9P: permissions, fids, short reads/writes, Tflush, cancellation, malformed frames, peer teardown, budgets. Real device and actual renderer, not host-side mock IPC. Test deterministic pixels plus interaction and isolation; add negative tests.
- Each visual implementation PR must capture actual running guest screenshots at **exact PR head** via QEMU, include architecture/scenario and before/after baseline, publish verified PNG attachments in GitHub PR Artifacts and keep Actions archive backup. Follow [AGENTS.md](../../AGENTS.md), including publishing credential separation. Concept wireframes are never acceptable replacement evidence.
- Acceptance review records completed and outstanding milestones. Docs-only RFD PR contains concept images, no runtime visual changes; native screenshots are not applicable yet. No changing CI timeouts or weakening assertions just to pass.
