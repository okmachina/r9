# Provenance — r9-memdraw (libmemdraw core slice, #421)

Upstream: `plan9foundation/plan9`, commit
`ed1a9c21e3297d7497a48053d33683375c75fbb4` (the pin the #419 audit
compared against). Sources fetched fresh for this slice; the whole
recursive header chain was present for the c2rust parse
(`sys/include/u.h`, `libc.h`, `draw.h`, `memdraw.h`, `pool.h`, and
`amd64/include/u.h`/`ureg.h`).

Translation: `c2rust transpile` 0.22.1 (Clang 18) per `C2RUST.md`,
run in a scratch tree outside the repo, then cleaned up by hand
into idiomatic Rust. No verbatim c2rust output is committed. No
anonymous-member fix was needed: none of these files embed an
anonymous member in a struct they define.

| Upstream file | SHA256 | r9 result |
| --- | --- | --- |
| `sys/include/draw.h` | `928010bab17b0f498f0b0fdbbb90b04be67adce3eb737bd62b8ae28c8efb4383` | `src/chan.rs` constants, `src/geom.rs` types |
| `sys/include/memdraw.h` | `1799564ae212427b75867595a34df2b8c63bffedb726918e163f0f826e8cfaa9` | `src/memimage.rs` struct/flags |
| `sys/src/libdraw/chan.c` | `b1a16c8da4a98b62b9038b19f18d946df62afa356eaf65b57ece4ff7d1c4b066` | `src/chan.rs` |
| `sys/src/libdraw/bytesperline.c` | `3148a06a36d36c507f3d87961503ee8dc96e45099a980f587596a635fe894d8a` | `src/memimage.rs` sizing |
| `sys/src/libdraw/rectclip.c` | `62761a26b92291abbf13f7cedb12cdc29f167e0b891ce981732a0fa54b6f6ed1` | `src/geom.rs` |
| `sys/src/libmemdraw/alloc.c` | `23646d3a773a1813673f281143bf1702f2a18b92b7cb4ed4afdd140b2c0cb578` | `src/memimage.rs` alloc/addressing |
| `sys/src/libmemdraw/load.c` | `93ca7799bd0cbc7d2c7fa150911fc4f522579fc0a20d7deb6288665d90a576bd` | `Memimage::load` |
| `sys/src/libmemdraw/unload.c` | `37aae81aa16c83fb3c219ff95bbbc11dfaeb2fb80a8a0beafee779ecf3f26fb7` | `Memimage::unload` |

Rectangle predicates (`rectinrect`, `rectXrect`, `ptinrect`) are
the standard definitions from `sys/src/libdraw/arith.c`/draw.h.

## Decisions and divergences

- **Word size fixed at 32 bits.** Upstream sizes scanlines in
  `ulong` words (host-ABI width). r9 fixes the image word at
  32 bits — the draw protocol's word — matching the frozen 9space
  surface format (RGBA8888, stride `width*4`). Pinned by tests.
- **Ownership replaces `Memdata` refcounting.** `Memimage` owns its
  buffer (`allocmemimage` semantics). Shared-data images
  (`allocmemimaged`) arrive with the layer slice, where sharing is
  actually used.
- **`Memcmap` deferred.** Upstream `allocmemimaged` installs the
  default map before `memsetchan`, so `memsetchan`'s `Fcmap`
  branch never fires on the allocation path; the map itself is
  ported with `cmap.c` in a later slice.
- **Errors are values.** Upstream's `nil`/`-1` + `werrstr` becomes
  `Result<_, Error>`; the conditions are unchanged.
- **Review hardening (#483, Dot's review).** This core will
  consume draw input arriving over 9P, so several upstream
  behaviours that are merely loose in C are fail-closed here:
  `unitsperline` is computed in widened Euclidean arithmetic
  (`ceil(max) - floor(min)`), fixing upstream's mis-sizing of
  fully negative spans; all extent/offset arithmetic is checked
  and widened, and allocation is fallible and capped
  (`MAX_IMAGE_BYTES`) instead of wrapping `int` arithmetic;
  `strtochan` rejects channel widths outside 1..=8 and more than
  four channels and requires the result to round-trip through
  `chantodepth` (upstream accepted `"r0g8"`/`"r9g7"` and silently
  truncated a fifth channel); channel kinds are a typed `Channel`
  enum at the API surface, with the packed descriptor bytes
  unchanged on the wire; a `Memimage`'s layout is fixed at
  allocation (no public `memsetchan` re-description) and its
  layout fields are private; inverted load/unload rectangles are
  rejected and empty ones are contained no-ops. Also documented
  in `memimage.rs`: the shift tables index a little-endian word,
  so RGBA32 memory bytes are A, B, G, R — not the surface
  contract's R, G, B, A stream; presenters convert explicitly.
- Translate-vs-vendor: this is Plan 9 C, translated (above). No
  C++ is touched by this slice.

Not in this slice: the rasteriser (`draw.c`), lines/polygons/text,
memlayer, subfonts, compressed image I/O (`cload.c`/`cread.c`),
the libdraw client protocol, and any guest presentation (#422).
