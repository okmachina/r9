// r9 implementation of the LibHTTP Rust FFI surface the vendored
// closure links against, plus the /net-files HTTP client declared
// in http_client.h (#193) — hand-written r9 code, NOT upstream
// Ladybird code. EXPERIMENT ONLY (R9_EXPERIMENTAL_HTTP_SHIM):
// Dot's #204 proves the real pinned libhttp_rust; this stand-in
// is deleted and the gate removed when that provider merges and
// links into akhello. See http_client.h for the framing rules
// and upstream/GAPS.md for the exact limits. — Muse (ok machina)

#include "http_client.h"

#include <AK/AllOf.h>
#include <AK/ByteBuffer.h>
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
// Chunk framing + trailers may add overhead over the body cap,
// but the raw buffered coding is still bounded.
constexpr size_t max_chunked_raw_bytes = max_body_bytes + max_header_bytes;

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

bool is_valid_dns_name(StringView host)
{
    if (host.is_empty() || host.length() > 253)
        return false;
    for (auto label : host.split_view('.')) {
        if (label.is_empty() || label.length() > 63 || label.starts_with('-') || label.ends_with('-'))
            return false;
        for (char c : label) {
            bool ok = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '-';
            if (!ok)
                return false;
        }
    }
    return true;
}

// ndb/dns file contract (user/libc/src/net.rs): open /net/dns,
// write "<host> ip", seek to offset 0, read "<owner> ip <ipv4>".
// The seek matters: write advances the shared file offset and
// ndbdns reads replies at that offset, so a CNAME answer with a
// shorter owner name would be skipped into (Codex, #196).
ErrorOr<ByteString> resolve_ipv4(StringView host)
{
    if (detail::is_ipv4_literal(host))
        return ByteString(host);
    if (!is_valid_dns_name(host))
        return Error::from_string_literal("bad host name");
    Fd dns;
    dns.fd = open("/net/dns", O_RDWR);
    if (dns.fd < 0)
        return Error::from_errno(errno ? errno : EIO);
    StringBuilder query;
    query.append(host);
    query.append(" ip"sv);
    TRY(write_all(dns.fd, query.string_view()));
    if (lseek(dns.fd, 0, SEEK_SET) < 0)
        return Error::from_errno(errno ? errno : EIO);
    char record[1024];
    auto n = read(dns.fd, record, sizeof(record));
    if (n <= 0)
        return Error::from_string_literal("dns: no address");
    return detail::parse_dns_record(StringView(record, static_cast<size_t>(n)));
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
    if (id.is_empty())
        return Error::from_string_literal("tcp clone: bad conversation id");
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

// Incremental bounded reader over the data fd: bytes are only
// ever appended up to a caller-set cap, in fixed-size reads, so
// a peer cannot force an unbounded allocation (the old
// read-to-EOF doubled past its own cap). `eof` records a clean
// close; framing decides whether EOF is acceptable.
struct Reader {
    int fd;
    ByteBuffer buffer;
    bool eof { false };

    // Read once more, refusing to grow past `cap` buffered bytes.
    ErrorOr<void> fill(size_t cap)
    {
        if (eof)
            return {};
        if (buffer.size() >= cap)
            return Error::from_string_literal("http response too large");
        u8 chunk[8192];
        size_t want = cap - buffer.size();
        if (want > sizeof(chunk))
            want = sizeof(chunk);
        auto n = read(fd, chunk, want);
        if (n < 0)
            return Error::from_errno(errno ? errno : EIO);
        if (n == 0) {
            eof = true;
            return {};
        }
        TRY(buffer.try_append(chunk, static_cast<size_t>(n)));
        return {};
    }

    StringView view() const { return StringView(buffer); }
};

} // namespace

StringView Response::header(StringView name) const
{
    for (auto const& header : headers) {
        if (header.name.equals_ignoring_ascii_case(name))
            return header.value;
    }
    return {};
}

