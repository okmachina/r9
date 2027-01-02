# Native compositor 9P contract (v1 proposal)

Status: design for independent review before implementation (#245, #240, #88).
This is not a rendered page, a transport implementation, or an alternative
to the existing tab file service.

## Boundary and namespace

At the pinned Ladybird revision, WebContent records display-list commands
and resource references, and the compositor raster host consumes them and
presents immutable frame generations. The POSIX transport and shared-memory
handles are not portable contracts for r9. Preserve the rendering semantics
and the actual upstream data codec where needed, not its transport.
The compositor is a native JetStream-backed 9P file service. The writer
(WebContent) and the presenter (browser UI or readback client) mount separate
authorized exports into their own namespaces; paths below are relative to an
export, never globally hard-coded. The existing external tab tree stays
unchanged.

Authorization is attached to a service-created connection/channel and its
export, not string uname/aname or a context ID. A trusted supervisor
allocates private native channels and assigns a server-side principal
record and role before an endpoint is delegated. The service records
which principal/channel receives a successful writer allocation; the
supervisor can select it via its own private privileged 9P administration
export (not the public writer/reader exports). A context ID in that
administrative request is an index checked against the authorized
principal and writer-channel allocation record, never a bearer
credential. The supervisor requests a fresh reader channel bound by the
service to exactly that context and delegates the reader endpoint only to
the authorized presenter. No context endpoint is re-bound after writer
disconnect; reconnect creates a new attach/context and new grants.
Multiple writer attaches for one principal share principal quotas and
cannot walk each other's contexts. Loss of the supervisor revokes channel
admission and retires supervised contexts; existing read-only frame
leases can drain immutable bytes on ordinary teardown only. Explicit
security revocation of a reader invalidates even open leases immediately
and cancels in-flight reads. No bootstrap credential in aname, guessed
ID, or pathname; no descriptor passing, socket bus or shared-memory
handle interface.

These are prerequisites, not properties of today's tab service: its
Tauth is rejected, attach fields ignored, Tflush acknowledged without
pending-operation cancellation, and Tcreate/Twstat are unsupported.
Authenticated/delegated channel admission and principal mapping,
actual Tflush cancellation, and create support must be implemented
and tested in the JetStream service stack before this service admits
untrusted clients. Until then fail closed; no shared unauthenticated
endpoint or test fixture that silently stands in for the mechanism.

## Relative files

```
contexts/
  new                             # writer only, open allocates; read ID
  <context>/
    ctl                           # writer only, control records
    info                          # current immutable status snapshot on open
    staging/
      current                     # writer only, active generation or none
      <generation>/
        display-list              # writer only
        resources/
          <id>                    # writer only, create/write/clunk
    frames/
      <generation>/
        info                      # immutable committed dimensions/format
        pixels                    # immutable RGBA8888, row-major, no padding
        png                       # optional lazy encoding of same pixels
    event                         # per-open fid timeline, read-only
```

Reader export is rooted at `contexts/<authorized-id>/` with an enclosing
`contexts/` containing exactly one entry; it exposes only `info`,
`frames/` and `event`. The writer export contains only that channel's
contexts and `new`. Reader cannot walk `ctl`, `staging`, `new` or
any other context even by guessing a known ID.

| Node | Writer | Reader | Open and lifetime |
|---|---|---|---|
| export root, contexts, visible context and frame directories | 0555 | 0555 scoped | OREAD, directory stat records; no frame lease |
| contexts/new | 0444 | absent | OREAD open allocates once, read ID snapshot; clunk does not retire context |
| context/ctl | 0200 | absent | OWRITE, one bounded command per write |
| context/info | 0444 | 0444 | OREAD snapshot selected at open; no frame lease |
| staging/current | 0444 | absent | OREAD snapshot of ID/none |
| staging and active generation directories | 0555 | absent | OREAD |
| active resources directory | 0733 owner | absent | OREAD, controlled Tcreate only |
| display-list (precreated) | 0200 | absent | one OWRITE fid, sequential, clunk seals |
| resources/<id> | 0200 | absent | Tcreate OWRITE exactly once, sequential, clunk seals |
| frames/<gen>/info | 0444 | 0444 | OREAD committed metadata snapshot; no backing lease |
| frames/<gen>/pixels, png | 0444 | 0444 | OREAD takes one generation backing lease; clunk releases |
| event | 0444 | 0444 | OREAD stream, one pending read per fid |

Creation permission is limited to the authorized writer's active resources
directory; its directory mode is 0733 for the writer, not a general
permission to remove or wstat. Created resource permission is fixed
0200; reject other mode/perms, directory creation, recreate and duplicate
IDs. Reject OTRUNC, ORCLOSE, OAPPEND, OEXEC, OPATH and read-write modes
everywhere (ordinary stat/walk does not require opening). Tremove and
Twstat always Rerror, including truncate/rename/chmod, with no side
effect. One active Tattach per admitted channel; a second Tattach is refused
until Tversion resets the connection. Normal Tversion resets that connection's fids and retires its old
attach contexts (a reader reset drops leases); a subsequent attach
cannot increase channel authority. The writer must allocate new contexts;
reader reattach is permitted only if its bound context and grant remain live.
Zero-name Twalk clones an unopened
fid within the same scoped export; "." is no-op, ".." at export root
stays at root; empty/invalid path components rejected. Walk into
stale/unowned nodes fails, including partial walks according to 9P
semantics. No symlinks or alternate routes.

Allocation is atomic on open of `new`; a bounded ASCII decimal ID plus
LF is per-fid immutable. Repeated reads never allocate; normal offset
reads return remaining bytes and EOF (count zero returns 0). Same
offset semantics for `staging/current` (decimal ID LF or `none\n`),
info, pixel and materialized PNG. Max lengths: ID/current 21 bytes,
context/frame info 512 bytes, event 128 bytes, ctl 256 bytes.
Context IDs and generations are server-allocated monotonic u64 values
non-reused within service lifetime/authority, exhaustion terminal.
Qid.path assigned unique non-reused server object identity; no reuse
across release. Each mutable directory/state file increments qid.version
when its visible content changes (context list, active staging, retained
frames, current info, PNG materialization). Immutable frame bytes have
fixed qid.path and version; lazy PNG bumps version once when published.
Per-open info snapshots preserve their captured bytes across later
updates, with stat on the open fid reflecting that snapshot. Event qid
identifies stream, version tracks current sequence modulo u32; it is not
a cursor or an authorization token. Versions are cache hints, not the
generation identifier; clients do not infer freshness from equality
across rollover. Revalidate scope and lifetime on all fid operations.

Context info exact ASCII line, captured at open:
`v1 latest=<u64-or-0> desired=<w>x<h> staging=<u64-or-0> seq=<u64> state=<active|retiring|error>\n`.
Before initial resize, desired=0x0; begin rejects until valid extent.
Frame info and event formats are below. Snapshot stat times use real
commit/change time if available or zero. Directory reads return ordinary
9P stat records, no side effects.

## Commands and staging

Every ctl write is one ASCII LF-terminated record (offset zero, at most
256 bytes, no NUL/CR/extra records). Malformed write has no side effect.
A successful write returns its full byte count. Failure is Rerror with
a bounded documented error code; no partial command application.

- `resize <width> <height>`: validate nonzero dimensions and checked
  allocation bounds. Changes desired extent, invalidates and abandons any
  active staging generation, emits a resize acknowledgement. An existing
  immutable frame is still at its committed dimensions.
- `begin`: allocate one generation using current extent; fail busy if
  one already exists. Read `staging/current` to obtain its ID. A writer
  may not introduce a client-selected generation directory.
- `abandon <generation>`: discard that active generation; stale/non-active
  IDs fail. Outstanding staging fids become stale. Directory clunk does
  not implicitly abandon it (multiple fids may exist).
- `commit <generation>`: validate the entire closed staging snapshot,
  display-list framing, resource type/references and checked arithmetic;
  rasterize only with the actual pinned renderer, then atomically publish
  immutable frame and success event. Failed validation/raster/allocation
  leaves the prior latest frame intact; busy leaves staging available for
  retry. No publication of partial output or placeholder image.
- `release`: stop admission and retire context; revoke writer/reader
  authorities, cancel outstanding operations, retire retained and staging
  objects when safe. Explicit release or writer connection teardown, not
  arbitrary directory fid clunk, initiates retirement.

Generation permits exactly one open staging generation. Each staging
file has exactly one writing fid, sequential offset equal to current
length (no sparse growth, truncate, overwrite, or mmap). Positive write
counts reflect accepted bytes; check quota before reserving/growing and
reject excess atomically. The first create reserves the unique resource ID;
ASCII IDs of 1–64 bytes using [A-Za-z0-9_-] only. Repeated create of the
same ID fails. Clunk seals that resource; a write failure does not silently
mark missing bytes complete. At commit all required files must be sealed,
and complete, self-delimiting actual upstream data must validate; reject
unreferenced or unknown resources unless explicitly defined by the codec.
Invalid/stale fids cannot recreate staging after abandon, resize, or commit.

Starting **maximum** quotas (advertise lower configured limits before
admission): 2048×2048 maximum extent and checked 4*w*h <= 16 MiB
pixels/frame; 16 MiB staging total/generation, 4 MiB display-list, 4
MiB/resource, 256 resources. 4 contexts/principal inclusive of all writer
attaches; 64 MiB staging/principal, 128 MiB frame/PNG/raster backing
per principal. Initial 2 writer connections and 4 reader connections
per principal, 64 total connections/service and 16 contexts/service;
up to 64 fids/connection
(8 event fids, 16 frame leases, 8 pending operations included), 1024 fids, 128 event fids,
256 frame leases, and 128 pending operations per service. Hard total service memory cap initially
256 MiB, subdivided by accounted pool; advertise smaller safe values
at runtime. The supervisor sets one principal identity across all
connections and attaches; no multiplying quotas via an additional
attach. Limit total contexts, connections, fids, staging bytes, leases,
event history, decoded structures and in-flight worker scratch across
all principals; every admission is checked before resource growth.
A read-only lease charges the backing exactly once to its originating
writer principal and service pool until final reclaim (even after writer
disconnect); each reader pays its separate fid/lease/operation slot.
Release settles the originating charge only after last authorized lease.

Permanent feasibility is checked at resize/begin against a reserved
replacement working set: two maximum admitted pixel backings (old latest
+ new), two maximum encoded PNGs (20 MiB each), and bounded raster/decoder
scratch budget (initially 32 MiB), so at max extent 32+40+32=104 MiB <=
128 MiB excluding staging budget. Smaller configured caps must lower the
admitted dimensions/scratch accordingly. If no admissible replacement
could ever fit with the required latest frame and worst-case scratch,
reject too-large at resize/begin; if a command's measured requirements
exceed its published hard budget, fail too-large before unsafe growth.
Never re-label permanent infeasibility as retryable busy. Busy only
means a temporary competing allocation, leased earlier frame or worker
reservation prevents a feasible operation; caller may retry after capacity
is released. Account *actual* raster/PNG/decode working memory and all
temporary/in-flight backing, not only retained output sizes. These are
upper bounds, not a claim today's native kernel supports the budgets.
No unbounded parser allocation, queues, recursion, worker spawning or
cache.

## Frame lifetime and backpressure

Frame IDs are the committed generation IDs, not process-local handles.
A successful frame is immutable until reclamation. Retain at most two
committed frames per context; latest is always retained until replacement
or retirement. Open any frame file takes a lease on that generation;
Clunk releases exactly once. Multiple leases do not duplicate pixel
backing. Opening an evicted/stale generation errors rather than returning
the latest under the old name. Reader may discover latest from context
info, and a commit event does not by itself pin an old generation.

Before admitting a commit, check capacity including pending output,
scratch, PNG and other context allocations; evict oldest unleased
non-latest retention if necessary. Never evict an open frame or block ctl
on a reader; if capacity cannot be reserved, return retryable busy with
staging intact. Previous latest stays intact on all failures. An optional
unleased earlier generation can be lost when retention is reclaimed;
this does not publish an unsuccessful generation. No unbounded extra
backing is permitted during rendering. Render/validate can run through a
bounded worker; do not park unrelated requests behind a slow ctl write.
A successful commit publishes frame and event atomically; failed ctl
does not emit a success event.

Frame info exact bounded ASCII record:
`v1 generation=<u64> width=<w> height=<h> stride=<w*4> format=RGBA8888 bytes=<n> png=<lazy|ready|unsupported> commit-time=<seconds-or-0>\n`.
Snapshot reports the PNG state at open; committed geometry/format/time
never changes. Normal offset reads return subsets or EOF. Frames only
have writable backing internal to renderer, never exposed to clients.

PNG is a lazy pseudo-file, always listed with length zero while lazy
(explicitly unknown, not a zero-byte PNG); directory reads and stat
do not encode and take no lease. Context/frame info advertises lazy
or unsupported; after successful materialization directory and file
stat show actual encoded length and a PNG qid.version bump on state change (lazy→ready or unsupported).
Only OREAD open can materialize. Reserve bounded encoder/scratch and
encoded backing before allocation, at most 20 MiB encoded per frame;
failed transient encode returns busy and leaves lazy for retry;
permanent unsupported/budget failure returns error and records
unsupported, never returns dummy bytes. On successful open, actual
precise stat size and immutable PNG bytes persist until generation
reclaim, included in writer/principal/service backing quotas. Opening
takes a lease only on success; failed open/stat does not pin memory.
No encoding at commit and no host-side renderer.

If a reader's context info names N but N is evicted before open, return
stale and client retries by rereading context info and walking latest
generation; no silent substitution. Directory and frame info opens pin
metadata snapshot only, not pixels. Only open pixels/png pin generation
backing; after normal writer death or release, already-open reader
pixel/PNG fids continue reading immutable bytes and can finish pending
reads through EOF until clunk/reader disconnect. No new walks/opens
after retirement; context access authorization no longer offers new
leases. Explicit supervisor security revocation differs: cancels
pending I/O and errors all subsequent reads immediately, then releases
the revoked reader's leases.

## Linearization and Tflush

Per-context ctl/staging state transitions serialize under one short
state lock, with commit admitting one bounded worker and holding a
pending-operation reservation; the lock is not held during raster.
Commit of unsealed/missing staging file returns invalid with staging
intact. Extra begin/commit/resize/abandon while a commit is in progress
returns retryable busy without effects; release/normal writer teardown
cancels any still-unpublished worker then retires. If commit already
published, release retires the newly committed generation. Worker checks
cancellation and active generation/epoch under lock immediately before
publication; canceled worker cannot publish after release/flush and
holds scratch quota until it exits. Reader info/frame access remains
available to unrelated contexts while work executes.

Tag-specific Tflush applies to all pending operations, not just event
reads. If cancellation wins before linearization, suppress the old
reply, undo admission/reservations when safe, no visible mutation or
cursor change. If the operation already linearized before receiving
Tflush, its side effect may already be visible; no original reply is
sent after Rflush. A completed reply may precede Rflush. Flush must not
wait on unbounded raster/encode; mark canceled, release read reservations
where safe, retain charged worker scratch until actual exit. A ctl
commit canceled before publication retains staging for retry after
worker drains (unless release/resize invalidates); if publication won,
read context info/frames to reconcile generation, never blindly repeat.
Staging write linearizes only when full accepted bytes committed to the
file; after ambiguous flush, stat current length and resume from that
offset. PNG open cancellation before publication does not create a
materialized object or lease; if materialization already won, backing
can remain as accounted cache, but reply-suppressed open must not leave
an inaccessible lease (reclaim/clunk canceled open fid). Clunk/connection
teardown cancels its pending operations and releases acquired leases
exactly once. Tests assert no late reply after Rflush and no visible
publication after cancellation won.

## Events and cancellation

```
v1 <seq> frame <generation>\n
v1 <seq> resize <width> <height>\n
v1 <seq> error <code>\n
v1 <seq> gap <latest-generation-or-0>\n
```

Sequence monotonic per context; sequence exhaustion terminal. Bounded
history, initially 64 entries/context; every event fid opens at current
seq, no replay. Writer and reader receive the same broadcast timeline
including resize acknowledgement. On each read, return next whole
record independently. If cursor has fallen behind retained history,
emit `v1 S gap N\n` where S = current sequence at gap delivery and N =
current latest committed generation or 0; advance cursor to S, next
read starts strictly at S+1. Client then reopens context info to
reconcile. Event frame publication and state visibility precede or
are atomic with the success event under context lock. Invalid input,
too-large, stale, busy or canceled command returns Rerror only, no
success/error event or sequence increment. Terminal codes restricted
to `writer-gone`, `released`, `supervisor-gone`, `renderer-fatal`,
`sequence-exhausted` (explicit reader authorization revocation is a
connection error, not a context event). Sequence exhaustion emits a
sticky terminal record at the last available sequence rather than
wrapping. Sticky terminal delivered to each current reader/event fid
once even if history lost; active terminal context may admit authorized
late event fids only until retirement, then all new opens fail. Already
open event fids drain terminal state then EOF, no stale replay.

Count zero returns 0 immediately without consumption/cursor change;
small nonzero count below record length returns error without advancing;
otherwise one complete record, block if none. Offset ignored for stream
(as explicitly documented, unlike offset-readable files). One outstanding
event read per fid; second errors. Tflush races as above: either reply
linearized first and cursor advanced, or cancellation wins and cursor
does not advance; no late read reply after Rflush. No busy polling.
Clunk cancels pending read without stealing another fid's event.
Peer death cancels its fids, releases slots/leases, and other contexts
remain unaffected.

## Required native CI evidence

Use actual native guest processes and JetStream 9P requests, not mocks
alone. Include userland writer, separately authorized presenter, and
unauthorized peer. Mount in isolated namespaces. Test:

1. Allocate two contexts, scope/role checks including malicious walk,
   parent/root escape, forged attach, unauthorized reads/writes,
   simultaneous attaches and shared-principal quota. Cap fids, event
   fids, leases and pending ops; secure admission/reader grant/revoke
   via supervisor; writer reconnect and supervisor death.
2. Incremental writes across multiple requests, zero/sparse/overlap,
   duplicate IDs, wrong modes/ORCLOSE/Tremove/Twstat-truncate,
   over-quota rejected before allocation, malformed data, missing
   references, unsealed commit, stale generation, abandon/resize,
   partial-read identity/current/status and stat size.
3. Real pinned display-list/raster output, expected dimensions,
   deterministic pixels/PNG, independent offset reads. Directory listing
   and stat do not encode or take a lease; materialization status,
   qid/version and exact length after actual open. Previous latest
   unchanged after failed commit.
4. Hold old frame through further commits; bounded retention, feasible
   busy with leased capacity vs permanent too-large at resize/begin,
   max admitted dimension replacement, no blocked ctl, eventual
   reclaim. Reader lease after normal writer death continues immutable
   reads, explicit revocation denies them; cleanup accounting.
5. Two native blocked event readers get independent whole records;
   count zero and too-small read do not consume; Tflush event/commit/
   staging/PNG open before and after linearization (no late reply or
   post-cancel publication), exact gap cursor recovery, resize, terminal
   sticky/EOF, frame visibility before event, peer teardown.
6. All supported architectures' QEMU boot smoke and regression checks in
   CI, warnings-free; native gfx lanes assert real pixel results.
   Exact-head actual guest PNG capture in the native PR Artifacts tab, with
   Actions archive backup. No fabricated visual or claim of a rendered
   web page from the existing 2×2 Bitmap fixture.

This specification is separate from the actual display-list, Skia and
WebContent integration, which remain under #240 and #88. The first service
conformance PR may exercise an explicitly labeled real compatibility
payload, but must not claim actual rendering until real upstream rasterizer
and readback execute natively.

## First trusted native writer fixture (implementation slice)

The separate `stdgfx compositor-fixture <fd>` process (numeric
inherited fd argument, not a resource name) receives only one delegated native
JetStream 9P channel. This fixture does not activate untrusted client admission:
no independent principal/reader grants, supervisor revocation, asynchronous
worker flush is implemented yet. Its
configured limits are one writer context, 64 fids, 256×256 extent, 64 KiB
staged display-list and two retained frames. The service renders only the
already validated rectangle and restricted two-font glyph replay profile. It exposes the
corresponding subset of the relative files above; unsupported operations fail.
No public #s publication or alternative compositor transport exists.

For this first one-chunk compatibility payload, `display-list` holds the
original pinned LibIPC encoding of exactly one LibCompositing
`PackedChunkSize`, followed by its original packed record bytes and command
runs. The upstream `receive_packed_chunks` validates the complete bytes and
returns the actual native tape; no raw descriptor attachment or shared memory
is encoded. The native renderer then produces a checked, packed RGBA frame.
The trusted font closure has one write-once typeface-<id> and at most two write-once
font-<id> files per generation, sharing that face. The former carries the actual pinned Fira
WOFF2 bytes (currently only that exact face is accepted); the latter is
the original pinned LibCompositing FontDescription data codec without
attachments, referencing that stage-local typeface ID. The compositor
independently unpacks and realizes the actual face from the staged bytes.
Both resource IDs are opaque stage-scoped wire identifiers, not local font
handles. Font admission checks native secure entropy before realization;
an unseeded writer receives a remote entropy-required error (the native
mount currently maps it to a generic mount error) rather than a guessed
hash seed or a renderer panic. The current profile rejects arbitrary fonts, synthetic/variable
font settings, sizes outside 6–24pt (8–32px), unknown references and unsealed/surplus resources. Other
resources/codecs are outside this fixture profile; system font authority
and private font service integration remain prerequisites. The presenter
test uses ordinary mounted reads of the real frame pixels and independently
verifies those pixels and decodes the exact PNG served by the compositor
before publishing that same PNG as the guest PR screenshot. Opening a PNG
lazily invokes the actual pinned LibGfx encoder, with a 512 KiB output cap
per retained frame; stat and directory reads leave it lazy. The PNG and
pixel fids share one generation lease count, and the PNG qid version
increments once on materialization. The serial encoder is restricted to
the trusted fixture, not the full worker reservation/cancellation contract.
The writer event file does support bounded 64-record history, up to eight
open event fids and pending tagged reads. The shared native stream runner
keeps pending event reads distinct from synchronous requests. Tflush
suppresses only the target pending event reply without moving its cursor;
clunk cancels its own pending read, version reset discards pending tags,
and release delivers a sticky terminal then EOF. The native raw protocol
fixture exercises outstanding tags before the same connection is mounted.
This does not implement independent reader grants or cancellable workers. This is a
restricted real compositor service path, **not** an implemented full v1
contract, browser page, or security boundary.


### Trusted fetched page across the native compositor

The seeded shell fixture navigates a real tab through DNS/TCP, reads its
mounted HTML, computes the admitted Ladybird subtree (including wrapped
text), and records the actual display list. It then creates a private
namespace and mounts the separately exec'd compositor at /env while the
source tab remains mounted at /proc. The same recorded tape and the actual
Fira WOFF2 bytes plus upstream FontDescription are staged over this mount;
the writer never uploads pixels. The compositor rejects the tape without
its resources, realizes the staged face, paints, and returns immutable pixel
and PNG files. The writer verifies all returned pixels against independent
same-process native replay, decodes the returned PNG, releases the context,
and unmounts/reaps the service; the original mounted tab is still readable.
CI requires both local and detached guest PNGs within the bounded fetched
shell command and rejects them unseeded. This is the trusted deterministic
four-element page profile, not general site support, arbitrary fonts, JS,
or secure reader/writer admission. Private fontsrv and principal authority
remain tracked requirements.


The bounded font closure now admits two font descriptions for the same
pinned face, with independent stable resource Qids, size and opaque wire
IDs. A tape must reference every staged font (no unused descriptors) and
cannot name a missing or foreign resource. A trusted two-size fixture
creates the larger descriptor first, checks the missing smaller descriptor,
refuses a third one, rejects a tape with an unused descriptor, and renders
actual shaped glyphs at 12pt/18pt through the same native Skia/HarfBuzz
adapter. No general typeface discovery or arbitrary web font admission.

The second trusted HTTP fixture changes the parsed middle element's
font-size and line-height to 12px. The leaf inherits that actual retained
font list, and its sibling retains the root's 16px font. The layout
reflows from 60px to 52px high; both retained glyph resources become
stage-scoped descriptors sharing the same pinned typeface. A commit
after just one descriptor is rejected even with the face present. The
separate server's actual frame and decoded PNG must equal the local
native replay, with distinct-size fragment and pixel region assertions.
Neither fetched fixture admits arbitrary CSS or arbitrary font files.

A replacement commit checks the oldest frame's lease before replay, but
does not remove it until the replacement has successfully rendered. The
single serial dispatcher holds the context across this operation; no new
lease can appear between the check and publication. At most one bounded
temporary raster exists in addition to the two published frames. A native
mounted regression submits an upstream-packed 65-command tape (valid wire
framing, outside the 64-command admission profile) with two unleased frames
retained; both original pixels, directory and Qid versions, event sequence,
latest pointer and active stage must survive the failed commit. A subsequent
valid replacement alone may evict the oldest frame.

A third trusted fetched scene is textless: the parsed root has an auto
width and 4px padding; three child blocks have actual absolute heights,
one auto width and a transparent background. The shared normal-flow
adapter consumes retained native sizing cells and an explicit 207×85
viewport. No font resources are realized or sent for this tape. The
separate native compositor commits and exports the actual variable-size
frame, independently decoded and compared to all local pixel regions.
This does not add arbitrary document admission or default UA styling.

The fourth trusted scene repeats the two-size fetched page with a
specified 28px content height on its wrapped text leaf. The native
retained size cells preserve the definite height rather than substituting
the 24px used line extent; the following sibling moves by 4px, and the
root's auto height increases from 52px to 56px. The unchanged text
fragments retain their original actual font and glyph positions. The
local replay checks the additional white area and relocated sibling
pixels; the separately spawned 9P compositor returns the same full
frame and independently decoded PNG. Definite-height text currently
requires all lines to fit, rather than claiming overflow support.

The next trusted body/div fixture uses three entire unmodified rules from
the pinned upstream LibWeb CSS Default.css, whose bytes are verified
against the pinned source archive. The body margin and grouped block
display declarations enter the native selector/cascade at UserAgent
origin, not as author rules. The fetched page omits display and default
margin declarations; an author margin-left of 12px overrides just that
side of the 8px UA margin. The root's auto content width becomes 187px
in a 207px viewport; its children preserve actual computed heights,
including the auto-width child. The independently checked native
frame and detached 9P PNG must match. This is a restricted textless
transparent-body profile: no full default stylesheet, document canvas
background propagation, collapsing descendant margins or general
WebContent admission is claimed.

The original Ladybird `color-rgb.html` and `color-rgb-ref.html` are
served verbatim by the guest HTTP fixture under their original relative
paths. Native rendering compares the mounted HTML bytes against the
original pinned archive sources before accepting the trusted reftest.
Both pages use the same explicitly deterministic test font environment
(Fira Code at 16px with 16px line height), not an author CSS rewrite or
claim of general UA serif-font resolution. The original default block
display/body margins apply; whitespace-only inter-block body text
remains in the DOM but generates no box. Each actual 200×20 div
contains its own shaped digit and has the authored computed background.
The 240×110 native Skia raster checks the expected opaque red/green
and transparent/white regions plus all four black glyphs. The two
independent native pages and their separate 9P compositor returns
must have matching actual PNG bytes, enforced in xtask before upload.
Missing or differing captures are rejected; no host-side render or
substituted reference image. This is one upstream reference pair in
a bounded trusted rendering profile, not a general test runner.

The second original pair, `color-hwb.html` and `color-hwb-ref.html`,
uses the same pipeline with eight 200×20 digit blocks and a 240×190
viewport. The HTML document element's authored opaque background is
cascaded and materialized separately from its transparent body; the
result fills the canvas, including the body margin and area below the
content. The bounded profile admits an opaque root background or the
previous default white canvas, not general CSS background propagation.
The input retains computed partial and missing alpha through display
list recording and native Skia blending. The independent opaque-hex
reference and both detached 9P PNGs must match all pixels and bytes;
the fixed pixel oracle also checks the eight expected rendered rows
and the glyph ink. The original HTML files are independently pinned
and fetched, with no author stylesheet rewrite.

The `/render-borders` trusted fixture extends the same actual fetched
document layout to square, opaque, solid borders of a uniform color per
box. The native cascade expands border shorthand/longhands and the actual
computed border side payload resolves currentColor. Used border widths
participate in the original box metric cells, including auto inline
underflow, padding/content offsets and vertical sibling placement.
The 207×105 scene covers asymmetric root and child edges, a transparent
auto-width child surrounded by blue borders, and a following sibling.
A shared background/border recorder emits the actual computed rectangle
and disjoint opaque edge strips; no border-color joins, radius, patterned
or translucent borders are claimed. Fixed independent geometry and
per-pixel assertions cover all padding, sides, transparent interior and
canvas, with separate native 9P compositor output matching exactly. No
font resource is needed in this textless case.

The `/render-margins` trusted fixture lays out four actual fetched
definite nonempty sibling boxes inside a padding-bounded parent. The
original Ladybird `BlockMarginState` closed top-group transition
consumes the pending bottom margin and the next top margin; the final
pending margin remains inside the parent. The 207×117 pixel scene
checks positive margins (maximum, not sum), mixed positive/negative
(addition), two negative margins (most negative), horizontal margins
reducing the auto-width box, and the later sibling painting over the
overlapped earlier box. The shared recursive driver only admits nonzero
vertical sibling margins when the parent has both block-edge barriers
and the affected child is a definite nonempty leaf; parent-child and
through-empty-box collapsing, floats and clearance remain excluded.
The same computed tape is replayed by the separately spawned native
JetStream 9P compositor and independently compared against the fixed
geometry and pixel oracle.

The `/render-sizing` trusted fixture exercises actual cascaded
`box-sizing` and percentage preferred sizes using the pinned
`cells_before_sizing` definite-length/percentage branch, including its
original border-and-padding adjustment. A definite 200×132 border box
supplies its 188×120 content area as the inline and block percentage
bases. The children have 50%/25%, 50%/25%, and 100%/25% preferred sizes;
the content-box child adds its own edges whereas the border-box
children include them. The normal-flow driver retains the parent's
specified height and rejects overflowing child flow. An auto-height
parent does not supply a definite block percentage basis. Fixed
geometry and a separate per-pixel oracle check the 207×144 native PNG,
including the unused parent height and outside canvas, and compare it
to the independently returned JetStream 9P compositor PNG. Indefinite
percentage height, min/max overrides and overflow painting remain
outside the bounded trusted profile.

The `/render-minmax` trusted fixture exercises definite preferred sizes
with definite min/max limits through the same original pinned
`used_values.rs` clamping branch (maximum first, minimum wins).
The root's preferred 207×120 border box is clamped to 200×132, supplying
188×120 content percentage bases. Its children exercise conflicting
percentage min/max widths/heights across border-box and content-box
sizing, and an absolute maximum width. The geometry and independent
pixel oracle cover the resulting sibling positions and painted edges;
direct and detached PNGs must match. Auto/intrinsic preferred sizing
with nontrivial limits and unresolved percentage bounds remain outside
this restricted profile.

The third original pair, `color-oklch.html` and `color-oklch-ref.html`,
exercises native OKLCH conversion to sRGB, percentage chroma, lightness
clamping and missing/partial alpha. Both unmodified source documents are
fetched separately and checked against the pinned original files.
Their seven rows of actual shaped digits over authored backgrounds are
rendered on 240×170 surfaces and require byte-identical PNGs across
both documents and their separate JetStream 9P compositor captures.
The seeded lane now crosses the 50-attachment publisher boundary;
each batch must be validated and all captures retained.

The `/render-auto-margins` trusted fixture uses the pinned normal-flow
block inline sizing closure, retaining the CSS 2.2 10.3.3 total,
underflow, overconstraint and automatic margin rules. The port extracts
only the LTR normal-block branch for a definite containing inline size;
floats, tables, orthogonal flows and other unavailable modes are not
fabricated. A 188px content area tests both auto margins, either auto
margin with an explicit opposite side, auto width with both margins
auto, and overconstraint that treats the auto margin as zero. Native
geometry, independent pixel regions and direct/detached 207×144 PNG
equality cover all five siblings.

The `/render-aligned` trusted fetched document keeps actual wrapped
HarfBuzz text and inherited font sizes, and uses pinned
`line_builder.rs` alignment and last-line decisions with the retained
computed style. Its first line inherits centered text, the second
takes the explicit right-aligned last-line override, and the sibling
aligns to its LTR end. The independent geometry oracle checks offsets
against real glyph advances and content widths, and the pixel oracle
checks separated ink regions. Both native 127×61 PNG captures must
match. Justification, bidi text and forced break alignment remain
outside this restricted profile.
