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


## Update (#179): LibCore File/ElapsedTimer closed, EventLoop open

Pinned upstream `Core::File`, `Core::Handle` and
`Core::ElapsedTimer` build and run in the aarch64 guest over
r9-cabi's new Plan 9 fd surface. Exact gaps from that scoping:

- Event loop: closed by #184 (see the #184 update at the end of
  this file for what runs and what still does not).
- `LibCore/System.cpp` is not vendored; `libcore_shim.cpp`
  implements only the System subset File/Handle need (open,
  openat, close, read, write, lseek, ftruncate, stat, lstat,
  fstat, fstatat, dup, set_socket_blocking, getpid, sleep_ms).
  Declared in System.h but not linkable: sockets and getaddrinfo
  (/net + ndb/dns are the r9 shapes), posix_spawn (rfork/exec),
  mmap/munmap/anon_create and the memory-reservation family,
  sigaction/signal/kill (Plan 9 notes), ioctl, tcgetattr/tcsetattr,
  chmod/chown/fchown, link/symlink/readlink, mkdir/rmdir/chdir/
  getcwd/rename/unlink/utimensat/access/mkstemp at the System
  layer (cabi has unlink; File does not use the rest), waitpid,
  resource limits, socketpair, current_executable_path,
  hardware_concurrency, physical_memory_bytes, isatty,
  terminal_size, set_close_on_exec, is_socket.
