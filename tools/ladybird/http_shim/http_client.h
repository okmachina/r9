// r9 HTTP client over Plan 9 /net files (#193) — hand-written r9
// code, NOT upstream Ladybird code.
//
// LibHTTP at the pinned commit has no client fetch: that is
// LibRequests, which sits on LibCore sockets/TLS in shapes r9
// deliberately does not have (epic #88: networking is /net files,
// DNS is the ndb/dns file server). This is the labelled stopgap in
// that design: resolve through /net/dns, dial through
// /net/tcp/clone + ctl + data, serialize the request with upstream
// HTTP::normalize_method/is_method/is_token, and parse the response
// status line against upstream HTTP::is_valid_status_code /
// reason_phrase_for_code. No sockets anywhere.
//
// Limits (upstream/GAPS.md, #193): plain HTTP only (no TLS — that
// needs real OpenSSL, #186), no redirects, no cookies, no
// connection reuse, IPv4 only, header block and body capped.
// Delete this when LibRequests can sit on /net files directly.
// — Muse (ok machina)
#pragma once

#include <AK/ByteBuffer.h>
#include <AK/ByteString.h>
#include <AK/Error.h>
#include <AK/StringView.h>
#include <AK/Types.h>
#include <AK/Vector.h>

namespace r9::http {

struct Header {
    ByteString name;
    ByteString value;
};

struct Response {
    u32 status_code { 0 };
    ByteString reason_phrase;
    Vector<Header> headers;
    ByteBuffer body;

    // First header with this name, ASCII case-insensitive, or empty.
    StringView header(StringView name) const;
};

// One request/response round trip. `host` is a DNS name resolved
// through /net/dns or a dotted IPv4 literal; `path` is the
// origin-form request target (must start with '/', no whitespace or
// control bytes — refused rather than injected into the request).
// `method` is validated with upstream HTTP::is_method and
// normalized with HTTP::normalize_method.
ErrorOr<Response> fetch(StringView method, StringView host, u16 port, StringView path);

} // namespace r9::http
