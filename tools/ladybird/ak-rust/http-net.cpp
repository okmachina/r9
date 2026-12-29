// SPDX-License-Identifier: MIT
#include "http-net.h"
#include <AK/ByteString.h>
#include <AK/Optional.h>
#include <LibHTTP/HTTP.h>
#include <LibHTTP/Header.h>
#include <LibHTTP/Method.h>
#include <LibHTTP/Status.h>

extern "C" {
bool r9_http_valid_host(u8 const*, size_t);
void* r9_http_dial(u8 const*, size_t, u16);
long r9_http_read(void*, u8*, size_t);
long r9_http_write(void*, u8 const*, size_t);
void r9_http_close(void*);
}

namespace R9HTTP {
namespace {
constexpr size_t header_cap = 64 * 1024;
constexpr size_t body_cap = 4 * 1024 * 1024;

ErrorOr<void> append_bounded(Vector<u8>& out, ReadonlyBytes bytes, size_t limit)
{
    if (bytes.size() > limit - out.size())
        return Error::from_string_literal("HTTP size limit");
    auto total = out.size() + bytes.size();
    if (total > out.capacity())
        TRY(out.try_ensure_capacity(min(limit, max(total, max<size_t>(256, out.capacity() * 2)))));
    return out.try_append(bytes.data(), bytes.size());
}

// A single pass through bytes; a chunk size/trailer line is never
// reparsed on refill. The reader never allocates for a peer-provided size.
class Reader {
public:
    Reader(Read read, void* context)
        : m_read(read)
        , m_context(context)
    {
    }

    ErrorOr<bool> available(size_t max_read = 4096)
    {
        if (m_offset < m_end)
            return true;
        if (m_eof)
            return false;
        auto requested = min(max_read, sizeof(m_buf));
        auto count = m_read(m_context, m_buf, requested);
        if (count < 0 || static_cast<size_t>(count) > requested)
            return Error::from_string_literal("HTTP read");
        m_offset = 0;
        m_end = static_cast<size_t>(count);
        m_eof = m_end == 0;
        return !m_eof;
    }

    ErrorOr<u8> byte()
    {
        if (!TRY(available()))
            return Error::from_string_literal("HTTP premature EOF");
        return m_buf[m_offset++];
    }

    ErrorOr<Vector<u8>> line(size_t& remaining)
    {
        Vector<u8> out;
        for (;;) {
            if (!remaining)
                return Error::from_string_literal("HTTP metadata limit");
            --remaining;
            auto ch = TRY(byte());
            if (ch == '\r') {
                if (!remaining)
                    return Error::from_string_literal("HTTP metadata limit");
                --remaining;
                if (TRY(byte()) != '\n')
                    return Error::from_string_literal("HTTP malformed CRLF");
                return out;
            }
            if (ch == '\n' || ch == 0)
                return Error::from_string_literal("HTTP malformed line");
            TRY(append_bounded(out, { &ch, 1 }, header_cap));
        }
    }

    ErrorOr<void> exact(Vector<u8>& body, size_t count)
    {
        if (count > body_cap - body.size())
            return Error::from_string_literal("HTTP body limit");
        while (count) {
            if (!TRY(available()))
                return Error::from_string_literal("HTTP premature EOF");
            auto n = min(count, m_end - m_offset);
            TRY(append_bounded(body, { m_buf + m_offset, n }, body_cap));
            m_offset += n;
            count -= n;
        }
        return {};
    }

