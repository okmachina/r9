// SPDX-License-Identifier: MIT
// r9-side HTTP/1.x file client. LibHTTP at the pin does not implement
// transport; the native service and parser below are explicitly r9 code.
#pragma once
#include <AK/Error.h>
#include <AK/StringView.h>
#include <AK/Vector.h>

namespace R9HTTP {
struct Response {
    unsigned status {};
    Vector<u8> body;
};

// Read callback: at most count bytes, 0 EOF, negative error.
using Read = long (*)(void*, u8*, size_t);
ErrorOr<Response> parse_response(Read, void*, bool head);
ErrorOr<Response> fetch(StringView method, StringView host, u16 port, StringView target);
void parser_regressions();
void native_regressions();
}
