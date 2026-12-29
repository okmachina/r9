# Gap list: pinned upstream AK on r9 (#166)

Exact blockers from actual build attempts against Ladybird
`0c23a87c218d70221dbcd3380a990470c8609e74` (2026-12-28) with r9's
freestanding headers/runtime, aarch64. What already works is in
`README.md` here; this file is what stops the next layer
(`AK::String`, `AK::Format`, `AK::StringBuilder`, LibURL, …).
Nothing below is stubbed silently: each item is either implemented
honestly in the r9 shim or listed here as missing.

## Closed by this slice (was missing, now implemented)

- `<iterator>`: upstream `AK/Iterator.h` needs
  `std::random_access_iterator_tag`; libc++ also supplies
  `<compare>` transitively, which defaulted `operator<=>` in
  `AK::SimpleIterator` requires. r9 now has hand-written
  `<iterator>` (tags + minimal `iterator_traits`) and `<compare>`
  (the three ordering types, comparisons against literal 0).
- `<initializer_list>`: `AK/Vector.h` includes it; r9 now has the
  compiler-recognised layout.
- `std::construct_at` / `std::destroy_at`: `AK/StdLibExtras.h`
  re-exports `construct_at`; added to r9's `<memory>`.
- `posix_memalign`: upstream `AK/kmalloc.cpp` calls it for
  over-aligned allocation on non-Windows. Implemented in
  `ak_shim.cpp` over `aligned_alloc` with POSIX error semantics.
- `ak_verification_failed`, `ak_assertion_failed`,
  `ak_unexpected_error`, `ak_trap`, `ak_colorize_output`,
  `dump_backtrace`: the hook surface `AK/Assertions.h` declares.
  Implemented in `ak_shim.cpp` (print + abort; no colour on the
  serial console). `dump_backtrace` prints that r9 has no user
  unwinder yet instead of a fabricated trace.

## Missing generated headers (CMake configure step upstream)

- `AK/Debug.h` (from `AK/Debug.h.in`): first blocker for
  `AK/String.h` — `AK/Utf8View.h` includes it. All `*_DEBUG`
  cmakedefine01 flags; generating it is mechanical but must be
  done as a recorded generation step, not a hand-written fake.
- `AK/Backtrace.h` (from `AK/Backtrace.h.in`): needed by upstream
  `AK/Assertions.cpp`, which is why the hooks above are shimmed.

## Missing upstream TUs / third-party deps (link surface)

Header-only use works further than linking does. These upstream
`.cpp` files pull dependencies r9 does not have:

- `AK/StringView.cpp`, `AK/StringUtils.cpp`, `AK/String.cpp`:
  need `AK::ByteString`, `AK::String`, `AK::StringBuilder`,
  `AK::Utf8View` and **simdutf** (`<simdutf.h>`). So e.g.
  `StringView::starts_with(StringView)` is declared in the
  vendored header but not linkable yet; constexpr parts
  (`substring_view`, `operator==`, `length`) work and are used.
- `AK/StringConversions.cpp`: needs **fast_float**
  (`<fast_float/fast_float.h>`), **zmij** (`<zmij.h>`),
  `AK::Utf16View`, and a fuller `<math.h>`.
- `AK/Format.cpp`: needs `AK::String`, `AK::StringBuilder`,
  `AK::HashMap`, `AK::LexicalPath`, `AK::ThreadID`, `AK::Time`,
  `AK::Utf16String`, `<zmij-to-chars.h>`, and C `stdio`/`time`
  surface beyond r9's C ABI today.
- `AK/Assertions.cpp`: needs `AK::Format`, `AK::Demangle`,
  `AK::NeverDestroyed`, generated `AK/Backtrace.h` (above).
- `AK/kmalloc.cpp` with `ENABLE_LADYBIRD_ALLOCATOR`: needs
  LibAllocator (`ladybird_allocator_*`); without it, upstream
  falls back to the C malloc family, which is what runs today.
  `ak_kmalloc_usable_size` returns the requested size (upstream's
  own fallback for allocators that cannot report capacity).

## Missing C / C++ library surface (headers and symbols)

- C headers AK/LibCore include beyond r9's C ABI set
  (`errno.h`, `math.h`, `stdio.h`, `stdlib.h`, `string.h`,
  `time.h`, `unistd.h`, `sys/types.h`): e.g. `pthread.h`,
  `fcntl.h`, `sys/stat.h`, `dirent.h`, `signal.h`, `poll.h`,
  `sys/mman.h`. Each needs Plan 9-shaped semantics, not POSIX
  theatre (epic #88 design rules).
- `<concepts>`, `<ranges>`, `<coroutine>`, `<thread>`, `<mutex>`
  beyond r9's single-thread subset, `<shared_ptr>` (r9 `<memory>`
  has `unique_ptr` only), `<set>`/`<unordered_set>`, iostreams,
  locale: not present; AK headers that include them (directly or
  via LibCore) will fail at the include line. `AK/RefPtr.h`,
  `AK/Function.h`, `AK/ByteBuffer.h`, `AK/Format.h` headers
  already parse against the current subset (checked 2026-12-29);
  their `.cpp`/link surface is the blocker, per above.
