// r9 implementation of the LibHTTP Rust FFI surface the vendored
// closure links against, plus the /net-files HTTP client declared
// in http_client.h (#193) — hand-written r9 code, NOT upstream
// Ladybird code. See RustFFI.h / http_client.h for why, and
// upstream/GAPS.md for the exact limits. — Muse (ok machina)

#include "http_client.h"

#include <AK/AllOf.h>
#include <AK/ByteBuffer.h>
#include <AK/GenericLexer.h>
#include <AK/StringBuilder.h>
#include <LibHTTP/HTTP.h>
#include <LibHTTP/Method.h>
#include <LibHTTP/RustFFI.h>
#include <LibHTTP/Status.h>

#include <errno.h>
#include <fcntl.h>
#include <string.h>
#include <unistd.h>

namespace HTTP::FFI {

// Rust/src/header.rs is_header_name: non-empty, every byte an HTTP
// token code point (upstream HTTP::is_http_token_code_point).
extern "C" bool http_is_token(AK::ReadonlyBytes value)
{
    return !value.is_empty() && all_of(value, [](u8 byte) { return is_http_token_code_point(byte); });
}

} // namespace HTTP::FFI

namespace r9::http {
namespace {

constexpr size_t max_header_bytes = 64 * 1024;
constexpr size_t max_body_bytes = 4 * 1024 * 1024;

struct Fd {
    int fd { -1 };
    ~Fd()
    {
        if (fd >= 0)
            close(fd);
    }
    Fd() = default;
    Fd(Fd const&) = delete;
    Fd& operator=(Fd const&) = delete;
    Fd(Fd&& other)
        : fd(other.fd)
    {
        other.fd = -1;
    }
    Fd& operator=(Fd&& other)
    {
        if (this != &other) {
            if (fd >= 0)
                close(fd);
            fd = other.fd;
            other.fd = -1;
        }
        return *this;
    }
};

ErrorOr<void> write_all(int fd, StringView bytes)
{
    size_t done = 0;
    while (done < bytes.length()) {
        auto n = write(fd, bytes.characters_without_null_termination() + done, bytes.length() - done);
        if (n <= 0)
            return Error::from_errno(errno ? errno : EIO);
        done += static_cast<size_t>(n);
    }
    return {};
}

// Read until EOF (n == 0) or the cap; a peer that never closes and
// never stops sending is an error, not an unbounded allocation.
ErrorOr<ByteBuffer> read_to_eof(int fd, size_t cap)
{
    auto buffer = TRY(ByteBuffer::create_uninitialized(4096));
    size_t used = 0;
    while (true) {
        if (used == buffer.size()) {
            if (buffer.size() >= cap)
                return Error::from_string_literal("http response too large");
            TRY(buffer.try_resize(buffer.size() * 2));
        }
        auto n = read(fd, buffer.data() + used, buffer.size() - used);
        if (n < 0)
            return Error::from_errno(errno ? errno : EIO);
        if (n == 0)
            break;
        used += static_cast<size_t>(n);
        if (used > cap)
            return Error::from_string_literal("http response too large");
    }
    TRY(buffer.try_resize(used));
    return buffer;
}

bool is_ipv4_literal(StringView host)
{
    int parts = 0;
    for (auto part : host.split_view('.')) {
        ++parts;
        if (part.is_empty() || part.length() > 3)
            return false;
        for (char c : part) {
            if (c < '0' || c > '9')
                return false;
        }
    }
    return parts == 4;
}

// ndb/dns file contract (user/libc/src/net.rs): open /net/dns,
// write "<host> ip", read "<host> ip <ipv4>" records, one per read.
ErrorOr<ByteString> resolve_ipv4(StringView host)
{
    if (is_ipv4_literal(host))
        return ByteString(host);
    for (char c : host) {
        bool ok = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '-' || c == '.';
        if (!ok)
            return Error::from_string_literal("bad host name");
    }
    Fd dns;
    dns.fd = open("/net/dns", O_RDWR);
    if (dns.fd < 0)
        return Error::from_errno(errno ? errno : EIO);
    StringBuilder query;
    query.append(host);
    query.append(" ip"sv);
    TRY(write_all(dns.fd, query.string_view()));
    char record[1024];
    auto n = read(dns.fd, record, sizeof(record));
    if (n <= 0)
        return Error::from_string_literal("dns: no address");
    auto fields = StringView(record, static_cast<size_t>(n)).split_view(' ');
    // Record is "<owner> ip <address>" (tab may separate fields).
    ByteString address;
    for (auto field : fields) {
        for (auto piece : field.split_view('\t')) {
            auto trimmed = piece.trim("\r\n"sv);
            if (is_ipv4_literal(trimmed))
                address = ByteString(trimmed);
        }
    }
    if (address.is_empty())
        return Error::from_string_literal("dns: bad reply");
    return address;
}

// Plan 9 dial: open /net/tcp/clone (the ctl file), read the new
// conversation id, write "connect <ip>!<port>" to ctl, open
// /net/tcp/<id>/data. Both fds stay open for the connection's life.
struct Connection {
    Fd data;
    Fd ctl;
};

ErrorOr<Connection> dial_tcp(StringView ipv4, u16 port)
{
    Connection connection;
    connection.ctl.fd = open("/net/tcp/clone", O_RDWR);
    if (connection.ctl.fd < 0)
        return Error::from_errno(errno ? errno : EIO);
    char id_buffer[32];
    auto n = read(connection.ctl.fd, id_buffer, sizeof(id_buffer));
    if (n <= 0)
        return Error::from_string_literal("tcp clone: no conversation id");
    auto id = StringView(id_buffer, static_cast<size_t>(n)).trim(" \t\r\n"sv);
    for (char c : id) {
        if (c < '0' || c > '9')
            return Error::from_string_literal("tcp clone: bad conversation id");
    }
    StringBuilder connect;
    connect.append("connect "sv);
    connect.append(ipv4);
    connect.append('!');
    connect.appendff("{}", port);
    TRY(write_all(connection.ctl.fd, connect.string_view()));
    StringBuilder data_path;
    data_path.append("/net/tcp/"sv);
    data_path.append(id);
    data_path.append("/data"sv);
    auto path = data_path.to_byte_string();
    connection.data.fd = open(path.characters(), O_RDWR);
    if (connection.data.fd < 0)
        return Error::from_errno(errno ? errno : EIO);
    return connection;
}

ErrorOr<ByteBuffer> decode_chunked(StringView body)
{
    auto out = TRY(ByteBuffer::create_uninitialized(0));
    GenericLexer lexer(body);
    while (true) {
        auto size_line = lexer.consume_until('\n');
        if (!lexer.consume_specific('\n'))
            return Error::from_string_literal("chunked: truncated size");
        auto size_text = size_line.trim("\r"sv);
        if (auto semi = size_text.find(';'); semi.has_value())
            size_text = size_text.substring_view(0, *semi);
        size_text = size_text.trim(" \t"sv);
        if (size_text.is_empty())
            return Error::from_string_literal("chunked: empty size");
        size_t chunk_size = 0;
        for (char c : size_text) {
            chunk_size *= 16;
            if (c >= '0' && c <= '9')
                chunk_size += static_cast<size_t>(c - '0');
            else if (c >= 'a' && c <= 'f')
                chunk_size += static_cast<size_t>(c - 'a' + 10);
            else if (c >= 'A' && c <= 'F')
                chunk_size += static_cast<size_t>(c - 'A' + 10);
            else
                return Error::from_string_literal("chunked: bad size");
            if (chunk_size > max_body_bytes)
                return Error::from_string_literal("chunked: chunk too large");
        }
        if (chunk_size == 0)
            break; // Trailer lines, if any, are not surfaced.
        if (lexer.tell_remaining() < chunk_size)
            return Error::from_string_literal("chunked: truncated chunk");
        TRY(out.try_append(lexer.consume(chunk_size).bytes()));
        if (out.size() > max_body_bytes)
            return Error::from_string_literal("http body too large");
        if (!lexer.consume_specific("\r\n"sv) && !lexer.consume_specific('\n'))
            return Error::from_string_literal("chunked: missing CRLF");
    }
    return out;
}

} // namespace

StringView Response::header(StringView name) const
{
    for (auto const& header : headers) {
        if (header.name.equals_ignoring_ascii_case(name))
            return header.value;
    }
    return {};
}

ErrorOr<Response> fetch(StringView method, StringView host, u16 port, StringView path)
{
    if (!HTTP::is_method(method))
        return Error::from_string_literal("bad method");
    if (path.is_empty() || path[0] != '/')
        return Error::from_string_literal("path must be origin-form");
    for (char c : path) {
        if (static_cast<u8>(c) <= ' ' || c == 0x7f)
            return Error::from_string_literal("bad path byte");
    }
    auto ipv4 = TRY(resolve_ipv4(host));
    auto connection = TRY(dial_tcp(ipv4, port));

    StringBuilder request;
    request.append(HTTP::normalize_method(method));
    request.append(' ');
    request.append(path);
    request.append(" HTTP/1.1\r\nHost: "sv);
    request.append(host);
    if (port != 80)
        request.appendff(":{}", port);
    request.append("\r\nConnection: close\r\n\r\n"sv);
    TRY(write_all(connection.data.fd, request.string_view()));

    // Connection: close, so EOF frames the response; Content-Length
    // and chunked are still honoured when present.
    auto raw = TRY(read_to_eof(connection.data.fd, max_header_bytes + max_body_bytes));
    StringView text(raw);
    auto head_end = text.find("\r\n\r\n"sv);
    size_t separator = 4;
    if (!head_end.has_value()) {
        head_end = text.find("\n\n"sv);
        separator = 2;
    }
    if (!head_end.has_value() || *head_end > max_header_bytes)
        return Error::from_string_literal("http: no header terminator");
    auto head = text.substring_view(0, *head_end);
    auto body_text = text.substring_view(*head_end + separator);

    Response response;
    bool first_line = true;
    for (auto line : head.split_view('\n')) {
        line = line.trim("\r"sv, AK::TrimMode::Right);
        if (first_line) {
            first_line = false;
            // "HTTP/1.x NNN reason"
            GenericLexer lexer(line);
            if (!lexer.consume_specific("HTTP/"sv))
                return Error::from_string_literal("http: bad status line");
            lexer.consume_until(' ');
            if (!lexer.consume_specific(' '))
                return Error::from_string_literal("http: bad status line");
            auto code_text = lexer.consume_until(' ');
            auto code = code_text.to_number<u32>();
            if (!code.has_value() || !HTTP::is_valid_status_code(*code))
                return Error::from_string_literal("http: bad status code");
            response.status_code = *code;
            auto reason = lexer.tell_remaining() > 0 ? lexer.consume_all().trim(" "sv, AK::TrimMode::Left) : StringView {};
            response.reason_phrase = reason.is_empty() ? ByteString(HTTP::reason_phrase_for_code(*code)) : ByteString(reason);
            continue;
        }
        auto colon = line.find(':');
        if (!colon.has_value())
            return Error::from_string_literal("http: bad header line");
        auto name = line.substring_view(0, *colon).trim(" \t"sv);
        auto value = line.substring_view(*colon + 1).trim(" \t"sv);
        if (!HTTP::is_token(name))
            return Error::from_string_literal("http: bad header name");
        TRY(response.headers.try_append(Header { ByteString(name), ByteString(value) }));
    }

    if (response.header("transfer-encoding"sv).contains("chunked"sv, AK::CaseSensitivity::CaseInsensitive)) {
        response.body = TRY(decode_chunked(body_text));
    } else if (auto length = response.header("content-length"sv).to_number<size_t>(); length.has_value()) {
        if (body_text.length() < *length)
            return Error::from_string_literal("http: truncated body");
        response.body = TRY(ByteBuffer::copy(body_text.substring_view(0, *length).bytes()));
    } else {
        response.body = TRY(ByteBuffer::copy(body_text.bytes()));
    }
    if (response.body.size() > max_body_bytes)
        return Error::from_string_literal("http body too large");
    return response;
}

} // namespace r9::http
