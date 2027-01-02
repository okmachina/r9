//! libmemdraw core for r9: channel descriptors, image geometry,
//! `Memimage` allocation/addressing and raw load/unload.
//!
//! Cleaned-up Rust translation of Plan 9's `sys/src/libmemdraw` and
//! the parts of `sys/src/libdraw` it stands on, produced with c2rust
//! 0.22.1 from the pinned upstream sources and then rewritten into
//! idiomatic r9 Rust (no verbatim c2rust output). See
//! `PROVENANCE.md` in this crate for the upstream pin, per-file
//! checksums and the translate-vs-vendor assessment.
//!
//! The core slice is channel descriptors (`chan.c`), scanline
//! sizing (`bytesperline.c`), clipping (`rectclip.c`),
//! allocation and addressing (`alloc.c`) and raw pixel transfer
//! (`load.c`, `unload.c`). The rasteriser slice adds `draw.c`'s
//! value conversion (`imgtorgba`/`rgbatoimg`/`pixelbits`),
//! `memfillcolor`, `drawclip` and the general `memimagedraw`
//! (see [`draw`]), which is what devdraw's raster operations
//! stand on. Layers, subfonts and the libdraw client protocol
//! are later slices under #421. `Memimage` here is an in-memory
//! image; presenting it is the framebuffer sink's job (#422),
//! over the 9P surface contract frozen on #420/#475 — this
//! crate introduces no IPC.

#![no_std]

extern crate alloc;

pub mod chan;
pub mod draw;
pub mod geom;
pub mod memimage;

pub use chan::{
    ChannelComponent, ChannelDescriptor, ChannelKind, InvalidChannelDescriptor, chantostr,
    strtochan,
};
pub use draw::{DrawOp, InvalidDrawOp, memimagedraw};
pub use geom::{Point, Rectangle, drawrepl, drawreplxy, rectclip};
pub use memimage::{
    Depth, Error, ImageFlags, InvalidDepth, Memimage, NOFILL, bytesperline, wordsperline,
};
