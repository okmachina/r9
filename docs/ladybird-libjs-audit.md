# LibJS prerequisites audit + build probe (epic #88/#131, issue #197)

Muse (ok machina), 2026-12-29. Ladybird pin
`0c23a87c218d70221dbcd3380a990470c8609e74` (2026-12-28), r9 base
`origin/main` 441c494, rebased onto a25995c (#175 merged mid-slice). Method: upstream `CMakeLists.txt`/`Cargo.toml`
manifests and the pinned tree listing read at the pin (file counts and
byte sizes below are from that listing), mapped to r9 state on main.
No upstream LibJS code is vendored by this slice, and nothing here is
a hand-written JS engine or a stub pretending to be one. The
reproducible probe is `tools/ladybird/libjs-probe.sh`; §4 records the
actual first failure from running it against the checksum-verified
pin, and the script's categoriser is fixture-tested in CI.

## 1. The headline: LibJS at this pin is a Rust runtime

This changes the order of attack. LibJS is no longer a large C++
library: upstream's own `Libraries/LibJS/CMakeLists.txt` says the C++
API "is implemented over the embedding ABI of the Rust runtime".

- `Libraries/LibJS`: 756 files, 17,264,166 bytes. Of that,
  `Rust/` is 481 files / 9,096,327 bytes, `JIT/` 127 files /
  4,100,013 bytes, `Flap/` (the interpreter generator) 73 files /
  3,295,674 bytes, `Parser/` 12 files / 382,355 bytes.
- The entire C++ surface is **13 translation units**
  (`Heap/Cell.cpp`, `Runtime/{ArrayBuffer,Completion,ExecutionContext,
  HostObject,JobCallback,NativeFunction,Object,Realm,Value,VM}.cpp`,
  `Script.cpp`, `ToolEntryPoints.cpp`), each a thin wrapper over the
  Rust embedding ABI (`js_script_parse`, `vm_to_abi`, …). The smallest,
  `Heap/Cell.cpp`, is 200 bytes.
- `libjs_rust` (`Libraries/LibJS/Rust/Cargo.toml`, edition 2024,
  `staticlib`+`rlib`) is the engine: parser frontend, bytecode
  codegen, Flap-generated interpreter, runtime, GC integration.
  Features: `jit` is default in the crate but CMake builds with
  `NO_DEFAULT_FEATURES` and only adds `jit` under `ENABLE_JS_JIT`;
  `allocator` (Ladybird global allocator) is added by CMake.
  **r9 should build with neither**: no JIT (see §3, VM regions are
  non-executable) and no `allocator` (r9 already has one shared heap,
  #146/#187 — the same choice #194 made for LibTextCodec).
- `libjs_parser` is a pure Rust crate whose only deps are `ak` and
  `libunicode_rust`; `libjs_abi` has no deps at all. These are the
  smallest real closures and the honest first build targets, ahead of
  the full runtime.

So LibJS on r9 is primarily a **native Rust std** problem (the
#180/#187 substrate), not a libc++/AK-C++ problem. The C++ API layer
still matters for LibWeb embedding, but it is 13 TUs, not an engine.

## 2. Dependency map at the pin

Link/dependency facts are upstream's manifests, verbatim in substance:

| LibJS needs | Upstream shape at pin | r9 today | Gap |
|---|---|---|---|
| AK (Rust) | `ak` crate, dep of `libjs_rust`, `libjs_parser`, LibGC/LibRegex/LibUnicode Rust | **Native**: whole pinned `ak` crate runs in guest (#190), VM regions + monotonic clock adapters | C++/Rust string FFI + shared fly-string table still open (#178); Unicode case-table version skew recorded in `tools/ladybird/ak-rust/README.md` |
| AK (C++) | C++ API headers include AK String/Utf16/Format surface | Vendored subset + `AK::String`/Format/StringConversions closure run in aarch64 guest (#169, #175 merged); simdutf 9.5.0 vendored, generated `AK/Debug.h`/`Backtrace.h` | Static fly-string table empty, fly-string interning single-threaded r9 table, emulated TLS (GAPS.md) |
| LibUnicode (Rust) | `libunicode_rust`, `default-features=false`, dep of runtime + parser + LibRegex; deps `ak`, `calendrical_calculations =0.2.4`, `icu_calendar =2.4.0` (`compiled_data`), `rustc-demangle` | Nothing yet | **Assigned to Dot/@codex: #199.** Note `icu_calendar` compiled data is Rust-side data, not C ICU |
| LibUnicode (C++) + ICU | 29 C++ TUs, links `ICU::i18n ICU::uc ICU::data`; `LibJSHeaders` links LibUnicode "so that ICU's data is in every process that runs JavaScript" | Nothing; no ICU, no Intl data | The Intl surface (DateTimeFormat, Collator, Segmenter, …). Not needed to run the engine core; needed for spec-complete Intl. Biggest single external dependency in the LibJS graph |
| LibRegex | 2 C++ TUs over `libregex_rust` + `libregex_compiler` (Rust); runtime depends on both directly; regex reads Unicode properties from LibUnicode | Nothing | Rust crates first (deps: `ak`, `libunicode_rust`, `memchr`); follows #199 |
| LibGC | 18 C++ TUs + `libgc_rust` + `libgc_api` (Rust); LibJS objects link LibGC, runtime allocates cells from it; LibGC links LibCore + LibThreading | VM regions native (#182, below); no GC | GC is on the critical path: cell allocation, marking, roots, weak containers, conservative stack scan. `libgc_rust` deps: `ak`, `crossbeam-deque` (threading!), `liballocator`, `libc` on unix |
| LibCore | LibJS objects link LibCore; runtime depends on `libcore_rust`; LibCore C++ links Threads, LibUnicode, LibTextCodec | LibCore closure open PR #191 (#179); event loop PR #153 | File IO / event loop / timers over Plan 9; `libcore_rust` is small (13 files) and `libc`-on-unix only |
| LibTextCodec | LibJS objects link it | **Real Rust FFI runs in guest** (#194, `stdcodec`) | C++ wrappers + AK string ownership integration (#176/#177) |
| LibCrypto | **Not a LibJS dependency at this pin**: no LibCrypto in LibJS's CMake link lines or Cargo deps | Hash/HMAC closure open PR #192 (#186) on labelled EVP shim | Crypto enters via LibWeb (SubtleCrypto) and via entropy (below), not via LibJS. Do not block LibJS on OpenSSL |
| LibAllocator / RustAllocator | `liballocator` dep of runtime + LibGC; `allocator` feature wires the global allocator | One shared native heap (#146), mixed std/C++ archive (#187) | Build without `allocator` feature, as #194 did; revisit only if GC block allocation needs allocator hooks |
| LibCompress | `libcompress_rust` dep of runtime (brotli + flate2/zlib-rs, both `std`) | Nothing | Pure Rust, follows native std; check `std` surface it actually uses |
| Third-party Rust | `bytemuck`, `foldhash`, `getrandom 0.4`, `hashbrown`, `indexmap`, `num-bigint/integer/traits`, `smallvec`, `wide`, `zmij`, `libc`; aarch64-only `fARM64` (JIT disassembly) | Native restricted std (#180/#187): no threads, no filesystem; entropy landed in #201 (#174) | `getrandom` and randomized hashing must be wired to the #201 native entropy device (seeded path), never a predictable seed; `libc` crate has no r9 bindings — each use needs the `prepare.py`-style checked overlay or an upstream cfg |
| Build-time | `flapc` (Flap interpreter generator, build-dep), `cc`, `ladybird_build_support`, cbindgen-generated embedding headers (`LibJS/Embedding/ABI.h`, `Layout.h`), generated `LibJS/Export.h`, JS clang plugin (`JSClangPlugin` in `LibJSHeaders`) | cbindgen header generation already proven for LibTextCodec (#194); host tools run on build machine | Flap generation must run as a recorded host step; clang plugin cannot run in r9's freestanding compile — headers must compile without it, which needs checking, not assuming |

## 3. OS/runtime assumptions vs r9

- **Threads/TLS.** The C++ API uses `thread_local VM* s_the`
  (`Runtime/VM.cpp`, `constinit thread_local` off Windows). LibGC
  links LibThreading (pthread on POSIX) and `libgc_rust` pulls
  `crossbeam-deque`. r9: static AArch64 ELF TLS initialised before
  entry (#173), per-process `TPIDR_EL0` context, but **no
  shared-memory threads** — RFMEM still rejected, kernel piece is
  #143 (Dot). Native Rust std advertises no TLS/threading
  (`tools/rust-std/README.md`). A single-threaded LibJS (one VM per
  process, which matches the tab-file-system design: one process per
  tab/helper) is the honest first target; GC parallel marking and
  worker threads wait for #143.
- **mmap/VM regions.** GC arenas and AK zones want reserve/commit/
  decommit. r9 now has exactly that natively (#182):
  `vmreserve/vmcommit/vmdecommit/vmrelease`, private, non-executable,
  guest-proven, and upstream AK's region backend already runs on it
  (#190). Limits that bite LibJS: 64 reservations / 256 segment runs,
  eager commit, **no executable mappings and no permission
  transitions** — so no JIT until that changes; build without the
  `jit` feature. No shared mappings (multi-process GC sharing is out).
- **Entropy.** `getrandom` is a direct runtime dep; `Math.random`,
  hash seeds and GC/ASLR-ish randomization need real entropy. r9
  randomness was fail-closed until the native entropy device landed
  in #201 (#174). LibJS `Math.random` must draw from that seeded
  device, and must not be given a predictable seed.
- **Clock/time.** Monotonic clock exists (AK adapter, #190); real UTC
  does not (upstream realtime API panics rather than fabricating).
  `Date.now()` needs the wall clock; timers need the LibCore event
  loop. Recorded already in `ak-rust/README.md`.
- **Stack.** AK's secondary-stack/guard-page machinery runs (#190).
  GC conservative scanning needs stack bounds + register capture on
  aarch64 — not yet audited against LibGC's actual mechanism; do that
  when LibGC is claimed, not by assumption.
- **Exceptions/RTTI.** Exceptions OFF, RTTI ON (#141) matches
  upstream. Rust side is panic=abort on the native target; the
  `abort_on_panic` composition is proven for LibTextCodec (#194) but
  LibJS's panic/demangle hooks (`rustc-demangle` is a dep) are not
  wired.
- **Architectures.** Everything above is aarch64-only today (native
  std target, ELF TLS, VM-region guest proof). x86-64/riscv64 have
  the freestanding C++ subset and `akhello`-class probes only.
  aarch64 remains the priority; do not claim LibJS progress on the
  other archs from aarch64 results.

## 4. Build probe: smallest real TU closure, categorised gaps

Vendoring the smallest C++ TU closure is **not** honest yet: the
smallest TU, `Libraries/LibJS/Heap/Cell.cpp` (200 bytes), includes
`<LibJS/Heap/Cell.h>`, which includes `<LibGC/Cell.h>`,
`<LibGC/CellAllocator.h>`, `<LibJS/Export.h>` and
`<LibJS/Forward.h>`. From there the closure runs through LibGC's
headers into AK's full String/Format surface and generated headers.
Copying that closure byte-identical would vendor most of LibGC's and
AK's headers to compile a 6-line file that links against nothing —
volume without proof. The Rust closures (`libjs_abi`: no deps;
`libjs_parser`: `ak` + `libunicode_rust`) are smaller, real, and on
the substrate that already runs upstream code in the guest.

So this slice ships `tools/ladybird/libjs-probe.sh`, a documented,
reproducible probe (not wired into CI, not a guest proof):

1. Fetches the pinned tarball and verifies it against the same
   SHA-256 `tools/ladybird/ak-rust/build.sh` already pins, extracts
   to scratch under `target/`. Nothing is vendored into the tree.
2. Syntax-only compiles `Heap/Cell.cpp` for aarch64 freestanding
   C++23 against the extracted upstream headers + r9's freestanding
   subset and C ABI headers (same flags shape as `akhello`).
3. Categorises compiler errors: generated headers, missing upstream
   headers, missing std headers, other. `--categorize-only <log>`
   runs just the categoriser.
4. Prints the Rust dependency closure from the pinned manifests so
   the next slice's target (`libjs_parser` after #199) is explicit.

Actual first failure, from running the probe against the
checksum-verified pin (2026-12-29, clang++-23; Dot independently
verified the same with clang++ 22.1.8): exactly one error —

```
Libraries/LibGC/CAPI.h:9:10: fatal error: 'LibGC/Export.h' file not found
```

via `Cell.cpp -> LibJS/Heap/Cell.h -> LibGC/Cell.h -> LibGC/CAPI.h`.
`LibGC/Export.h` is a generated header absent from the pinned tree.
The earlier static-closure prediction (`LibJS/Export.h` first) was
wrong; all three manifest paths the probe prints
(`Libraries/LibJS/ABI/Cargo.toml`, `Libraries/LibJS/Parser/Rust/Cargo.toml`,
`Libraries/LibJS/Rust/Cargo.toml`) exist at the pin. After generated
headers, the next categories are LibGC headers (not vendored) and std
headers beyond r9's subset. None of these is stubbed: the probe
reports them. The categoriser is regression-tested in CI against
`tools/ladybird/libjs-probe-fixture.log` (`--self-test`); the full
download/compile probe remains an explicitly optional
expected-failure diagnostic.

What would make a guest proof honest, in order:

1. #199 `libunicode_rust` on native r9 (Dot).
2. `libjs_parser` in the native-std probe graph, guest-exercising a
   real parse (the crate is designed to unit-test standalone).
3. LibGC Rust API + cell allocation over #182 regions; `getrandom`
   wired to the #201 entropy device.
4. `libjs_rust` without `jit`/`allocator`, single-threaded, running a
   script in the guest — that, not the C++ API, is "LibJS works".
5. C++ API TUs + generated embedding headers for LibWeb embedding;
   ICU/Intl last, as its own decision.

## 5. Explicit non-claims

- No LibJS code runs on r9 after this slice. No JS executes.
- The probe has been run and its actual categorised result is
  recorded in §4; only its deterministic categoriser fixture runs in
  CI, not the download/compile probe itself.
- ICU is not ported, decided, or stubbed; Intl is unaddressed.
- JIT is out of scope until executable VM regions exist.