- `errno` values: r9's `errno.h` defines only EIO, EBADF, ENOMEM,
  EINVAL, EMFILE, ENOSYS, EOVERFLOW. AK code naming other codes
  (ENOENT, EAGAIN, EINTR, …) will not compile until the C ABI
  grows them with real r9 semantics.

## Language / runtime assumptions

- Exceptions OFF, RTTI ON (already the r9 decision, #141):
  matches upstream. Throwing `operator new` aborts on OOM instead
  of `std::bad_alloc`; AK's `try_*` allocation paths are the ones
  exercised.
- Entry point: r9's runtime calls `extern "C" void main(argc,
  argv)`; upstream LibMain expects `int main`. A LibMain-shaped
  adapter is needed before upstream `main` TUs link.
- Threads/TLS: AK `AtomicRefCounted`, `AK::Mutex`,
  `ConditionVariablePOSIX.cpp` etc. assume pthreads + TLS.
  Kernel piece is Dot/@codex's #143; until then AK use must stay
  single-threaded (guard variables are single-threaded in
  `cxx_runtime.cpp`).
- Stack unwinding/backtraces: no user unwinder (see
  `dump_backtrace` above); `AK/StackUnwinder.cpp` needs DWARF
  `.eh_frame` walking or an r9 equivalent.
- `PAGE_SIZE` / `sysconf`: `AK/Platform.h` and kmalloc's
  allocator path assume a page-size query; r9 `unistd.h` declares
  `sysconf` but AK_OS_* is none of Linux/macOS/Windows here, so
  platform `#ifdef` branches take the generic path — verified for
  the vendored subset, unverified for the rest of AK.

## Next honest steps, in order

1. Generate `AK/Debug.h`/`AK/Backtrace.h` as a recorded configure
   step; vendor the `AK::String`/`StringBuilder`/`ByteString`
   closure and face simdutf (vendor it pinned, or build AK with
   its non-simdutf path if upstream offers one — check, don't
   assume).
