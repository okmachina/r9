# Provenance — r9-memdraw (libmemdraw core + rasteriser slices, #421)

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
| `sys/src/libdraw/drawrepl.c` | `d52cee37eb90b8ec745eb791b978d8aedfccacf00152f5a26197704a3dd826ce` | `src/geom.rs` `drawreplxy`/`drawrepl` |
| `sys/src/libmemdraw/alloc.c` | `23646d3a773a1813673f281143bf1702f2a18b92b7cb4ed4afdd140b2c0cb578` | `src/memimage.rs` alloc/addressing |
| `sys/src/libmemdraw/load.c` | `93ca7799bd0cbc7d2c7fa150911fc4f522579fc0a20d7deb6288665d90a576bd` | `Memimage::load` |
| `sys/src/libmemdraw/unload.c` | `37aae81aa16c83fb3c219ff95bbbc11dfaeb2fb80a8a0beafee779ecf3f26fb7` | `Memimage::unload` |
| `sys/src/libmemdraw/draw.c` | `a98f9c392b6c8a58724465a30db2b4a3678decae78e9bada0c6844f6de520038` | `src/draw.rs`; `memfillcolor`, `pixelbits`, `imgtorgba`/`rgbatoimg` in `src/memimage.rs` |

Rasteriser slice (draw.c) assessment, per C2RUST.md: c2rust
0.22.1 transpiled `drawrepl.c` cleanly from the real headers,
and its two functions were cleaned up into `src/geom.rs`. On
`draw.c` itself the translator panics
(`assertion failed: arg_tys.len() == exprs.len()` in
c2rust-transpile 0.22.1), reproducibly, with and without the
file's debug `print` calls; no output was produced to clean
up. The ported functions were therefore hand-translated from
the pinned source, function by function, with their arithmetic
preserved verbatim (the `MUL` rounding, the `alphacalc*`
factor tables, `RGB2K`, the bit-replication expansion) and
oracle-tested in the crate. The parts of draw.c not ported are
its machinery, not its semantics: the reader/writer/calc
function-pointer dispatch over a global draw buffer, the
`hwdraw` hook (always false in libmemdraw), and the
specialised sub-drawers (`memoptdraw`, `chardraw`, the
`boolcalc`/`boolcopy` fast paths), which are optimisations
whose results the general per-pixel path reproduces — the
argument is made in `src/draw.rs`'s module comment. Lines,
polygons, ellipses and text (`line.c`, `ellipse.c`, `poly.c`,
`string.c`) and memlayer remain later slices, as do the
compressed-image readers (`cload.c`/`cread.c`).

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
  four channels and requires the summed widths to form a
  representable depth (upstream accepted `"r0g8"`/`"r9g7"` and
  silently truncated a fifth channel); a `Memimage`'s layout is
  fixed at allocation (no public `memsetchan` re-description)
  and its layout fields are private; inverted load/unload
  rectangles are rejected and empty ones are contained no-ops.
  Also documented in `memimage.rs`: the shift tables index a
  little-endian word, so RGBA32 memory bytes are A, B, G, R —
  not the surface contract's R, G, B, A stream; presenters
  convert explicitly.
- **Typed interfaces (#485 rule, #483 re-review).** Finite
  semantic choices are Rust types, not C integers: channel kinds
  are the `ChannelKind` enum, a kind plus validated width is a
  `ChannelComponent`, and the packed descriptor itself is the
  validated newtype `ChannelDescriptor` with named constants
  (`ChannelDescriptor::RGBA32`, …). There are no public raw
  constructors — upstream's `__DC`/`CHANn` macros masked both
  fields (a type of 16 or a width of 24 silently became valid),
  and that whole class of bypass is gone. Raw values cross only
  at the boundary, through checked conversions that preserve the
  exact upstream discriminants, packed layout and byte order:
  `TryFrom<u32>`/`From<ChannelDescriptor> for u32`,
  `FromStr`/`Display` for the textual form. `Memimage` carries
  the typed types through the domain (`alloc` takes a
  `ChannelDescriptor`, `chan()` returns it, per-kind accessors
  take `ChannelKind`, the `F*` bits are the `ImageFlags`
  bitflags type), and line layout takes a validated `Depth`
  newtype (1..=32) and rejects inverted spans explicitly rather
  than relying on a `debug_assert`. Every supported encoding,
  the invalid/reserved encodings and the round-trips are
  exercised by the crate tests that CI runs.
- **Rasteriser divergences (draw.c slice).** The operator is a
  typed `DrawOp` enum whose variants are exactly upstream's
  twelve `Drawop` values (the #485 rule; checked `TryFrom` at
  the boundary). `Memimage` gains checked `clipr`/replication
  setters — the two fields upstream mutates directly — without
  touching the fixed storage layout. The combiners' two-term
  sums wrap in `u8` exactly as the C assignment to `uchar`
  wraps. `drawclip`'s coordinate shuffling keeps upstream's
  wrapping `int` arithmetic (its results are immediately
  clipped against real rectangles; the clip decisions
  themselves go through the exact `rectclip`), unlike the
  core's widened sizing. Self-draws go through
  `Memimage::draw_self`, which snapshots the image — the
  guarantee upstream's scanline buffering gives, since safe
  Rust cannot alias `&`/`&mut` on one image. Colour-map
  conversion remains deferred with `cmap.c`: `imgtorgba`/
  `rgbatoimg` return `None` and fill/draw return
  `Error::UnsupportedChannel` for a descriptor with a Map
  component, instead of inventing a map.
- Translate-vs-vendor: this is Plan 9 C, translated (above). No
  C++ is touched by this slice.

Not in this slice: lines/polygons/text, memlayer, subfonts,
compressed image I/O (`cload.c`/`cread.c`), the colour map
(`cmap.c`), the libdraw client protocol, and any guest
presentation (#422).
