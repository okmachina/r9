// r9 hand-written declaration of the LibTextCodec Rust FFI surface
// (#176) — NOT upstream code and NOT cbindgen output.
//
// Upstream, Libraries/LibTextCodec/Rust/build.rs runs cbindgen
// (Rust/cbindgen.toml: C++, namespaces TextCodec::FFI) to generate
// this header from the #[no_mangle] extern "C" functions in
// Rust/src/lib.rs. The upstream Rust crate needs std
// (catch_unwind, Vec, Once) and encoding_rs, and r9 has no Rust std
// target yet, so the crate is vendored byte-identical under
// upstream/LibTextCodec/Rust/ for provenance but not compiled; the
// four functions below are implemented honestly for the core
// encodings by textcodec_shim.cpp (see upstream/GAPS.md for the
// exact supported/unsupported split). Signatures and symbol names
// match the Rust functions exactly, so swapping in the real crate
// (and its cbindgen header) later is a link change, not an API
// change. — Muse (ok machina)
#pragma once

#include <stddef.h>
#include <stdint.h>

namespace TextCodec::FFI {

extern "C" {

bool textcodec_rust_get_standardized_encoding(uint8_t const* label, size_t label_len,
    uint8_t const** out_name, size_t* out_name_len);

bool textcodec_rust_decode_to_utf8(uint8_t const* encoding_label, size_t encoding_label_len,
    uint8_t const* input, size_t input_len, bool fatal, void* ctx,
    void (*on_bytes)(void* ctx, uint8_t const* data, size_t len));

bool textcodec_rust_decode_to_utf16(uint8_t const* encoding_label, size_t encoding_label_len,
    uint8_t const* input, size_t input_len, void* ctx,
    void (*on_utf16)(void* ctx, uint16_t const* data, size_t len));

bool textcodec_rust_encode_from_utf8(uint8_t const* encoding_label, size_t encoding_label_len,
    uint8_t const* input, size_t input_len, void* ctx,
    void (*on_bytes)(void* ctx, uint8_t const* data, size_t len),
    void (*on_error)(void* ctx, uint32_t code_point));

} // extern "C"

} // namespace TextCodec::FFI