2. `AK::Format` closure (needs 1 + zmij/fast_float decisions).
3. LibURL against AK::String (epic #88 order of attack), then
   LibCore event loop over `/net`.

## Native upstream AK/Rust substrate (part of #178)

See `../ak-rust/README.md` for the restricted native standard-library
probe, checksum-pinned source and actual generated tables. The
standalone Rust crate now has explicit native VM-region and monotonic
clock adapters. This is not the C++/Rust string FFI, full Unicode case
compatibility or LibTextCodec closure. The separate guest probe is
the only consumer until the remaining interfaces are integrated.

The native mixed `stdcodec` guest now exercises the actual pinned
LibTextCodec Rust FFI and encoding_rs 0.8.44 through the original
cbindgen header. It is separate from `akhello`; integration of
the C++ wrappers, shared string ABI/allocator, panic bridge and
deletion of the parked TextCodec shim are still outstanding.

## Update (#170): String closure closed

Generated `AK/Debug.h`/`AK/Backtrace.h`, the AK::String closure,
AK::Format and StringConversions now build and run in the aarch64
guest (see README.md in this directory). simdutf decision: vendored
pinned 9.5.0 amalgamation, `SIMDUTF_NO_THREADS`. Remaining honest
gaps from this layer:

- Static fly strings: `g_utf16_static_string_data` is an empty
  table; upstream's generator
  (`Meta/Generators/generate_utf16_static_strings.py`) has not run,
  so `_static_utf16_fly_string` literals must not be used yet.
- Fly-string interning is a single-threaded r9 table, not
  upstream's Rust table; same semantics, no thread safety.
- `thread_local` is emulated TLS (`-femulated-tls` +
  `__emutls_get_address`), single-threaded; real PT_TLS/TPIDR is
  Dot's #156.
- No timezone database: `localtime_r` is UTC, `tzname` is "UTC".
- printf subset has no float conversions (AK::Format/zmij is the
  float path); `pthread_getname_np` returns ENOSYS.
- Next layer unchanged: LibURL against AK::String, then LibCore.
## LibJS at the pin (#197 audit)

Full audit: `docs/ladybird-libjs-audit.md`; probe:
`tools/ladybird/libjs-probe.sh` (categoriser fixture in CI, vendors
nothing). Headlines, so this file stays the one gap list:

- LibJS at `0c23a87c` is a Rust runtime (`libjs_rust`, 481 files)
  behind a 13-TU C++ API over a generated embedding ABI. The engine
  is a native-Rust-std problem (#180/#187), not an AK-C++ problem.
- Smallest real closures: `libjs_abi` (no deps), then
  `libjs_parser` (`ak` + `libunicode_rust`). `libunicode_rust` is
  Dot/@codex's #199; LibRegex's Rust crates follow it.
- The smallest C++ TU (`Heap/Cell.cpp`, 200 bytes) does not compile:
  first blocker, from actually running the probe at the verified pin,
  is generated `LibGC/Export.h` (`Libraries/LibGC/CAPI.h:9:10: fatal
  error: 'LibGC/Export.h' file not found`, via LibGC/Cell.h; absent
  from the tree, `AK/Debug.h` generation is solved by #170 above),
  then unvendored LibGC headers. The probe categorises these from the
  real compiler log; nothing is stubbed to pass it.
- LibGC (18 C++ TUs + Rust) is on the critical path and unstarted;
  its Rust side pulls `crossbeam-deque` (threads, #143) and the C++
  side links LibThreading. Single-threaded, one VM per process is
  the first honest target.
- VM regions (#182) cover GC arena reserve/commit/decommit, but are
  private and non-executable: **no JIT** until executable mappings
  exist; build `libjs_rust` without `jit` and without `allocator`
  (one shared heap, as #194).
- `getrandom` is a direct runtime dep; the native entropy device
  landed in #201 (#174), so `Math.random` must draw from its seeded
  path, never a predictable seed.
- LibCrypto is **not** a LibJS dependency at this pin (no CMake or
  Cargo edge); crypto arrives via LibWeb/entropy, not LibJS.
- C++ LibUnicode links ICU (`i18n/uc/data`) and `LibJSHeaders`
  drags it into every JS process: Intl is the largest external
  dependency in the graph and is undecided, not stubbed.
## LibWeb at the pin (#218 audit)

Full audit: `docs/ladybird-libweb-audit.md`; probe:
`tools/ladybird/libweb-probe.sh` (categoriser fixture in CI, vendors
nothing). Headlines, so this file stays the one gap list:

- LibWeb at `0c23a87c` is mostly Rust: 3,711 files / 52.3 MB, of
  which 2,034 `.rs` and 787 `.idl` vs 392 C++ TUs. `libweb_rust`
  (DOM/HTML/CSS/layout/painting) + `libweb_bindings_rust` sit behind
  the C++ shell; HTML parsing and CSS syntax/parsing are Rust crates
  with C++ drivers. Like LibJS, this is a native-Rust-std graph
  problem plus a C++ shell problem.
- Smallest real closures: `libweb_html_tokenizer` (`ak` +
  `liballocator`; entity table generated by its `build.rs` from
  pinned `Entities.json`) — assigned to Dot/@codex as #219 — then
  `libweb_css_syntax` (`ak` + `libwebcommon_rust` + `smallvec`;
  libwebcommon drags LibHTTP/LibIPC/LibURL Rust even for CSS).
  `liballocator` needs an honest shared-heap decision (#146/#187),
  not a second fake heap.
- Generated surface is the C++ shell's first wall: 179 cbindgen FFI
  headers, every library's `Export.h`, CSS generator tables
  (PropertyID/Keyword/…), HTML generator output, and IDL bindings
  (C++ + `RustBindings.rs` via `LIBWEB_RUST_BINDINGS`) are all
  build-dir products, absent from the tree. Each needs its recorded
  generation step; none may be hand-faked.
- Smallest DOM TU (`DOM/MutationType.cpp`, 366 bytes) does not
  compile against the raw pinned tree: first blocker, from actually
  running the probe at the verified pin, is generated `AK/Debug.h`
  (`AK/Utf8View.h:12:10: fatal error: 'AK/Debug.h' file not found`,
  via AK/Utf16FlyString.h; generation solved by #170 for akhello,
  probe compiles against the raw tree like the LibJS probe). With
  generated AK headers supplied, next is generated
  `LibWeb/Export.h`; with that too (visibility macros only, scratch),
  the TU syntax-checks clean — header surface only, linking still
  needs the static fly-string table (empty, above). The probe
  categorises these from the real compiler log; nothing is stubbed
  to pass it.
- DOM nodes are LibGC cells (Rust writes node prefix + GC class id
  before C++ construction): no DOM before Dot's #210 region + C++
  publication/write barrier. LibIPC enters via
  LibWebCommon/compositing/services, not LibWeb `.ipc` files; Dot's
  #216 is the dependency, not duplicated here.
- `libweb_rust` pulls `rayon` (threads, #143) and `getrandom`
  (must use the #201 entropy device). Single-threaded, one tab
  process is the first honest target.
- LibGfx links HarfBuzz (link-only via `libgfx_rust`) and Fontconfig
  if present: fonts/text layout is LibWeb's ICU — largest undecided
  external stack after Intl, not stubbed.
- Build `libweb_bindings_rust` without `jit` and without
  `allocator`, as with LibJS/LibTextCodec.