- POSIX fd semantics Plan 9 cannot honour, failing honestly and
  touching nothing first: O_EXCL|O_CREAT (MustBeNew,
  create_temporary) is ENOSYS — Plan 9 create truncates an
  existing writable file and r9 has no atomic create-exclusive
  primitive yet, so no stat-then-create substitute is offered.
  O_NONBLOCK becomes the kernel's ONONBLOCK, honoured only on
  the kernel's own seekable regular trees (boot tree, /env),
  whose I/O never blocks, which is what upstream
  `File::open_regular_file_or_directory` needs. Name resolution
  refuses it before any device open, create or truncation and
  before crossing into a mounted tree, because a 9P server
  supplies the stat record and can claim '/' or a directory
  for a rendezvous file: no stat-then-open in user space can
  prove the ordering. Mounted trees are therefore ENOSYS, as
  are devices whose I/O may block, at open and at fcntl
  F_SETFL (where the opened channel's kernel device letter,
  or its validated cache, is the proof), and
  `set_blocking(false)` is ENOSYS. Plain O_CREAT's create
  fallback is non-atomic against a concurrent creator (a file
  created and written in the window would be truncated by
  create); exclusion is only ever the ENOSYS above, never
  approximated. fcntl F_GETFD reports the kernel-proven
  close-on-exec bit from #d metadata; F_SETFD is ENOSYS
  (OCEXEC is chosen at open/create and cannot be changed per
  descriptor), and dup/dup2 of a close-on-exec descriptor
  refuse ENOSYS rather than create a duplicate that would
  inherit close-on-exec through the shared channel, until
  per-descriptor flag state exists. F_SETFL status flags are shared across
  dup aliases of one open description. flock is
  ENOSYS, so `File::try_lock_until_closed` errors. O_NOFOLLOW is
  a no-op (no symlinks in a namespace; lstat is stat). O_APPEND
  becomes the kernel's OAPPEND channel flag, for the same
  reason O_NONBLOCK does: appending is selecting the live end
  and writing there as one operation, and a user-space seek to
  the end first races across processes (fork shares the
  environment group, so two appenders on one /env file could
  both select the same end and overwrite each other while
  reporting success). The kernel honours it only where the
  atomicity is the device's to give — the environment tree,
  whose write holds the group lock across both, and the
  offset-ignoring console and pipe — and refuses it ENOSYS
  before any device open, create or truncation and before
  crossing into a mounted tree, at open and at fcntl F_SETFL
  (which toggles the kernel flag through fdctl; F_GETFL reads
  it back from #d metadata). Append on a mounted or boot-tree
  file is therefore unsupported, not approximated.
  `File::tell()` after an append write reports File's own
  offset, not the append position. O_PATH becomes the
  kernel's OPATH channel flag: the channel itself refuses
  read/write/seek/fwstat/fdctl EBADF whoever asks (native
  Rust included), so F_SETFL cannot mutate a path-only
  descriptor's append/nonblock flags after open, and
  OPATH|ORCLOSE is refused at open so a path-only
  descriptor never removes the env file it names on close;
  dup aliases share it, and it dies with the
  channel, so a descriptor closed and reopened through the
  native boundary cannot inherit it from a stale per-number
  table (#254); F_GETFL derives O_PATH/O_NONBLOCK/O_APPEND
  and access from #d metadata. An O_PATH open of #d/<fd> or
  a posted #s service is ENOSYS (that open returns a channel
  other descriptors hold), and opening #d/<fd> for a
  path-only descriptor is EBADF. openat/fstatat join paths
  remembered by the shim (no fd-relative open, nameless
  channels); openat on an adopted fd is ENOSYS. Truncate is
  fwstat's length field, so it works only on trees that
  implement wstat length; on #e it is ENOSYS. Before that
  fwstat, cabi proves writable, non-path-only access from
  the kernel's #d metadata: a read-only or O_PATH
  descriptor (or unknown access metadata) refuses EBADF
  and touches nothing, since Plan 9 metadata operations
  do not themselves enforce POSIX truncate restrictions
  on a mounted length-changing tree. fchmod's fwstat is
  gated likewise except that read-only is allowed where
  the tree permits; O_PATH and unknown/closed refuse.
- `AK::fill_with_random` reads the native secure random device
  (#c/random via libc::secure_random, #174/#201) and aborts if
  entropy is unavailable rather than supply predictable bytes.
  `File::create_temporary` remains unsupported, but on
  MustBeNew (ENOSYS above), not entropy. `get_random_uniform`,
  UUID generation and XorShift128PlusRNG are declared in
  Random.h but not linkable.
- errno mapping is coarse: cabi maps Plan 9 error strings to
  ENOENT/EACCES/EEXIST/ENOTDIR/EISDIR/ENOSYS, everything else
  EIO.
- struct stat is r9's own layout (mode/size/atime/mtime/ino from
  the Dir record); no uid/gid, blocks, or nanosecond times.
- Rest of LibCore not vendored: Directory/DirIterator, Socket/
  TCPServer/UDPServer/LocalServer, Process, ConfigFile,
  ArgsParser, StandardPaths, Environment, MappedFile,
  AnonymousBuffer, Resource, FileWatcher, TimeZone, CrashHandler,
  and the Rust crate under LibCore/Rust.

## Update (#209): LibGC cell/pointer headers vendored, no collector

Vendored byte-identical at the pin: `LibGC/{Forward,
HoldsNoCellEdges,Internals,HeapRegion,CompressedPointer,Ptr,
Member,NanBoxedValue,Cell,CAPI}.h` + `LibGC/CMakeLists.txt`
(see README.md). `akhello` proves the header closure and
upstream pointer arithmetic in the aarch64 guest. What does
**not** exist yet, in dependency order:

- **Heap region**: upstream reserves 32 GiB aligned to its size
  via `Core::System::reserve_address_space`
  (`BlockAllocator.cpp`), publishes `js_heap_region_base` to all
  registered copies, and `libgc_rust` commits chunks and owns
  the card table (`HEAP_REGION_SIZE >> CARD_SHIFT` bytes). r9
  has none of that: base is 0, `gc_card_table` is null, and
  Member **assignment** (the write barrier) is unsupported and
  must never be called: dereferencing the null table (or
  `gc_card_table + offset`) is undefined behaviour, not a
  guaranteed trap, until the actual card table exists. The
  shim supplying this pre-region state is isolated to the
  akhello guest fixture, with no production collector
  linkage. A Member round-trip over a real object is also
  invalid pre-region: compressed pointers are 32-bit region
  offsets and r9 guest stack addresses lie outside any 32 GiB
  region, so the round-trip truncates (this slice's first CI
  run failed exactly there); akhello proves encoding arithmetic
  only at a synthetic in-region offset, never dereferenced, and
  a stack probe cell is not a heap cell. Region reservation over
  the native VM reserve (#181/#182), publish-base and a real
  card table are Dot's #210.
- **Collector TUs not vendored**: `Heap`, `HeapGroup`,
  `HeapBlock`, `BlockAllocator`, `BlockDescriptor`,
  `CellAllocator`, `Cell.cpp`, `CAPI.cpp`, `Root*`, `Weak*`,
  `Function`, `CrossHeapMember`, `PrimitiveStorage`, `Timer`,
  `CaptureTraits`, `HeapHashTable`/`HeapVector`, `DeferGC`,
  `Testing`. They link LibCore (PR #191, not on main),
  LibThreading and `libgc_rust` (`RustFFI.h`, generated by
  cbindgen from `Libraries/LibGC/Rust`), plus AK headers not yet
  vendored (`AK/Mutex.h`, `AK/NeverDestroyed.h`, `AK/JsonObject.h`,
  `AK/StackInfo.h`, `AK/StackUnwinder.h`, `AK/SourceLocation.h`,
  `AK/BinarySearch.h`, `AK/DistinctNumeric.h`,
  `AK/IntrusiveList.h`, `AK/NumberFormat.h`, `AK/QuickSort.h`,
  `AK/TemporaryChange.h`, …).
- **Declared, not linkable** from the vendored headers:
  `GC::class_name_of(Cell)` and `Cell::is_marked()` (Cell.cpp
  needs BlockDescriptor/CellAllocator/HeapBlock),
  `Cell::Visitor::visit(NanBoxedValue)` and the default
  `visit_ephemeron` (Cell.cpp), `Cell::heap()`/`type_info()`
  (dereference a heap block header that only a real heap
  writes), and every `CAPI.h` function except the fail-closed
  `gc_cell_identity_hash` shim. Formatting a `GC::Cell` with
  AK::Format reaches `class_name_of`, so it does not link yet.
- **Threads**: upstream guards the base-copy list with
  `AK::Mutex` and LibGC heaps are single-thread-owned with
  cross-thread marking; r9's registration list is
  single-threaded until threads/TLS (#143) and AK::Mutex land.
- No JavaScript executes because of this slice; LibJS still
  needs Dot's `libjs_parser` (#207), then the collector above,
  then `libjs_rust`.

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
- Restack update (2026-12-29, onto main 2e08b3302962f7d55e6648cf1c52a7c1bb07d06b): #211 landed the
  pinned LibGC cell/pointer header closure (pre-region, no
  collector) and #222 landed the recorded GenerateExportHeader
  step for `LibWeb/Export.h` plus the first real LibWeb TU
  (`DOM/MutationType.cpp`) linked into akhello with a guest
  fly-string proof — so the Export.h wall above is now solved
  for LibWeb, and the probe's raw-tree failure is historical
  for that TU. Dot's #219 also landed (#227): the pinned
  `libweb_html_tokenizer` now runs natively in the guest
  (standalone names; see its GAPS section below). Since then
  #217 landed the pinned LibThreading closure (no thread has
  started; `pthread_create` ENOSYS), Dot's #229 landed the
  actual native LibWeb CSS syntax lexer over Infra-only
  WebCommon (lexer only — no CSS parser embedding, CSSOM, style
  computation, layout or rendering), #230 landed generated
  `LibWebCommon/Export.h` + `CSS/PreferredColorScheme.cpp` in
  the guest (no CSSOM/media-query evaluation), and Dot's #232
  landed the actual generated LibGC `RustFFI.h` sparse-pool/
  card-table FFI (HeapRegion publication, Member barrier and
  collection remain #210), and #234 landed LibGfx groundwork
  (pinned Color header closure + `RasterizerData.cpp` TU in the
  guest; no Bitmap/Font/rendering, HarfBuzz/fonts undecided);
  see their GAPS sections below.
  Everything else above stands: no DOM/tree-building runs, and
  the production CSS/IDL/IPC generated surface remains
  ungenerated.

## LibWeb generated headers + first TU; css_syntax blocked (#222)

Assessment of the next closure after Dot's html_tokenizer (#219),
per the LibWeb audit (#218): pinned `libweb_css_syntax`
(`Libraries/LibWeb/CSS/Syntax/Rust`) depends on `ak`, `smallvec`
and `libwebcommon_rust`. The syntax crate itself uses exactly one
symbol from the last of those —
`libwebcommon_rust::infra::character_types::is_ascii_whitespace`,
two call sites — but Cargo builds the whole `libwebcommon_rust`
crate, whose manifest drags `libhttp_rust` and `liburl_rust`
(both native already), `rustc-demangle`, and `libipc_rust`.
`libipc_rust` unconditionally depends on the `libc` crate and on
`libcore_rust`, and contains socket/shared-memory transport code:
that is Dot's LibIPC territory (#216) plus a libc surface r9
deliberately does not fake. So css_syntax is blocked on an honest
LibIPC/libcore decision, not on CSS. It was not shimmed around
with a fake `libwebcommon_rust`, and no CSS tokenising runs on r9
after this slice. Unblocking options, in order: Dot's #216
landing a native LibIPC surface the Rust crate can build against,
or an upstream-shaped feature split in `libwebcommon_rust` that
lets `infra` build without IPC — either is its own slice.

What landed instead is the audit's other recorded blocker, the
generated-headers configure step, scoped to exactly what the
first vendored LibWeb TU needs:

- `LibWeb/Export.h` is generated in the akhello build tree by
  CMake's `GenerateExportHeader` with `EXPORT_MACRO_NAME WEB_API`,
  mirroring upstream `ladybird_generate_export_header`
  (`Meta/CMake/targets.cmake` at the pin), including
  `-fvisibility=hidden`. It is a build product, never checked in
  or hand-edited. No other library's `Export.h` is generated yet.
- `LibWeb/DOM/MutationType.{h,cpp}` are vendored byte-identical
  at the pin (BSD-2-Clause, provenance in README.md) and run in
  the aarch64 akhello guest: the three mutation-type fly strings
  (`attributes`, `characterData`, `childList`) with interned
  identity for the long name. That is the first real LibWeb TU
  in the guest — and only that. No DOM node, document, HTML or
  CSS code runs; the static fly-string table is still empty, so
  `_static_utf16_fly_string` literals remain unusable.
- Still ungenerated, each needing its recorded host step before
  the TU that includes it can vendor: every other `Export.h`,
  the 179 cbindgen `*RustFFI.h` headers, CSS generator output
  (PropertyID/Keyword/… tables), HTML entity/known-name tables
  (Dot's #219), and the IDL bindings. None may be hand-faked.

## Actual LibWeb HTML tokenizer native standalone closure (#219)

The native Rust std probe builds and calls the pinned upstream HTML
tokenizer with actual generated named-character-reference and known-name
tables. It uses the original standalone name representation, explicitly
selected for the probe only; the C++ static fly-string identity and
fragment FFI still require their real generated/linked implementation.
The original LibAllocator collections-only System allocator backend
uses the native shared heap without enabling a second native allocator.
This validates tokenization, attributes, incremental entity expansion
and malformed reference recovery, not DOM/tree-building or rendering.

## LibWebCommon generated header + first TU (#228)

- `LibWebCommon/Export.h` is generated in the akhello build tree
  by CMake's `GenerateExportHeader` with
  `EXPORT_MACRO_NAME WEBCOMMON_API`, mirroring upstream
  `ladybird_lib(LibWebCommon webcommon EXPLICIT_SYMBOL_EXPORT)`
  -> `ladybird_generate_export_header`
  (`Meta/CMake/targets.cmake` at the pin), including
  `-fvisibility=hidden`. Build product only, never checked in.
  Together with `LibWeb/Export.h` (#222) that is two of the
  per-library export headers; every other library's remains
  ungenerated.
- `LibWebCommon/CSS/PreferredColorScheme.{h,cpp}` are vendored
  byte-identical at the pin (BSD-2-Clause, provenance in
  README.md) and run in the aarch64 akhello guest: light/dark
  parsing (ASCII case-insensitive), unknown/empty -> Auto, and
  the fly-string names round-trip. That is the first real
  LibWebCommon TU in the guest â and only that. There is no
  LibWebCommon library target, no CSSOM, no media-query
  evaluation and no user-preference source behind it; the
  `prefers-color-scheme` value a page would see does not exist.
- Still ungenerated/blocked, unchanged by this slice: the
  cbindgen `*RustFFI.h` headers (incl. `LibWebCommon/RustFFI.h`
  for `libwebcommon_rust`, itself blocked on
  `libipc_rust`/`libc` per #222/#225), CSS generator output
  (PropertyID/Keyword/PseudoElement tables â LibWebCommon's own
  CMakeLists generates `CSS/PropertyList.{h,cpp}` and
  `CSS/PseudoElement.h` from LibWeb JSON), the IPC codec headers
  (`compile_ipc`, Dot's #216 territory), and the IDL bindings.
  HTML entity/known-name tables are no longer in that list as
  ungenerated: #227 already generated them for the native Rust
  HTML tokenizer; what remains pending is their production C++
  embedding, not the generation itself. Likewise Dot's #229
  (merged) proves the real CSS lexer through Infra-only
  WebCommon; that does not make the CSS generator output above
  (or CSSOM) done.
  None of the still-blocked items may be hand-faked; each needs
  its recorded host generation step before the TU that includes
  it can vendor.

## LibThreading at the pin (#214, #309)

Vendored and linked as described in `README.md` here. Honest
limits, nothing stubbed silently:

- **Real threads (#309).** `pthread_create`/`join`/`detach`/`exit`,
  mutex/cond contention, pthread keys, `pthread_once` and
  thread-safe `__cxa_guard_*` are implemented in Rust in the
  native archive (`user/cabi/src/pthread.rs`, r9 runtime glue —
  the C++→Rust preference assessment is in that file) over RFMEM
  (#143) and the kernel wordwait/wordwake pair (keyed by address
  space + word, FIFO multi-waiter, timeout). Stacks/TCBs are
  preallocated before sharing because the shared layout is
  immutable while siblings live (brk/vm-region/copy-fork EINUSE):
  a pool of 8 threads with 128 KiB stacks, larger attr stacks
  heap-allocated before the rfork (EAGAIN if the heap cannot grow
  while other threads live). Upstream `Thread::try_start()` now
  really starts its thread; the akhello proof asserts the action
  ran, join returned its value (8 MiB stack path), and two raw
  pthreads' mutex counter, cond ping-pong, distinct TLS/errno,
  raced guard static and a detached thread.
- The mixed native-std guests (ak-rust) still use the
  single-thread shim (`libthreading_shim.cpp`, create ENOSYS):
  std owns TPIDR_EL0 there, so real threads need TP/TLS
  coexistence first. `__cxa_guard_*` is thread-safe in both.
- Limits: at most 8 created threads at once; no cancellation
  (ENOSYS), no cleanup handlers, no ELF TLS (keys + per-thread
  errno are the TLS surface; `pthread_create` from a thread with
  a foreign nonzero TP — static ELF TLS — fails ENOSYS and its
  errno falls back to static storage, the TP never being
  dereferenced), no priority inheritance. Threads are RFNOWAIT,
  so their exits never enter the creator's AWAIT queue. A default
  cond's timedwait still returns ENOSYS (CLOCK_REALTIME unreadable,
  no RTC; MONOTONIC not substituted); monotonic timedwait sleeps
  in the kernel now, no polling. C stdio streams and the fly-string
  table and atexit registry are not yet thread-safe; exit/exec
  from a created thread affects only that thread's process and
  does not publish its slot (joining it afterwards hangs) — use
  pthread_exit. Heap growth while threads live
  fails EINUSE, so allocation-heavy thread work must pre-grow.
- `ThreadPool.cpp` is not linked yet: its worker proof (and
  `ak_release_idle_thread_memory`/`ak_kmalloc_collect`) is a
  follow-up slice now that threads exist.
- QoS: `core_set_current_thread_qos` returns ENOSYS (no QoS
  classes on r9); upstream `ThreadPOSIX.cpp` ignores that result.
  Thread naming is stored in the TCB (15 chars).

## Actual LibWeb CSS syntax lexer native closure (#225)

The pinned CSS lexer now runs over the actual WebCommon Infra
implementation, using an explicit infra-only Cargo feature boundary
rather than replacing WebCommon or pretending native LibIPC exists.
Full/default WebCommon still retains its upstream dependency and
module graph; the probe excludes that graph, its C++ FFI generation,
and CSS standalone fly-string test helpers. Actual build metadata
asserts that LibIPC and LibCore are not compiled. No CSS parser
embedding, style computation, layout or rendering is claimed.

## LibGC generated RustFFI header (#231)

The existing pinned native std mixed TextCodec build already generates
a real cbindgen header; LibURL, LibHTTP and LibUnicode are also checked
from their actual build scripts. The mixed native archive now adds the
real LibGC Rust crate. Its upstream cbindgen.toml and build.rs from the
checksum-verified source pin generate LibGC/RustFFI.h with locked
cbindgen 0.29.2. The C++ guest uses that header (not hand-written ABI
declarations), compares descriptor layout to the linked Rust type, and
calls the actual sparse pool and card-table FFI. This leaves actual
HeapRegion/BlockAllocator publication, registered base copies, Member
barrier and collection to #210. The production WebCommon/RustFFI,
CSS/IDL/IPC generators and DOM embedding remain separate.

## LibGfx groundwork (#233)

Vendored and linked as described in `README.md` here. Honest
limits, nothing stubbed silently:

- **Color and geometry:** #233 initially proved only header-inline
  Color arithmetic and RasterizerData. #239 brought in Bitmap and
  Point/Rect/Size arithmetic; #235 now builds actual Color.cpp and
  genuine generated geometry codec implementations in the native
  stdipc fixture. Ordinary akhello uses the generated declarations
  without linking the codec implementations (see #235 below).
- **At #233 no Bitmap/Font/ImageFormats/HarfBuzz/`libgfx_rust`, no
  rendering.** Bitmap later landed (#239); rendering remains absent. Upstream LibGfx links LibCore/LibCrypto/
  LibFileSystem/LibTextCodec/LibIPC/LibUnicode, JPEG, HarfBuzz
  and the Rust crate (see the vendored CMakeLists.txt); none of
  that is provided. `RasterizerData` is the one TU whose closure
  (AK Atomic/Once/NonnullOwnPtr/kmalloc) is already native; the
  probe data in akhello is not a font/typeface/image frame and
  no rasterizer exists to ask for it.
- **`ladybird_math_*` transcendentals**: declared here, provided
  by #236 (next section); this LibGfx proof itself uses only
  `rint` (via `round_to`).
- `AK/Once.h` is single-threaded in effect: `call_once` runs
  over AK::Mutex and the single-thread pthread shim (#214);
  there is no contention to arbitrate until threads land (#143).
- Further work follows the #235 real Color/geometry wire fixture,
  #240 graphics closure, then Font against HarfBuzz and `libgfx_rust`
  decisions. Geometry and Color compatibility codecs do not imply
  a transport or an actual rendering stack.
## ladybird_math transcendentals / libm surface (#236)

The `ladybird_math_*` surface AK/MathFunctions.h declares at the
pin is now provided by the C ABI archive. The numerical provider
is the Rust `libm` crate, pinned exactly (`=0.2.16` in
`user/libc/Cargo.toml`, checksum in the workspace `Cargo.lock`):
a `no_std`, MIT-licensed port of musl's libm. `user/libc/src/
math.rs` is only thin r9-shaped wrappers over it and
`user/cabi/src/native.rs` only forwards the C/`ladybird_math_*`
names to those wrappers; no hand-written kernels live in r9.
(The first cut of #236 hand-wrote ~1300 lines of numerics;
review of PR #237 rejected that — unprovenanced, with concrete
edge-case bugs — in favour of this pinned provider. A c2rust
translation of Plan 9's libm is still possible future work, but
Plan 9's libm does not provide the AK surface whole.) Surface:
unary acos/asin/atan/cbrt/cos/cosh/exp/exp2/expm1/log/log10/
log1p/log2/sin/sinh/tan/tanh, binary atan2/hypot/pow, and
sincos, each in double and float (42 symbols), plus the plain
C99 names around them in cabi `math.h` (floor/ceil/trunc/round/
rint/fabs/fmod/remainder/fmax/fmin/fdim/copysign/nextafter/
scalbn/ldexp/frexp/modf, exp10, asinh/acosh/atanh, sqrt).
akhello asserts known values in the aarch64 guest, including
sin/cos(1e300) and the PR #237 review regressions (fmod with an
overflowing quotient, nextafterf adjacency, scalbn at the int
exponent extremes, pow(-inf, 0.5), signed zero).

Honest limits:

- Accuracy is the provider's (musl-grade, typically within
  1 ulp, not correctly rounded 0.5 ulp); LibJS Math functions
  built on this inherit that. Host tests assert bounds against
  std over deterministic sweeps including large arguments
  (user/libc math tests): most functions within 2 ulp of std,
  tan/inverse-trig/hyperbolics within 4, pow within 8,
  fmod/remainder exact. One oracle caveat: glibc's atanh is
  itself inaccurate near -1, so atanh is tested against the
  ln1p identity and a known value instead.
- Float variants are the provider's native f32 functions, not
  double-computed-and-cast: no double rounding, and
  nextafterf steps exactly one float ulp. The freestanding
  `<cmath>` subset carries matching float overloads
  (`std::nextafter(float, float)` returns float and steps one
  float ulp, asserted in akhello with compile-time return-type
  checks and runtime-fed values); long-double and mixed-type
  overloads are deliberately absent.
- Domain errors return NaN, overflow infinity, underflow zero
  or subnormal, but errno is not set and no fenv flags exist;
  code that checks errno after a math call (AK does not, at the
  pin) would not see EDOM/ERANGE.
- Absent, not stubbed: erf/erfc, tgamma/lgamma, Bessel
  j0/j1/y0/y1, and the long-double variants (the provider has
  erf/tgamma/lgamma/Bessel; exporting them is #238, not done
  here). AK/Math.h (vendored by #234) templates forward to
  this surface and are asserted in akhello
  (AK::sin/pow/exp/sincos).


## LibIPC data-wire groundwork (#216)

The separate native `stdipc` fixture in `ak-rust/` builds the actual
pinned C++ Encoder/Decoder and pure MessageBuffer from the verified
archive, over a real AK memory stream and native C ABI. It uses the
generated upstream Rust URL ABI header to compile the real LibURL
types, but URL serialization, full parsing and BlobURL IPC are not
linked or exercised. No substitute URL type exists.

The scratch build omits only MessageBuffer's transport/poster closure
and avoids importing the unused platform SocketAddress header. The
data algorithms and observed wire layout are unchanged. There is no
socket, live Connection, channel transfer, shared memory or FD passing
implementation here. Actual LibIPC Rust transports currently assume
Unix domain socket/SCM_RIGHTS, Mach or Windows handles and IO workers.
Sevki's #242 architectural rule resolves the transport: the native
JetStream-backed 9P file interface is IPC itself. Do not introduce a
parallel message bus or transfer process-local descriptor numbers.
Expose named resources in private bind/mount namespaces, grant access
through file permissions and per-client fids, and define clunk, flush,
cancellation, bounded reads/writes and peer teardown in the contract.
Retain the pinned message codec only for existing Ladybird semantics
that actually require it; the current fixture's little-endian layout
is proven only on AArch64, not x86-64 or RISC-V guests.
Connection/Transport integration awaits the file contract, real
readiness via LibCore EventLoop (#184), and native thread support
(#143). No sockets façade or fake shared memory.
## LibGfx Bitmap closure (#239)

Vendored and linked as described in `README.md` here. Honest
limits, nothing stubbed silently:

- **Geometry codecs:** #239 initially carried explicit absence
  headers. #235 removed `libgfx_shim/` and uses genuine
  `compile_ipc` generation in the CMake build. The ordinary
  guest compiles against these declarations; the native stdipc
  guest links the generated codec implementations and exercises
  int/float Point/Rect/Size compatibility payloads over memory.
- **No shareable bitmaps.** `ShareableBitmap.cpp` is not vendored
  (it includes `<LibIPC/Encoder.h>`/`<LibIPC/Decoder.h>`/
  `<LibIPC/File.h>`), so `Bitmap::to_shareable_bitmap` and the
  ShareableBitmap IPC codec are declared, not linkable.
  `Bitmap::create_shareable` links (AnonymousBuffer.cpp is
  vendored) but fails closed ENOSYS in the guest, asserted:
  `Core::System::anon_create` and `mmap`/`munmap` are labelled
  ENOSYS shims in `libcore_shim` because r9 has no anonymous
  shared-memory object or mapping yet. A heap buffer dressed as
  shareable memory would silently break the cross-process
  contract, so none is offered. `create_with_anonymous_buffer`
  likewise cannot be fed a valid buffer until anon/mmap exists.
  `pread`/`pwrite` (AnonymousBuffer snapshot) are ENOSYS shims,
  asserted in the guest: r9's native syspread unconditionally
  advances the channel offset even at an explicit offset and
  syspwrite ignores the offset on OAPPEND channels, so wrapping
  them would impersonate POSIX positional I/O while silently
  moving a shared/duped fd's sequential position. Snapshot fails
  closed until a real positional primitive exists. Per #242,
  future shared-bitmap resources are native 9P file interfaces,
  not a second IPC mechanism; upstream ShareableBitmap IPC is
  compatibility surface only.
- **No Painter/fill/blit API, no Font/ImageFormats/HarfBuzz/
  `libgfx_rust`, no rendering.** Bitmap itself has no fill or
  blit; the guest proof fills via `set_pixel`/scanline and uses
  upstream `clone`/`cropped`/`diff` as the copy-shaped ops.
  Actual compositor/graphics closure is Dot's #240, after LibIPC.
- Next honest steps: #240 actual graphics closure over this Bitmap, with
  #235 Color/geometry available in the wire fixture. Shared
  bitmap resources need an actual named 9P file interface (#245),
  not a separate handle-transfer IPC mechanism.

## LibGfx Color and generated geometry codecs (#235)

Pinned upstream Color.cpp and the actual Python IPC generator (with
its two verbatim helper modules and Point/Rect/Size IPC inputs)
are vendored. The ordinary CMake build runs the same compile_ipc
generator with the upstream LibGfx library/export arguments (empty
export macro at this pin); no fake or handwritten codec headers remain. The separately linked native stdipc fixture uses
the generated translation units and actual Color.cpp over the
upstream Encoder/Decoder. It verifies the vendored inputs against
the checksum-verified pinned archive.

Both native std lanes assert the real Color parsing and CSS
serialization/formatter, luminance/contrast, six generated int/float
geometry codecs and Color compatibility payload, little-endian
independent expected bytes, and malformed/truncated input rejection.
Ordinary akhello links the geometry TUs and Bitmap, but not Color.cpp
or codec implementations. No Color parsing or geometry codec claim
for other architectures, no live IPC transport, shared bitmap,
Painter, image decoding, layout, or rendering. IPC remains 9P (#242);
these upstream codecs are only payload compatibility where needed.

## LibGfx PNG frame encoder and actual compositor boundary (#240)

The verified pin does not contain the old LibGfx Painter header or TU.
Actual painting is in `Services/Compositor/SkiaPainter.cpp` with
LibCompositing's Rust display-list machinery. Do not port a nonexistent
legacy Painter or claim rendering from a local Bitmap fixture.
The native std fixture now compiles the archive's unchanged
`LibGfx/Rust/src/png_encoder.rs` with the original locked `png` dependency.
Guest decode/readback verifies RGBA/BGRA stride, alpha conversion and
metadata, and rejects invalid dimensions/stride and failed writes.
The C++ `PNGWriter.cpp`/generated Rust FFI, display lists and Skia
backend remain unlinked. This is encoding preexisting pixels, not
rasterization, rendering, or browser integration. #245 tracks the native
9P file contract for the actual compositor service boundary.

## LibHTTP core + Header/HeaderList and native HTTP client (#193, #250, #251)

Pinned upstream `LibHTTP/{HTTP,Method,StructuredFields,Header,
HeaderList}.cpp`, `Forward/HTTP/Method/Status/StructuredFields/
Header/HeaderList/RustInterop` headers and `AK/Base64` are vendored
byte-identical (blob hashes in README.md; build-http.py filecmp-
verifies them against the checksum-verified archive) and linked in
the `stdhttp` aarch64 guest against the genuine `libhttp_rust`
(#204) in the mixed native-std archive, through the real cbindgen
`LibHTTP/RustFFI.h` from that exact build. `isomorphic_encode`
comes from the pinned LibTextCodec C++ wrappers (#257); Header's
IPC encode/decode specializations link the genuine LibIPC
Encoder/Decoder data wire compiled from the verified archive as in
stdipc (#216) — codec compatibility only, no transport, connection
or descriptor passing (r9 IPC is 9P; the build asserts no
Transport/Connection symbols). No handwritten header rule, token
check, FFI header or IPC codec remains; the stale #196 draft's
gated shim was not carried over. Guest proof covers append/get/set/
combine/sort_and_combine, extract_length (duplicate same-value ok,
differing values fail, malformed lengths null upstream),
extract_header_list_values, forbidden request/response headers,
range parsing and the IPC Header round-trip, asserted exactly in
xtask std-smoke.

Open, deliberately not shimmed:
- Native plain HTTP client over `/net` files (#251): the r9-side
  strict response framing and real guest connectivity use the
  upstream Header wrappers and existing shared native network client,
  separate from upstream LibRequests or integrated WebContent. See
  [http-net.md](../ak-rust/http-net.md) for limits and tests. Still
  missing request deadlines, TLS, redirect/cache/cookie integration,
  URL/IDNA parsing, HeaderList delivery and full browser integration.
- `HttpRequest`, Cookie, Proxy, Authentication, HSTS, cache and
  TLS/OpenSSL (#186/#198) remain unvendored/unlinked; the guest is
  asserted free of EVP/OpenSSL/SQLite symbols.

The next #240 slice connects the actual C++ `PNGWriter` over the already
ported Bitmap to the upstream PNG-only `libgfx_rust` module using a real
cbindgen-generated header. The color metadata header and export generation
are present; its IPC codec TU is not linked. Both native guest lanes test
pixel readback/metadata through the real C++ writer, including native
close success, invalid descriptor and native reuse. It does not port
full LibGfx Rust (fonts, paths, other codecs), shared memory, drawing or
Skia. No inter-process data is transferred by this fixture.

## LibTextCodec C++ wrappers linked (#176)

The C++-wrapper remainder of #176 is closed: pinned upstream
`LibTextCodec/{Forward,Decoder,Encoder}` (byte-identical, blob
hashes in README.md) plus `CMakeLists.txt` for provenance are
vendored, `LibTextCodec/Export.h` is produced by the recorded
CMake GenerateExportHeader step (`TEXTCODEC_API`, upstream
`EXPLICIT_SYMBOL_EXPORT`) into the build tree, and
`Decoder.cpp`/`Encoder.cpp` link in the new `stdtextcodec`
aarch64 guest against the genuine `libtextcodec_rust` (#194)
through the real cbindgen `RustFFI.h` from that exact Cargo
build. Guest proof covers labels, UTF-8 multibyte/invalid/fatal,
Shift_JIS both directions with unmappable reporting, BOM
sniffing, output-encoding rules, error propagation, and
isomorphic encode/decode identity incl. >= 0x80, asserted exactly
in xtask std-smoke. No handwritten codec shim (#177 stays parked
and unused); each `textcodec_rust_*` symbol is required defined
exactly once by the build.

Still open, deliberately not shimmed:
- The wrappers run only in the aarch64 mixed native-std guest,
  not in akhello (no Rust std / `RustFFI.h` in that lane) and not
  on x86-64/riscv64.
- `libtextcodec_rust` is built without upstream's `allocator`
  feature (#194 boundary); shared AK/Rust string ABI and panic
  bridge integration remain outstanding.
- LibHTTP `Header`/`HeaderList` (#250) now link over
  `isomorphic_encode` in stdhttp; see the LibHTTP section above.

### Rust geometry prerequisites for actual display-list replay (#240)

The pinned `libgfx_rust` native lane now exposes the upstream numeric
geometry, color, corner-radii, affine/4x4 matrix/SIMD and paint enum
modules in addition to PNG encoding. The original #259 checked overlay
removed only the legacy wire imports and `Encode, Decode` derive entries
in four math type modules; #262 restores them using the genuine data-only
codec. Numeric bodies and all layout/allocator derives are unchanged;
no `libcore_rust`, fake wire types or host transport are built. The matrix/columns and SIMD files are
verified byte-identical against the archive. The actual `zerocopy` derive
is locked to 0.8.66 (upstream 0.8 semver range), with the existing genuine
LibAllocator crate. Native std smoke asserts geometry/clipping, rounded
corners, affine and general matrix inverses, blend behavior and enums.

Not a display-list tape/validator, Skia raster or compositor port; these
are internal numeric prerequisites and have no visual output of their
own. Path geometry, font/resource types, upstream display-list tape and
replay, the JetStream 9P private context contract (#245), and real page
rendering remain open. The existing real guest PNG fixtures still run.
The actual upstream trigonometry fallback exposed a missing `ladybird_math_sincos`
symbol in the pure Rust guest. Route native AK's Rust facade directly to
the existing r9-libc pinned libm provider (#237); the mixed C ABI already uses
the same implementation. No duplicate symbol or host math fallback. Non-r9
upstream C math bindings are unchanged.

### Rust filter prerequisite (#262)

The formerly removed geometry/Color/paint wire derives are restored on
the actual pinned data-only LibIPC Rust codec. The checked scratch root
excludes host transport and endpoints entirely; the attachment collection
is uninhabited, so no real descriptor or parallel IPC is possible. The
native filter graph has explicit lower depth/byte/node limits to fit
r9's guarded 64 KiB user stack; unvalidated recursive bounds inspection
is not permitted. See the native probe README. Actual native filter
painting, frame resource storage, path/font shaping, full display-list
validation/replay, Skia raster and 9P compositor integration remain open.

## LibWebCommon PixelUnits + SystemColor (#266)

Vendored and (SystemColor) linked as described in `README.md`
here. Honest limits, nothing stubbed silently:

- **PixelUnits is header-only in akhello.** `CSSPixels`/
  `DevicePixels`/`CSSPixelFraction` and the CSSPixel/DevicePixel
  Point/Rect/Size aliases are upstream header arithmetic over
  vendored LibGfx geometry, asserted in the guest. But
  `PixelUnits.cpp` — the `CSSPixelPoint` IPC encode/decode
  specializations — is vendored byte-identical and **not
  linked**: it includes `<LibIPC/Encoder.h>`/`<LibIPC/Decoder.h>`,
  whose closure (LibURL, LibIPC Attachment/File/Message, …)
  exists only in the stdipc lane (#216/#235), not akhello. Those
  two specializations are declared, not linkable, in this lane.
  The stdipc native data lane now links the actual PixelUnits.cpp,
  not a substitute.
- **Generated codecs are declarations only here.**
  `PixelUnitsCodecs.h` is produced by the pinned compile_ipc
  generator from vendored `PixelUnits.ipc` (DevicePixelPoint/
  Size/Rect, `--library LibWebCommon
  --export-macro=WEBCOMMON_API`); the generated implementation
  TU is not linked in akhello, for the same LibIPC reason.
  The #268 follow-up exercises both actual generated DevicePixels
  and CSSPixelPoint wire implementations in the stdipc fixture;
  they remain declarations-only in akhello. Per #242,
  r9 IPC is 9P file resources in private namespaces; these
  upstream codecs are compatibility payload only, never a
  parallel transport, and no descriptor numbers cross processes.
- **SystemColor has no preference source.** `canvas`/
  `canvas_text`/`inactive_highlight`/
  `transform_selection_background_color` run as the real TU over
  vendored Color + PreferredColorScheme, but nothing supplies a
  scheme: no CSSOM, media-query evaluation, user-preference or
  platform theme plumbing exists, so no page ever sees these
  colours yet.
- **No layout/painting/rendering.** No box tree, style
  computation, display list, rasterizer or framebuffer output
  is produced by this slice; screenshot evidence is not
  applicable (no user-visible change). Next honest steps remain
  Dot's #240/#245/#265 graphics/compositor work and the
  LibWeb CSS/IDL generated surface; PixelUnits/SystemColor are
  prerequisites those layers compile against, not a rendering
  claim.

### Non-text Path prerequisite (#265)

The actual pinned LibGfx Path non-text algorithms (arcs, curves,
geometry, measurement, hit test, stroke, SVG string, in-process FFI)
are selected without glyph/font text-on-path dependencies. Checked
scratch overlays add conservative bounds to native path encode/decode
(64 KiB, 4096 verbs, 8192 points, 4096 weights) before allocation;
the strict decode rejects malformed input rather than using the
legacy empty fallback. A single process owner implements the upstream
path identity callback for each native probe executable; not an IPC
identifier. Native std Rust and mixed C++ FFI fixtures verify the
actual wire/contours, lifetime and numerical behavior in CI. Additional
work bounds for downstream curve/stroke/raster operations,
LibCompositing tape/validator/resource closure, real font/text,
Skia and private JetStream 9P frame service remain open. No
painted pixels or page rendering are claimed by this slice.

### Actual LibCompositing tape data prerequisite (#274)

The native scratch closure selects genuine upstream CSS pixels, fast
hash, record/tape, builder, chunks, validator and nested data modules
with the original extent helper. Only the explicit checked native
data-admission overlay, crate feature boundary, and the unported
shaped-text adapter removal differ. It uses the actual LibGfx Path
and Filter native strict data paths, bounds input/run/record/pending
work and validates nonempty serialized path spans. It does not link
LibCore, host LibIPC transport, WebGL or the real compositor. No
generic IPC bus, file descriptors or permission decisions via chunk
hashes. Actual draw replay, complete peer resource/work admission
including curve and stroke cost, visual contexts, Skia, fonts and
native JetStream 9P presentation remain open. No rendered page or
framebuffer proof is claimed by this data prerequisite.

## LibWeb CSS Units generation (#270)

The first CSS generator table is generated, not hand-faked:
pinned `Units.json` + `generate_libweb_css_units.py` +
`Meta/Utils/css_dimensions.py` (utils.py already vendored, #235)
run in the akhello build exactly as upstream
`generate_css_implementation()` runs them, producing
`generated/LibWeb/CSS/Units.{h,cpp}` in the build tree. The
generated TU links and runs in the aarch64 guest: `LengthUnit`
names, `ratio_between_units` for the absolute units, and
`is_absolute`/`is_font_relative`/`is_container_relative`/
`is_viewport_relative`. Honest limits, nothing stubbed silently:

- Only length units exist at this pin's generator: there is no
  generated Angle/Time/Frequency/Resolution unit table in
  `Units.h` (those live elsewhere upstream); nothing here
  supplies them.
- `ratio_between_units` on a non-absolute unit is upstream
  `VERIFY_NOT_REACHED` (abort); font/container/viewport-relative
  resolution needs font metrics, container size and viewport
  size, none of which exist on r9 yet. The guest proof does not
  exercise the abort path.
- `LibWeb/CSS/Length.{h,cpp}` is not vendored: `PixelUnits.h`
  landed in #269 and Units generation removes another blocker,
  but it still needs `Serialize.h`/`StyleValueRustFFI.h` (and
  `LibWeb/Forward.h`/`SerializationMode.h` closures).
- Still ungenerated, unchanged: Enums/Keyword/PropertyID/
  DescriptorID/PseudoClass/PseudoElement/TransformFunctions
  tables and their generators, the cbindgen `*RustFFI.h` headers,
  and the IDL bindings. No CSS parsing, CSSOM, style computation,
  layout or rendering runs because of this slice; it is a
  numeric/data prerequisite with no visual output.

## LibWeb CSS Keyword generation (#276)

The second CSS generator table is generated, not hand-faked:
pinned `Keywords.json` (780 keywords) +
`generate_libweb_css_keyword.py` (utils.py already vendored, #235)
run in the akhello build exactly as upstream
`generate_css_implementation()` runs them, producing
`generated/LibWeb/CSS/Keyword.{h,cpp}` in the build tree. The
generated TU links and runs in the aarch64 guest:
`keyword_from_string` in both StringView and Utf16View forms
(ASCII case-insensitive, unknown/empty names yield no keyword),
`string_from_keyword`, `utf16_fly_string_from_keyword`, and the
`is_css_wide_keyword` overloads. Chosen ahead of PropertyID
because that generator also consumes `Enums.json` (Dot's #272)
and `LogicalPropertyGroups.json`; Length still needs the
`Serialize.h`/`StyleValueRustFFI.h` closure above. Honest limits,
nothing stubbed silently:

- This is a name table only: no CSS parser, CSSOM, style
  computation, cascade or layout consumes `Keyword` on r9 yet,
  so no page behaviour changes.
- `Keyword::Invalid` stringifies to upstream's
  `(invalid CSS::Keyword)` placeholder in both reverse mappings;
  the guest proof asserts that rather than inventing a name.
- Still ungenerated, unchanged: Enums (#272, Dot)/PropertyID/
  DescriptorID/PseudoClass/PseudoElement/TransformFunctions
  tables and their generators, the cbindgen `*RustFFI.h` headers,
  and the IDL bindings. Data prerequisite with no visual output;
  screenshot evidence is not applicable.

## LibWeb CSS PseudoElement generation (#281)

The third CSS generator table is generated, not hand-faked: pinned
`PseudoElements.json` (35 entries, 8 of them `alias-for` entries the
generator skips, leaving 27 known pseudo-elements) +
`generate_libweb_css_pseudo_element.py` (utils.py already vendored,
#235) run in the akhello build exactly as upstream runs them —
`--enum-only` for the LibWebCommon enum header
(`generated/LibWebCommon/CSS/PseudoElement.h`) and the full
`generate_css_implementation()` step for
`generated/LibWeb/CSS/PseudoElement.{h,cpp}`. The generated TU links
and runs in the aarch64 guest: `pseudo_element_name` across the
synthetic/element-reference/functional categories the generator
orders the enum by, `is_synthetic_pseudo_element`/
`is_element_reference_pseudo_element` range helpers, and
`is_highlight_pseudo_element`. Chosen ahead of DescriptorID because
its generated header includes `LibWeb/Forward.h` (not vendored;
LibCompositing/Bindings/StyleEngineIdentifiers closure), and ahead
of PseudoClass/TransformFunctions because those are header-only
enums with no TU. Honest limits, nothing stubbed silently:

- This is a name/category table only: no CSS parser, CSSOM, style
  computation, cascade or layout consumes `PseudoElement` on r9
  yet, so no page behaviour changes; the JSON's
  property-whitelist/spec metadata is not generated into any
  consumer.
- `pseudo_element_name(KnownPseudoElementCount)` and
  `pseudo_element_name(UnknownWebKit)` are upstream
  `VERIFY_NOT_REACHED` (abort); the guest proof does not exercise
  the abort path, and alias names (e.g. `-webkit-input-placeholder`)
  have no enum entry of their own, exactly as upstream.
- Still ungenerated, unchanged: Enums (#272, Dot)/PropertyID
  (#278, Dot)/DescriptorID/PseudoClass/TransformFunctions tables
  and their generators, the cbindgen `*RustFFI.h` headers, and the
  IDL bindings. Data prerequisite with no visual output; screenshot
  evidence is not applicable.

## LibCompositing native animation timing and sampling (#284)

Actual pinned easing, animation timing, visual animation and filter
function sampling algorithms now form a native data-only prerequisite
for the visual context and placement/replay closure. The genuine
`visual_context/ffi_types.rs`, original host re-export and exact manual
transform wire codec are used; there is no fabricated host or painter.
Native guest checks cover timing, easing, transform, color, filter samples,
wire bytes and invalid input. These do not execute CSS animations in a
browser, admit arbitrary peer animations or render pixels. The full
visual-context tree and its bounded publication, world transforms,
placement, storage, actual replay and pinned Skia CPU raster remain
outstanding (#240/#285). Screenshot evidence is not applicable to
the numeric prerequisite; existing native PNG baselines remain mandatory.

The #286 pending-stream budget review follow-up also exercises 511/512 actual isolated groups (1022/1024 distinct nested streams) and exact rejection at 513, below the other native caps.

## LibWeb CSS TransformFunctions generation (#288)

The fourth CSS generator table is generated, not hand-faked: pinned
`TransformFunctions.json` (21 transform functions) +
`generate_libweb_css_transform_functions.py` (self-contained, no
`Meta/Utils` helper) run in the akhello build exactly as upstream
`generate_css_implementation()` runs them
(`invoke_py_header_generator`, arguments `-j
CSS/TransformFunctions.json`), producing
`generated/LibWeb/CSS/TransformFunctions.h` in the build tree. The
generated header is header-only upstream — the `TransformFunction`
enum with no includes and no TU — and runs in the aarch64 guest:
every enumerator asserted at its ordinal in JSON order
(`Matrix`=0 .. `SkewY`=20). Chosen as the smallest remaining CSS
generator closure: PseudoClass is also a header-only enum but larger
(75 JSON entries, 72 non-alias) and its generator imports
`Meta/Utils/utils.py`; DescriptorID is a real TU but its generated
header includes `LibWeb/Forward.h`, whose closure reaches
`LibWeb/Bindings/Forward.h` — absent from the pinned tree because it
is generated IDL-bindings output — so that closure is not feasible
without the IDL generation step and was not hand-faked. Honest
limits, nothing stubbed silently:

- This is an enum table only: no CSS parser, CSSOM, style
  computation, cascade, layout or transform application consumes
  `TransformFunction` on r9 yet, so no page behaviour changes.
- The JSON's per-function parameter metadata (types/required) is
  not generated into C++ upstream at this pin; nothing here
  supplies parameter validation or serialization.
- Still ungenerated, unchanged: Enums (#272, Dot)/PropertyID
  (#278, Dot)/DescriptorID (blocked on generated
  `LibWeb/Bindings/Forward.h` via `LibWeb/Forward.h`)/PseudoClass
  tables and their generators, the cbindgen `*RustFFI.h` headers,
  and the IDL bindings. Data prerequisite with no visual output;
  screenshot evidence is not applicable.

### Native pinned Skia CPU raster and canvas (#285/#297)

Ladybird pins google/skia `e7c90ecca9444fe09598f1630ab7cee2c0ee027a`
with the SHA512 checked by build-skia.py. The checked original GN graph
compiles 492 CPU translation units, plus the original native stdio
log port; three explicit exclusions are HDR metadata, stdio and POSIX
file ports. GPU, external codecs, font managers other than empty,
effect deserialization, general filesystem and native thread-pool
support are not admitted. No host library or substitute renderer is
linked. The actual default/immediate executor and semaphore atomic
fast path run; unsupported blocking/thread creation aborts.

The native graphics guest uses checksum-verified LLVM libc++ headers
and actual pinned LLVM numeric, printf, string and shared-count
sources. Source-local overlays preserve real native monotonic-clock,
classic C-locale, SPIR-V hex, debug trace and SkSL number formatting
semantics without inventing localization or iostream support. This is
a restricted single-thread profile, not a complete libc/libc++ or fenv
implementation. See ak-rust/README.md for exact verified source
manifest and native symbol/guest checks.

Both genuine QEMU lanes independently check actual SkRasterPipeline
fill/blend and SkSurface/SkCanvas clipping, transform, paint and
readback on padded odd-width 127×61 RGBA buffers, wrapped by original
Ladybird Bitmap and PNGWriter with independent native Rust PNG decoding.
The exact PR Artifacts report carries the actual captured PNGs.
This is **native rendering primitives, not a rendered browser page**.
Remaining work includes full admitted SkSL runtime effects, fonts,
general SkiaPainter callbacks, actual page frames and private JetStream
9P compositor/frame service. Bounded actual Rust replay is described below. Do not present a mock or host-rendered frame as browser output.

## Native LibCompositing visual context (#287)

Actual complete pinned visual context/world transform/scroll and effect
tree modules plus their original data codec now build natively on r9,
with a checked native structural epoch owner (not an authorization
identity), deterministic engine FastMap for internal bounded numeric
keys only, strict clip-path decode and native tree/vector byte/count
bounds. The original upstream matrix wire codec is used. Native guest
checks cover transforms, clip/effect queries, tree and matrix data
codec, invalid node/path/filter inputs, and both entropy lanes. The
visual context proof is not a claim of arbitrary peer publication or
visual output; ownership, aggregate admission/work budgets, canvas
storage, full placement, actual replay, full Skia Canvas and native 9P
compositor remain outstanding. PNG baseline fixtures remain mandatory;
screenshot evidence for this data-only delta is not applicable.

## LibWeb CSS PseudoClass generation (#290)

The fifth CSS generator table is generated, not hand-faked: pinned
`PseudoClasses.json` (75 pseudo-classes) +
`generate_libweb_css_pseudo_class.py` (imports `Meta/Utils/utils.py`
`title_casify`, already vendored byte-identical by #235) run in the
akhello build exactly as upstream `generate_css_implementation()`
runs them (`invoke_py_header_generator`, arguments `-j
CSS/PseudoClasses.json`), producing `generated/LibWeb/CSS/PseudoClass.h`
in the build tree. The generated header is header-only upstream —
the `PseudoClass` enum with no includes and no TU — and runs in the
aarch64 guest: every enumerator asserted at its ordinal in JSON
order (`LibwebHtmlDocument`=0 .. `Where`=71, `__Count`=72). This is
the last unclaimed CSS generator table: Enums (#272) and PropertyID
(#278) are Dot's, and DescriptorID is a real TU but its generated
header includes `LibWeb/Forward.h`, whose closure reaches
`LibWeb/Bindings/Forward.h` — absent from the pinned tree because it
is generated IDL-bindings output — so that closure is not feasible
without the IDL generation step and was not hand-faked. Honest
limits, nothing stubbed silently:

- This is an enum table only: no CSS parser, CSSOM, selector
  matching, style computation, cascade or layout consumes
  `PseudoClass` on r9 yet, so no page behaviour changes.
- The 3 legacy aliases in the JSON (`-webkit-any-link`,
  `-webkit-autofill`, `-webkit-full-screen`) have no enumerator of
  their own — the generator skips them, exactly as upstream; the
  guest proof pins that via ordinals (`Active`=2). The JSON's
  per-class `argument`/`style-engine-state` metadata is not
  generated into C++ upstream at this pin; nothing here supplies
  argument validation or style-engine state tracking.
- Still ungenerated, unchanged: Enums (#272, Dot)/PropertyID
  (#278, Dot)/DescriptorID (blocked on generated
  `LibWeb/Bindings/Forward.h` via `LibWeb/Forward.h`) tables and
  their generators, the cbindgen `*RustFFI.h` headers, and the IDL
  bindings. Data prerequisite with no visual output; screenshot
  evidence is not applicable.

## Actual native LibCompositing replay (#313)

The genuine upstream Rust replay and placement/storage/depth/effect
geometry/raster-cache closure builds on the existing native visual
context and tape validator. The first narrow Rust CPU ReplayPainter
adapter drives the genuine Skia CPU canvas through native in-process
C ABI calls, not new IPC. Actual builder records + validated tape and
original replay_records perform normal solid rectangle fill, transform
and rectangular clipping through SkCanvas. Unsupported valid records
and malformed tape fail admission without touching the buffer;
unexpected calls poison the frame. Readback checks actual Skia
surface/padding and independent PNG decode; two genuine guest lanes
publish `skia-replay` with existing baselines in the PR Artifacts tab.
Native cache uses genuine AK monotonic clock and upstream deterministic
maps for bounded internal numeric keys. Local image-frame types are
original; external descriptor transfer is excluded, and the painter
does not admit images, text, layers or filters. Full page layout,
arbitrary display-list replay, native 9P frame resource/authority
and interactive browser still outstanding.

## Actual LibWeb HTML tree construction + native DOM host fixture (#317)

The pinned upstream Rust tree builder
(`Libraries/LibWeb/HTML/Parser/Rust/src/parser.rs`, already compiled in
the native std lane since #227 but never driven) now runs in the
aarch64 guest: incremental UTF-16 through the real tokenizer into the
real tree builder, against a native DOM host fixture implementing the
actual `TreeHost` contract. The fixture owns every node in an arena
with explicit lifetime (boxed nodes, address-validated on each host
call, freed at teardown after the parser drops), and records parent/
children/sibling order, element namespace and attributes (including
attribute namespaces), text/comment/doctype nodes, template contents
and declarative shadow roots. Expectations for the foster-parenting,
flat-sibling and text-merging cases are upstream `parser/tests.rs` at
the pin for the same inputs (all four upstream tests are run, adapted
to the fixture; none omitted); insertion modes, adoption agency,
active formatting reconstruction, quirks/limited-quirks, template,
shadow-root and foreign-content shapes are the HTML standard's
results for their inputs. One counted scratch overlay: the parser's
insertion-target redirection map keys only internal `TreeNode`
identities, so it uses `BTreeMap` instead of std `HashMap`, whose
`RandomState` correctly fails closed on an unseeded boot (the visual
context FastMap precedent); algorithms unchanged. Upstream is already
Rust, so there is no translate-vs-vendor question for this slice; the
C++ `HTMLParser.cpp` shell is not ported.

The fixture is not production WebContent and not a DOM: nodes are
arena records, not LibGC cells, and there are no IDL bindings, no
script execution (pending script/meta stops are recorded and parsing
resumes), no custom-element reactions (queueing is recorded), no
form submission, document lifecycle/navigation, CSS/style/layout
(Dot's parser closure) or display-list generation from a real
document. Screenshot evidence is not applicable: there is no
rendering yet, only asserted tree shapes.

### Native HarfBuzz shaping prerequisite

- The actual pinned HarfBuzz 10.2.0 aggregate compiles to native
  AArch64 and links with the restricted single-thread stdgfx guest.
  Original read-only memory-font OpenType shaping is tested with
  Unicode and Adobe GSUB fixtures, exact glyph/cluster/advance
  assertions and an explicit feature-disabled control. No file-based
  host font loading, native font discovery, glyph rasterizer, style
  resolution or rendered document is implied.
- Native signed and unsigned LP64 number parsing, bounded string copy
  and substring search are real Rust C ABI functions, not stub symbols.
  Remaining upstream Rust LibGfx font integration and font service
  require their own native tests and 9P resource contract (#316).

## LibWeb Forward-closure subset; DescriptorID still blocked (#293)

DescriptorID was investigated first at the pin and remains blocked,
not faked: `generate_css_implementation()` runs
`generate_libweb_css_descriptors.py` over `CSS/Descriptors.json`
(6 at-rules, 40 non-alias descriptors plus `Custom`, 1 legacy alias
skipped) producing `CSS/DescriptorID.h/.cpp`; the generated header
includes `<AK/Utf16FlyString.h>`/`<AK/Types.h>` (already native) and
`<LibWeb/Forward.h>`. That header's closure is mostly small forward
declarations, but it includes `<LibWeb/Bindings/Forward.h>`, absent
from the pinned tree because it is output of
`generate_libweb_bindings.py` (the 25-module
`Meta/Generators/libweb_bindings/` package) over all parsed IDL
files in `generate_js_bindings()` — the full IDL bindings generation
step, not a small honest closure, and a hand-written substitute
would be a fake.

What is used instead, from the okmachina/ladybird submodule at the pin, is the compilable remainder of that Forward
closure, at the pin: `Libraries/LibWebCommon/Forward.h`,
`Libraries/LibCompositing/Forward.h`, `Libraries/LibWeb/CSS/StyleEngineIdentifiers.h`
and `Libraries/LibWeb/CSS/StyleRecordID.h`. The guest proof exercises the real
distinct-numeric style IDs (`style_node_is_text` top bit,
TreeScopeID/UniqueNodeID increment, comparison, underlying/bool
casts, sizes) and the forward-declared enums' pinned underlying
types. Honest limits, nothing stubbed silently:

- Forward declarations only beyond the ID types: no LibWeb, DOM,
  CSSOM, style-engine or compositor type is defined or runs; the
  IPC `encode`/`decode` declarations for `ScrollGesturePhase`/
  `WheelDeltaPrecision` in `LibWebCommon/Forward.h` are declarations
  only, not called and not stubbed — their definitions live in
  LibWebCommon TUs not linked here.
- `LibWeb/Forward.h` itself is not used and DescriptorID is not
  generated: both wait on the IDL bindings generation step that
  produces `LibWeb/Bindings/Forward.h` (and `IntrinsicDefinitions.h`).
- Still ungenerated, unchanged: Enums (#272, Dot)/PropertyID
  (#278, Dot)/DescriptorID (blocked as above) tables and their
  generators, the cbindgen `*RustFFI.h` headers, and the IDL
  bindings. Data prerequisite with no visual output; screenshot
  evidence is not applicable.

## LibWebCommon HTML AutoplayPolicy TU (#296)

The smallest remaining real LibWebCommon TU whose closure is already
native now links and runs in the aarch64 guest:
`Libraries/LibWebCommon/HTML/AutoplayPolicy.{h,cpp}` from the okmachina/ladybird submodule at the pin
(closure: AK Optional/Types/Utf16View plus the generated
`LibWebCommon/Export.h`), in the existing LibWebCommon OBJECT
library. The guest proof round-trips all three policy names through
`autoplay_policy_from_string`/`autoplay_policy_to_string`, asserts
the `u8` ordinals, and asserts unknown/empty/case-mismatched/
trailing-space names yield no policy (upstream matching is exact,
no ASCII case folding). Chosen ahead of the remaining
LibWebCommon/CSS headers (PreferredContrast/PreferredMotion are
bare enums; SizeWithAspectRatio is header-only over PixelUnits) and
StyleSheetIdentifier, whose TU needs the LibIPC Encoder/Decoder
closure that exists only in the stdipc lane. Honest limits, nothing
stubbed silently:

- Name mapping only: no media element, autoplay decision, HTML
  parser, settings/preference plumbing or rendering consumes
  `AutoplayPolicy` on r9 yet, so no page behaviour changes.
- `autoplay_policy_to_string` on an out-of-range value is upstream
  `VERIFY_NOT_REACHED` (abort); the guest proof does not exercise
  the abort path.
- Still ungenerated, unchanged: Enums (#272, Dot)/PropertyID
  (#278, Dot)/DescriptorID (blocked on generated
  `LibWeb/Bindings/Forward.h`) tables and their generators, the
  cbindgen `*RustFFI.h` headers, and the IDL bindings. Data
  prerequisite with no visual output; screenshot evidence is not
  applicable.

### Native Rust SFNT / WOFF / WOFF2 data closure (#316)

The pinned original LibGfx Rust `sfnt.rs`, `woff.rs` and `woff2.rs`
compile with fixture-only visibility of `woff::unpack` and a mechanical
newer-Clippy update to iterate the already resized WOFF2 xMin table.
Actual LibCompress Rust zlib/Brotli decoders are used. The probe owns
decoded bytes, caps its final allocation at 10 MiB, validates the face
and checks exact reconstructed length, directory count, units per em,
glyph count and FNV-1a against the original host decoder; separately
checks raw SFNT copying, allocation refusal and original malformed
container fixtures. WOFF2's `totalSfntSize` is informational in the
original implementation; its mismatched-size fixture correctly accepts
with the recomputed actual length.

Original fixtures are read directly from the checksum-verified Ladybird
archive and source verification includes them: Lato valid WOFF (Lukasz
Dziedzic, SIL OFL 1.1 metadata), FiraCode-Latin WOFF2 (adjacent
`Tests/LibWeb/Assets/FiraCode-LICENSE.txt`, SIL OFL 1.1) and original
upstream malformed test cases. No host font service or new transport.
This is **trusted fixture only**: WOFF2 allocates temporary decoder
storage before the destination callback; final output budgeting alone
is not sufficient for accepting arbitrary untrusted web fonts. Restore
actual owned FontData/Typeface and enforce a full resource/admission
boundary before exposing them to untrusted content. The container decoder itself has no visual output or
font discovery, CSS parser or rendered-page integration.

### Native installed-font glyph raster prerequisite (#321)

Use the exact decoded FiraCode-Latin fixture with the actual pinned
HarfBuzz OpenType library. Native draw callbacks construct SkPathBuilder
paths from genuine glyph outlines, and actual SkCanvas paints the
three glyphs into a 96×44 RGBA image. FontTools independently checks
glyph IDs, design-unit extents and advances. Native tests assert
nonempty antialiased coverage in the expected bounded glyph regions;
the original Bitmap/PNGWriter result is independently decoded and
compared with every source pixel and a deterministic pinned-pixel
regression signature. Include the actual glyph PNG in each native
guest lane and exact-head PR Artifacts (six per lane, twelve total).

This is a trusted in-process engine proof for the future fontsrv,
not the mounted service, contextual text layout or a rendered web
page. All font parsing, installed-face discovery, shaping and
rasterization will be owned by native fontsrv behind JetStream 9P.
No client-side font engine objects, host font substitution, shared
HB_NO_MT handles or webfont admission are introduced. Original
HarfBuzz and Skia are vendored as substantial upstream C++ rather
than translated; Rust keeps ownership of the byte buffer and
validates PNG readback.

### Classic native fontsrv file-service proof (#321)

The portable qpath, descriptor and Fontchar bitmap-stream codec was cleaned
from C2Rust output of the original Plan9port fontsrv/main.c and real headers at
5eb5c9fab5b89313c0ccc53e0fe48bddeb9fd33e. The original license is included.
New Rust JetStream 9P2000 server glue owns fixed-size per-connection fid
snapshots; only read-only installed-face access is admitted. This limited
provider uses actual pinned HarfBuzz OpenType name/cmap/metrics/outlines and
actual pinned Skia CPU coverage, not host Fontconfig/FreeType or CoreText.
HarfBuzz and Skia remain pinned C++ dependencies; Rust owns the source bytes,
protocol, bitmap packing and process lifetime. The initial trusted FiraCode
fixture has no webfont admission or client-side font parsing.

The opt-in native std guest builds a separate fontsrv executable and a
client in the existing stdgfx fixture. The client delegates exactly one
native anonymous full-duplex channel to each child and mounts the
read-only installed-face service in its own composed name space, without
an ambient #s entry. The guest exercises JetStream frame negotiation,
unknown-version recovery, fid limits/reset, partial walks, open modes
and directory record boundaries over that actual channel, followed by
failed-attach and failed-target cleanup with child reap. This trusted
endpoint delegation does NOT establish #299 process authority. It reads
actual classic descriptor/k8/k1 files and compares both sizes and five
ranges to independent FontTools metrics, including visible zero-advance
combining marks and fraction slash; a separate 40×22 client-read capture
proves this ink survives export. The capture is of the genuine
client-read subfont bitmap using the native PNG writer, with separate PNG
decode/pixel comparison. The merged #340 exact-head report contained 16
native PNGs across both entropy modes. There is no animation, browser page, style or
layout claim. This is a bounded test service, not general installed-font
discovery, full libc/GUI support or the modern private font admission and
shaping extension. The latter depends on the reviewed #299 authority and
a full temporary allocation budget. RISC-V native user entry/syscalls
remain tracked under #324; the portable protocol/codec itself cross-checks
for all supported architectures.

### Restricted native Rust CSS parser and clock (#316, #326)

The real pinned LibWeb CSS parser crate and its original build.rs generate
property metadata, enums, keyword, descriptor, unit and selector tables
from the pinned source files. The native profile retains actual syntax,
selector arena and declaration payloads but does not admit untrusted CSS,
provide font-dependent style computation, select fonts, or adopt C++
BlobURL authorities. Font palette syntax is retained; its conversion
into live font-engine data and the platform font plugin are not compiled.
An attempted font-dependent initial-metric resolution fails closed.
The native BlobURL-entry type is uninhabited and rejects a non-null
borrowed entry instead of leaking or fabricating one. MIME type parsing
uses the actual LibWebCommon/LibHTTP data-only closure, not LibCore or
another transport. The two AK string release entrypoints are small exact
upstream C++ ownership calls, retained rather than reimplementing the
existing C++ string ownership boundary.

The CSS parser retention cache now has real Rust std Instant using the
native #c/time counter/frequency; wall-clock SystemTime remains unsupported.
Foldhash 0.2.0 is extracted from its original checksum-pinned Cargo registry
archive (original license and all source files verified) with a narrowly
scoped r9 global seed adapter reading genuine native secure entropy, not
boot-relative time pretending to be UTC or predictable layout addresses.
The upstream mixing algorithm is unchanged. Foldhash is not a security
boundary or strong HashDoS defense: bounded resource admission and genuine
font/URL/service authority are still required before arbitrary web content.

The finite seeded guest fixture checks property ID/name, 127px typed length,
exact RGBA color, invalid value and property rejection, actual selector
specificity and the typed declaration block's important-vs-normal cascade
precedence. The unseeded guest refuses to enter the parser before accessing
hash/cache state. There is no layout, paint, document style integration or
new visual output; all existing native guest glyph/bitmap/Skia screenshots
remain required by the combined smoke. The eventual page screenshot must
come from a genuine document-to-style-to-layout-to-display-list path.

### Actual ordinary-selector evaluation over parsed DOM (#331)

The native mixed process now exercises the genuine upstream generic
SelectorEvaluator and component_matching implementation against the already
reviewed HTML TreeHost and actual CSS parser. The evaluator and compiler
modules are retained byte-for-byte; only exact declarations and attribute
and positional helper ranges from the much larger style engine are
extracted to avoid pulling in unneeded cache, projection and transport
dependencies. Six original file hashes and the generated closure are
verified, in addition to the pinned source verification.

The bounded standards-mode HTML fixture asserts 39 match/non-match
results on actual parsed elements (type/id/class/attribute, descendant,
child and adjacent/following siblings, HTML case rules). Text/comment nodes
are not elements. Unsupported dynamic, logical, positional, shadow and
pseudo-element selectors are refused by a full selector preflight rather
than fabricating state. Any accidental dynamic-state hook fails closed.
Native unseeded entropy refusal is checked before entering the parser.
This is not a full DOM, cascade engine, style calculation or layout; no
new graphical output is asserted. Existing native guest captures
remain required and the eventual actual webpage screenshot remains open.

### Actual native CSS longhand cascade winner/rollback (#333)

The restricted ordinary-rule host stages the actual pinned Rust cascade
priority module and the original pipeline `longhand_below`, `rolled_back`
and `is_revert` implementation byte-for-byte. Six additional original
source digests and all generated closure members are verified; negative
original/generated tamper fixtures fail closed. Real parsed HTML elements,
real selectors and typed parser declaration entries feed the original
winner algorithm. A separate native entropy gate refuses before parsing.

The finite fixture supplies stylesheet/layer ranks for normal document
rules; it does not yet build the full retained rule index or consume
`@layer` syntax, inline styles, custom property environments, pseudo
elements, logical property counterparts or dynamic/shadow state. Eleven
actual guest cases cover selector eligibility, specificity and source
order, normal and important origins, layer precedence reversal,
revert/revert-layer/revert-rule and absence of a winning value. This is
the native longhand selection boundary, not computed style, layout or
rendering. Existing guest screenshots remain required; this change
adds no standalone visual output.

### Native length computation from actual cascade winners (#336)

The same restricted ordinary-rule host hands the selected typed Length
declaration directly to the pinned LibWeb CSS parser's original
`style_compute::absolutize_length` (no additional source overlay or
substitute computation). Seventeen native assertions cover absolute
and relative lengths, explicit font, viewport and container metrics,
writing direction, zoom, changed and dependency flags, and unavailable
container basis remaining unresolved. The native smoke checks a
distinct completion marker, also checking entropy refusal.

All contexts are explicit fixture inputs, not calculated from retained
style records, real selected fonts or layout boxes. Inheritance and the complete
computed-style/group pipeline remain outside this slice. No graphical output is asserted; existing actual
guest screenshots are still mandatory.

The calculation successor within #336 passes actual selected typed
`Calculated` values through the pinned upstream
`absolutize_calculation_value` and
`resolve_calculated_length_percentage_with_context` functions, not a
second arithmetic evaluator. The guest verifies collapse of mixed
absolute/font lengths, preservation of a mixed percentage expression
at computed-value time and different used results at two explicit box
bases, min/max/clamp, container-context failure and success, and parser
refusal of incompatible units. The percentage basis and font/viewport
metrics are fixture inputs rather than layout-derived values. A
distinct mandatory native smoke marker covers both entropy lanes.

### Native color resolution from actual cascade winners (#337)

The actual pinned CSS parser's original `color_resolution::to_color`
now consumes selected declaration values produced by real DOM matching
and cascade, including distinct element winners and the actual
foreground value as the context for `currentColor`. Seventeen seeded
guest assertions cover opaque and alpha colors, named and hex colors,
RGB/HSL/color(srgb), color-mix, transparency, light/dark system colors
and light-dark(), malformed declaration refusal, and separate
foreground/background resolution. The native fixture requires secure
entropy before parsing, and both entropy lanes have an explicit smoke
marker.

The scheme is an explicit test input; style inheritance and retained
computed groups have not been implemented by this fixture. The same #337 paint
fixture asserts actual native paint, but placement is supplied
explicitly; no document layout is claimed.

### Computed box model paint (#349)

Actual cascaded margin, border-width, padding, width and height
longhands (including a `calc()` padding resolved against explicit font
metrics, and specificity deciding margin-left) now derive the painted
geometry of a single block box: margin offset, per-side border widths
and colors, padding box and content size, painted through the pinned
LibCompositing replay into native Skia and verified pixel-for-pixel in
the seeded guest, with a seeded-only `css-box-model-paint` capture.
Longhands only: no shorthand expansion, margin collapsing, auto sizing,
retained layout tree or document layout is claimed.


### Native layout geometry and replaced-object sizing (#341)

Stage the actual pinned original layout geometry methods (Frame,
AvailableSize, containing-block constraints and writing-direction
queries), complete original replaced-object default sizing algorithm,
and exact NaturalSize/OptionalCssPixels declarations. The original
LibCompositing CSS pixel types and generated CSS keyword codes are
reused. Verify each original source and generated closure against the
pin; modified source and modified generation are rejected. Native
parsed HTML image elements and real computed width/height/writing-mode/
direction/color winners enter the original sizing/frame algorithms.
The fixture independently asserts five physical placements and real
object sizing fallback/aspect-ratio cases, then actual LibCompositing
replay/SkCanvas paints three transformed rectangles. Separate native
PNG decode checks every pixel plus untouched stride padding; seeded
PR Artifacts adds css-layout-primitives, unseeded must decline.
Natural dimensions and containing-block offsets are explicit fixture
inputs, not image decoding, BFC placement, retained layout trees or
full rendered page. No alternate IPC is introduced.


### Retained computed sizing values (#344)

The pinned upstream `ComputedSize`, `SizingValues`, handle retain/clone/drop
and lazy inline/fallback length-percentage readers now execute over six
actual typed cascade winners, after the original sheets and source values
are dropped. Exact source digests and generated ranges are checked against
the fork pin. A bounded fixture admission rejects unresolved anchor/relative
and container inputs rather than supplying fake facts. Absolute lengths,
percentages with and without inline storage, a computed deferred mixed
calculation at two independently provided bases, fit-content and keyword
forms exercise the original representation, equality and lifetime. The
previous replaced-object layout fixture now reads its computed width and
auto height through these retained values; its real guest PNG remains
unchanged. No
full group sharing/publication engine or LayoutNodeArena is implemented by
this dependency. It is nonvisual; retained prior screenshots remain
mandatory and the full rendered page still requires actual document
layout and compositor integration.


### Native sizing group publication (#348)

The original pinned allocation header, typed payload layout, trailing
retained-value slot, reference count operations, clone/release, actual
`build_sizing_group` and `share_or_publish_group_payload` now run for the
sizing group. Only that group's type dispatch is admitted. The selected
one-slot constant comes from the original typed-slot initialization;
the fixture also runs the original `home` and `maps_in_every_flow` over
the actual generated style group masks and property metadata and checks
all six physical typed field offsets. Atomic header initialization writes
a constructed AtomicUsize into uninitialised allocation storage, preserving
the upstream ABI rather than creating a reference to uninitialised bytes.
An actual owned initial payload and actual computed cascade winner handles
exercise default/parent sharing, clone/patch, refcounts and final release
of a real style value (with a separate arc witness). The replaced sizing
fixture now reads from the actual published group after its input handles
are dropped. No complete StyleGroups set, group value cache/untold
typed-value publication, anonymous or inherited style logic, full DOM
tree, or formatting context is claimed. This slice is nonvisual; the
preceding real CSS-paint and layout images remain mandatory and unchanged.

### Retained layout-column generations (#351)

The actual pinned LibWeb `cow_column.rs` is staged byte-for-byte
and compiled with the existing upstream LibWeb CSS parser heap-size
implementation and LibCompositing `NodeSlotId`. Native seeded guest
rows carry actual parsed DOM identities and retained computed CSS
sizing values. The regression asserts sparse/default chunks,
multi-group growth, unchanged writes, published and forked generation
isolation, generation-tagged slot reuse, default-chunk release and
heap-accounting deduplication; retained values remain readable after
the live columns and source references are dropped. Slot placement
and reuse are fixture inputs, not a full arena or document layout.
No IPC or visual changes; the existing screenshot suite is preserved.

### Forked layout rows and dirty shape chunks (#353)

Stage the byte-identical pinned LibWeb `fork_vec.rs`, which uses
the genuine LibCompositing FastMap reexport and AK allocation helper,
and the exact independent `ShapeCell`/`ShapeWrites` range from
`layout/tree_shape.rs` (three private methods made crate-visible
only so the nested profile can test them without the full ShapeWriter).
Actual native fork log generations preserve prior copied segments and
rows with retained computed CSS sizing; the fixture crosses a
256-row segment, truncates, regrows, forks a fork, and releases the
owner while a fork remains readable. The original dirty chunk bitmap
tracking spans multiple words, drains each marked chunk exactly once,
preserves forked generations, and distinguishes identity/style/other
writes. Single-thread fixture exercises the original ownership protocol;
does not prove parallel layout passes, full arena or formatting context.
No visual changes; existing screenshot suite is preserved.

## Update (#184): pinned LibCore EventLoop over waitread

Pinned upstream `Core::EventLoop`, `EventLoopImplementationUnix`,
`ThreadEventQueue`, `EventReceiver`, `Timer` and `Notifier` build
and run in the aarch64 guest (akhello, seeded and unseeded lanes),
polling through `Core::System::poll` in libcore_shim over the
native waitread syscall. Timers (single-shot, repeating,
cancelled, `Duration::max()`), deferred invocation (including
cross-thread through `WeakEventLoopReference`, waking the loop
through its wake pipe), and Read notifiers on pipes are proven
there, data told from EOF by reading. What does not work, exactly:

- Write readiness: `System::poll` refuses POLLOUT ENOSYS before
  waiting (r9 has no write-readiness primitive, and a helper proc
  cannot probe writability without writing into the owner's
  stream), so Write/HangUp/Error notifiers must not be
  registered — upstream treats a poll error as fatal and the
  loop aborts. HangUp/Error are also never reported distinctly
  for Read notifiers: waitread readiness includes EOF/error and
  is reported as POLLIN, told apart by reading, because telling
  them apart in poll would mean consuming the owner's bytes.
- Read notifiers only work on waitread-supported descriptors
  (pipes, /net TCP/UDP data, TCP listen). A regular file, console,
  mounted 9P file or write-only descriptor fails the whole poll
  (ENOSYS/EBADF) and upstream aborts; those devices need their
  own readiness contracts first. A closed descriptor is POLLNVAL
  and excluded, as POSIX requires — every entry, duplicates and
  events=0 included, in one snapshot with the ready entries.
  The owner must read bounded amounts after an activation on a
  blocking descriptor: /net descriptors have no nonblocking
  mode yet, so reading past what is queued blocks the loop
  (a pipe can be made nonblocking, below).
- Signals: `EventLoop::register_signal` has no source — Plan 9
  notes are not delivered to a user handler — so the shim's
  `signal()` aborts with the reason rather than register a
  handler that silently never fires (upstream ignores signal()'s
  return). `register_process` is upstream's default
  VERIFY_NOT_REACHED in the Unix manager; process-exit handlers
  need a wait/await file contract, not a helper-proc poll.
- `System::pipe2` honours O_NONBLOCK on both ends (kernel
  ONONBLOCK channel flag; empty read and full write are
  EAGAIN), which upstream's `wake()` requires: it drops EAGAIN
  when a wake is already pending, so wake saturation — same
  thread before `exec()`, inside a callback, or a cross-thread
  producer against loop teardown — coalesces in the pipe
  itself instead of deadlocking. O_CLOEXEC is honoured
  atomically at creation on both ends (#364): the flags go
  to the kernel as the PIPEMODE creation mode, which sets
  OCEXEC (and ONONBLOCK) on both channels before publishing
  either descriptor in the fd group, so no sibling sharing
  that group can observe or exec with an unflagged end;
  exec closes the marked ends while plain ends survive
  (cabismoke pipe-cloexec-check). F_SETFD toggles the
  channel's OCEXEC through fdctl after creation; dup
  aliases share the flag, where POSIX FD_CLOEXEC is per
  descriptor. Both ends remain bidirectional Plan 9 pipe
  channels. Other flags are EINVAL.
- Fork: `EventLoopManagerUnix::did_fork` cannot complete —
  dup2 of the close-on-exec wake pipe is ENOSYS in r9-cabi
  (F_SETFD itself now works, #364) — so an event loop carried across a
  fork-without-exec is unsupported; exec a fresh program (its
  ThreadData and wake pipe are its own) instead.
- `pthread_rwlock` (new, for AK::RWLock) is reader-preference:
  a writer can starve under a continuous reader stream.
  Process-shared locks are ENOSYS. A read lock by the writer, or
  a recursive write, fails EDEADLK; unlocking a read hold one
  does not own is undefined, as with a NORMAL mutex.
- One event loop per thread, as upstream; per-thread ThreadData
  (wake pipe, timer/notifier registry) lives for the thread's
  lifetime, so its two descriptors are held until thread exit.
  `quit()` from another thread still needs `wake()` beside it,
  exactly as upstream.
### Principal box generation and tree-plan display facts (#358)

This profile selects the original pinned NodeKind/NodeFlag declarations,
ElementBoxKind and element construction facts, original CSS display_of,
tree builder box-kind and used-display rules, node classification and
construction flags, and original tree-plan box facts. Native regression
feeds actual parsed DOM and cascaded retained display values (including
multi-keyword display); checks box suppression, inline/block/flow-root,
flex/grid, list/table classifications, and original fieldset, legend,
replaced-element, native-control appearance, and line-break adjustments.
The DOM element's kind and construction facts are supplied by the
bounded fixture, not the full style mirror; no tree mutation or layout
arena is claimed. No formatting-context algorithm runs here. No new IPC
or visual result; the real prior guest PNG baselines remain mandatory.


### Retained surround group (#360)

The pinned Rust layout-side `ComputedLengthPercentageOrAuto`, `ComputedLengthBox`,
`SurroundValues`, allocation/share/clone/release and
`rust_build_surround_group` plus the original typed-longhand offset table
and lazy readers now run in the restricted native profile. The genuine
builder receives actual physical cascade winners for inset, margin and
padding, including auto, negative margin, percentage and absolutized calc;
layout queries use two different bases after the source values and
original group have dropped. Native tests verify parent/default sharing,
separate clone and final handle release. No anchor or named-position
input is admitted by the fixture; the upstream builder is retained, not
replaced. This is a dependency of style-record/row publication, not
a complete StyleGroups mirror, formatting context or a new visual output.
Existing guest screenshot regressions remain unchanged.

### Retained box group (#363)

The real pinned `BoxValues`, `ComputedVerticalAlign`, `ComputedAspectRatio`,
`ComputedContainIntrinsicSize`, the original initial constructor and
`rust_build_box_group` run through original payload publication and ownership.
Unlike SIZING/SURROUND, BOX has 21 trailing retained value slots at this pin.
The projection of original GroupValueLayout slot assignment uses the original
physical-alias mapping, group home, generated bit-field codes and exact
typed/handle longhand membership; no other groups' offsets are fabricated.
The upstream C++ full payload materializer is not staged: the trusted fixture
supplies native cascaded display and column-width with all other values coming
from the original initial constructor. It asserts inline-grid, a 42px column
width, parent/default sharing, an independent clone, full slot allocation and
retained trailing column-width value clone/release after source values drop.
No full StyleGroups/NodeData, tree arena, formatting context or new visual
output; existing guest screenshots remain required. No new IPC.

### Inherited and reset style bit words (#368)

Original pinned InheritedBits, ResetBits, InheritedSetValues and StyleBits
and the upstream impl_bit_word, initial words, flow/zoom readers, with/value,
and of_values logic run natively using the actual parser StyleBitField metadata.
The fixture supplies 24 admitted keyword winners from a real parsed-DOM
cascade; the values are suitable for packing, not a general computed-value
or parent inheritance engine. It asserts the raw two-word bit layout and
generated codes for all fields, every admitted enum code's update/readback
and unrelated-field/word preservation, initial fallback for missing inputs,
and flow/zoom with retained input dropped. Inheritance down the DOM (#366)
and cross-property computed-value resolution remain separate. No complete
StyleGroups/NodeData/formatting context, IPC change or new visual output.
Existing real guest screenshots remain required.

### Retained flex and alignment group (#370)

The genuine pinned Rust AlignmentValues, ComputedFlexBasis, ComputedGap,
initial values, alignment position/baseline/overflow helpers and
rust_build_alignment_group run through original group allocation and ownership.
The original group-slot projection accounts for 19 trailing retained slots
at this pin. The native fixture supplies 19 actual cascade inputs including
legacy flex fields, numeric flex factors and order, percent basis, normal
and calculated gaps, safe/unsafe and last-baseline fallback alignment.
It verifies the original builder returns null for an invalid direction,
parent sharing, independent clone, retained lazy readback after inputs
drop at two containing bases, plus content basis and final gap handle release.
This is the upstream baseline fallback, not actual baseline layout; cross
property computation and full group-set/materializer/layout remain separate.
The trailing slots are allocated, not populated by the complete materializer.
No new IPC or rendered webpage; existing actual guest screenshots required.

### Inherited computed values down the parsed DOM (#366)

The genuine pinned `LonghandDecision` / `longhand_decision` and
`value_is_initial_or_unset` ranges from LibWeb Rust `style_compute.rs`
(already digest-pinned for the display range) are staged byte-for-byte
apart from visibility and one property-metadata path, alongside the
parser crate's original inherited-property range, initial-value table and
absolute-length admission. Real parsed-DOM ancestors and real cascade
winners feed a restricted host that supplies only the parent value the
full style engine's snapshot would: ancestor-declared color, font-size,
visibility, direction and writing-mode reach nested descendants, a
descendant winner overrides, `inherit`/`initial`/`unset` and
`color: currentColor` follow the upstream decision (including `inherit`
of non-inherited width/margin and root `inherit` falling back to
initial), and non-inherited width/margin do not leak. Explicit colors are
admitted only in genuinely context-independent forms (upstream
`value_depends_on_current_color` / `value_depends_on_color_scheme` must
both be false, on top of resolving with no context): `to_color` against an
empty input is not used as an admission oracle, since pinned upstream
defaults absent currentColor to black and absent scheme to light, so
nested currentColor (e.g. in color-mix), system colors and light-dark()
are refused until a real scheme/currentColor context is supplied; bare
`color: currentColor` alone is admitted, via the genuine decision's
inheritance. Admitted absolute lengths are normalized to px through the
original `absolute_length_to_px` (1in = 96px) before publication, so
inheritance carries computed px, not the specified unit. Admission fails
closed for `var()`, font-relative/percentage/calc font sizes, container
units and properties outside the admitted longhand set; descendants
inheriting a refused value are refused rather than reset to initial,
while their own winners still resolve. This is not the full
StyleGroups/NodeData style engine: no logical-alias pairing, zoom,
animation/highlight inheritance, custom-property environment, font
selection or layout tree is claimed, and initial values such as
`font-size: medium` are carried as the upstream table's values for the
later font machinery, not resolved here. No new IPC or visual output;
existing guest PNG captures remain mandatory and unchanged.

### Native retained border and background visual groups (#374)

Original pinned StyleColor, ComputedBorderSide, BorderLayoutFacts, BorderValues
and BackgroundValues, initial constructors, clone/equality, and the original
border layout-input comparison run through the original group allocation,
sharing, cloning and release. The restricted fixture supplies actual cascade
winners for explicit px solid/dashed border facts, context-independent color
and lazy currentColor, radius and retained background repeat/size; it is not
the C++ full payload materializer. It asserts the original repr(C) prefix
offsets, paint-only color changes preserving layout equality but width or
line-style changes breaking it, two currentColor resolutions, and retained
clone/readback/final release. The original slot projection gives 26 border
and one background trailing slots; all nine original background payload
handle offsets are staged and checked against the live actual group.
Trailing slots are allocated, not full materializer-populated. No general
image loading/painting, layout tree, new visual output or IPC; existing
actual guest screenshots remain mandatory.


### Native retained inherited list/table and UI groups (#377)

The original pinned InheritedListTableValues and InheritedUIValues, their
initial constructors, Clone/PartialEq, UI layout-input comparison, and
the original retained cursor-list macro run through native group
allocation/share/clone/release. The fixture supplies twelve actual parsed
DOM cascade winners: named counter style, none list image/quotes, absolute
two-axis px border spacing, ruby enums, lazy currentColor caret, absolute
accent color, predefined cursor and UI enums. Initial/parent group sharing,
changed child separation, independent clone/readback, named counter-style
handle lifetime through source release/final drop, cursor-list deep-copy
ownership, paint-only accent comparison and layout-affecting image-rendering
comparison are exercised. Original inherited-property metadata and trailing
slot projection (six list/table, eight UI), raw CSSPixels spacing and live
repr(C) field offsets are asserted. This tests typed payload publication,
not the general C++ materializer, actual DOM inheritance of every group,
counter-style/image/cursor resolution, system color/scrollbar resolution,
full StyleGroups assembly or layout. The existing guest pixel artifacts
remain mandatory; no new visual output or IPC.


### Native retained content and anchor groups (#379)

The genuine pinned ContentValues and AnchorValues, initial constructors,
derived clone/equality, retained position-area/fallback list macros and
original allocation/share/clone/release dispatch now run natively. The
digest-checked table_group_builder materialization ranges fill content
handles and lower anchor names/scope, named/auto position-anchor,
canonical two-axis position areas, name+tactic and area try fallbacks,
try order and visibility flags. The only adaptation is a bounded lookup
of real parsed-DOM cascade winners and the publication wrapper (the full
LonghandSource/GroupBuilder arena is not yet staged). The original
generated_content_facts reader and pinned list-item counter-name constant
identify definitions by each of increment/reset/set, references in visual
content and alternative text, and absence for unrelated counters/plain
text. Native assertions cover original four/seven trailing slot counts,
non-inherited metadata, content prefix offsets, default and equal-group
sharing, distinct changed groups, cloned retained content final-release,
nested anchor list deep clone and readback after input/source release.
Actual counter numbering, generated pseudo-element insertion, anchor
resolution/placement, full style-group assembly, page layout and painting
remain outstanding. No new IPC or visual output; existing actual guest
screenshots remain mandatory.

### Native retained text-reset and mask groups (#383)

The pinned Rust TextResetValues and MaskValues types, initial constructors,
retained decoration list, clone/equality and shared payload allocation/release
run natively. The original table_group_builder text-reset lowering (including
its color helper), complete text-reset publication helper and mask handle
assignments are staged from digest-pinned source; only the fixture's complete
longhand lookup and mask publication wrapper are adapted. Actual parsed DOM/CSS
cascade winners exercise decoration lines, auto/from-font/length thickness,
lazy currentColor and white-space-trim, plus the canonical mask longhands and
all 16 original handle offsets. Both groups use the original paint-only
layout-input equality; changes produce distinct groups without changing layout
inputs. The fixture asserts exact trailing slots, default and equal sharing,
deep list cloning, retained source lifetime and final release. This is not
actual decoration, mask painting, white-space trimming, hit testing, full
StyleGroups assembly or page layout. No new visual output or IPC; actual
guest screenshot artifacts remain required.

### Native retained misc-layout group (#376)

Original pinned MiscLayoutValues, ComputedOverflowClipMargin and
ComputedGapRules, the initial constructor, clone/equality and the original
layout-input comparison (outline/column-rule color, gap rules and rule
overlap paint-only) run through the original group allocation, sharing,
cloning and release. The restricted fixture supplies actual cascade
winners for admitted keyword, explicit px, context-independent color and
lazy currentColor facts, appearance compat normalization (checkbox
computed, auto appearance), object-position edge split, overflow-clip
margin, retained shape-outside/shape-margin and column/row gap-rule
handles; it is not the C++ full payload materializer. It asserts initial
and parent sharing, paint-only changes preserving layout equality but an
outline-width change breaking it, and retained clone/readback/final
release after source values drop. Trailing slots from the original slot
projection are allocated, not full materializer-populated. No general
fragmentation, multicol, shape layout, painting, layout tree, new visual
output or IPC; existing actual guest screenshots remain mandatory.


### Native retained SVG reset and misc interaction groups (#385)

Stage the pinned Rust SVGResetValues and MiscInteractionValues types,
initial constructors, clone/equality and retained will-change property list.
The original SVG reset field-lowering body, wrapped opacity and keyword
readers and original misc interaction compound-value lowering and
assignments run on the admitted fixture longhands. The six enum mappings
are projected directly from the pinned generic builder descriptors. The
fixture supplies explicit trusted implicit-animation hints rather than
pretending that an animated overlay has run. Actual parsed CSS cascade
winners cover SVG geometry, path, radii, currentColor and absolute color,
opacity and baseline; physical scroll margin/padding, asymmetric and
single-value scroll snap, gutter, view-transition name and will-change
and overscroll. The exact 8/21 trailing slots and all six original SVG handle offsets
are checked. The restricted interaction profile refuses noninitial
touch-action and named view-transition classes; an actual noninitial
touch-action cascade winner is rejected. Original group allocation/share/clone/release and
layout-input comparison distinguish paint-only implicit hints from
layout-affecting hints. The complete generic builder, full trailing slot
materialization, view-transition class/touch-action runtime, SVG layout
or painting, animation, actual scroll/input behavior, and a rendered page
remain outside scope. No new IPC or visual output; existing real guest PNG
artifacts remain mandatory.


### Native retained inherited SVG and text groups (#387)

The pinned original InheritedSVGValues and InheritedTextValues, their
nested paint, dash, shadow and text types, initial constructors, layout
comparison and retained ownership run in the native guest. The original
specialized group-compound lowering and helpers are extracted by exact
digest-pinned ranges, with the original generic descriptor field
mappings projected to the typed fixture. Parsed cascade winners exercise
URL paint with currentColor fallback, absolute paint, marker handles,
numeric/length/percentage dashes, one- and two-keyword paint order,
resolved opacity, text shadows and color, text edge/underline/indent,
font-size-relative spacing, autospace, numeric and length tab-size.
The restricted fixture accepts explicit font size, not invented glyph
metrics: it rejects spacing requiring unprovided metrics or missing
length context. The native fixture checks 18/22 trailing slots, all
eight exact handle offsets, default/parent sharing, unequal layout
inputs, paint-only comparison, deep cloning and final retained release.
Font selection, general cascade normalization, full StyleGroups and
trailing-value assembly, formatting/SVG painting and page rendering
are not implemented by this fixture. No new IPC or visual surface;
existing actual native guest screenshot artifacts remain mandatory.


### Native retained effects and animation groups (#391)

Stage the pinned original EffectsValues and AnimationValues, their
initial values, retained filter and shadow lists, payload layout equality,
allocator/share/clone/release, and original compound lowerers. The three
generic effects field mappings are projected directly from the pinned
descriptors; all animation and transition handle assignments and the
single-zero-time fact use original code. The native fixture consumes
parsed cascade winners for blur, drop-shadow with resolved currentColor,
hue-rotate, brightness, retained URL, backdrop grayscale, box shadows
including inset and lazy currentColor, clip rectangle, opacity, blend
and isolation, animation names/timing/ranges/timelines and transition
lists. An unresolved font-relative blur is refused before lowering.
It asserts 0/23 original trailing slots, all seven effects handle
offsets, equal default/parent sharing, paint-only opacity comparison,
unequal layout inputs, deep filter/shadow list copies, canonical retained
fields, single-zero versus multiple-zero transitions and final release.
The fixture does not execute filters, animation timelines, transitions,
full StyleGroups assembly or page layout/paint. No new visual surface
or IPC; existing native PR screenshot artifacts remain mandatory.


### Native retained transform group (#392)

Stage the pinned original TransformValues, ComputedResolvedTransform,
retained list/initial values, original transform functions, matrix math
using LibGfx trigonometry, original per-axis lowering and three generic
descriptor enum mappings. The native fixture consumes actual parsed
cascade winners for individual translate/rotate/scale followed by the
transform list in original order, box-relative percentage translation
retained rather than resolved against an imaginary box, 3D translation,
matrix row ordering, rotate/skew and subpixel perspective clamp, origin,
perspective and motion-path handles. The restricted caller invokes the
original no-box resolution predicate and rejects an unresolved em
translation, allowing direct percentage axes to remain retained. Tests
cover the 15 original trailing slots, default/parent sharing, unequal
layout inputs, deep transform-list copy and final retained release.
No complete transformation accumulation against actual layout geometry,
motion-path execution, full StyleGroups assembly, new visual surface or
page rendering; existing native screenshot artifacts remain required.


### Native retained grid group and track arena (#393, #394)

Stage the pinned original GridValues and indexed track/name/area/placement
types, allocation, sharing, clone/release, the original complete grid
builder and placement-copy remapping. Parsed authored cascade winners
exercise named explicit lines with interned identity, fixed px/flex,
minmax, fixed and auto-fill repeats, auto tracks, named areas with original
implicit names and zero-based half-open bounds, line/span/negative
placements and subgrid with preserved line names. The native fixture
checks ten original trailing slots, all canonical retained handles,
default/parent sharing, deep arena clone, name remap and final release.
The original pinned all-initial shortcut omitted fit-tolerance (#394):
native baseline reproduced a fit-tolerance-only noninitial value
incorrectly sharing default. The digest-checked extraction explicitly
adds FIT_TOLERANCE to that exact nine-entry list; the modified native
regression requires a distinct payload retaining the authored value,
while all ten genuinely initial values share default.
No actual grid layout/track sizing algorithm, full StyleGroups assembly,
new visual output or page rendering; existing native screenshot
artifacts remain required.


### Native layout-axis equations, margin collapse and box alignment (#396)

Stage the digest-pinned upstream absolute positioning AxisEquation and
CollapsedMargins arithmetic, the original box alignment keyword/overflow
and fixed-point share distribution algorithms, and four original
alignment tests in the guest. Only direct scalar view getters are
projected onto the actual retained AlignmentValues payload, checked
against the pinned upstream accessor declarations. Drive the native
positioning and margin-collapse algorithms with real parsed/cascaded
SurroundValues, including percentage, auto and negative margins,
padding, static-position fallback, both-autos overflow and overconstraint.
The alignment fixture reads genuine published values, including the
initial child/parent auto fallback and reversed start, safe overflow and
rounding remainder. Both seeded and rejected-unseeded outcomes are
mandatory native smoke markers. No full fragment/formatting-context run,
computed style integration, anchor resolution, font selection or new
page screenshot is claimed; earlier pixel fixtures remain mandatory.


### Native font type closure and complete computed longhand places (#395, #321)

Compile pinned LibGfx Font, FrozenFontListRef, Typeface, face, HarfBuzz,
metrics, cascade and shaping modules. Native FontData is immutable owned
bytes in the trusted fontsrv process, not LibCore anonymous shared memory
or a host-font/file-transfer transport. Original WOFF/SFNT and face
construction remain, with the existing 10 MiB output cap. The actual
FiraCode font fixture in fontsrv verifies real 12pt/18pt ascent, descent,
x-/cap-height and zero advance against the pinned SFNT tables, same
request cache identity, independent size, original frozen cascade
retention and final release. The seeded run is mandatory; unseeded
construction refuses before using the random-dependent font code.
Process-local identity, observer and recent-font queue preserve the
original RustProcessState ownership contract. The C++ rasterizer-data
destructor remains original. No native CoreText/platform font discovery,
new font IPC, webfont admission or client-side parsing is introduced.

The original complete GroupValueLayout and LonghandPlace, including the
actual FontValues type representation, now supply the retained group
allocation counts and value lookups. The original exhaustive upstream
longhand-placement test runs in native seeded QEMU. It checks allocation
counts, 68 original retained handle offsets, the typed fields, bit
ownership and read masks across all 22 groups; actual typed sizing
values are read back through the original value_at method. The
fit-content argument is correctly projected by the typed payload. The
subsequent native GroupValuesWriter now publishes its complete function
into TYPED_VALUES_SLOT and builds real shared StyleGroups records, including
custom-property and rare facts. This still does not publish browser
FontValues: a real, private JetStream 9P-facing font resource contract is
needed before the browser uses font-backed style. No full page render
or new visual output; all existing screenshots remain required.


### Descriptor-driven static group build (#395)

The pinned original general descriptor table, scratch allocation,
GroupFieldPoke and GroupBuilder are compiled with the real native
GroupValues-backed LonghandSource. Its per-group read guards use the
original GroupValueLayout; the host ViewLonghands/AnimatedOverlay variant
is not staged. The actual effects builder reads retained normalized CSS
from GroupValuesWriter, uses the canonical descriptors and fills complex
filter/shadow/clip values using the same original lowerers as the prior
fixture. The native payload now drives its ownership/paint-value
assertions; the earlier direct fixture supplies only parity evidence.
Both distinct value sets and parent reuse are tested. Other general
descriptor paths, the static full-style drive, computed font authority
and sampled animations remain follow-ups. This is not page rendering.

### Native retained content, mask and background builders (#395)

The original descriptor-driven content, mask and background builders now
consume real GroupValues through the native masked LonghandSource. Tests
exercise the constraint-only default content path, specialized retained
content and mask fields, repeated background-layer clip selection and all ten
background handles, with parent sharing and reference lifetimes. The
content and mask native payloads enter the existing ownership/offset
assertions. The original descriptor table and builder are retained rather
than translated into new matching or layout code. Actual generated-content
boxes, image load and layer paint, the other descriptor groups and full
computed style/formatting context remain separate gaps.

### Native inherited SVG and text descriptor builders (#395)

Retain the complete original specialized group builders and descriptor
field handling. The actual GroupValuesWriter backed read masks feed
canonical parsed SVG and text longhands, including currentColor, fallback
URL paint, dash lists, marker ownership, spacing and text shadows. Native
tests compare two value sets against the previous direct fixture path,
assert parent sharing and deep ownership, and use the new native payload
in the existing downstream assertions. Text accepts only admitted
font-size-relative/absolute spacing; glyph-relative lengths still require
the real font authority and are rejected before building. Full SVG and
text layout/paint, general style compute and remaining groups are gaps.

### Native list/table, anchor and animation descriptor groups (#395)

The pinned specialized builders read the complete canonical parsed
longhands from actual GroupValuesWriter and its original read mask.
Native tests compare list/table spacing and retained counter/quote data,
anchor name/scope/fallback/visibility (named and auto), and all animation
and timeline fields including the single-zero transition fact against the
previous fixture projection. The actual published payloads drive existing
ownership and layout-input assertions. No counter or anchor positioning
layout or sampled animation is implemented by this slice.
