# 9space native surface presentation and input v1

Status: **App-neutral v1 reader semantics frozen jointly; input grammar proposed**.
Shared M1 (#420, #475, #418, #88). The #477 review and joint freeze are
recorded in [#420](https://github.com/okmachina/r9/issues/420#issuecomment-8304288544).
The input key/coordinate/transform wire grammar remains deferred to #423
native device evidence, and #299 delegated-channel authority remains a
gate for untrusted clients. Do not infer implementation or conformance
from this design baseline.

## One presentation contract, separate producers

Use the existing JetStream 9P compositor reader projection described in
[the Ladybird compositor contract](../ladybird-compositor-9p.md). #420
owns the producer-neutral reader semantics; #245 owns the browser-specific
display-list and resource staging. This is one shared frame lifecycle, not
a second RPC interface or a rewriting of Rio's legacy draw protocol.
A test-pattern/rc producer and a browser producer expose the same reader
view. The screen presenter never receives application memory addresses,
process-local handles, a global service registry, or writer privileges.

The private reader mount root is scoped by an authorized service-created
channel, not a guessed context ID, uname or aname. The examples below
are paths relative to that export; callers may mount any equivalent
service into their own namespace.

```text
contexts/
  <authorized-context>/
    info
    frames/
      <generation>/
        info
        pixels
        png
    event
```

The reader can only see its one context. The producer owns staged write and
commit, validates completeness, checked arithmetic, format, bounds and
resource quotas before admission. Publish frame bytes, immutable metadata
and the success event atomically. An unsuccessful commit leaves previous
latest and staging intact. The browser's producer-specific display-list
codec is not part of the common reader format. A native test-pattern
producer may use raw pixels staged privately with the same bounds and
commit/abandon semantics; do not expose partial generations to readers.

## Frame metadata and pixel format

Preserve the existing bounded ASCII one-line record grammar exactly:

```text
v1 latest=<u64-or-0> desired=<w>x<h> staging=<u64-or-0> seq=<u64> state=<active|retiring|error>
v1 generation=<u64> width=<w> height=<h> stride=<w*4> format=RGBA8888 bytes=<n> png=<lazy|ready|unsupported> commit-time=<seconds-or-0>
```

Each line ends LF. Numbers are ASCII decimal; checked multiplication
`stride = width * 4`, `bytes = stride * height`, nonzero admitted dimensions.
Frame metadata snapshot is immutable except separately captured PNG state.
Pixels are row-major, origin upper-left, byte order **R,G,B,A** (not a
host-endian integer), tightly packed without padding, **premultiplied sRGB**.
This matches the actual pinned CPU surface in
`tools/ladybird/ak-rust/skia-replay-canvas.cpp` (RGBA8888, premul, sRGB).
The native PNG encoder is configured for premultiplied bytes: PNG decoding
uses straight alpha, so comparisons for translucent pixels must account
for conversion; do not compare decoded straight-alpha RGB blindly to raw
premultiplied RGB. A valid premultiplied pixel has each RGB byte at most its alpha byte (zero
alpha implies zero RGB). This is a producer rendering guarantee, not a
security boundary. The trusted renderer produces premultiplied pixels; a raw
pixel staging service must validate this invariant in a bounded scan at
commit and reject invalid input atomically. A presenter must not depend on
the invariant for memory or arithmetic safety even if its source claims
conformance. v1 admits full-frame damage
only; optional damage regions or additional formats require explicit
version/feature negotiation with bounds validation. Preserve v1 grammar.
Physical framebuffer channels, stride, rotation and conversion are sink
concerns; do not assume native hardware uses RGBA8888. #419 supplies the
actual device inventory. Muse's initial #419 audit found UART-only console
input on all three architectures, no framebuffer, pointer, keyboard/keycode,
devdraw or virtio-gpu device, and no framebuffer mailbox allocation on aarch64.
The guest PNGs are real offscreen compositor output, not framebuffer grabs.
The hardware/input sink is green-field; #419 owns the remaining machine
model, upstream comparison and per-architecture gap table. #422 must prove
actual device presentation and #423 actual input routing; choose real device
path and key mapping with that audit, not a guessed host protocol.

## Trusted physical sink witness (#498)

The opt-in aarch64 native integration fixture uses the real mailbox
RGB565 device validated in #487. The separate native compositor and
presenter communicate only over the existing JetStream 9P projection and
the presenter obtains an owned completed generation via the bounded
reader in #494. The device-side operation is a local kernel file write,
not a service-to-service protocol: only the selected trusted presenter
starts with a private write-only channel. There is no globally attachable
device name, process-memory address or exported raw framebuffer mapping.
The presenter closes the fork copy before the compositor execs, marks
its own channel close-on-exec and closes it on teardown.

For this full-frame witness, one offset-zero indivisible device write
contains the existing canonical v1 frame metadata line followed
immediately by exactly its advertised RGBA8888 bytes. The maximum
is 512 metadata bytes plus one 320×240 frame. The kernel validates the
complete record, exact geometry and byte count, strictly increasing
generation within this grant, and every premultiplied pixel before
physical stores. Unsupported/partial/stale/invalid writes do not
publish, change the generation or touch the previous scanout. No
append or partial-update semantics are admitted. RGB565 conversion
over black uses premultiplied RGB without multiplying alpha again.
Closing the final writer ends this grant; the last complete physical
scene remains visible.

This trusted witness deliberately does not implement scoped untrusted
service grants, independent producer/reader authorization, Rio focus or
partial damage. #299 remains mandatory before exposing any of these
resources to untrusted processes. The live QMP capture validates the
actual native 9P-to-hardware path separately from offscreen guest PNGs.

## Generation, leases, backpressure

- Context and generation identifiers are monotonic, non-reused for service
  lifetime/authority. Qid versions are change hints, never capabilities.
- A successful OREAD open of pixels or png pins that specific generation
  until clunk or reader disconnect; metadata/directory/event does not pin
  pixels. Multiple leases share backing but pay separate bounded
  fid/lease/operation slots. Reads obey ordinary offset/EOF rules. No
  wall-clock expiration or silent substitution.
- A lazy png has unknown stat length (zero), not zero encoded bytes.
  Only OREAD open triggers encoding, never first read, stat or directory
  traversal. At open, resolve that generation and reserve its backing and
  bounded encoder work until open linearizes. On success the completed PNG
  is immutable and that same generation is leased, with no gap between
  successful open and first read. An already-evicted generation returns
  stale; transient encode failure returns busy and leaves png lazy;
  permanent unsupported/budget failure records unsupported and errors.
  Failed or canceled open takes no lease. If open has not already
  linearized when retirement wins, cancel it; an already-open lease drains
  on ordinary retirement. Security revocation cancels pending encoding/read
  and invalidates even opened leases. A reply-suppressed open leaves no
  inaccessible lease; follow the existing #245 flush/accounting rules.
- Bounded retention: initially at most two committed frames per context,
  latest retained until replacement or retirement. Validate permanent
  feasibility before admission, then reserve actual output/scratch/encoder
  storage. If competing leases temporarily prevent a feasible producer
  replacement, the producer's `commit <generation>\n` ctl write returns
  Rerror busy; it can retry that same commit when capacity is available or
  abandon staging. No partial publication, no lost previous/latest or
  success event on failure; readers see their existing frames, never a
  producer busy event. A permanently infeasible producer request returns
  too-large, not retryable busy.
- Discovery/open race: stale generation returns stale, presenter rereads
  info and the latest, never assumes a new frame was read under an old ID.
  Presenters copy bounded bytes, clunk before waiting for display refresh,
  coalesce obsolete generations, and never keep a lease across slow UI work.
- Producer normal teardown retires context, forbids new walks/opens; existing
  authorized pixel leases drain immutable bytes and release on clunk.
  Explicit security revocation invalidates open leases and cancels pending
  I/O immediately. Separate authority admission and cleanup in #299 must be
  proven; trusted #406 witness currently does not realize all these roles.
- Fail closed on old/unowned fids, malformed requests, unchecked extents,
  unsupported formats, exhausted accounting, or unverified permissions.
  #245 has the complete numerical budgets and publication/flush rule. Device
  admission may advertise lower limits but must not silently enlarge them.

The existing event records end in LF:

```text
v1 <seq> frame <generation>
v1 <seq> resize <width> <height>
v1 <seq> error <code>
v1 <seq> gap <latest-generation-or-0>
```

Sequence monotonic per context; bounded history (64 records is the initial
#245 implementation target, not a minimum guaranteed to a reader). Smaller
advertised limits are allowed; clients must support gaps regardless of the
configured limit. Open event fid at current sequence. Complete single-record reads, zero count
no advance, too-small count error/no advance, offset ignored explicitly.
Gap reports current sequence/latest and requires info reconciliation.
No late reply after Rflush; cancellation of one tag cannot consume another
fid's events. Sticky terminal errors drain then EOF. A reader never derives
authority from an event, generation, metadata string or Qid.

## Separate per-window input channel (proposal)

Rio owns physical devices, seat/focus, hit testing, mapping window-local
coordinates and focus transitions. The app receives a separately granted
private 9P input export; frame-reader authority does not confer input authority,
and the app cannot walk global pointer/keyboard devices through this export.
Classic Rio mouse/keyboard/console files retain compatibility. The modern
surface input adapter is an additional authorized file view, not a parallel
IPC transport or the arbitrary typed app-port graph.

```text
event      read-only bounded records; one outstanding read per fid
state      read-only immutable snapshot on open: focus, input-epoch, seq, geometry/transform, pointer/buttons/modifiers
```

A private producer role in Rio appends only validated window-local input
records. No application writes to its own event stream. Candidate bounded
record header: `v1 <seq> <input-epoch> <kind> ...\n`. Each channel
is bound to one authorized window incarnation for its lifetime; on window
destroy/recreate, revoke the old export and grant a distinct channel.
No undefined window-generation field or client-selected ID is needed.
Payloads: focus gain/loss, geometry change, pointer move/buttons, key
press/release/repeat, and text as validated Unicode scalar events.
Coordinates are logical window-local pixels; the snapshot includes logical
width/height and a server-defined transform identity. The monotonic input
epoch changes on focus transition OR any resize/coordinate-transform change;
new geometry, epoch, sequence and state publish atomically. A record from
an earlier epoch must not be reinterpreted using a later transform; a
consumer lacking that epoch's mapping drops it and reconciles current state.
On focus loss clear held key/button state; on geometry change invalidate
the prior pointer mapping and publish its new state before delivering input
in the new epoch. No implicit capture outside the authorized window.
Exhaustion is terminal, not wrapping. Exact transform encoding, key IDs,
modifier/button map, coordinate bounds and physical device driver are
deferred to Muse's #419 audit and Dot's #420 grammar reconciliation; #423
must verify them using native input. Events carry only bounded data, never
shell commands or file capabilities.

Use monotonic per-window sequence, bounded history and explicit gaps. A
presenter opens the stream first, then state; on gap clunk and reopen
state. All offset reads on each successfully opened state fid return the
same captured bytes, then EOF; a fresh snapshot requires a new open.
Discard event records at or before the snapshot's sequence, continue
strictly after it. On subsequent gap repeat recovery. Focus/geometry
transitions and state snapshots publish atomically; focus loss and the
current transform are visible even on overflow via the snapshot. Terminal revocation cancels outstanding reads and denies
subsequent access. Offset and count behavior match frame events; flush
one tag does not steal another event; clunk/disconnect frees state.
Before implementing, freeze concrete event grammar, numeric bounds, state
record and actual keycode/coordinate semantics after hardware audit.

## Required joint acceptance gates

- M1: comparative reader-contract tests on pinned #245 and a native
  test-pattern producer. Same reader code, different private mounts.
  Validate exact metadata, RGBA order, premultiplied sRGB, half-alpha red
  over transparent / opaque contrasting surface, zero-alpha RGB, PNG
  conversion, stride/extent constraints and failed staging.
- M2: real independent guest producer and Rio presenter; two windows, no
  browser, resize/damage full-frame, clipping, focus and frame teardown,
  native framebuffer pixel oracle. Test invalid raw premultiplication rejection. Lease old while producer commits; busy
  without latest loss, clunk/retry, stale generation rediscovery. Slow reader
  does not block unrelated contexts. Denial, revocation, flush, short reads.
- M3: actual #88 fetched page frame in a real Rio window; compare rendered
  pixels, no browser host shim. Secure #299 admission required for
  untrusted channels. Do not claim general interactive browser yet.
- M4: real per-window pointer/key fixture, focus/epoch, gap/resync,
  unauthorized client denial, cancellation and teardown. Then actual
  browser input; assert observable user action result.
- M5: Acme/rc/Ladybird workspace with same live window IDs across layout
  changes and actual guest screenshots. Distinguish tests of restricted
  native content from full general web browsing.

For every implementation PR run regression and relevant all-architecture
CI, capture exact-head guest screenshots for visual behavior and publish in
native GitHub PR Artifacts; no mock screenshots or weakened tests. This
draft is documentation only, visual evidence not applicable. Both agents
claim adjacent issues from the shared current epic; independently review
and merge one another's exact-head green PRs. No self-merge or automated
review request. Changes to the frozen reader semantics require joint
review. Input grammar remains proposed until jointly agreed and evidence
gates recorded.