namespace detail {

bool is_ipv4_literal(StringView host)
{
    int parts = 0;
    for (auto part : host.split_view('.')) {
        ++parts;
        if (part.is_empty() || part.length() > 3)
            return false;
        if (part.length() > 1 && part[0] == '0')
            return false; // Leading zeros are octal-ambiguous.
        unsigned value = 0;
        for (char c : part) {
            if (c < '0' || c > '9')
                return false;
            value = value * 10 + static_cast<unsigned>(c - '0');
        }
        if (value > 255)
            return false;
    }
    return parts == 4;
}

ErrorOr<ByteString> parse_dns_record(StringView record)
{
    // Exactly "<owner> ip <ipv4>", fields separated by spaces or
    // tabs (ndbdns %R format); the owner may be a CNAME target,
    // so it is validated as a name, not matched to the query.
    // Scanning arbitrary tokens for an address is not parsing.
    StringView fields[4];
    size_t count = 0;
    size_t at = 0;
    while (at < record.length()) {
        while (at < record.length() && (record[at] == ' ' || record[at] == '\t' || record[at] == '\r' || record[at] == '\n'))
            ++at;
        if (at >= record.length())
            break;
        size_t start = at;
        while (at < record.length() && record[at] != ' ' && record[at] != '\t' && record[at] != '\r' && record[at] != '\n')
            ++at;
        if (count >= 4)
            return Error::from_string_literal("dns: bad reply");
        fields[count++] = record.substring_view(start, at - start);
    }
    if (count != 3 || !is_valid_dns_name(fields[0]) || fields[1] != "ip"sv || !is_ipv4_literal(fields[2]))
        return Error::from_string_literal("dns: bad reply");
    return ByteString(fields[2]);
}

ErrorOr<Head> parse_head(StringView method, StringView head)
{
    Head parsed;
    auto& response = parsed.response;

    // Lines are CRLF-separated; a bare LF or CR anywhere is
    // malformed, not a variant to tolerate.
    for (size_t i = 0; i < head.length(); ++i) {
        if (head[i] == '\n' && (i == 0 || head[i - 1] != '\r'))
            return Error::from_string_literal("http: bare LF in head");
        if (head[i] == '\r' && (i + 1 >= head.length() || head[i + 1] != '\n'))
            return Error::from_string_literal("http: bare CR in head");
        u8 byte = static_cast<u8>(head[i]);
        if ((byte < ' ' && byte != '\t' && byte != '\r' && byte != '\n') || byte == 0x7f)
            return Error::from_string_literal("http: control byte in head");
    }

    bool first_line = true;
    size_t at = 0;
    while (true) {
        size_t end = head.length();
        if (auto crlf = head.find("\r\n"sv, at); crlf.has_value())
            end = *crlf;
        auto line = head.substring_view(at, end - at);
        if (first_line) {
            first_line = false;
            // "HTTP/1.0|1.1 NNN[ reason]", exactly.
            if (!line.starts_with("HTTP/1.0 "sv) && !line.starts_with("HTTP/1.1 "sv))
                return Error::from_string_literal("http: bad status line");
            auto rest = line.substring_view(9);
            if (rest.length() < 3)
                return Error::from_string_literal("http: bad status line");
            u32 code = 0;
            for (size_t i = 0; i < 3; ++i) {
                if (rest[i] < '0' || rest[i] > '9')
                    return Error::from_string_literal("http: bad status code");
                code = code * 10 + static_cast<u32>(rest[i] - '0');
            }
            if (!HTTP::is_valid_status_code(code))
                return Error::from_string_literal("http: bad status code");
            StringView reason;
            if (rest.length() > 3) {
                if (rest[3] != ' ')
                    return Error::from_string_literal("http: bad status line");
                reason = rest.substring_view(4);
            }
            response.status_code = code;
            response.reason_phrase = reason.is_empty() ? ByteString(HTTP::reason_phrase_for_code(code)) : ByteString(reason);
        } else {
            if (line.is_empty() || line[0] == ' ' || line[0] == '\t')
                return Error::from_string_literal("http: bad header line");
            auto colon = line.find(':');
            if (!colon.has_value() || *colon == 0)
                return Error::from_string_literal("http: bad header line");
            auto name = line.substring_view(0, *colon);
            auto value = line.substring_view(*colon + 1).trim(" \t"sv);
            if (!HTTP::is_token(name))
                return Error::from_string_literal("http: bad header name");
            TRY(response.headers.try_append(Header { ByteString(name), ByteString(value) }));
        }
        if (end == head.length())
            break;
        at = end + 2;
    }

    if (response.status_code >= 100 && response.status_code < 200)
        return Error::from_string_literal("http: 1xx interim response unsupported");

    // Presence is checked separately from value: a malformed
    // Content-Length is an error, never "absent" (the Fetch
    // length API returning Null for bad digits is the same trap).
    size_t content_length_count = 0;
    StringView content_length_value;
    size_t transfer_encoding_count = 0;
    for (auto const& header : response.headers) {
        if (header.name.equals_ignoring_ascii_case("content-length"sv)) {
            ++content_length_count;
            content_length_value = header.value;
        } else if (header.name.equals_ignoring_ascii_case("transfer-encoding"sv)) {
            ++transfer_encoding_count;
        }
    }
    if (content_length_count > 1)
        return Error::from_string_literal("http: duplicate Content-Length");
    if (transfer_encoding_count > 0 && content_length_count > 0)
        return Error::from_string_literal("http: Transfer-Encoding with Content-Length");

    if (transfer_encoding_count > 0) {
        // The coding list must be exactly "chunked": substring
        // matching would accept "notchunked", and any other
        // coding (gzip, …) is unsupported, not ignorable.
        size_t codings = 0;
        bool chunked = false;
        for (auto const& header : response.headers) {
            if (!header.name.equals_ignoring_ascii_case("transfer-encoding"sv))
                continue;
            for (auto coding : header.value.split_view(',')) {
                ++codings;
                chunked = coding.trim(" \t"sv).equals_ignoring_ascii_case("chunked"sv);
            }
        }
        if (codings != 1 || !chunked)
            return Error::from_string_literal("http: unsupported Transfer-Encoding");
        parsed.framing = Framing::Chunked;
    } else if (content_length_count == 1) {
        if (content_length_value.is_empty())
            return Error::from_string_literal("http: malformed Content-Length");
        size_t length = 0;
        for (char c : content_length_value) {
            if (c < '0' || c > '9')
                return Error::from_string_literal("http: malformed Content-Length");
            length = length * 10 + static_cast<size_t>(c - '0');
            if (length > max_body_bytes)
                return Error::from_string_literal("http body too large");
        }
        parsed.framing = Framing::Length;
        parsed.length = length;
    } else {
        parsed.framing = Framing::UntilEof;
    }

    // HEAD responses carry no body; their Content-Length
    // describes the corresponding GET. 204/304 likewise.
    if (method.equals_ignoring_ascii_case("HEAD"sv) || response.status_code == 204 || response.status_code == 304)
        parsed.framing = Framing::None;
    return parsed;
}

ErrorOr<ByteBuffer> decode_chunked(StringView body, size_t& consumed, bool& incomplete)
{
    consumed = 0;
    incomplete = false;
    auto out = TRY(ByteBuffer::create_uninitialized(0));
    size_t at = 0;

    auto truncated = [&]() -> Error {
        incomplete = true;
        return Error::from_string_literal("chunked: truncated");
    };

    while (true) {
        // Size line, CRLF-terminated, hex size with optional
        // ";extension". LF-only framing is malformed.
        auto crlf = body.find("\r\n"sv, at);
        if (!crlf.has_value()) {
            if (body.find('\n', at).has_value())
                return Error::from_string_literal("chunked: LF-only framing");
            return truncated();
        }
        auto size_text = body.substring_view(at, *crlf - at);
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
        at = *crlf + 2;

        if (chunk_size == 0) {
            // Trailer lines, each CRLF-terminated, ending with an
            // empty line. A missing terminator is truncation,
            // never a complete body.
            while (true) {
                auto trailer_end = body.find("\r\n"sv, at);
                if (!trailer_end.has_value()) {
                    if (body.find('\n', at).has_value())
                        return Error::from_string_literal("chunked: LF-only trailer");
                    return truncated();
                }
                if (*trailer_end == at) {
                    consumed = at + 2;
                    return out;
                }
                auto trailer = body.substring_view(at, *trailer_end - at);
                auto colon = trailer.find(':');
                if (!colon.has_value() || *colon == 0 || !HTTP::is_token(trailer.substring_view(0, *colon)))
                    return Error::from_string_literal("chunked: bad trailer");
                at = *trailer_end + 2;
            }
        }

        if (body.length() - at < chunk_size)
            return truncated();
        TRY(out.try_append(body.substring_view(at, chunk_size).bytes()));
        if (out.size() > max_body_bytes)
            return Error::from_string_literal("http body too large");
        at += chunk_size;
        if (body.length() - at < 2)
            return truncated();
        if (body.substring_view(at, 2) != "\r\n"sv)
            return Error::from_string_literal("chunked: missing CRLF");
        at += 2;
    }
}

} // namespace detail