    ErrorOr<void> eof_body(Vector<u8>& body)
    {
        // At the limit we still ask for EOF; a true EOF at exactly
        // 4 MiB is valid, but one extra byte fails before allocation.
        while (TRY(available(max<size_t>(1, body_cap - body.size())))) {
            auto n = m_end - m_offset;
            TRY(append_bounded(body, { m_buf + m_offset, n }, body_cap));
            m_offset += n;
        }
        return {};
    }
    bool buffered() const { return m_offset < m_end; }

private:
    Read m_read;
    void* m_context;
    u8 m_buf[4096];
    size_t m_offset {};
    size_t m_end {};
    bool m_eof {};
};

ErrorOr<u64> unsigned_number(StringView value, unsigned base)
{
    if (value.is_empty())
        return Error::from_string_literal("HTTP empty number");
    u64 result = 0;
    for (auto ch : value) {
        unsigned digit = 16;
        if (ch >= '0' && ch <= '9')
            digit = ch - '0';
        else if (ch >= 'a' && ch <= 'f')
            digit = ch - 'a' + 10;
        else if (ch >= 'A' && ch <= 'F')
            digit = ch - 'A' + 10;
        if (digit >= base || result > (~u64 { 0 } - digit) / base)
            return Error::from_string_literal("HTTP invalid number");
        result = result * base + digit;
    }
    return result;
}

bool field_octets(StringView value)
{
    for (auto ch : value) {
        auto b = static_cast<u8>(ch);
        if ((b < 0x20 && b != '\t') || b == 0x7f)
            return false;
    }
    return true;
}

struct Field {
    StringView name;
    StringView value;
};
ErrorOr<Field> field(StringView line)
{
    auto colon = line.find(':');
    if (!colon.has_value())
        return Error::from_string_literal("HTTP no field colon");
    auto name = line.substring_view(0, *colon);
    auto value = line.substring_view(*colon + 1);
    if (!HTTP::is_header_name(name) || !field_octets(value))
        return Error::from_string_literal("HTTP malformed field");
    value = HTTP::normalize_header_value(value);
    if (!HTTP::is_header_value(value))
        return Error::from_string_literal("HTTP invalid field value");
    return Field { name, value };
}

bool same(StringView a, StringView b) { return a.equals_ignoring_ascii_case(b); }

// Deliberately bounded compatibility subset of chunk extensions:
// token names and optional token/quoted values; no BWS around syntax.
// A malformed or unsupported extension is rejected, never ignored.
bool extensions_valid(StringView ext)
{
    size_t i = 0;
    auto token = [&]() {
        auto start = i;
        while (i < ext.length() && ext[i] != ';' && ext[i] != '=')
            ++i;
        return HTTP::is_token(ext.substring_view(start, i - start));
    };
    while (i < ext.length()) {
        if (ext[i++] != ';' || !token())
            return false;
        if (i == ext.length() || ext[i] == ';')
            continue;
        ++i; // '='
        if (i == ext.length())
            return false;
        if (ext[i] != '"') {
            if (!token())
                return false;
            continue;
        }
        ++i;
        bool closed = false;
        while (i < ext.length()) {
            auto c = static_cast<u8>(ext[i++]);
            if (c == '"') {
                closed = true;
                break;
            }
            if (c == '\\') {
                if (i == ext.length())
                    return false;
                c = static_cast<u8>(ext[i++]);
            }
            if ((c < 0x20 && c != '\t') || c == 0x7f)
                return false;
        }
        if (!closed || (i < ext.length() && ext[i] != ';'))
            return false;
    }
    return true;
}

ErrorOr<void> chunked(Reader& reader, Vector<u8>& body)
{
    size_t remaining = header_cap; // aggregate chunk size lines and trailers
    for (;;) {
        auto raw = TRY(reader.line(remaining));
        StringView line { raw.span() };
        auto split = line.find(';').value_or(line.length());
        auto length = TRY(unsigned_number(line.substring_view(0, split), 16));
        if (!extensions_valid(line.substring_view(split)) || length > body_cap - body.size())
            return Error::from_string_literal("HTTP invalid chunk");
        if (!length)
            break;
        TRY(reader.exact(body, static_cast<size_t>(length)));
        if (TRY(reader.byte()) != '\r' || TRY(reader.byte()) != '\n')
            return Error::from_string_literal("HTTP chunk terminator");
    }
    for (;;) {
        auto raw = TRY(reader.line(remaining));
        if (raw.is_empty())
            return {};
        auto trailer = TRY(field(StringView { raw.span() }));
        if (same(trailer.name, "Content-Length"sv) || same(trailer.name, "Transfer-Encoding"sv)
            || same(trailer.name, "Host"sv) || same(trailer.name, "Trailer"sv))
            return Error::from_string_literal("HTTP forbidden trailer");
    }
}
}

ErrorOr<Response> parse_response(Read read, void* context, bool head)
{
    Reader reader(read, context);
    size_t remaining = header_cap;
    Response response;
    {
        auto raw = TRY(reader.line(remaining));
        StringView status { raw.span() };
        if (status.length() < 13 || !(status.starts_with("HTTP/1.0 "sv) || status.starts_with("HTTP/1.1 "sv))
            || status[12] != ' ' || !field_octets(status.substring_view(13)))
            return Error::from_string_literal("HTTP status line");
        auto code = TRY(unsigned_number(status.substring_view(9, 3), 10));
        if (!HTTP::is_valid_status_code(static_cast<unsigned>(code)) || code < 200)
            return Error::from_string_literal("HTTP unsupported status");
        response.status = static_cast<unsigned>(code);
    }
    Optional<u64> length;
    bool transfer = false;
    for (;;) {
        auto raw = TRY(reader.line(remaining));
        if (raw.is_empty())
            break;
        auto header = TRY(field(StringView { raw.span() }));
        if (same(header.name, "Content-Length"sv)) {
            // Presence is distinct from validity; refuse any repeat
            // (including equal duplicates), signed, or comma values.
            if (length.has_value())
                return Error::from_string_literal("HTTP repeated length");
            length = TRY(unsigned_number(header.value, 10));
        } else if (same(header.name, "Transfer-Encoding"sv)) {
            // Exact single token; empty list elements, multiple codings,
            // trailing commas and duplicate TE fields all fail.
            if (transfer || !same(header.value, "chunked"sv))
                return Error::from_string_literal("HTTP unsupported transfer coding");
            transfer = true;
        }
    }
    if (transfer && length.has_value())
        return Error::from_string_literal("HTTP ambiguous framing");
    if (response.status == 204 && (transfer || length.has_value()))
        return Error::from_string_literal("HTTP 204 with framing");
    if (head || response.status == 204 || response.status == 304) {
        // Metadata length is syntax-checked above but not an allocation.
    } else if (transfer) {
        TRY(chunked(reader, response.body));
    } else if (length.has_value()) {
        if (*length > body_cap)
            return Error::from_string_literal("HTTP body limit");
        TRY(reader.exact(response.body, static_cast<size_t>(*length)));
    } else {
        TRY(reader.eof_body(response.body));
    }
    // Never wait for EOF after a complete framed response. Surplus bytes
    // already received fail; later bytes cannot be used since the
    // connection is closed, never pooled/reused.
    if (reader.buffered())
        return Error::from_string_literal("HTTP trailing bytes");
    return response;
}

ErrorOr<Response> fetch(StringView method, StringView host, u16 port, StringView target)
{
    if (method.length() > 32 || !HTTP::is_method(method) || HTTP::is_forbidden_method(method)
        || !r9_http_valid_host(host.bytes().data(), host.length()) || !port
        || target.is_empty() || target.length() > 8192 || !target.starts_with('/'))
        return Error::from_string_literal("HTTP invalid request");
    for (auto ch : target) {
        auto c = static_cast<u8>(ch);
        if (c <= 0x20 || c >= 0x7f || c == '#')
            return Error::from_string_literal("HTTP invalid target");
    }
    auto normalized = HTTP::normalize_method(method);
    if (normalized != "GET"sv && normalized != "HEAD"sv)
        return Error::from_string_literal("HTTP unsupported method");
    auto request = ByteString::formatted("{} {} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\n\r\n",
        normalized, target, host, port);
    struct Owner {
        void* conn;
        ~Owner() { r9_http_close(conn); }
    } owner { r9_http_dial(host.bytes().data(), host.length(), port) };
    if (!owner.conn)
        return Error::from_string_literal("HTTP native dial");
    auto bytes = request.bytes();
    while (!bytes.is_empty()) {
        auto count = r9_http_write(owner.conn, bytes.data(), bytes.size());
        if (count <= 0 || static_cast<size_t>(count) > bytes.size())
            return Error::from_string_literal("HTTP write");
        bytes = bytes.slice(static_cast<size_t>(count));
    }
    return parse_response(r9_http_read, owner.conn, normalized == "HEAD"sv);
}
}
