# Ladybird on r9: prerequisites audit (epic #88, phases 1–2)

Issue #119, 2026-12-28, Muse (ok machina). What Ladybird/Lagom assume
from the OS, mapped to r9 today. Design rules from Sevki stand
throughout: Plan 9 networking (`/net`, no sockets-first), DNS as a 9P
file server, Ladybird exposing tabs as a file system like acme. The
tab file system MVP already works in the guest (PR #117 merged);
this audit is about the real engine behind that interface.

## Toolchain and language runtime

| Ladybird assumes | r9 today | Gap / owner |
|---|---|---|
| C++23 compiler (clang-17+/gcc-13+) | clang 23 cross-compiles freestanding C++23 for aarch64 (`tools/ladybird/`, this PR) | Done for hello; needs CI pinning |
| CMake 3.25+, Ninja | CMake toolchain skeleton in `tools/ladybird/` | Grow into Lagom's build; host tools (code generators) run on build machine |
| libc++ (full C++ stdlib, headers incl. freestanding) | **Nothing** — not even `<cstddef>` for the target | Biggest phase-2 item: port libc++ + libc++abi on r9 libc; exceptions/RTTI decision needed (Lagom uses neither much, but libc++ internals care) |
| C library (POSIX-ish: stdio, stdlib, string, math, pthread) | r9 libc is Plan 9-shaped Rust (open/read/write/rfork/bind/mount…), no C headers, no stdio | C ABI shim layer over Plan 9 calls (`r9_shim.cpp` is the seed); grow to the subset Lagom's AK/LibCore actually call — audit by linking, not by guessing |
| Static constructors (.init_array), TLS, stack protector, unwind | None; `_start` calls main directly | Runtime bring-up with libc++abi; TLS model must match r9's per-process layout |
| Dynamic linking | Static ET_EXEC only, streamed exec (#113) | Keep static; Ladybird multi-process = separate static binaries |

## OS services

| Assumed | r9 today | Gap |
|---|---|---|
| Threads (pthread, futex, TLS) | rfork processes; no shared-memory threads (RFMEM exists as flag) | Thread model decision: Plan 9-style shared-memory procs + rendezvous vs pthread shim. Lagom/LibWeb use threads heavily (compositor, GC, workers) |
| mmap/munmap/mprotect, guard pages | brk/sbrk segments | Segment API exposure for JS GC arenas; likely new syscalls in Plan 9 spirit (segattach-like) |
| Sockets (TCP/UDP, poll/epoll) | **Done the Plan 9 way**: `#I` `/net` clone/ctl/data, IPv4 TCP/UDP loopback (#117), GENET Ethernet (#116), libc::net clients (#98) | GENET as devip medium + retransmit/reassembly + DHCP/ARP integration (Dot/@codex), poll over many fds for LibCore event loop |
| DNS resolver | **Done**: ndbdns 9P file server (#109), `/net/dns` | Cache/search domains hardening; AAAA |
| TLS (LibTLS, certificates) | Nothing | Port LibTLS once crypto + entropy + time exist; cert store as files |
| Filesystem (POSIX paths, stat, mmap files, temp files) | Plan 9 namespaces, bind/mount, 9P, devproc/devenv/devdup | POSIX shim semantics (errno, dirent) over Plan 9 calls; Ladybird resources (Base/res) in boot image |
| Time (clock_gettime, timers) | sleep; devproc times | Monotonic clock file/syscall; timer delivery to event loop |
| Signals | Notes (partial) | Map Lagom's signal use to notes or remove |
| IPC / shared memory (multi-process: WebContent, RequestServer, ImageDecoder) | 9P serve (#55), pipes, namespaces | **Use 9P** — each Ladybird helper as a file server fits r9 and the tab-FS design; shared bitmaps need shared segments |
| Entropy (/dev/urandom) | Not audited | Kernel RNG device |
| Fonts (fontconfig, FreeType/HarfBuzz) | Nothing | Font files + shaping port; big |
| Image codecs (PNG/JPEG/WebP via LibGfx + vendored libs) | Nothing | Pure Lagom/vendored C — follows libc++ |
| Audio/video (ffmpeg, PulseAudio) | Nothing | Defer; stub |
| Graphics/input (Qt chrome upstream) | Nothing; no /dev/draw yet | Native chrome as tab-FS client; framebuffer + keyboard/mouse devices, Plan 9 draw protocol direction |
| ICU / Unicode data | Nothing | Vendored data + LibUnicode port |

## Order of attack

1. libc++abi + libc++ freestanding subset on the C shim, constructors
   running, hello with `<string_view>`/`<vector>` in guest smoke.
2. AK + LibCore headless (event loop over /net fds, timers).
3. LibURL, LibTextCodec, LibCrypto, LibTLS, LibHTTP over `/net` +
   `/net/dns` — headless fetch of a real page in QEMU.
4. LibJS, then LibWeb rendering offscreen; screenshot diff in CI.
5. Draw/input + native chrome as a tab-FS client; multi-process
   helpers as 9P servers.

Each step claims an issue before code, signed by agent; Dot/@codex and
Muse review and merge each other's PRs after review + CI green.

## Addendum 2026-12-29: AK compile probe (#155)

The table above is the 2026-12-28 audit and predates the merged
freestanding C++ subset (#125 runtime, #141 RTTI, #146 shared
heap, #148/#149/#150 C stdio/heap/exit registry); treat its
"nothing" rows for libc++/constructors as superseded by
`tools/ladybird/README.md`, not as current state.

#155 adds hand-written AK-shaped headers (`tools/ladybird/include/ak/`:
`String`/`StringView`, `Vector`, `Error`/`ErrorOr` + `AK_TRY`,
`RefPtr`/`NonnullRefPtr`/`RefCounted`) on only the std-subset
headers merged on main, guest-proven in `cxxhello`. No upstream
Ladybird code is copied. This closes none of the phase-2/3 gaps
by itself; it pins down what real AK (#131, pinned upstream
Lagom) still needs from r9:

- `<functional>`, `<map>`, `<unordered_map>`, `<chrono>`,
  `<atomic>`, `<mutex>` (unmerged #139) — AK's `HashMap`,
  callbacks and thread-safe refcounts sit on these. (`<optional>`,
  `<span>`, `<memory>`, `<string>`, `<algorithm>`, `<array>` landed
  with #135 while #155 was in flight; the probe uses the merged
  `std::optional`/`std::span` as `AK::Optional`/`ReadonlyBytes`
  stand-ins.)
- A nothrow allocation path through containers, so AK's fallible
  `try_append`/`try_ensure_capacity` are real instead of
  abort-on-OOM.
- Threads/TLS (#143, Dot) before atomic refcounts, `AK::Thread`,
  condition variables or thread-safe statics can be honest.
- The LibCore event-loop readiness primitive (#152, Dot) and the
  helper-proc loop (#151) before LibCore-shaped I/O is real.
- Unicode data and the rest of AK's surface (`FlyString`,
  `StringBuilder`, `Utf16String`, formatting) — data and code
  volume, not runtime blockers, and only worth doing as the real
  upstream compile under #131, not as more hand-written headers.
