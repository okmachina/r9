// r9 HTTP client over Plan 9 /net files (#193) — hand-written r9
// code, NOT upstream Ladybird code. EXPERIMENT ONLY: built only
// under R9_EXPERIMENTAL_HTTP_SHIM until Dot's #204 real
// libhttp_rust provider merges and links into akhello; the
// hand-written http_is_token stand-in must not ship by default.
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
// Framing is strict and bounded: the header block is read first
// (64 KiB cap, CRLF only), then the body is read exactly as
// framed — Content-Length bytes, strict chunked with complete
// trailer termination, no body for HEAD/204/304, EOF only when
// neither length nor transfer-encoding is present. Ambiguous or
// malformed framing (duplicate/malformed Content-Length,
// Transfer-Encoding with Content-Length, unsupported transfer
// codings, LF-only chunk framing, trailing bytes) is refused,
// never guessed. There is no read deadline: /net/tcp has no
// timeout ctl yet, so a peer that stalls mid-response blocks the
// caller; allocations and reads are bounded regardless.
//
// Limits (upstream/GAPS.md, #193): plain HTTP only (no TLS — that
// needs real OpenSSL, #186), no redirects, no cookies, no
// connection reuse, IPv4 only, 1xx interim responses refused.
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

// The strict parsing pieces, exposed for the akhello guest
// regressions (malformed framing must fail deterministically,
// without a hostile server fixture).
namespace detail {

enum class Framing {
    None,     // HEAD, 204, 304: no body, whatever headers claim.
    Length,   // Exactly `length` bytes.
    Chunked,  // Strict chunked transfer coding.
    UntilEof, // No length, no transfer-encoding: close frames it.
};

struct Head {
    Response response;
    Framing framing { Framing::UntilEof };
    size_t length { 0 };
};

// Parse a response head (status line + headers, without the
// terminating CRLFCRLF) for a request made with `method`, and
// decide the body framing. Refuses 1xx, malformed/duplicate
// Content-Length, unsupported Transfer-Encoding, and
// Transfer-Encoding together with Content-Length.
ErrorOr<Head> parse_head(StringView method, StringView head);

// Decode a chunked body: strict CRLF framing, terminal zero
// chunk, trailer lines, final empty line. On success `consumed`
// is the exact byte count of the chunked coding (trailers
// included); trailing bytes are the caller's to refuse. If the
// input is a strict prefix of a valid coding, `incomplete` is
// set and an error returned, so a streaming caller reads more;
// malformed input errors with `incomplete` clear.
ErrorOr<ByteBuffer> decode_chunked(StringView body, size_t& consumed, bool& incomplete);

// Dotted IPv4 literal: four decimal octets, each 0-255, no
// leading zeros.
bool is_ipv4_literal(StringView host);

// One ndb/dns reply record, exactly "<owner> ip <ipv4>".
ErrorOr<ByteString> parse_dns_record(StringView record);

} // namespace detail

} // namespace r9::http
