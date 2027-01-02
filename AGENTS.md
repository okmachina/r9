r9 is a cross-platform Plan9-inspired OS written in Rust.

The architectures supported are: aarch64, x86-64 and riscv64.

The project must be free of errors and warnings at all times, including those from check and clippy, and for all supported architectures.  All tests must pass.

## Architecture: files, 9P, and private name spaces (mandatory)

r9 follows the Plan 9 architectural principles, not merely the Plan 9
API surface. These are requirements for **all subsystems and ports, existing and new**:

1. **Resources are files.** Name, discover, control and access resources
   as hierarchical file trees. Use ordinary file operations and explicit
   file contracts (for example, `ctl`, `data`, `event` and `status`
   where appropriate). A resource name is not a process-local pointer
   or file-descriptor number.
2. **IPC is 9P.** All inter-process and inter-service communication,
   local or remote, MUST use 9P file-service interfaces; the entire
   9P stack MUST use JetStream (see #32). No parallel RPC bus, ad hoc
   socket protocol, POSIX socket/SCM_RIGHTS emulation, or proprietary
   message transport may be introduced as an alternative to 9P.
   Existing upstream codecs may be retained for compatibility where
   needed, but their messages travel through the native 9P interface.
   Pipes or network connections may carry 9P, and native kernel
   primitives may implement it; neither makes a second application IPC
   mechanism permissible.
3. **Compose private name spaces.** Use bind and mount to combine the
   file trees exported by independent services into a process's private
   hierarchical name space (shared only deliberately). Do not assume
   global service paths, global handle registries or a single uniform
   name space. Clients should be able to substitute a service without
   changing its callers. Enforce access and lifetime at the service
   boundary, including per-client fids, permissions, clunk and teardown.

In existing and ported software with internal IPC (including Ladybird), map its
service boundaries to 9P file contracts rather than reproducing the
host platform's IPC architecture. An acme-style file service is itself
the IPC mechanism, not a decorative file facade over a second bus.
Do not introduce, retain or extend a non-9P IPC mechanism as an
alternative service interface. Existing violations must be brought into
conformance; track migration work explicitly rather than treating legacy
code or upstream compatibility as an exemption.

Define the file contract and its name-space composition before writing
the service. Exercise actual communication between native guest
processes in CI, including authorization/isolation, framing or partial
I/O as applicable, request cancellation, peer teardown, and resource
cleanup. Do not substitute a host-side service or a fake IPC shim.

Design references: [Plan 9 from Bell Labs](http://doc.cat-v.org/plan_9/4th_edition/papers/9)
([mirror](https://9p.io/sys/doc/9.html)) and
[The Use of Name Spaces in Plan 9](http://doc.cat-v.org/plan_9/4th_edition/papers/names)
([mirror](https://9p.io/sys/doc/names.html)).

## Translating Plan 9's C

For a subsystem that already exists in Plan 9's C, start from a
c2rust translation of the original, then clean it up into r9's
Rust. See `C2RUST.md` for the setup, the translation process,
and the cleanup, in that order. Do not commit c2rust's output
verbatim.

## Porting C++: prefer translating to Rust where it helps

When porting a C++ file — Ladybird or one of its friends
(dependencies) — prefer translating it to Rust where that is
feasible and where it helps. That is Ladybird's own tradition:
upstream has been migrating libraries to Rust (LibJS, LibWeb,
LibURL, LibUnicode, LibRegex, LibTextCodec, LibGC, …), and a Rust
translation is easier to keep safe, test and shape to Plan 9 file
contracts than a vendored C++ translation unit plus its shim
surface.

This is a preference, not a mandate. No file is required to be
Rust, and translation must never block the port. Vendoring and
compiling the C++ is acceptable — often the right call — when the
translation cost, risk or divergence from upstream outweighs the
benefit: a large or fast-moving file, generated code, a C++ API
whose implementation upstream has already moved to Rust, an ABI
surface other code depends on, or simple sequencing (get it
running now, translate later).

Each Ladybird/friend PR briefly states its translate-vs-vendor
assessment for the files it touches: translated, vendored because
…, or deferred with a tracked follow-up. A sentence is enough;
this is not a hard gate like screenshot evidence. Existing
vendored C++ closures are not exempt from the preference, but
neither are they defects: track a Rust translation explicitly
where it would help, rather than treating the vendored unit as
either done forever or as something that must be redone before
progress counts.

Generated files stay generated: keep running the recorded upstream
generator into the build tree. Hand-translating generator output
is not translation, and checked-in generated code is not a Rust
port. Where the generator itself is the blocker, say so.

Translations and porting patches should live where they can be
tracked against upstream — `okmachina/ladybird` (Sevki's fork of
LadybirdBrowser/ladybird; `master` tracks upstream, `r9` carries
the pin plus r9 patches) and, as slices need them, friend forks —
rather than only as vendored fragments inside r9. r9 consumes
`okmachina/ladybird` as the git submodule
`tools/ladybird/ladybird`, pinned by gitlink; bumping the pin is
a reviewed change like any other. Glue, shims and generated
headers stay in r9; provenance/gaps in
`tools/ladybird/provenance/`.

## Typed Rust interfaces (mandatory review guideline)

Use Rust's type system to make invalid states unrepresentable. When a
value denotes one of a finite set of semantic alternatives (for example,
a draw channel kind, protocol operation, device mode or state), use a
Rust `enum` and exhaustive matching in the domain model and its APIs.
Do not port C's integer constants, numeric discriminants, magic numbers
or unchecked casts as the internal representation of those choices.
This is a review requirement for new or changed code, including ports:
request changes when a finite meaning is left as an unchecked integer.
Use typed flags for independent bit combinations and validated newtypes
where a distinct constrained numeric value, rather than an enum, is the
right abstraction. Ordinary counts, dimensions and arithmetic remain
numeric; do not invent an enum merely because a field is an integer.

**Preserve the wire and ABI, not the C representation.** Keep the exact
upstream discriminants, packed bit layout, byte order and width at the
9P, draw, file-format, FFI or hardware boundary. Decode untrusted raw
values with checked conversions (for example, `TryFrom`), rejecting
unknown, out-of-range or reserved encodings unless the specified
compatibility contract explicitly supports them. Encode typed values
back to the required numeric representation; never silently truncate,
mask away invalid input or transmute an unvalidated discriminant. Keep
raw integers at the boundary, not throughout the implementation.
Exercise every supported encoding, invalid/reserved values and
round-trip compatibility in regression tests running in PR CI. If raw
representation is genuinely necessary beyond the boundary, document
why and explicitly constrain and validate it in review.

## CI and tests

- Add or update regression tests in the same PR as a behaviour change.
  Run those tests in GitHub Actions on pull requests. Local results or a
  successful build do not replace a green CI test run.
- Run the QEMU boot smoke test for every supported architecture in CI.
  Exercise changes to boot or userspace behaviour in the affected guest,
  not only in a host unit test.
- When bringing up a serial shell on any architecture, add the QEMU
  shell test in the same PR. It must wait for the prompt, send a command,
  verify its output, and check that the prompt returns. Keep earlier boot
  checks; a kernel banner or syscall probe is not a shell test.
- Verify the relevant GitHub Actions checks on the latest PR commit
  before calling it ready. Report any missing, skipped, or failing
  checks explicitly.

## Screenshot evidence (mandatory)

Every PR must include visual evidence of any user-visible change. This
includes browser UI, web-page rendering, graphics, layout, input and
interactive shell/boot behaviour where there is observable output.

- Capture screenshots from the actual running r9 guest at the exact PR head.
  For headless graphics tests, capture/export the real guest framebuffer or
  rendered image (PNG); a host-side mockup, fabricated screenshot, or image
  of a passing CI badge is not evidence of a rendered guest.
- Generate screenshots in the relevant QEMU/guest CI job and upload them as
  named GitHub Actions artifacts (including the architecture/test scenario).
  Publish a Markdown report with the actual PNG attachments in GitHub's
  [PR Artifacts tab](https://docs.github.com/en/pull-requests/reference/pull-request-artifacts),
  associated with the exact PR head commit. The Actions archive is a backup,
  not a substitute for the PR artifact. Use a deterministic test scene;
  include before/after screenshots for visual changes whenever a baseline
  exists. Keep publishing credentials out of guest build/test jobs; do not
  enable privileged fork workflows. For fork PRs, a trusted reviewer must
  publish verified screenshots for the exact head before visual acceptance.
- Keep the automated assertions and CI checks; screenshots complement,
  never replace, regression tests. For rendering, assert the expected
  pixels or other deterministic visual result as applicable.
- If there is no visual output (for example, a purely internal refactor),
  explicitly mark screenshot evidence not applicable and explain why in the
  PR. If a visual change cannot produce a real guest screenshot, report the
  blocker; do not claim that the visual milestone works or is ready for review.

## Commands
- Build:
  - aarch64: `cargo xtask dist --arch aarch64`
  - riscv64: `cargo xtask dist --arch riscv64`
  - x86-64: `cargo xtask dist --arch x86-64`
- Check:
  - `cargo xtask dist`
- Clippy:
  - aarch64: `cargo xtask clippy --arch aarch64`
  - riscv64: `cargo xtask clippy --arch riscv64`
  - x86-64: `cargo xtask clippy --arch x86-64`
- Test:
  - `cargo xtask test`
