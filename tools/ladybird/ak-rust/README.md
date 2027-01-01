# Actual upstream AK/Rust native substrate (part of #178)

This is a **standalone guest probe**, not the finished AK/C++ FFI or
browser. It builds the entire pinned upstream Rust `ak` crate at
the okmachina/ladybird submodule pin (BSD-2-Clause; gitlink in
`tools/ladybird/ladybird`), copied to the scratch target directory.
The original sources, manifests and generator input are not modified
in the upstream tree. `prepare.py` checks exact source context before
adding the r9 target backend and adapting the scratch workspace; the
committed lockfile holds the actual dependency closure. No fake Unix
target or rewritten AK algorithms are involved.

Run `cargo xtask smoke --arch aarch64 --semihosting --std-smoke` (and
the corresponding Clippy command). The existing std-smoke CI job builds
and embeds the distinct native `stdak` ELF, then asserts the actual
guest output and successful exit. The guest exercises upstream Zone
allocation/reset/trim/recommit including zeroed pages, ZeroedMemory,
the actual secondary stack switching assembly with a real protection
fault on the guard page, real UTF-8/WTF-8/UTF-16 decoding and validation,
and monotonic clock progression. Neither the kernel nor the fixture
uses a mock host-side VM or clock.

## Recorded portability limits

- Native VM operations are the existing private regions from #182.
  The address-space limit is the AArch64 r9 user-space top, 128 TiB;
  other architectures do not yet run this native user probe. Commit
  is eager and decommit can fail when region metadata is exhausted
  (the upstream infallible decommit contract asserts rather than
  continuing after failure). No executable or shared mapping provided.
- The existing native `#c/time` parser moves from C ABI to r9-libc,
  so both consumers read one complete native snapshot. Real UTC is
  unavailable; upstream's infallible realtime API therefore panics
  rather than fabricating a date. Coarse is just monotonic.
- The original static fly-string generator runs on the full pinned
  source and manifest, using its normal Rust-only backing table.
  This does not yet link that same table with C++ AK, or intern
  through the actual `ak_ffi` and allocator crate.
- Upstream's original Unicode case generator runs with **Rust 1.98.0**,
  its pinned host compiler. Running the generator with r9's 1.101
  nightly fails on supplementary-character expansion introduced
  in the newer Unicode data. Do not treat wide case operations as
  validated (some fallback mappings are compiled with the native
  Rust version). Before integrating string/FFI consumers, reconcile
  the Unicode versions and test full case mappings, including new
  supplementary expansions, across the C++ and Rust boundary.
  The isolated probe does not invoke those paths.
- Upstream built-in platform-neutral stack walk fallback remains
  unlinked, and thread/QoS, filesystem, JIT, wall clock, allocator FFI,
  randomness and C++ string operations are unproven. Do not use this
  probe as proof of those capabilities. #178 remains open until actual
  upstream AK/FFI plus LibTextCodec and its encoding_rs dependency
  share the native runtime and guest tests.

## Actual LibTextCodec Rust FFI

The next executable, `stdcodec`, compiles the real pinned
`libtextcodec_rust` and `encoding_rs` 0.8.44 in the **same** Rust
archive as r9-cabi and its native std runtime. The optional Ladybird
global allocator feature remains off, so C++ and Rust have exactly
the shared native heap rather than separate arenas. The upstream
build script generates `RustFFI.h` using pinned cbindgen; the C++
fixture includes the header selected from the actual Cargo build
message. Readelf requires singleton startup, allocation and FFI
entry points in the linked ET_EXEC.

On the native panic=abort target the upstream `abort_on_panic`
wrapper calls the closure directly: a panic already terminates
through native Rust std, and cannot unwind to C++. This stand-alone
fixture does not initialize Ladybird's C++ panic/demangler hooks;
those will need actual platform support when linking the browser.

The guest asserts Shift_JIS label normalization, UTF-8/UTF-16 output,
fatal incomplete sequence, whole upstream encoder multi-callback
output (8192 bytes), unmappable-character callback, and upstream
streaming decoder split sequence/final fatal error/reuse. This is
the actual Rust FFI boundary, not another implementation of codecs.
The C++ LibTextCodec wrappers and AK string ownership/FFI still
must be integrated when Muse's #175 lands and #177 shim is deleted.


## Actual pinned LibUnicode Rust (#199)

The same native std AK executable now builds the real upstream
`Libraries/LibUnicode/Rust` crate (without allocator or IDNA) and
ICU4X `icu_calendar` 2.4.0 with its compiled data and
`calendrical_calculations` 0.2.4. Every registry dependency in the
pruned lockfile retains the original pinned upstream version and checksum.
The isolated target enables ICU provider's original `logging` feature
to use its no_std log facade instead of the debug-only `std::eprintln`
fallback, retaining debug assertions and the actual calendar algorithms.
The upstream cbindgen header is generated and checked from the exact
build message. The native executable contains the two actual calendar
FFI symbols, not replacements.

The guest exercises Gregorian leap dates, upstream overflow normalization and invalid dates, Persian Nowruz and
roundtrip via the actual C ABI functions, the compiled-data Chinese
calendar and roundtrip, and upstream ASCII identifier property paths
using runtime values restricted to ASCII. The existing AK region,
stack, Unicode decode, clock and LibTextCodec checks remain separate.
Non-ASCII character-property operations still call original C++ ICU
functions: #202 tracks that native closure for JS/Regex. No non-ASCII
lexical correctness, IDNA, C++ Intl, collation, timezone data, full
JS/parser or browser readiness is claimed by this isolated proof.


## Actual pinned LibHTTP Rust header FFI (#195)

The standalone native std AK executable also builds actual upstream
`libhttp_rust` with its `cpp` feature, no allocator, disk-cache or
link-header feature. The broader cpp feature compiles the genuine
`libcrypto_rust` declarations for disk-cache keys, but the isolated
header fixture never calls those routines, and the linker drops them.
The build asserts that no EVP/OpenSSL, RAND, CRYPTO or SQLite symbols
are present in the executable. No crypto shim or invented HTTP FFI
header/symbol is provided. All 105 registry package checksums in this
pruned workspace lockfile match the original pinned Ladybird lock.
The genuine generated `LibHTTP/RustFFI.h` is checked from the exact
Cargo build; the native ELF includes the original header FFI symbols.

