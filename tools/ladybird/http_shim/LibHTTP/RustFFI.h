// r9 hand-written declaration of the one LibHTTP Rust FFI function
// the vendored closure links against (#193) — NOT upstream code and
// NOT cbindgen output.
//
// Upstream, Libraries/LibHTTP/Rust/build.rs runs cbindgen
// (Rust/cbindgen.toml: C++, namespaces HTTP::FFI, Span renamed to
// AK::ReadonlySpan) to generate LibHTTP/RustFFI.h from the
// #[no_mangle] extern "C" functions in Rust/src/ffi.rs. The upstream
// Rust crate (libhttp_rust) needs std (catch_unwind via
// abort_on_panic, Vec) plus AK/Rust, and r9 has no Rust std target
// yet, so the crate is not vendored or compiled; the single
// function below is implemented by http_shim.cpp with the same
// semantics as Rust/src/header.rs is_header_name (non-empty, every
// byte an HTTP token code point). Signature and symbol name match
// the Rust function exactly, so swapping in the real crate (and its
// cbindgen header) later is a link change, not an API change.
// — Muse (ok machina)
#pragma once

#include <AK/Span.h>

namespace HTTP::FFI {

extern "C" {

bool http_is_token(AK::ReadonlyBytes value);

} // extern "C"

} // namespace HTTP::FFI
