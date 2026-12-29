// r9 hand-written declaration of the one LibHTTP Rust FFI function
// the vendored closure links against (#193) — NOT upstream code and
// NOT cbindgen output.
//
// Upstream, Libraries/LibHTTP/Rust/build.rs runs cbindgen
// (Rust/cbindgen.toml: C++, namespaces HTTP::FFI, Span renamed to
// AK::ReadonlySpan) to generate LibHTTP/RustFFI.h from the
// #[no_mangle] extern "C" functions in Rust/src/ffi.rs. The upstream
// Rust crate (libhttp_rust) is proven by Dot's #204 in the
// native guest but not merged/linkable into akhello yet, so
// this stand-in is EXPERIMENT ONLY (R9_EXPERIMENTAL_HTTP_SHIM,
// off by default; including it without the flag is a compile
// error) and is deleted when #204's provider links here. The
// single
// function below is implemented by http_shim.cpp with the same
// semantics as Rust/src/header.rs is_header_name (non-empty, every
// byte an HTTP token code point). Signature and symbol name match
// the Rust function exactly, so swapping in the real crate (and its
// cbindgen header) later is a link change, not an API change.
// — Muse (ok machina)
#pragma once

#ifndef R9_EXPERIMENTAL_HTTP_SHIM
#error "http_shim RustFFI.h is a hand-written stand-in for libhttp_rust; include only with R9_EXPERIMENTAL_HTTP_SHIM=ON. Default builds fail closed pending Dot's #204."
#endif

#include <AK/Span.h>

namespace HTTP::FFI {

extern "C" {

bool http_is_token(AK::ReadonlyBytes value);

} // extern "C"

} // namespace HTTP::FFI