The actual Rust guest calls that FFI using AK's original Span and copies
lent values via native callbacks: token and header bytes, normalization
offset/length, forbidden request/response names, valid and malformed
extraction, parsed ranges, duplicate Content-Length extraction and
sorted header combination preserving separate Set-Cookie values.
The Fetch length API returns Null for malformed digits; the actual
transport still must distinguish a missing header from invalid framing
and enforce its own HTTP message rules. No C++ Cookie/Header/HeaderList
or IPC wrapper closure, full parser/client integration, OpenSSL,
disk caching, connection reuse or TLS is claimed. This is the genuine
Rust provider for those later C++ wrappers (#193/#196).

## Actual libjs_abi (LibJS ABI crate, #205)

The same `stdak` guest also links the pinned upstream `libjs_abi`
crate (`Libraries/LibJS/ABI` at the Ladybird pin above, BSD-2-Clause;
each source file carries its SPDX header). It is the smallest LibJS
closure from the #197 audit: `#![no_std]`, zero dependencies, pure ABI
values/types (NaN-boxed value tags, builtin ids, abstract locations,
helper-call / direct-getter / host-member descriptors, feedback bits)
that bytecode, the interpreter, the runtime, the JIT and LibJS's C++
API must agree on. `prepare.py` adds it as a scratch-workspace member
and a probe dependency only — its sources and manifest are not
modified, so what compiles is byte-identical to the checksum-verified
pinned archive. No shim surface was needed: it builds against the
native restricted Rust std as-is.

The guest exercises that API at runtime (tag invariants, every
builtin id round-tripping through `Builtin::from_u8`, `Locations` set
algebra, `HelperCall::values_input`, direct-getter field and node
class-id descriptors) with `black_box` inputs, and xtask asserts the
resulting line in the aarch64 std-smoke. Honest limit: this proves
the ABI crate compiles, links and runs on native r9 — no JavaScript
executes, and the runtime, GC and C++ LibJS API are not integrated.
The separate parser proof below extends this closure.

## Actual LibURL Rust host parser and opaque origins (#172)

The native probe builds the unchanged algorithms of the pinned
`Libraries/LibURL/Rust` crate (BSD-2-Clause), including its
`libregex_rust` and `libregex_compiler` dependencies, with the
default Ladybird allocator disabled. The upstream IDNA generator
uses the original pinned ICU4X normalizer and IDNA adapter on the
host. The resulting tables are generated by upstream's build script;
the actual upstream cbindgen header is checked from the build message.
No registry dependency versions/checksums change. The checked scratch
overlay opts the Rust crates into restricted std and selects the real
no_std features of arrayvec, memchr (alloc), simdutf8 and wide; it
does not replace their implementations. The newer compiler's Clippy
requires mechanical semicolon/raw-borrow/lowest-set-bit syntax updates
in unlinked URL parser and FFI paths; exact contexts are checked.

The actual upstream host parser is called with runtime inputs and
asserts lowercasing, internationalized domain mapping to Punycode,
IPv4 canonicalization, IPv6 compression, and rejection of invalid
hosts. This is not DNS or a complete URL parse. The same guest links
the original `getrandom` 0.4.2 custom r9 backend, using trusted
boot-seeded entropy only. Two opaque origins must be distinct and
a clone must compare equal; opaque serialization is null. In the
unseeded lane, a child calls the actual upstream constructor and
must terminate with the CSPRNG error; an exact panic hook recognizes
only that error at the original origin.rs source, preserving the
default hook for unexpected panics. The parent verifies the child's
native error status, and xtask requires the correct lane's markers.
No entropy bytes are printed.

This slice does not implement C++ BlobURL entry ownership,
file-origin policy, public suffix / registrable domain hooks,
URLPattern/Unicode regular expressions, or the full URL parser and
C++ AK::String boundary. Those require real dependencies, and the
linked ELF is checked not to contain substitute C++ URL hooks. #172
remains open until the whole URL parsing/serializing path is proven.

## Actual LibJS Rust parser (#207, #202)

The native guest links the pinned upstream `Libraries/LibJS/Parser/Rust`
crate. It invokes the original parser and inspects actual AST tags,
interned identifiers and error diagnostics. The fixture uses a native
AK Zone and an AK secondary stack with a guarded lower boundary passed
to upstream's parser. The valid script includes Greek, combining and
supplementary Unicode identifiers, a function, class, template literal
and await expression; invalid syntax and an invalid identifier must
produce diagnostics. The scratch overlay has one newer-Clippy
mechanical capture-loop update, preserving bounds checking and order.

The parser's two Unicode identifier C ABI hooks use ICU4X
`icu_properties` 2.2.0 compiled ID_Start/ID_Continue data. Upstream
LibUnicode uses ICU 78.3 for those exact properties. The host build
compares the same adapter linked into the guest against the
checksum-pinned ICU 78.3 Unicode 17 DerivedCoreProperties reference for
all 1,114,112 code points, requiring zero differences (145,916 ID_Start
and 149,240 ID_Continue members) and rejecting out-of-range inputs.
The native ELF must contain exactly one definition of each hook.
This is evidence for these two properties only, not a general ICU4C
replacement.

The embedding regex callback explicitly rejects regex literals with an
unsupported diagnostic; a fixture checks that refusal. No substitute
regex validator is used. JS execution, bytecode compilation, runtime,
GC, C++ parser entry points and complete Unicode/regex/Intl support
remain separate work. CI requires the guest's actual parser marker in
both native std-smoke lanes.

## Actual LibGC Rust region and block pool (#210, partial)

The pinned upstream `Libraries/LibGC/Rust` crate builds using actual
LibAllocator and the pinned Crossbeam dependencies. The scratch overlay
adds the r9 OS backend, uses allocator-api2's existing no_std alloc
feature, and opts only those three Crossbeam crates into restricted std
on the native target. This opt-in is not evidence of working worker
threads. The pinned nightly's atomic method rename is mechanical.

The Rust guest reserves 64 GiB of sparse native address space, aligns a
32 GiB region inside it, and passes that region to upstream
`rust_gc_heap_region_init`. Native VM release currently permits only a
whole reservation, so the unused alignment padding stays reserved and
unmapped (as upstream does on Windows). The upstream 4 GiB low and 2 MiB
high guards stay uncommitted and the guest checks real child protection
faults at both boundaries. This does not allocate 64 GiB of RAM.

The original LibGC descriptor-table constructor reserves the real 64 MiB
card-table address space and corresponding sparse descriptor/external
byte tables. The r9 backend rounds metadata commits to 4 KiB and tracks
committed intervals so overlapping requests commit only holes without
zeroing the live neighbors. Heap chunks use native commit. The upstream
block pool hands out 129 actual 16 KiB blocks across two 2 MiB chunks;
the fixture checks block addresses, initial zeroes, direct writes to
their corresponding actual card bytes, preservation of earlier cards,
and the upstream committed frontier. The full region lives until process
teardown. The ELF must contain the genuine upstream region, descriptor,
card and block-allocation entry points, not replacements.

This is the native Rust block pool and real sparse metadata proof,
**not** the C++ HeapRegion/BlockAllocator publication, registered base
copies, Member barrier, collection, concurrent marking or background
decommit worker. Those need their real C++ and native threading
dependencies before integration; no fake base, card table or worker
is installed. The aarch64 guest executes this proof. The x86-64 page
table model admits 128 TiB user VA, but its native userspace VM syscall
execution is not demonstrated by this test; RISC-V has no userspace VM
implementation in the checked boot path. #210 remains open for the
actual C++ publication/barrier closure.

## Actual LibCompress Rust (#213)

The guest links the pinned original `Libraries/LibCompress/Rust` crate
and real Brotli 9.1.3 and flate2 1.1.11 with zlib-rs 0.6.8. The lock uses
the upstream checksums; unused miniz/crc optional dependencies are not
selected. The only source overlay opts LibCompress into restricted std;
the compiler wrapper scopes the same opt-in to the exact pinned
compression dependencies requiring std on r9. No codecs are replaced.

For each of Brotli, zlib, raw deflate and gzip the guest decodes
independent wire fixtures (system libbrotlienc and Python zlib/gzip),
using three-byte input pieces and seven-byte bounded output. It streams
compression with original Compressor, decodes back, verifies trailing
unconsumed bytes, and rejects invalid framing/reserved deflate block or
Brotli's unsupported large-window extension. Truncated input must not
report end-of-stream. Both native lanes require the actual marker before
stdak exit. This is the original Rust codec closure, not the C++ wrapper,
LibWeb content decoding or an integrated JavaScript runtime.

## Actual LibWeb HTML tokenizer (#219)

The native std guest builds the pinned upstream
`Libraries/LibWeb/HTML/Parser/Rust` crate and runs its tokenizer state
machine, including the original host `build.rs` generation of the
named-character-reference DAFSA and known names from pinned sources.
The probe consumes UTF-16 in two chunks with a split named entity, a
two-codepoint named entity and supplementary numeric character, checks
the actual known tag ID, tag names, attributes and duplicate-attribute
recovery, exact text/end/EOF tokens and invalid numeric reference
replacement.

The checked scratch overlay selects upstream's standalone (normally
unit-test-only) name representation through the explicitly named
`r9-standalone-names` feature, not global `cfg(test)`. No tokenizer state-machine algorithm is replaced; the overlay only
nests equivalent match patterns and simplifies one reference iteration
for the newer Clippy. The C++ fly-string identity/ABI path
requires generated static fly strings and real C++ AK integration;
the fragment FFI module is excluded rather than returning test-only
IDs as actual C++ identities. This does **not** prove DOM/tree
construction, C++ embedding or the production name representation.

