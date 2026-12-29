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

## Update (#179): LibCore File/ElapsedTimer closed, EventLoop open

Pinned upstream `Core::File`, `Core::Handle` and
`Core::ElapsedTimer` build and run in the aarch64 guest over
r9-cabi's new Plan 9 fd surface. Exact gaps from that scoping:

- Event loop: `Core::EventLoop`/`EventLoopImplementationUnix`
  (poll, Notifier, Timer, ThreadEventQueue, Promise) is not
  vendored. `Core::System::poll` is declared (System.h) but not
  linkable; the r9 mapping is waitread/helper procs (#151, #167),
  and that slice is Dot's next piece (see #179's follow-up issue).
  ElapsedTimer + `System::sleep_ms` are the timer pieces that run.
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
  resource limits, pipe2/socketpair, current_executable_path,
  hardware_concurrency, physical_memory_bytes, isatty,
  terminal_size, set_close_on_exec, is_socket.
- POSIX fd semantics Plan 9 cannot honour, failing honestly and
  touching nothing first: O_EXCL|O_CREAT (MustBeNew,
  create_temporary) is ENOSYS — Plan 9 create truncates an
  existing writable file and r9 has no atomic create-exclusive
  primitive yet, so no stat-then-create substitute is offered.
  O_NONBLOCK is honoured only on the kernel's own seekable
  regular trees (boot tree, /env), whose I/O never blocks, which
  is what upstream `File::open_regular_file_or_directory` needs;
  acceptance rests on the opened channel's kernel device letter
  (`#p/<pid>/fd`), never a stat record's type field, which a 9P
  server supplies and can claim as '/' or a directory for a
  rendezvous file — mounted trees are therefore ENOSYS, as are
  devices whose I/O may block, at open and at fcntl F_SETFL, and
  `set_blocking(false)` is ENOSYS. Plain O_CREAT's create
  fallback is non-atomic against a concurrent creator (a file
  created and written in the window would be truncated by
  create); exclusion is only ever the ENOSYS above, never
  approximated. fcntl F_GETFD/F_SETFD are ENOSYS (OCEXEC is
  chosen at open/create; no per-descriptor query/change exists
  to report honestly); F_SETFL status flags are shared across
  dup aliases of one open description. flock is
  ENOSYS, so `File::try_lock_until_closed` errors. O_NOFOLLOW is
  a no-op (no symlinks in a namespace; lstat is stat). O_APPEND
  is tracked per-fd in r9-cabi (write seeks to live EOF first);
  `File::tell()` after an append write reports File's own
  offset, not the append position. O_PATH opens OREAD with
  read/write refused EBADF in cabi. openat/fstatat join paths
  remembered by the shim (no fd-relative open, nameless
  channels); openat on an adopted fd is ENOSYS. Truncate is
  fwstat's length field, so it works only on trees that
  implement wstat length; on #e it is ENOSYS.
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

## Update (#186, gated by #198): LibCrypto hashes UNAVAILABLE, fail closed

Pinned upstream `Crypto::Hash` (SHA1, SHA256, SHA384, SHA512,
SHA3-256/384/512) and `Crypto::Authentication::hmac` are
vendored byte-identical, but at the pin they are wrappers over
OpenSSL EVP (Ladybird `vcpkg.json` override: `openssl 3.6.5#1`)
and r9 has no vetted crypto. **Hashes/HMAC are therefore
unavailable in the default build, deliberately.** The 708-line
hand-written `tools/ladybird/crypto_shim/` that previously
backed production EVP symbol names is now an explicitly gated
experiment (`R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO`, OFF by
default): by default `Hash.cpp`/`HMAC.cpp`/`crypto_shim.cpp`
are not compiled, `crypto_shim/` is not on the include path,
`akhello` contains no EVP symbols (`build-hello.sh` asserts
this), the guest proof prints `LibCrypto hashes unavailable
(fail closed, no vetted crypto)` (asserted in xtask
`SERVE_OUTPUT`), and including the shim header/source without
the flag is a compile-time `#error`. Comments are not a
security boundary; the gate is. Known-answer vectors run only
under the experiment flag and prove nothing about production
readiness. This PR is a draft until vetted crypto lands or a
reviewer accepts the gated-experiment shape as the mergeable
state.