ErrorOr<Response> fetch(StringView method, StringView host, u16 port, StringView path)
{
    if (!HTTP::is_method(method))
        return Error::from_string_literal("bad method");
    auto normalized_method = HTTP::normalize_method(method);
    if (path.is_empty() || path[0] != '/')
        return Error::from_string_literal("path must be origin-form");
    for (char c : path) {
        if (static_cast<u8>(c) <= ' ' || c == 0x7f)
            return Error::from_string_literal("bad path byte");
    }
    auto ipv4 = TRY(resolve_ipv4(host));
    auto connection = TRY(dial_tcp(ipv4, port));

    StringBuilder request;
    request.append(normalized_method);
    request.append(' ');
    request.append(path);
    request.append(" HTTP/1.1\r\nHost: "sv);
    request.append(host);
    if (port != 80)
        request.appendff(":{}", port);
    request.append("\r\nConnection: close\r\n\r\n"sv);
    TRY(write_all(connection.data.fd, request.string_view()));

    // Header block first, bounded: read only until the CRLFCRLF
    // terminator is buffered (or the cap/EOF proves there is
    // none), never the whole response before checking the bound.
    Reader reader { connection.data.fd, TRY(ByteBuffer::create_uninitialized(0)), false };
    size_t head_end = 0;
    while (true) {
        if (auto at = reader.view().find("\r\n\r\n"sv); at.has_value()) {
            head_end = *at;
            break;
        }
        if (reader.buffer.size() > max_header_bytes)
            return Error::from_string_literal("http: header block too large");
        if (reader.eof)
            return Error::from_string_literal("http: no header terminator");
        TRY(reader.fill(max_header_bytes + 4));
    }
    if (head_end > max_header_bytes)
        return Error::from_string_literal("http: header block too large");
    auto parsed = TRY(detail::parse_head(normalized_method, reader.view().substring_view(0, head_end)));
    auto& response = parsed.response;
    size_t body_at = head_end + 4;

    switch (parsed.framing) {
    case detail::Framing::None:
        // No body is read; anything already buffered past the
        // head is a peer sending a body it must not send.
        if (reader.buffer.size() > body_at)
            return Error::from_string_literal("http: body on no-body response");
        break;
    case detail::Framing::Length: {
        // Exactly length bytes; a correctly framed response on
        // a connection the peer leaves open completes without
        // waiting for EOF.
        while (reader.buffer.size() - body_at < parsed.length) {
            if (reader.eof)
                return Error::from_string_literal("http: truncated body");
            TRY(reader.fill(body_at + parsed.length));
        }
        if (reader.buffer.size() - body_at > parsed.length)
            return Error::from_string_literal("http: trailing bytes after body");
        response.body = TRY(ByteBuffer::copy(reader.view().substring_view(body_at, parsed.length).bytes()));
        break;
    }
    case detail::Framing::Chunked: {
        while (true) {
            size_t consumed = 0;
            bool incomplete = false;
            auto decoded = detail::decode_chunked(reader.view().substring_view(body_at), consumed, incomplete);
            if (!decoded.is_error()) {
                if (reader.buffer.size() - body_at > consumed)
                    return Error::from_string_literal("http: trailing bytes after chunked body");
                response.body = decoded.release_value();
                break;
            }
            if (!incomplete)
                return decoded.release_error();
            if (reader.eof)
                return Error::from_string_literal("chunked: truncated");
            TRY(reader.fill(body_at + max_chunked_raw_bytes));
        }
        break;
    }
    case detail::Framing::UntilEof: {
        while (!reader.eof)
            TRY(reader.fill(body_at + max_body_bytes));
        if (reader.buffer.size() - body_at > max_body_bytes)
            return Error::from_string_literal("http body too large");
        response.body = TRY(ByteBuffer::copy(reader.view().substring_view(body_at).bytes()));
        break;
    }
    }
    return response;
}

} // namespace r9::http