LibAllocator's upstream collections-only mode has neither native-heap
nor ffi enabled and uses its existing `std::alloc::System` backend
over r9's native shared allocator; no second heap is installed. The
existing allocator-api2 alloc-only dependency overlay is retained.
Both native std-smoke lanes require the exact tokenizer marker before
guest exit.

## Actual LibWeb CSS syntax lexer (#225)

Builds pinned upstream `libweb_css_syntax` and real
`libwebcommon_rust` Infra modules on the native std target. The checked
scratch overlay adds a default `full` feature that retains WebCommon's
original module/dependency graph for ordinary consumers, while CSS
selects a no-default-features dependency for Infra only. The existing
Infra implementations remain unchanged; C++ FFI header generation is
skipped only for the Infra-only feature selection. The lockfile may
resolve optional LibIPC/LibCore dependencies, but CI inspects the actual
Cargo build messages and requires both CSS and WebCommon to have no
enabled features. Native LibCore and LibIPC transport remain excluded;
#262 enables the genuine LibIPC Rust data-only codec solely for LibGfx
filter/geometry, checked by its exact Cargo feature. The CSS crate's
standalone fly-string test feature is not enabled.

The guest runs the genuine lexer and input/value helpers, with assertions
for escaped identifiers, comment/whitespace flags, signed dimensions,
percentages, ID hashes, escaped strings, URL and malformed URL/string
tokens, EOF, CRLF preprocessing and component-boundary whitespace
(including whitespace inside an unclosed function). The latter calls
the actual WebCommon Infra helper. This is CSS lexical tokenization,
not production fly-string interning, complete CSS parser/component tree,
computed styles, layout or rendering. Both native std smoke lanes
require the marker.

## Actual generated LibGC FFI in the mixed guest (#231)

The upstream LibGC Rust crate's original `build.rs` consumes its
byte-identical `cbindgen.toml` from the checksum-verified Ladybird pin.
The locked host cbindgen 0.29.2 generates `RustFFI.h` in Cargo's
OUT_DIR, just as for LibTextCodec. The build discovers that header from
the exact mixed native Cargo build, stages the unchanged bytes under
`LibGC/RustFFI.h`, and checks the generator version. No generated header
is checked in or manually recreated.

The existing mixed `stdcodec` guest adds the actual LibGC Rust crate
to its single native std/C ABI static archive, without a second allocator.
Its C++ fixture uses GC::FFI declarations to check descriptor size,
alignment and field offsets against the actual Rust type, initialize
the real sparse pool, allocate two blocks and observe distinct committed
block bytes and card bytes. The fixture-only Rust bridge reserves native
VM space; the actual GC APIs are upstream. Both native std smoke lanes
require the C++ marker before program exit, and the linker symbol gate
requires the real pool and metadata functions.

