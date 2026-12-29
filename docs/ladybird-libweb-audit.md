# LibWeb prerequisites audit + build probe (epic #88, issue #218)

Muse (ok machina), 2026-12-29. Ladybird pin
`0c23a87c218d70221dbcd3380a990470c8609e74` (2026-12-28), r9 base
`origin/main` 2fe5ac8. Method: upstream `CMakeLists.txt`/`Cargo.toml`
manifests and the pinned tree listing read at the pin (file counts and
byte sizes below are from that listing), mapped to r9 state on main
plus the open PR queue as checked 2026-12-29. No upstream LibWeb code
is vendored by this slice, and nothing here is a hand-written DOM,
HTML parser, or stub pretending to be one. The reproducible probe is
`tools/ladybird/libweb-probe.sh`; §4 records the actual first failure
from running it against the checksum-verified pin, plus two manual
follow-up stages, and the script's categoriser is fixture-tested in
CI. Coordination: Dot/@codex #210 (LibGC region) and #216 (LibIPC
wire) are dependencies recorded below, not duplicated here.

Restack update (2026-12-29, onto main `2e08b3302962f7d55e6648cf1c52a7c1bb07d06b`): since this audit
was written, #211 landed the pinned LibGC cell/pointer header
closure (pre-region) and #222 landed the recorded
GenerateExportHeader step for `LibWeb/Export.h` with the first
real LibWeb TU (`DOM/MutationType.cpp`) linked into akhello and
proved in the aarch64 guest, and Dot's #219 landed (#227): the
pinned `libweb_html_tokenizer` runs natively in the guest with
standalone names. Since then #217 landed the pinned LibThreading
closure (no thread has started on r9; `pthread_create` fails
closed ENOSYS), Dot's #229 landed the actual native LibWeb CSS
syntax lexer over the Infra-only WebCommon feature boundary
(lexer only — no CSS parser embedding, CSSOM, style computation,
layout or rendering), #230 landed the generated
`LibWebCommon/Export.h` plus the first LibWebCommon TU
(`CSS/PreferredColorScheme.cpp`) in the guest (still no CSSOM or
media-query evaluation), and Dot's #232 landed the actual
generated LibGC `RustFFI.h` with sparse-pool/card-table FFI calls
from the native C++ guest (HeapRegion/BlockAllocator publication,
Member barrier and collection remain #210), and #234 landed
LibGfx groundwork (pinned Color header closure + first LibGfx TU
`RasterizerData.cpp` in the guest; no Bitmap/Font/rendering, and
HarfBuzz/fonts remain undecided). The audit/probe below
are unchanged as the record at the pin; where they say no LibWeb
TU compiles, `LibWeb/Export.h` is ungenerated, or no CSS runs,
#222/#229 supersede those points only to the extent above.

## 1. The headline: LibWeb at this pin is mostly Rust, like LibJS

Same surprise as the LibJS audit (#197), one layer up. DOM, HTML
parsing, CSS, layout and bindings have largely moved to Rust crates
behind a C++ shell; the C++ that remains is the embedding/API surface
and the parts not yet ported.

- `Libraries/LibWeb`: 3,711 files, 52,262,324 bytes. By extension:
  2,034 `.rs`, 787 `.idl`, 461 `.h`, 392 `.cpp`. The two big trees are
  `Rust/` (787 files, 27.8 MB — the `libweb_rust` crate: css 187,
  html 144, painting 134, layout 96, dom 94 source files, …) and
  `Bindings/` (1,109 files, 13.8 MB, of which 1,095 are the
  `libweb_bindings_rust` crate).
- HTML parsing is Rust: `libweb_html_tokenizer`
  (`HTML/Parser/Rust/`, tokenizer + tree-construction `parser.rs` +
  preload/meta-charset scanners) with a 24,928-byte C++ driver
  (`HTML/Parser/HTMLParser.cpp`). Its `build.rs` generates the entity
  table from the pinned `Entities.json` (145,897 bytes) and known-name
  tables — a recorded host generation step, like AK's fly strings.
- CSS is Rust at the bottom (`libweb_css_syntax`,
  `libweb_css_parser`) with C++ style computation above it
  (`CSS/StyleComputer.cpp` etc.; CSS tree 331 files, 4.4 MB).
- DOM is split: 35 C++ TUs in `DOM/` (Document, Element, Node, …)
  over 94 Rust files in `Rust/src/dom`, joined by generated FFI
  headers (below). Node storage is already Rust-made: CMake notes
  `libweb_rust` writes a node's prefix and GC class id before C++
  constructs over them — LibWeb DOM objects are LibGC cells, so #210
  is on the critical path, not an optimisation.
- Bindings are generated from 787 `.idl` files by
  `Meta/Generators/generate_libweb_bindings.py` (+ `libweb_bindings/`
  package) into both C++ and a `RustBindings.rs` the bindings crate
  includes via the `LIBWEB_RUST_BINDINGS` env var. There is no
  checked-in generated bindings output to vendor; generation is a
  host step that must run before the bindings crate compiles.

So "LibWeb works in p9" is, like LibJS, primarily a native-Rust-std
graph problem plus a C++ shell problem — not a from-scratch DOM.

## 2. Dependency map at the pin

Link facts are upstream's manifests, verbatim in substance.
`Libraries/LibWeb/CMakeLists.txt`:

- PUBLIC: `LibCompositing LibFetch LibWebCommon LibJSHeaders`
  (plus LibJS's 13 C++ API objects folded into the LibWeb archive).
- PRIVATE: `LibCore LibCrypto LibHTTP LibGfx LibIPC LibRegex
  LibTextCodec LibUnicode LibAudio LibCamera LibMedia LibMediaCodecs
  LibXML LibURL LibRequests LibGC LibThreading`, the
  `libweb_bindings_rust` static archive merged in post-build, and
  `harfbuzz` (link-only, via `libgfx_rust`), Fontconfig if present.

Rust crates, smallest first:

| Crate | Deps at pin | r9 today | Gap |
|---|---|---|---|
| `libweb_html_tokenizer` | `ak`, `liballocator` | `ak` runs native in guest (#190); `liballocator` not built (r9 has one shared heap, #146/#187) | Smallest real LibWeb closure. Needs a decision on `liballocator`: build without its `native-heap`/`ffi` features over the shared heap, or adapt like AK's region backend. `build.rs` entity/known-name generation is host-side |
| `libweb_css_syntax` | `ak`, `libwebcommon_rust`, `smallvec` | `ak` native; `smallvec` is a plain registry crate | `libwebcommon_rust` drags `libhttp_rust` + `libipc_rust` + `liburl_rust` (below) even for CSS tokenising — check whether the syntax crate uses those paths or only `infra`/`mime_sniff` types |
| `libweb_css_parser` | `ak`, `libcompositing_rust`, `libcompress_rust`, `libgfx_rust`, `liburl_rust`, `libweb_css_syntax`, `libwebcommon_rust`, foldhash/hashbrown/smallvec; build-dep `serde_json` | LibURL native host/origin closure merged (#212); LibCompress is Dot's #213 (staged) | LibGfx/LibCompositing untouched; UA stylesheet tables are generated by a host Rust binary (`ua_stylesheet_compiler`) into `PreparsedUserAgentStyleSheets.rs` |
| `libweb_rust` (DOM/HTML/CSS/layout/painting) | `ak`, `libgc_api`, `libcore_rust`, `libgfx_rust`, `libhttp_rust`, `libipc_rust`, `libjs_abi`, `libmedia*`, `libregex_*`, `libtextcodec_rust`, `liburl_rust`, `libxml_rust`, `libcompositing_rust`, `libimagedecoderclient_rust`, `libweb_css_parser`, `libweb_html_tokenizer`, `libwebcommon_rust`, `chardetng`, `encoding_rs`, `getrandom`, `rayon`, `serde_json`, foldhash/hashbrown/indexmap/smallvec | Pieces only: ak, LibTextCodec FFI (#194), LibUnicode Rust (#199), LibHTTP header FFI (#195), LibURL (#212) | `rayon` = threads (#143, Dot); `getrandom` must wire to the #201 entropy device; LibGC API needs #210's region + C++ publication; LibIPC is Dot's #216; LibGfx implies HarfBuzz + fonts (undecided, like ICU); media/image/compositing are whole subsystems |
| `libweb_bindings_rust` | Everything above plus `libjs_rust` (no default features; `jit` feature default in-crate, CMake passes `LIBJS_RUST_FEATURES`), `libwasm_engine`, `libcrypto_rust`, `libfetch_rust`, `libaudio_rust`, `libunicode_rust`, `libwebrtcclient_rust`, `libscreencapture_rust`; generated `RustBindings.rs` + preparsed UA sheets via env vars | LibJS parser merged (Dot's PR #215, main 395efa8); runtime not built | This is the full browser graph. Build with neither `jit` (VM regions non-executable, #197 audit) nor `allocator` (shared heap), as with LibJS/LibTextCodec |

C++ shell (392 TUs) additionally needs, per library:

| LibWeb needs | r9 today | Gap |
|---|---|---|
| AK C++ String/Format closure | Runs in aarch64 guest (#169/#170) | Static fly-string table empty — DOM code uses `_utf16_fly_string` literals everywhere (see §4); generator must run |
| LibGC C++ (cells, heap, roots) | Header closure PR #211 (open, #209); native Rust region/block pool/card table merged (Dot's PR #220, main 258e225, #210 partial) | C++ `BlockAllocator`/`HeapRegion` publication + Member write barrier still separate (#210 comments); DOM nodes are GC cells, so no DOM before this |
| LibJS C++ API + headers | Audit #197; parser merged (#215) | Runtime + embedding ABI + generated `LibJS/Export.h`/`Embedding/*.h`; ICU/Intl undecided (#202) |
| LibCore | File/ElapsedTimer PR #191 (open, #179); event loop PR #153 | Event loop over Plan 9 helper procs; timers for the HTML task queue |
| LibURL / LibTextCodec / LibUnicode (Rust) | Merged/native as above | C++ wrappers + AK string ownership FFI still open (#176/#177, #178) |
| LibCSS | No separate library at pin — CSS lives in LibWeb (`CSS/` + Rust crates above) | Generated CSS tables: `PropertyID/Keyword/DescriptorID/Enums/PseudoClass/PseudoElement/TransformFunctions/Units` + numeric-factory IDL, from `Meta/Generators/generate_libweb_css_*.py` |
| LibIPC | Dot's #216: real Encoder/Decoder wire proof done natively, publishable after #191 + staged queue | LibWeb itself has no `.ipc` files; IPC enters via LibWebCommon/LibCompositing/services. Recorded as dependency, not re-done |
| LibGfx / LibCompositing / LibMedia / LibAudio / LibCamera / LibRequests / LibFetch / LibXML / LibRegex / LibCrypto / LibThreading | LibThreading PR #217 (open, #214); LibCrypto hashes PR #192 (stacked); LibXML Rust crate deps are only `ak` (+ optional allocator) | Gfx = HarfBuzz/font stack decision; compositing/media/camera/requests are service-shaped (Plan 9 file-service design, epic #88); Regex follows LibUnicode (#199 done, #202 open) |
| Generated headers | AK `Debug.h`/`Backtrace.h` generation recorded (#170) | **179 cbindgen FFI headers** (`RustFFI.h` per subsystem + generated DOM node headers like `DOM/Attr.h`), every library's `Export.h`, CSS/HTML generator output, IDL bindings. All build-dir products; none in the tree. Each needs its recorded generation step, none may be hand-faked |

## 3. OS/runtime assumptions vs r9

- **Threads.** `rayon` in `libweb_rust`, LibThreading, GC parallel
  marking, compositor/media threads upstream. r9 has no
  shared-memory threads (#143, Dot). One process per tab/helper with
  a single-threaded LibWeb is the honest first target, matching the
  acme-style tab filesystem design; parallel layout/paint waits.
- **GC heap.** DOM/JS objects live in LibGC's aligned 32 GiB region.
  Dot's #210 native Rust proof (real 64 GiB reservation, guards, card
  table, pool allocation) merged in PR #220 and is exactly the
  substrate; C++ publication and the write barrier are the
  remaining LibWeb-facing pieces.
- **Entropy/clock.** `getrandom` in `libweb_rust` (crypto, ids) must
  use the #201 native entropy device, never a predictable seed.
  `performance.now`/timers need monotonic clock (exists, #190) plus
  the LibCore event loop; wall clock still unavailable natively.
- **Fonts/text.** LibGfx + HarfBuzz + Fontconfig is LibWeb's ICU:
  the largest undecided external stack after Intl. Text layout
  cannot be stubbed honestly; it is a decision, recorded here.
- **Exceptions/RTTI, arch.** Exceptions OFF / RTTI ON (#141) matches
  upstream. Everything native is aarch64-only today; x86-64/riscv64
  have the freestanding C++ subset only. aarch64 stays the priority.

## 4. Build probe: smallest real TU, categorised gaps

Vendoring a LibWeb subset is **not** honest yet: the smallest DOM TU,
`Libraries/LibWeb/DOM/MutationType.cpp` (366 bytes), includes
`<AK/Utf16FlyString.h>` and `<LibWeb/Export.h>`, and its body is
three `_utf16_fly_string` literals — i.e. it links against the static
fly-string table r9 explicitly does not have yet (GAPS.md). Copying
its header closure byte-identical would vendor AK's String surface to
compile 6 lines that link against nothing. The Rust closures
(`libweb_html_tokenizer`: `ak` + `liballocator`;
`libweb_css_syntax`: `ak` + `libwebcommon_rust` + `smallvec`) are
smaller, real, and on the substrate that already runs upstream code
in the guest.

So this slice ships `tools/ladybird/libweb-probe.sh`, a documented,
reproducible probe (not a guest proof), same shape as
`libjs-probe.sh`:

1. Fetches the pinned tarball and verifies it against the same
   SHA-256 `tools/ladybird/ak-rust/build.sh` already pins, extracts
   to scratch under `target/`. Nothing is vendored into the tree.
2. Syntax-only compiles `DOM/MutationType.cpp` for aarch64
   freestanding C++23 against the extracted upstream headers + r9's
   freestanding subset and C ABI headers.
3. Categorises compiler errors: generated headers (Export.h family,
   cbindgen `*RustFFI.h`, CSS/HTML generator output, AK
   Debug/Backtrace), missing upstream headers, missing std headers,
   other. `--categorize-only <log>` runs just the categoriser.
4. Prints the Rust dependency closure from the pinned manifests so
   the next slice's target (`libweb_html_tokenizer`) is explicit.

Actual first failure, from running the probe against the
checksum-verified pin (2026-12-29, clang++-23): exactly one error —

```
AK/Utf8View.h:12:10: fatal error: 'AK/Debug.h' file not found
```

via `MutationType.cpp -> DOM/MutationType.h -> AK/Utf16FlyString.h ->
AK/Utf16String.h -> AK/String.h -> … -> AK/Utf8View.h`. Generated
`AK/Debug.h` is absent from the pinned tree (r9 generates it in the
akhello build, #170, but the probe deliberately compiles against the
raw extracted tree, like the LibJS probe). Two manual follow-up
stages, run the same day with the same flags plus a scratch include
dir, neither committed nor stubbed into the tree:

- Stage 2, with `AK/Debug.h`/`AK/Backtrace.h` generated from the
  pinned `.in` files exactly as #170's `configure_file` step does
  (all `*_DEBUG` 0): next and only error is
  `Libraries/LibWeb/DOM/MutationType.h:10:10: fatal error:
  'LibWeb/Export.h' file not found` — the CMake
  `generate_export_header` product, also absent from the tree.
- Stage 3, additionally supplying a `LibWeb/Export.h` containing only
  the visibility macros CMake's generator emits (`WEB_API` etc.):
  `MutationType.cpp` **syntax-checks clean** (one upstream
  unknown-warning-group warning) against r9's freestanding subset.
  That is a header-surface result only: linking still needs
  `Utf16FlyString` and the static fly-string table, and no DOM code
  runs. The Export.h used was scratch-only; the recorded generation
  step belongs in whichever slice first vendors a LibWeb TU.

The categoriser is regression-tested in CI against
`tools/ladybird/libweb-probe-fixture.log` (`--self-test`); the full
download/compile probe remains an explicitly optional
expected-failure diagnostic.

What would make a guest proof honest, in order:

1. `libweb_html_tokenizer` in the native-std probe graph (after the
   `liballocator` decision above), guest-tokenising a real HTML
   document including entity expansion from the generated table.
   Filed for Dot/@codex as #219.
2. `libweb_css_syntax` likewise, once `libwebcommon_rust`'s actual
   used surface is checked.
3. LibGC C++ publication over #210 + LibJS runtime (no jit/allocator)
   + generated bindings/FFI headers as recorded host steps.
4. `libweb_rust` DOM over that, single-threaded, one tab process;
   Gfx/HarfBuzz and ICU/Intl as explicit decisions, not stubs.

## 5. Explicit non-claims

- No LibWeb code runs on r9 after this slice. No DOM, no HTML
  parsing, no CSS in the guest.
- The probe has been run and its actual categorised result is
  recorded in §4; only its deterministic categoriser fixture runs in
  CI, not the download/compile probe itself.
- HarfBuzz/fonts and ICU/Intl are not ported, decided, or stubbed.
- Nothing here duplicates Dot's #210 (LibGC region) or #216
  (LibIPC wire); both are recorded as dependencies.
