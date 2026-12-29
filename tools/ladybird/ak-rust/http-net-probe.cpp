// SPDX-License-Identifier: MIT
// Deterministic in-guest framing and real /net client regressions.
#include "http-net.h"
#include <AK/ByteString.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

namespace R9HTTP {
namespace {
void expect(bool ok, char const* message)
{
    if (!ok) {
        fputs(message, stderr);
        fputc('\n', stderr);
        abort();
    }
}
struct Input {
    StringView bytes;
    size_t step;
    size_t offset {};
    size_t calls {};
    size_t generated {};
    bool no_eof {};
    StringView trailing {};
    size_t trailing_offset {};
};
long read_input(void* opaque, u8* buf, size_t count)
{
    auto& input = *static_cast<Input*>(opaque);
    ++input.calls;
    if (input.offset == input.bytes.length() && input.generated == 0 && input.trailing_offset == input.trailing.length())
        return input.no_eof ? -1 : 0;
    count = min(count, input.step);
    if (input.offset != input.bytes.length()) {
        count = min(count, input.bytes.length() - input.offset);
        __builtin_memcpy(buf, input.bytes.characters_without_null_termination() + input.offset, count);
        input.offset += count;
    } else if (input.generated) {
        count = min(count, input.generated);
        __builtin_memset(buf, 'x', count);
        input.generated -= count;
    } else {
        count = min(count, input.trailing.length() - input.trailing_offset);
        __builtin_memcpy(buf, input.trailing.characters_without_null_termination() + input.trailing_offset, count);
        input.trailing_offset += count;
    }
    return static_cast<long>(count);
}
void reject(StringView wire, char const* name, bool head = false)
{
    Input input { wire, 1 };
    expect(parse_response(read_input, &input, head).is_error(), name);
}
void body(StringView wire, StringView want, size_t step, bool head = false)
{
    Input input { wire, step, 0, 0, 0, true };
    auto response = parse_response(read_input, &input, head);
    expect(!response.is_error() && StringView { response.value().body.span() } == want,
        "framed body did not complete without EOF");
}
}

void parser_regressions()
{
    body("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nX-Empty: \t \r\n\r\nhello"sv, "hello"sv, 1);
    body("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2;a=b\r\nhe\r\n3;q=\"x;y\"\r\nllo\r\n0\r\nX-Ok: yes\r\n\r\n"sv, "hello"sv, 1);
    body("HTTP/1.1 200 OK\r\nContent-Length: 90000000\r\n\r\n"sv, ""sv, 1, true);
    body("HTTP/1.1 304 Not Modified\r\nContent-Length: 90000000\r\n\r\n"sv, ""sv, 1);
    body("HTTP/1.1 204 No Content\r\n\r\n"sv, ""sv, 1);
    reject("HTTP/1.1 100 Continue\r\n\r\n"sv, "1xx refusal");
    reject("HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 1\r\n\r\nx"sv, "duplicate length");
    reject("HTTP/1.1 200 OK\r\nContent-Length: 1,1\r\n\r\nx"sv, "comma length");
    reject("HTTP/1.1 200 OK\r\nContent-Length: +1\r\n\r\nx"sv, "signed length");
    reject("HTTP/1.1 200 OK\r\nContent-Length: \r\n\r\n"sv, "empty length");
    reject("HTTP/1.1 200 OK\r\nContent-Length: 18446744073709551616\r\n\r\n"sv, "overflow length", true);
    reject("HTTP/1.1 200 OK\r\nContent-Length: 4194305\r\n\r\n"sv, "over cap fixed");
    reject("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nx"sv, "short fixed");
    reject("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked,\r\n\r\n0\r\n\r\n"sv, "trailing empty coding");
    reject("HTTP/1.1 200 OK\r\nTransfer-Encoding: ,chunked\r\n\r\n0\r\n\r\n"sv, "leading empty coding");
    reject("HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n"sv, "multiple codings");
    reject("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 0\r\n\r\n"sv, "ambiguous framing");
    reject("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1;bad=\r\nx\r\n0\r\n\r\n"sv, "empty chunk extension");
    reject("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1;q=\"\x01\"\r\nx\r\n0\r\n\r\n"sv, "control extension");
    reject("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n400001\r\n"sv, "oversize chunk");
    reject("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\nx\n0\r\n\r\n"sv, "bare LF chunk");
    reject("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\nX-T: y\r\n"sv, "incomplete trailers");
    reject("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\nX: y\x01\r\n\r\n"sv, "control trailer");
    reject("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\nContent-Length: 1\r\n\r\n"sv, "framing trailer");
    reject("HTTP/1.1 200 OK\r\nX: a\0b\r\n\r\n"sv, "NUL field");
    reject("HTTP/1.1 200 OK\r\n X: a\r\n\r\n"sv, "obs-fold");
    {
        Input input { "HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\nxy"sv, 4096 };
        expect(parse_response(read_input, &input, false).is_error(), "buffered trailing data");
    }
    {
        Input input { "HTTP/1.0 200 OK\r\n\r\n"sv, 4096, 0, 0, 4 * 1024 * 1024 };
        auto response = parse_response(read_input, &input, false);
        expect(!response.is_error() && response.value().body.size() == 4 * 1024 * 1024, "exact EOF cap");
        expect(response.value().body[0] == 'x' && response.value().body.last() == 'x', "EOF cap content");
    }
    {
        Input input { "HTTP/1.0 200 OK\r\n\r\n"sv, 4096, 0, 0, 4 * 1024 * 1024 + 1 };
        expect(parse_response(read_input, &input, false).is_error(), "EOF cap plus one");
    }
    {
        Input input { "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n400000\r\n"sv, 4096, 0, 0, 4 * 1024 * 1024, false, "\r\n1\r\ny\r\n0\r\n\r\n"sv };
        expect(parse_response(read_input, &input, false).is_error(), "aggregate chunk cap plus one");
    }
    {
        Input input { "HTTP/1.1 200 OK\r\nX-Long: "sv, 4096, 0, 0, 65536 };
        expect(parse_response(read_input, &input, false).is_error(), "header cap");
    }
    puts("r9 native HTTP framing: strict incremental fixed, chunked, EOF, metadata and bounds ok");
}

void native_regressions()
{
    for (auto invalid : { "fixture..r9.test"sv, "1..2.3.4"sv, "127.0.0.1."sv, "127.00.0.1"sv })
        expect(fetch("GET"sv, invalid, 80, "/"sv).is_error(), "invalid hostname refusal");
    expect(fetch("GET"sv, "fixture.r9.test"sv, 80, "/a\r\nInjected: x"sv).is_error(), "request injection");
    {
        auto result = fetch("get"sv, "fixture.r9.test"sv, 80, "/"sv);
        expect(!result.is_error() && result.value().status == 200, "native DNS HTTP GET");
        expect(StringView { result.value().body.span() }.contains("Fetched through /net."sv), "native HTTP body");
    }
    {
        auto result = fetch("GET"sv, "fixture.r9.test"sv, 80, "/http-fixed"sv);
        expect(!result.is_error() && result.value().status == 200 && StringView { result.value().body.span() } == "hello"sv, "native fixed length body");
    }
    {
        auto result = fetch("GET"sv, "fixture.r9.test"sv, 80, "/chunked"sv);
        expect(!result.is_error() && result.value().status == 200, "native chunked GET");
        expect(StringView { result.value().body.span() }.contains("Decoded from chunks."sv), "native chunked body");
    }
    {
        auto result = fetch("GET"sv, "127.0.0.1"sv, 80, "/does-not-exist"sv);
        expect(!result.is_error() && result.value().status == 404, "native IPv4 404");
        expect(StringView { result.value().body.span() }.contains("no such fixture"sv), "native 404 body");
    }
    {
        auto result = fetch("HEAD"sv, "fixture.r9.test"sv, 80, "/http-head"sv);
        expect(!result.is_error() && result.value().status == 200 && result.value().body.is_empty(), "native HEAD metadata");
    }
    for (auto path : { "/http-ambiguous"sv, "/http-bad-trailer"sv, "/http-truncated"sv })
        expect(fetch("GET"sv, "fixture.r9.test"sv, 80, path).is_error(), "native malformed response refusal");
    puts("r9 actual LibHTTP client: mounted DNS, native /net TCP, GET/HEAD/chunked/404 and malformed responses ok");
}
}