This prepares the actual C++ BlockAllocator/HeapRegion publication and
Member barrier work (#210); it is not that publication, a full allocator
of C++ cells, collector, or threading.

## Actual upstream LibIPC C++ data-wire closure (#216)

The separate aarch64 `stdipc` fixture uses the pinned, checksum-verified
Ladybird archive and the actual generated LibURL Rust cbindgen header
from the same native build. Original Encoder.cpp, Decoder.cpp, Attachment
and AK FixedMemoryStream/Stream are compiled from that archive. The
fixture does not introduce a second URL representation. The URL
specialisations are not called or linked: the complete C++ URL
serialization/parser/BlobURL boundary is a separate dependency.

The checked scratch overlay removes Message.h's otherwise unnecessary
Transport include (the header already forward declares Transport) and
includes actual AK/Time.h explicitly. Message.cpp's retained pure
MessageHeader and MessageBuffer methods are byte-identical; only its
transport/poster tail is excluded, so those methods are not linkable.
The fixture links the real native C ABI archive and LibCore close
adapter, not a handwritten file descriptor or socket substitute.
Executable symbol checks require the actual encoder, decoder, buffer,
header and close methods and prohibit transport/Connection and URL
parser linkage.

The native fixture round-trips the 16-byte message header and request ID,
integer, UTF-8 String, Vector, Optional, Variant and an application
structure through the original C++ encode/decode specialisations.
It verifies independent little-endian header bytes, rejects short
headers, truncated scalars, invalid bools, and an oversized vector
using upstream's bounded decoder. The buffer has no attachments.
Both native std lanes require the actual data-wire marker before
the guest exits. This is a memory-wire proof, not a transport, live
Connection, attachment transfer, or integrated browser.


## Actual LibGfx Color and generated geometry codecs (#235)

The CMake stage runs the pinned upstream compile_ipc Python generator
and its original Point/Rect/Size IPC files into the generated build
directory. The IPC fixture checks all seven vendored source/input
files against the checksum-verified archive. It compiles actual Color.cpp
and the generated codec implementations with the existing upstream
Encoder/Decoder. Native std smoke asserts CSS hex/named parsing,
serialization/formatter, luminance and contrast, all six int/float
Point/Rect/Size codecs plus Color, independently expected little-endian
payload bytes, and truncated input rejection. Both seeded and unseeded
guest lanes require the new marker before stdipc exits.

This is useful compatibility wire coverage, not a new IPC transport.
AGENTS.md requires native JetStream-backed 9P resource files and private
namespaces for actual inter-service communication. No shared bitmap,
Painter, rendering, or actual browser claim.

## Actual LibGfx PNG frame encoder (#240)

At the pinned commit, LibGfx no longer contains `Painter.h`/`Painter.cpp`.
The painter is `Services/Compositor/SkiaPainter.cpp`, driven by Rust
LibCompositing display lists. Port that real dependency chain; do not
invent a legacy Painter API. The first narrow frame-export milestone
compiles the original `Libraries/LibGfx/Rust/src/png_encoder.rs` directly
from the checksum-verified archive in the native std fixture. No source
algorithm is patched. The `png` dependency and its transitive checksums
come from the original upstream lock; the restricted-std opt-in is
limited to the relevant target crates. This encoder uses no transport,
LibCore or renderer. The separate #262 filter closure adds only the
genuine upstream Rust data codec.

Both native guest lanes require the real encoder symbol and exercise
padded 2x2 RGBA and premultiplied BGRA rows in default and fast modes,
color metadata, all pixels decoded through the separate PNG decoder,
and failure on invalid width/stride or a callback rejecting writes.
This is a native frame serialization proof, not an image renderer or
an integrated C++ PNGWriter/Bitmap boundary. The pinned C++ PNGWriter
and generated FFI, actual compositor, display lists, Skia, font and
surface lifecycle still need integration. Any cross-process frame data
must travel through native 9P file resources (#245), never descriptor
passing or a parallel IPC bus.

## Actual pinned LibHTTP C++ core over libhttp_rust (#193)

The mixed native archive now also builds genuine `libhttp_rust`
(`cpp` feature, no allocator/disk-cache/link-header, as #204), and
its real cbindgen header is extracted as `LibHTTP/RustFFI.h` from
that exact build. `build-http.py` compiles the vendored byte-identical
upstream `LibHTTP/{HTTP,Method,StructuredFields}.cpp` TUs (plus the
AK closure and `AK/Base64`) and links them against that archive into
the `stdhttp` guest; upstream `HTTP::is_token` therefore calls the
actual Rust `http_is_token`. The build asserts singleton defined
`http_is_token`, the genuine LibHTTP symbols, and no EVP/OpenSSL/
SQLite symbols. The guest asserts token/quoted-string/method/status/
structured-fields behaviour including malformed input, and xtask
requires its exact line before `stdhttp: exited` in std-smoke.

Header/HeaderList closure landed with #250 (below); the r9-side
plain HTTP client and strict framing (#251) are described in
[http-net.md](http-net.md). No TLS, cookies, cache or integrated
WebContent fetch is claimed.

## Actual pinned LibHTTP Header/HeaderList over libhttp_rust (#250)

`build-http.py` also compiles the vendored byte-identical upstream
`LibHTTP/{Header,HeaderList}.cpp` (plus `Header/HeaderList/
RustInterop` headers, filecmp-verified against the checksum-verified
archive) and the pinned LibTextCodec C++ wrappers (#257), and links
Header.cpp's IPC specializations against the genuine LibIPC
Encoder/Decoder data wire from that archive, as stdipc does (#216):
codec only, no transport/connection/descriptor passing (r9 IPC is
9P). Every header rule calls genuine `libhttp_rust` `http_*` FFI
through the real cbindgen header; the build requires each provider
symbol defined exactly once and forbids Transport/Connection and
EVP/OpenSSL/SQLite symbols. The guest asserts append/get/set/
combine/delete/sort_and_combine, extract_length duplicate/malformed
semantics, extract_header_list_values, forbidden request/response
headers, range parsing, isomorphic_encode identity and the IPC
Header round-trip; xtask requires its exact line before
`stdhttp: exited` in std-smoke.

## Actual pinned LibTextCodec C++ wrappers over libtextcodec_rust (#176)

`build-textcodec.py` compiles the vendored byte-identical upstream
`LibTextCodec/{Decoder,Encoder}.cpp` TUs (plus the AK closure) and
links them against the same mixed native archive into the
`stdtextcodec` guest, through the genuine cbindgen `RustFFI.h`
extracted from that exact build and the CMake-generated
`LibTextCodec/Export.h` (`TEXTCODEC_API`). The build asserts each
`textcodec_rust_*` provider symbol defined exactly once and the
genuine `TextCodec::` wrapper symbols present. The guest asserts
labels, UTF-8 multibyte/invalid/fatal decode, Shift_JIS
encode/decode with unmappable reporting, BOM sniffing,
output-encoding rules, error propagation, and isomorphic
encode/decode identity incl. >= 0x80; xtask requires its exact
line before `stdtextcodec: exited` in std-smoke. No handwritten
codec shim is used.

## Actual C++ Bitmap PNGWriter with generated LibGfx Rust FFI (#240)

The isolated native overlay now selects the original `libgfx_rust`
crate's PNG-only module closure. Its `png_encoder.rs` and `cbindgen.toml`
are compared byte-for-byte with the checksum-verified pinned archive;
only the scratch manifest/crate root and build script selection are
restricted to PNG, skipping the unported font service and IPC features.
The original `generate_crate_ffi_header` call produces `LibGfx/RustFFI.h`
from the exact mixed Cargo build. Both the standalone Rust probe and
single mixed archive use the same upstream encoder module.

`build-gfx.py` builds the byte-identical upstream C++ PNGWriter and
existing Bitmap implementation into `stdgfx`, using the real cbindgen
header, generated MediaCodecs export header, and the original color
metadata header. The fixture creates two padded local Bitmaps, one RGBA
and one premultiplied BGRA, exercises both PNG compression options, and
uses a separate native Rust decode path to assert all output pixels and
metadata. It also verifies real close success, EBADF and lowest-free
native descriptor reuse across the Rust/C boundary. The mixed target reuses the close adapter already landed in #252; the
separate tracked mixed FD lifecycle gap is #254. No shareable Bitmap or
IPC transport is added.
Both native std lanes require the actual C++ marker before `stdgfx` exits.

This proves frame serialization from an upstream Bitmap, not web page
layout, Skia rasterization, or the compositor service. The real frame
resource/9P interface remains the #245 design and implementation work.

Under the screenshot rule, the verified guest PNGWriter emits its actual
PNG bytes via a bounded diagnostic serial record. `xtask` accepts only
unique named records before the fixture exits and writes the returned
bytes unchanged to `target/r9-screenshots/<arch>-<seeded|unseeded>`;
CI uploads the artifacts. These are the native 2x2 Bitmap sample images,
not screenshots of a rendered web page. No host-side drawing is used.

The #240 geometry probe exercises actual upstream `LibGfx/Rust/src` math
modules in the native std guest: integer rectangle intersection/union,
affine transforms and inverse, 4x4 transforms and inverse, rounded corner
containment, color source-over blending and paint enums. The checked
scratch overlay originally excluded legacy wire derives; #262 restores
them against a real data-only codec, preserving the numeric, layout and
LibAllocator implementations. No transport is introduced. This is a
headless math prerequisite, not a rendered image.

## Actual LibGfx filter graph / Rust data codec (#262)

The pinned LibIPC Rust scalar, string, sequence, size and enum/struct derive
algorithms are compiled in a checked `r9-data-only` scratch feature.
The original macro crate and numeric/geometry modules are byte-identical.
The upstream byte codec's attachment collection can contain only
`core::convert::Infallible`, not a file descriptor; File,
connection/transport and endpoint/reply code are excluded. No LibCore
transport dependency is compiled. This provides the real native-endian
filter data representation used as Skia input, not an alternative IPC bus.

The native AArch64 user stack is 64 KiB; the scratch filter overlay
restricts graph depth to 32 (the same single limit in generated C++
headers), serialized bytes to 16 KiB, and graph nodes to 1024. Validate a raw graph before invoking upstream recursive bounds
inspection, so malformed/deep inputs conservatively affect bounds;
ordinary numeric algorithms and wire tags remain upstream. The guest
checks independent little-endian goldens, restored numeric derives,
nested graphs/bounds, invalid/truncated input, oversized counts,
depth and node/byte bounds. These are headless data/geometry tests; no
filter is painted, and no actual display-list transport, font or Skia
renderer is claimed. The future compositor 9P export still needs
per-client resource/generation budgets and real render/readback validation.

## Actual non-text LibGfx Path geometry and data (#265)

The checked scratch root selects the pinned upstream Path, including
arcs, curves, geometry, hit-testing, measurement, stroke, SVG text
serialization (not font text), and in-process path FFI. The original
numeric modules and FFI sources are compared byte-for-byte against
the verified archive. The narrow root overlay removes the glyph/font
outline cache, text-on-path methods and their cache-only test, and
exposes the existing contour iterator for the native non-text probe.

Native strict decode and bounded export entry points use the original
little-endian v1 path encoding with conservative pre-allocation
limits of 64 KiB, 4096 verbs, 8192 points and 4096 conic weights;
checked encoded size must also fit. The upstream convenience decode
and C++ FFI deliberately map malformed input to an empty path; they
are not the untrusted display-list validation API. Actual compositor
admission still needs full resource quotas and work bounds for all
subsequent measure/stroke/raster operations (in particular complex
curves and dash work); the data cap alone is not that guarantee.

Each native probe executable owns one process-local monotonic atomic
counter at the pinned RustProcessState callback ABI. Path identity
recognizes unchanged in-process snapshots; it is not a wire resource
identifier, not a substitute for 9P names. Exhaustion fails closed.
The real native Rust guest tests independent wire golden, geometry
bounds, fill hit testing, distance/contour measurement, ellipse
round trip, stable identity and invalidation on mutation, padding,
non-finite values, truncation, oversized counts and byte limits.
The mixed C++ guest calls the actual generated Path FFI on a separate
wire golden, verifies contours, and destroys the native Rust object.

No pixel rendering, font shaping, display-list validator or
compositor service is established by this internal numerical/data
proof. Both native std lanes retain existing actual Bitmap PNG
assertions and PR artifacts, not full browser screenshots.

## Actual LibWebCommon PixelUnits compatibility wire (#268)

The native stdipc lane now compiles the byte-identical pinned
`LibWebCommon/PixelUnits.cpp` CSSPixelPoint specializations and the
genuine `PixelUnitsCodecs.cpp` generated by CMake from the original
`PixelUnits.ipc` with the pinned compile_ipc tool. The source inputs
and generator are verified against the checksum-pinned upstream archive;
the executable must contain the actual CSSPixelPoint and three
DevicePixel geometry decoder specializations. No handwritten codecs
or transport are introduced.

The native guest asserts one independent little-endian 40-byte wire
golden with CSSPixels raw signed 1/64 fixed-point values and
DevicePixels raw signed i32 values, actual decode of each independent
record, every truncated prefix rejected, concatenated wire consumed
exactly and no attachment. All four records use the genuine upstream
Encoder/Decoder. Both seeded/unseeded std lanes require the exact marker
before stdipc exits. No new IPC transport, layout, painting, or rendered
screen claim; native services continue to use JetStream-backed 9P files
and private namespaces. The existing native guest PNG baseline remains
the CI artifact.

## Actual LibCompositing display-list tape builder and validator (#274)

The native Rust scratch manifest selects the pinned actual
`LibCompositing/Rust` data-only modules: CSSPixels arithmetic,
fast_hash, display-list builder, commands, tape, chunks, nested
records, record-fields and validation. Real foldhash 0.2 uses its
no-std configuration (not a substitute hasher); the other upstream
runtime/host transport, WebGL/FFI generator, fonts and media are not
built. The placement extent helper is isolated by checked extraction
of the exact pinned constant and function bodies. The commands
overlay removes only the unported shaped glyph conversion method;
the glyph command data layouts remain genuine and no text rendering
is implemented. The builder changes only a redundant as_slice spelling
for the newer native Clippy; clone semantics unchanged. Other selected tape algorithm sources are compared
byte-for-byte with the verified archive.

The native data admission overlay retains the upstream structural
validator and limits tape bytes (256 KiB), run table bytes (64 KiB),
record work (4096 total across nested streams), and pending nested
streams (1024). Strict native Path decoding validates each nonempty
serialized path span rather than accepting malformed data through
the legacy empty-path rendering fallback. The original filter validator
passes the bounded filter span itself to actual Filter::deserialize,
not the complete enclosing decoder. Actual command/record layout,
builder, run summary and chunk hash logic remain upstream. Chunk hashes
are noncryptographic cache identifiers, not authorization, integrity
proofs, or a substitute for 9P names.

Native std smoke proves independent FillRect record and run table
goldens, actual builder/validator valid Path and isolated group/filter
data, malformed header/tag/bool, truncated tape/run, run-summary
mismatch, bad path/filter bytes, overlapping nested spans, and
oversized tape/run/command budget rejection. This is a data-structure
validation and builder prerequisite, not full untrusted raster work
validation. Resource ownership/reference semantics, stroke/curve
work limits, actual replay, font shaping, visual context, Skia
rasterizer and native 9P compositor are separate requirements.
No new transport or fabricated rendered images; guest Bitmap PNG
baseline stays a CI artifact. Both native lanes assert the exact tape
marker before stdak exits.

## Native LibCompositing visual animation timing and sampling (#284)

The pinned `easing.rs`, `animation_timing/{mod,calculations,effect_timing,playback,time_value}.rs`,
`filter_bytes.rs`, `visual_animation.rs` and `visual_context/ffi_types.rs`
are used from the SHA-256 verified upstream archive (the build compares
those files byte for byte, modulo a single visibility change exposing the
existing `values_padded_with_zeros` helper to the native guest probe). The native feature boundary exposes
only the original host re-export of the FFI types, without the host
runtime. The original `VisualAnimationTransformOperation` manual
Encode/Decode implementations are extracted verbatim from
`visual_context/serialize.rs`; the rest of visual context serialization
is not yet compiled.

The native guest proof exercises linear, cubic and stepped easing,
alternate playback, delayed/backwards fill, finite-end sampling,
translation, premultiplied color, actual filter sampling, independent
transform operation wire bytes, truncation, an invalid value count,
bounded locally constructed animation codec round trips and invalid
timing, keyframes, transform and filter values. No external animation
data is admitted by this proof; full tree validation, resource ownership,
quotas, raster budgets, replay and actual Skia rendering remain separate.
No additional IPC transport or image is created; the actual Bitmap/PNG
baseline is still required in both native smoke lanes.

The #286 regression additionally builds genuine top-level isolated groups
with distinct content/mask streams: 511 and 512 groups validate (1022/1024
pending streams), 513 are rejected by the specific pending-stream budget
before the 4096-command, 256 KiB tape or 64 KiB run limits.

#### Actual native Skia raster fixture (#285)

The stdgfx probe also builds the pinned upstream SkRasterPipeline and
its real native CPU stage/allocator/skcms closure using the isolated
genuine libc++ header profile in build-skia.py (no host binary
libraries). It verifies solid rectangles and source-over on an odd-width
127×61 padded buffer, wraps that guest memory in the original Bitmap,
encodes it through PNGWriter, independently decodes every pixel in the
guest, and emits the PNG as `skia-raster`. Both native std QEMU lanes
must produce the screenshot and all existing baseline PNGs. The exact
PR Artifacts report carries the actual captures per lane; this is
not a browser page or a claim the full Skia CPU library runs.

## Native LibCompositing visual context (#287)

The actual pinned `visual_context` tree, world transforms, queries, scroll
state/table, visual animation target bookkeeping, `node_slot_id` and
original visual context serialization now compile in the native Rust
guest. This retires the earlier isolated transform-operation codec
extraction. Uses the genuine original Gfx matrix data codec (`ipc.rs`)
and `smallvec` with upstream's union feature. The two numeric node/effect
index maps use the pinned engine's own deterministic `FastMap` (no
unbounded external string keys), preserving fail-closed secure entropy in
unseeded guests. The native RustProcessState adapter implements a
process-local checked monotonic structural epoch; it is never a principal,
security identity or cross-service resource authorization.

The remaining scratch source boundary extracts the actual placement
finite-rect helper and animated-transform in-plane predicate, and exposes
a few existing replay-only helpers to the native fixture via visibility
changes. Strict Path decoding replaces the legacy malformed-to-empty
fallback; tree decode begins with a 256 KiB limit and each spatial, clip
and effect node vector has a 1024-node cap before reservation. The
original reference, root, filter, animation and scroll-table validation
remains. This is not a general untrusted visual pipeline admission policy:
aggregate resource/work limits, peer authorization, raster bounds,
ownership and publication over native 9P remain separate.

Guest assertions cover exact native matrix bytes, transforms, real tree
and clip/effect queries, original wire serialization, strict Path and
filter rejection, cycle/dangling references, truncation and oversized
data. Repeated native QEMU smoke exercises both unseeded and
secure-entropy guests. This probe does not invoke the renderer; the actual
Skia raster-pipeline fixture is separate and full browser UI remains absent.

The #291 provenance verifier streams the already-SHA-256-verified archive
once, comparing all 41 selected sources (the previous checks plus the
original numerical scale helper, with explicit visibility-only changes
normalized). It rejects missing/duplicate/nonregular members, unexpected
normalization anchors and changed bytes. Its own miniature archive
positive/negative fixtures run before each real scan. On the same local
archive and extracted source, the former repeated tar comparisons took
74.258 s versus 2.652 s for one streaming pass; the guest smoke and
artifact gates are unchanged. This is local timing, not a claimed CI
runtime reduction.

### Restricted native Skia executor and semaphore (#305)

The genuine pinned SkExecutor immediate/default executor and SkSemaphore
atomic counter run in the native no-thread profile. The source overlay
preserves their real implementations and the separate original thread-pool
implementation for other targets. Unsupported R9 thread-pool factories or
OS semaphore blocking/wakeup paths terminate through the native C abort
instead of pretending that a thread exists or that blocking succeeded.
The real libc++ header's documented verbose-abort customization retains
fatal termination via native abort without requiring the unavailable full
diagnostic runtime. There is no cross-process shared memory or IPC added.

The stdgfx guest exercises immediate work and semaphore counts, then forks
six disposable children to check blocking wait, each pool constructor and
an empty std::function terminate with the exact C-abort status. The stdgfx
marker requires every child status before exit. This is a restricted native
runtime prerequisite, not general synchronization; #143 remains responsible
for actual thread lifecycle.

### Native SkSL string/numeric closure (first #306 slice)

Use the exact Debian LLVM 22.1.8 upstream source archive (matching the
checksum-pinned native libc++ headers). Stream only the selected 1,149
regular source/support files and verify their canonical SHA256 manifest;
every one was independently compared against official upstream
llvmorg-22.1.8 commit ca7933e47d3a3451d81e72ac174dcb5aa28b59d1.
Compile genuine libc++ charconv/Ryu and basic_string external
instantiations, genuine LLVM libc strtof/strtod against the same native
errno and C-runtime boundary, not any Linux binary. No full standard
library or fenv implementation is implied.

The checked source-local SkSLString overlay preserves the pinned
classic-locale stream's actual formatting precision and roundtrip rule,
NaN spelling, leading whitespace/sentry, numeric subject sequence,
end-pointer and ERANGE behavior using the original numeric implementations.
Tested against the original pinned SkSLString with actual libc++ 22.1.8
host reference: 60,061 identical records after initially finding and
correcting the NaN and empty-input differences. Both the ordinary host
C parser and genuine LLVM libc parser gave exact matches. Native
QEMU asserts an independent reference digest (957c20bff32b66fa) from
1,597 formatting/parsing cases, actual unsigned conversion, and
short/long supported variadic formatting. A negative native vsnprintf
result now aborts instead of being cast to size_t and used for a
huge append/allocation; the guest proves an isolated child fails closed.
The initial slice used a restricted formatter; the real LLVM formatting
provider below replaces it for stdgfx. Existing native PNGs are unchanged.

### Native CPU SkSurface/SkCanvas and LLVM printf (#297/#306)

The checked `skia-raster-gn-sources.json` records 495 original translation
units from Skia GN 2175 (the upstream `bin/fetch-gn` pin
b2afae122eeb6ce09c52d63f67dc53fc517dbdc8). To regenerate it at the pinned
Skia source, run `bin/gn gen out/r9-raster --args='<args from manifest>'`
then `ninja -C out/r9-raster -t commands skia` and inspect the compile
commands. Build all 492 admitted TUs, preserving their target definitions,
plus the original stdio log port and the native probes. No GPU, font
system, native thread pool, HDR metadata or OS file ports are claimed.
The upstream effect-deserialization disable switch is selected; this is
not production untrusted-input admission.

Use checked source-local adaptations for SkTime's original monotonic
clock path, SkMesh classic single-byte character classification, SPIR-V
hex formatting and the debug trace line splitter. The native graphics
guest links actual LLVM libc printf-core, vsnprintf/snprintf and error
string conversion, actual libc++ shared-count implementation and string
formatting from source. The native vfprintf adapter writes through the
existing native FILE ABI using the real LLVM flushing writer, preserving
native errno on success. Other guests retain their existing restricted
formatter. The admitted profile has default IEEE rounding only and no
public fenv API, filesystem, localization or threads. The native numeric
probe verifies float/integer formatting, count-only, truncation and
stream return values; a null %n target fails closed in an isolated child.

The native SkSurface wraps a real 127×61 padded RGBA buffer, uses SkCanvas
clear, saved clipping, translation, rectangle drawing, restore and
source-over paint. SkSurface::peekPixels and an independent per-pixel
oracle verify the full image and untouched row padding. Native
Bitmap/PNGWriter wraps this exact buffer, and the original Rust PNG
decoder independently validates it. The two genuine QEMU lanes each
produce four PNGs in the exact-head PR Artifacts report, including
`skia-canvas`; no host screenshot or generated mock is used.
This is an actual CPU canvas rendering primitive, not a rendered browser
page, actual SkiaPainter replay, full SkRuntimeEffect, font shaping,
compositor or 9P frame service.

### Actual native LibCompositing display-list replay (#313)

The pinned Rust `display_list/replay.rs`, placement, depth sort, effect
geometry, storage, layer and tile planning, raster caches and original
host replay data now compile natively. The actual original LibGfx BSP
tree and local ImageFrameHandle data compile alongside these modules.
Original C++ image receive/send attachment transport is explicitly
excluded on r9 (there is no alternate IPC path); image handles are not
admitted by this first painter. Source verification includes the
admitted files and checked native-only replay overlays. The raster
cache uses the existing actual AK MonotonicTime on the native target in
place of unavailable restricted-std Instant and the upstream
deterministic FastMap/FastSet for bounded internal numeric cache keys.
No security keys or untrusted peer data rely on that hasher.

Translate-vs-vendor: the small CPU ReplayPainter and surface lifetime
adapter is Rust, preserving genuine upstream Rust dispatch and calling
the original Skia C++ API through a narrow native C ABI; it is not a
replacement display-list interpreter or renderer. The CPU surface
translation follows PaintingSurface::wrap_bitmap's sRGB/premultiplied
RGBA/stride semantics and SkiaPainter's save, matrix, clip, transform,
solid-color fill and restore operations.

The trusted internal fixture records actual FillRect commands and inline
rectangle clipping/translation using the original DisplayListBuilder,
validates the tape/run table, then passes it to genuine
`replay_records` / `ReplayCanvas` with an actual identity visual tree
and unscrolled frame. The restricted admission gate accepts only
bounded normal-blend solid rectangles and finite inline rectangle
clips/transforms on the default context. Unexpected callbacks poison
the staged frame; valid unsupported ellipse and malformed records are
rejected before touching the buffer. No external frame-service input
or partial frame publication is enabled. The native CPU surface
checks save depth, SkSurface::peekPixels and untouched row padding;
original Bitmap/PNGWriter and independent Rust image decoder check
every actual pixel. The two native QEMU lanes require five PNGs each
and the PR Artifacts report publishes all ten, including
`skia-replay.png`, generated by real original Rust tape replay.

This is genuine bounded display-list replay, not a rendered HTML
page or a full compositor: further paint ops, images, fonts, layout,
placement of actual frames, trusted 9P resource admission and
compositor service integration remain open.

### Native HarfBuzz shaping

The stdgfx guest also links the original HarfBuzz 10.2.0 aggregate
`src/harfbuzz.cc` in a separate native static archive: the Ladybird
vcpkg override and baseline are checked, the source archive is
SHA512-pinned to the corresponding original vcpkg port, and every build
extracts fresh verified source and fixture bytes. The shared restricted
libc++ profile and real native C ABI are used, with no host library or
font service. Compile-time upstream options disable threads, mmap/open,
host environment and locale discovery, and atexit. The actual caller
uses a bounded read-only memory font blob; unavailable file APIs must
not remain in the linked ELF.

The exact Apache-2.0 Unicode `TestGSUBOne.otf` and Adobe
`gsub4_1_simple_f1.otf` test fonts are extracted from the pinned archive;
see ../third-party/harfbuzz for their license notices and the HarfBuzz
software license. The guest checks actual contextual substitution,
ligature formation, feature-disabled control, glyph IDs, clusters and
horizontal advances against the upstream tests and same-version host
OpenType reference. This is text shaping, not font discovery, glyph
rasterization, CSS font selection, or page rendering. The existing
five native PNG captures per lane remain mandatory; there is no new
visual output to fabricate for this nonvisual dependency.

Rust is preferred for the small native C ABI adapters; HarfBuzz's
large upstream OpenType algorithms remain original C++ rather than
being rewritten or approximated. The Ladybird Rust font integration
and native 9P font resource contract are separate dependencies.


The baseline computed-style group fixture now constructs all 22 original
payloads with the actual default constructor and canonical allocation layout,
including the original FontValues clone/equality/metric readers. It verifies
empty trailing slots, independent deep copies, reference counts and final
release in the native seeded guest. The unbound initial font is explicitly
not a usable resolved font; its upstream empty cascade is never presented as
a browser font or used for layout. Full StyleGroups assembly and the private
9P-backed font authority are still separate integration dependencies.


The native style prerequisite also retains the actual original custom-property
environment and its Arc-owned declaration chains. Real parsed custom
declarations enter the original sorted ThinSlice store; guest tests cover
source retention, declaration order and importance, inherited shadowing,
bounded chain compression, unresolved variable identity, and ownership of
sampled/following-font overlay values. Registry-dependent inheritance and
substitution, keyframe sampling, and the full style record remain outside
this restricted projection. Original GroupValueFacts is also retained,
including currentcolor-dependent specified values, group read masks, and
publication comparisons. These are genuine data/ownership prerequisites to
full StyleGroups, not a second cascade or a rendered web page.


The static native style projection now constructs the original StyleGroups
(56-byte host-facing representation), original RareStyleFacts (120 bytes),
DefaultGroups, shared inherited/rare/visual sets, ComputedGroups, and
GroupValuesWriter. The original ownership and copy-on-write paths operate on
the actual native 22 group payloads, custom-property environment, and
computed longhand flags. The guest exercises four original upstream writer
and reference-lifetime tests and parsed fit-content() round-trip through the
actual typed-value sentinel, without a synthetic computed-style map.
The nonnative host pointer-view accessor is not staged. The derived-source
record retains genuine groups but omits its optional animation sample
in this static-only projection; sampled styles and the full catalog/layout
drive are not available, and no animation sample or fake value is produced.
This is live native style assembly, not yet fully built paint payloads,
font-backed style computation, or a rendered web page.

The native static profile also stages the actual descriptor table,
GroupFieldPoke, ScratchPayload and GroupBuilder from pinned Ladybird, and the
GroupValues-backed LonghandSource with its original per-group read-mask guard
and column-rule value mapping. The complete upstream effects-group builder
now receives the parsed retained longhands via the real GroupValuesWriter;
the former fixture lowering is used only as a parity check and the native
descriptor-built payload is used by the downstream paint-value and ownership
assertions. The native proof covers distinct effect sets, specialized fills,
same-parent sharing and independent release. Other descriptor-driven groups
and the full computed-style/layout drive are not yet enabled; the host
ViewLonghands/AnimatedOverlay variant and sampled animations remain outside
the admitted static profile. No new visual output is claimed.

The original descriptor/specialized builders for content, mask and background
also read the complete canonical parsed longhands from the native
GroupValuesWriter and its per-group read mask. The content all-initial
constraint-only path shares the default allocation; the noninitial content
and mask groups use the real published payload in their generated-content,
handle-offset and last-release tests. The background group uses the original
repeatable-list logic, including a three-image/two-clip case whose final
layer reuses the first clip, verifies all ten canonical retained handles,
and proves same-parent sharing and destruction. No image fetch, layer paint,
generated-content boxes or rendering is claimed by this slice.

The real descriptor and specialized inherited SVG/text group builders also
consume normalized parsed values from GroupValuesWriter with original read
masks. Both primary and alternate payloads match the prior direct fixture
lowering and are distinct; native repeat builds share the parent. The
published groups drive the existing SVG paint/dash and text spacing/color
assertions, retained handle offsets, deep clone and final-release checks.
Text input is restricted to resolvable font-size-relative lengths; unsupported
glyph-relative spacing is rejected before building, rather than supplying
invented font metrics. These are retained native style payloads, not glyph
layout or SVG rendering.

The inherited list/table, anchor-positioning and animation descriptor builders
also receive actual canonical longhands from GroupValuesWriter. The native
list/table payload uses parsed 3px/5px and changed 3px/6px border spacing;
the anchor group exercises named and auto inputs, retained fallback tactics
and position areas; the animation group distinguishes single zero-time
transitions from multi-item zero and other durations. Real published
payloads enter the prior ownership, equality, parent-share and teardown
assertions. This adds canonical style facts, not counter layout, anchor
position resolution or animation sampling.

The native transform and grid builders now consume the actual computed
longhand table through the declared group read masks. Transform's original
descriptor fields and paint-ready lowering are compared with the earlier
projected fixture, including percentage translations and alternate none
values. Grid uses the same pinned arena builder with the fit-tolerance
correction, and verifies initial sharing, named tracks, areas, repeats,
subgrid, deep cloning and final release against the fixture reader. This
is retained style computation, not grid layout or transformed page paint.

The genuine text and SVG reset specialized builders now read the original
computed table with the same source interface as their earlier parity
fixtures. Text tests auto/from-font/explicit thickness and real decoration
fields; SVG tests canonical handles, color, opacity and geometry facts.
Static interaction uses the original descriptor builder without an
animation overlay (the upstream Values source has none). Actual table
tests assert scroll snapping, parent sharing, ownership and explicit native
admission rejection of noninitial touch-action rather than silently dropping
it. Upstream descriptor constraints only select the specialized slow path;
the restricted native boundary refuses unsupported consumers. The separate
trusted animation-hint fixture remains; animation sampling is not admitted.

The original misc-layout and inherited UI specialized builders also consume
canonical GroupValues through their actual group masks. The native Values
source reads the writer's native-appearance-disabled, user-agent margin
side and used-color-scheme facts, rather than inventing a host overlay.
Misc-layout tests compare earlier field lowering, rule handles, retained
shape and origin flags; UI tests real parsed scrollbar and color-scheme
values, dark accent resolution, cursor ownership and parent sharing. These
are retained computed facts, not an implemented UI widget or layout engine.

The pinned specialized surround and alignment builders also read the canonical
GroupValues table through their original masks. Native tests compare their
published payloads against the earlier direct-builder parity fixtures, including
inset/margin/padding with mixed bases, flex factors, order and alignment gaps.
Flex scalar inputs remain actual parsed retained values through table construction,
and the upstream numeric readers perform the conversion. The tests require
default/parent sharing and preserve the existing layout-equation assertions.
No new visual output or full formatting context is claimed.

The original specialized box and border builders consume canonical GroupValues
through their pinned read masks. Box tests distinguish the transformed display
from its separate before-transformation input, retain the real column-width
value, and exercise content-visibility containment. Border tests retain the
computed width even when none/hidden line styles suppress the used width,
resolve currentcolor and explicit color, retain a parsed radius, and check
parent sharing/final release. Explicit parsed superellipse values are already
canonical computed inputs; raw initial corner-shape keywords are not. Missing
other descriptor inputs use the original
initial-value handles. This is native computed-value lowering, not page layout
or newly rendered visual output.

The native unified non-font assembly now drives one GroupValues table from
actual selector/cascade winners for a single element and original initial
handles for its other admitted longhands. The pinned non-font dispatcher
builds the 21 payloads, using the original source color and scheme facts and
display-before-transformation fact; the earlier restricted interaction gate
still applies. The original GroupValues::put_into operation publishes the
canonical trailing slots into retained StyleGroups. Each of those 21 payloads
is independently rebuilt with its upstream read mask, and every stored
non-font longhand is read back from the assembled style and compared.
The native unified test now computes scalar line widths and corner shape
keywords from actual specified cascade winners before writing canonical
values. The extracted pinned Rust style_compute.rs scalar-width computation,
device pixel snapping and corner-parameter mapping are the original code.
Unit-zoom absolute lengths (including physical units), width keywords and
corner keywords are admitted; the test checks subpixel rounding at two DPRs,
absolute-unit resolution and negative-infinite corner parameters. Relative
or calculated widths and repeating rule lists still require their complete
resolution context and remain outside this fixture. Other dedicated
normalization rules are not automatically computed yet. The font slot remains
unbound and is deliberately not used for rendering. This is not the live style
engine, a complete font cascade, or a rendered HTML page. The existing guest
screenshots remain required; this scalar test adds no visual output.

The original pinned inherited font group builder and its platform input
structure now have a same-process native ownership test. The fixture reads
absolute font size, line height, numeric weight/width and font/math keywords
from actual parsed cascade winners and resolves the pinned Fira Code face
locally using the real LibGfx/HarfBuzz Font and FrozenFontListRef. It supplies
the actual measured ascent, descent, x-height, cap-height and zero advance
and a retained local list to the original builder, publishes canonical
longhands through GroupValuesWriter/put_into, and checks equal-parent
sharing, changed line-height isolation, late access and final release.
This is not font selection from the browser's private namespace: there is
no new IPC, no cross-process pointer or fabricated font, and no font-backed
page rendering. The private JetStream font resource bridge remains separate
(#321/#299); all existing guest PNGs are still required.

The combined native fixture now also builds all 22 original style groups
from a single element's actual cascade winners and original initial values:
the font resource inputs are the same live Fira Code font and retained
cascade list as the font-only ownership test. Each group is independently
built through its actual read mask, the complete canonical values are
published by GroupValues::put_into, and all stored longhands (including
font) are compared against the input table. The built StyleGroups owns its
font after the dedicated font-only style and local caller release their
references, and the last full-style release frees the retained list and
face. The unbound 21-group test remains a separate negative resource
boundary. The real local font metrics populate the element length context,
but this controlled fixture still does not perform the full DOM style
drive, private 9P resource acquisition or actual page formatting/paint.
No new visual output is claimed; existing native guest captures remain
required.

The original transparent StyleRecordGroups wrapper and borrowed
ComputedValuesView now read the live complete style, including the original
scalar/reference getter macros and typed native group lookup. A seeded
native regression reads width, height, column width, percentage margins
and padding against two containing-block sizes, auto margin, used border
widths, resolved currentcolor/background, real font identity and measured
metrics after caller release. The pinned block formatting context's
content_alignment_offset uses the view's borrowed AlignmentValues at the
existing narrow alignment boundary, proving center placement and safe
overflow without re-decoding style. Full layout arena, formatting context
driver and page painting remain outstanding. No new visual output;
existing native guest screenshots remain required.

The pinned RootInputCells, BoxMetricCells and BoxSides now form a native
retained-layout witness. The definite-size branch of cells_before_sizing
consumes the actual computed view and keeps original percentage resolution,
box-sizing adjustment, max-then-min clamping, side resolution, frame
conversion and size-held bookkeeping; auto preferred and stretch-fit sizing
still require the full arena/formatting context and are not admitted here.
A real cascaded 80px width with max 70px/min 84px yields 84px content, plus
actual margin, padding and used border widths. The native replay tape paints
these cells with the retained style's resolved colors and asserts every
pixel, then encodes and decodes the real seeded css-retained-layout-cells
capture. The original eight unseeded and eleven seeded captures remain;
the CI PR Artifact publisher requires the new seeded-only one too.
This is a definite-layout box fixture, not a complete formatted webpage.

The adjacent-block witness exercises two real parsed sibling elements in DOM
order, each with its own cascade winners and full retained style. The original
BlockMarginState transitions collapse the trailing positive and following
negative margins, and original physical_offset converts each content position.
Only the container identity is adapted to the parser's existing DOM slot;
the full layout arena is not fabricated. The definite horizontal root/leaf
profile has no floats, clearance, escaping top margins, fragmentation or
inline formatting. The native Skia tape draws both computed border boxes
and compares all pixels to independent geometry, with a new seeded-only
css-sibling-block-flow PNG required by CI. Actual text layout, fragment
tree, formatting-context driver and private compositor export remain open.

The restricted native DOM text witness shapes actual text children of the
two parsed siblings using each element's retained Fira font. Original
ItemGlyphRun ownership, inline_advance and TextLayoutBounds with leading
compute single-line metrics; original CommandPayloadBuilder packs
DrawGlyphRun and the original replay dispatch paints actual pinned HarfBuzz
outlines on the native SkCanvas. The local font ID must match the retained
font, and an unbound/wrong ID is rejected. ICU4X compiled Unicode properties
supply the original TextLayout.cpp script-extension/default-ignorable
queries; the locale-free ASCII case-mapping ABI rejects unsupported inputs.
This is a trusted horizontal, fixed-face, fill-only fixture, not general
Unicode, line breaking, complete fragments or a page/compositor service.
The new seeded css-dom-text-lines capture requires bounded nonblank ink
in both lines and PNG round-trip validation; original captures remain.

The next native subtree witness combines real parsed sibling text and
computed block layout in one scene. Separately cascaded auto-height
blocks use the pinned RootInputCells initialization, actual shaping and
line-height bounds to populate original retained LineRecord values.
Their last-line physical block ends determine content height; the
original margin state collapses adjoining margins and original fragment
coordinate conversion supplies content positions. The original glyph
emission helper computes device baseline and bounds from these retained
lines. Paint replays the actual backgrounds, borders and shaped words
in a single native tape; a deterministic independent geometry/ink
oracle and PNG decode verify the result. Native seeded-only
css-integrated-text-flow is a restricted auto-block subtree witness,
not full HTML page layout, wrapping, a complete fragment arena, or
private compositor export. All earlier pixel captures remain required.

The wrapped text witness adds a separately parsed paragraph whose real
DOM text is `hello world`. The pinned ASCII line-break predicates and
AvailableSize comparison determine a legal wrap at the actual space
for the retained 80px width. The restricted greedy adapter shapes
candidate runs with the actual retained local font, trims the break
space and publishes original LineRecord, FragmentRecord and
GlyphRunRecord values. The original lazy ClusterGeometry verifies
caret positions and real DOM code-unit ranges (including the trimmed
space). Isolated parser node slots map to original NodeSlotId values;
there is still no full layout arena or DOM offset mapper. The last
line sizes the auto-height block and original device glyph emission
paints its two retained fragments on the same native background.
Seeded-only css-wrapped-text-flow is a real guest capture with
independent per-line ink/border checks and PNG decode, not an entire
fetched web page. Non-ASCII wrapping, bidi, hyphenation, floats and
other full formatting-context modes remain outside this profile.