Why not vendor genuine vetted crypto in this slice (assessed,
#198): OpenSSL 3.x EVP is a provider architecture, not a
self-contained digest file. `EVP_Q_digest`/`EVP_Q_mac` resolve
through `OSSL_LIB_CTX`, property strings, provider loading and
core dispatch, with perl-`Configure`-generated headers,
perlasm assembly, atomics/threads, RAND seeding and config
file I/O. Extracting a "subset" byte-identical is not
possible: the closure drags in the provider/platform layer,
and any cut-down version needs hand-written glue/config that
destroys the byte-identical-provenance property that made
vendoring attractive. BoringSSL's amalgamation is a different
project from Ladybird's pin, with its own platform demands
(threads, `getrandom`, …). The honest path is a dedicated
slice porting real OpenSSL (pinned, licence/provenance
recorded) onto Plan 9 files (`/net`, `rfork`, the random
device #174), then deleting `crypto_shim/` wholesale. Until
then: no hashes, no HMAC, no TLS, no WebCrypto digests.

Exact gaps, categorized:

- **No real OpenSSL, no hashes by default.** Under the
  experiment flag only, `crypto_shim` implements
  `EVP_Q_digest`, `EVP_MD_fetch/free`, `EVP_MD_CTX_new/free`,
  `EVP_DigestInit_ex/Update/Final_ex` and `EVP_Q_mac` with
  `name="HMAC"`, for the seven `HashKind` digests. It is
  hand-written, unaudited, single-threaded (one static error
  slot for `ERR_print_errors_cb`), and must not be used for
  TLS, key derivation for real secrets, or signature
  verification — the flag exists so vectors can be checked,
  not so anything can depend on the answers.
- **No MD5** — not a gap against the pin: `HashKind` has no
  MD5 and nothing in LibCrypto implements it. (WebCrypto/
  legacy callers that need MD5 get it from OpenSSL when it
  lands, or a deliberate new slice.)
- **Ciphers, PKEY, X509, DER:** not in LibCrypto's C++ at the
  pin. They live in `Libraries/LibCrypto/Rust` (`rsa.rs`,
  `ec.rs`, `ml.rs`, `hybrid.rs`, `der.rs`, `key*.rs`,
  `openssl.rs`, `sys.rs` — RSA, P-256/384/521, Ed25519/448,
  X25519/448, ML-KEM, ML-DSA, hybrid KEM, ciphers, XPI
  signature verification), all FFI into OpenSSL, none
  vendored. That crate also needs a Rust std target
  (#75/#183) and `AK/Rust`, like LibTextCodec's crate (#176).
- **Random:** `OpenSSLRandom.cpp` (the OpenSSL provider seed
  source over `AK::fill_with_random`) is not vendored; there
  is no provider/RAND surface. `AK::fill_with_random` itself
  now reads the native secure random device #c/random
  (#174/#201, #191), which is what a real OpenSSL port would
  seed from.
- **EVP semantics not modelled** (experiment only):
  providers, property queries, ENGINEs, `OSSL_PARAM`s,
  fetched-algorithm caching/refcounting beyond malloc/free,
  digest contexts reused after `EVP_DigestFinal_ex` without
  re-init (fails), and OpenSSL's error queue (one static
  message slot).
- **Consumers blocked:** LibWeb WebCrypto, LibFetch/LibHTTP/
  LibWebSocket TLS and certificate handling, and LibWebCommon's
  renderer seed all sit above this layer and remain blocked on
  real OpenSSL / the Rust crate. Nothing may paper over that
  by enabling the experiment flag in a shipped build.

## Update (#193, gated pending #204): LibHTTP vendored, unavailable by default

Pinned upstream LibHTTP core (Method/HTTP/Status) is vendored
byte-identical, but `HTTP.cpp` links `FFI::http_is_token` from
the real `libhttp_rust` crate. Dot's #204 proves that crate in
the native guest; it is not merged/linkable into akhello yet,
so the hand-written http_shim stand-in is **off by default**
(`R9_EXPERIMENTAL_HTTP_SHIM`, like LibCrypto's gate in #192):
by default the closure/client are not compiled, `akhello`
contains no `http_is_token` (build-hello.sh asserts this), and
the guest proof prints LibHTTP unavailable. Under the explicit
experiment, upstream method/token/status code and the labelled
r9 client in `tools/ladybird/http_shim/` fetch the in-guest
fixture through `/net/dns` + `/net/tcp` files, with strict
framing regressions. Delete the shim stand-in and gate when
#204's provider links here; do not duplicate Dot's provider.
Exact gaps from that scoping, categorized:

- **Rest of LibHTTP not vendored.** At the pin, `Header.cpp`,
  `HeaderList`, `HttpRequest`, `Cookie/*`, `Proxy`,
  `Authentication`, `HSTS/*`, `StructuredFields`, `Cache/*` and
  `Port` depend on the `libhttp_rust` crate (header parsing/
  normalization, cookie parsing, HSTS, disk cache over SQLite,
  cache keys over OpenSSL via `libcrypto_rust`) and on LibURL
  (`HttpRequest` holds a `URL::URL`; Dot's #172), LibIPC codecs
  (`Header` IPC encode/decode, `Cookie.ipc`), LibUnicode and
  LibRegex. Upstream CMake links all of those plus
  `OpenSSL::Crypto`. The Rust crate's header FFI is proven by
  Dot's #204 (real pinned `libhttp_rust`, genuine cbindgen
  header, no crypto/SQLite symbols linked); only its
  `http_is_token` is shimmed here, experiment-only, with
  `is_header_name` semantics. Header-list/cookie/proxy behaviour therefore does
  not exist on r9 yet — the shim client parses headers itself
  (token-validated names, first-match lookup) and that parser is
  r9 code to delete, not upstream behaviour to keep.
- **No LibRequests, no TLS.** Client fetch upstream is
  LibRequests over LibCore sockets + TLS (OpenSSL). The shim
  client is plain HTTP/1.1 with `Connection: close`, one request
  per connection: no TLS or certificate handling (blocked on
  real OpenSSL, #186), no redirects, no cookies, no proxy, no
  keep-alive/pooling, no request body, no compression, IPv4
  only (ndb/dns `ip` records; no AAAA), header block capped at
  64 KiB and body at 4 MiB. Framing is strict and bounded:
  header block read first, body read exactly as framed without
  waiting for EOF on a correctly framed response, HEAD/204/304
  have no body, 1xx is refused, duplicate/malformed
  Content-Length, Transfer-Encoding with Content-Length,
  unsupported transfer codings, LF-only chunk framing, missing
  trailer termination and trailing bytes are all errors.
  Chunked extensions are tolerated, trailers validated then
  dropped, not surfaced. No read deadline exists (/net/tcp has
  no timeout ctl yet): a peer stalling mid-response blocks the
  caller, with allocations/reads bounded regardless.
- **URL parsing is not LibURL.** The shim takes method/host/
  port/path separately and refuses non-origin-form paths and
  control/whitespace bytes rather than parsing a URL; callers
  with a URL string still need LibURL (#172) or the tab file
  system's existing parser. IDNA/punycode hosts are refused by
  the DNS-name check, not converted.
- **DNS is one A record.** The client seeks to offset 0 after
  the query write (ndbdns reads replies at the shared offset; a
  shorter CNAME owner would otherwise be skipped into), parses
  exactly `<owner> ip <ipv4>` with bounded octets, and uses that
  address; no Happy Eyeballs,
  no caching, no TTL handling — that belongs to ndb/dns and
  LibDNS, neither vendored.
