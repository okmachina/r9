// LibURL-shaped URL parser for r9 (Ladybird epic #88, issue #158).
//
// Hand-written WHATWG-URL-ish subset. No upstream Ladybird code is
// copied; the shape (namespace URL, class URL, parse against an
// optional base, serialize, percent-encode sets) follows what LibURL
// consumers expect so real LibURL can replace this file later.
//
// Base: origin/main's merged std-subset headers (std::string /
// string_view / optional). The AK-shaped headers live only on the
// unmerged PR #157, so this does not stack on it; swapping
// std::string for AK::String once #157 lands is mechanical.
//
// What works: scheme/authority (userinfo, host, port)/path/query/
// fragment parsing, special schemes (http/https/ws/wss/ftp/file)
// with default-port elision and backslash-as-slash, opaque paths
// (mailto:, data:, about:), relative resolution against a base
// (empty, ?query, #fragment, //authority, /absolute, merged
// relative path), dot-segment removal (incl. %2e spellings),
// percent-encode sets per component, percent-decode, IPv4
// (decimal 1-4 part forms) and bracketed IPv6 validation,
// serialization and serialized origin.
//
// Honest limits (also in tools/ladybird/README.md): no IDNA /
// punycode (a non-ASCII host is an error, not a conversion),
// hex/octal IPv4 forms are rejected explicitly rather than parsed
// (decimal only), no Windows drive-letter handling, no
// WHATWG validation-error taxonomy (invalid percent sequences in a
// path stay literal, as in browsers; the strict decoder reports
// them), setters (set_host etc.) not implemented yet, input bytes
// are assumed UTF-8 and non-ASCII path/query/fragment bytes are
// percent-encoded byte-wise. Allocation failure aborts via the
// std-subset string (exceptions are OFF); parse errors are values.
// — Muse (ok machina)
#pragma once
#include <cstddef>
#include <cstdint>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

namespace URL {

enum class ParseError {
    None,
    EmptyInput,     // nothing left after trimming, and no base
    MissingScheme,  // relative reference without a base
    InvalidScheme,  // ':' present but scheme is not alpha-led
    MissingHost,    // special scheme (not file) with empty host
    InvalidHost,    // forbidden host code point / non-ASCII host
    InvalidIPv4,
    InvalidIPv6,
    InvalidPort,    // non-digit port
    PortOutOfRange, // port > 65535
    OpaqueBase,     // relative reference against a cannot-be-a-base URL
};

inline std::string_view to_string(ParseError e) {
    switch (e) {
    case ParseError::None: return "none";
    case ParseError::EmptyInput: return "empty input";
    case ParseError::MissingScheme: return "missing scheme";
    case ParseError::InvalidScheme: return "invalid scheme";
    case ParseError::MissingHost: return "missing host";
    case ParseError::InvalidHost: return "invalid host";
    case ParseError::InvalidIPv4: return "invalid IPv4 address";
    case ParseError::InvalidIPv6: return "invalid IPv6 address";
    case ParseError::InvalidPort: return "invalid port";
    case ParseError::PortOutOfRange: return "port out of range";
    case ParseError::OpaqueBase: return "relative reference against opaque-path base";
    }
    return "unknown";
}

// Percent-encode sets, WHATWG-shaped. A byte is encoded when it is
// a C0 control, >= 0x7F, or listed for the set. '%' itself is never
// encoded, so existing %XX sequences survive a parse/serialize
// round trip (and a stray '%' stays literal, as in browsers).
enum class PercentEncodeSet { C0Control, Fragment, Query, SpecialQuery, Path, Userinfo, Component };

namespace detail {
inline bool is_alpha(char c) { return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z'); }
inline bool is_digit(char c) { return c >= '0' && c <= '9'; }
inline bool is_alnum(char c) { return is_alpha(c) || is_digit(c); }
inline char to_lower(char c) { return (c >= 'A' && c <= 'Z') ? static_cast<char>(c - 'A' + 'a') : c; }
inline int hex_value(char c) {
    if (is_digit(c)) return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
}
inline bool in_set(PercentEncodeSet set, unsigned char c) {
    if (c <= 0x1F || c >= 0x7F) return true; // C0 controls + DEL/non-ASCII bytes
    switch (set) {
    case PercentEncodeSet::C0Control:
        return false; // only the C0/DEL/non-ASCII rule above
    case PercentEncodeSet::Fragment:
        return c == ' ' || c == '"' || c == '<' || c == '>' || c == '`';
    case PercentEncodeSet::Query:
        return c == ' ' || c == '"' || c == '#' || c == '<' || c == '>';
    case PercentEncodeSet::SpecialQuery:
        return c == ' ' || c == '"' || c == '#' || c == '<' || c == '>' || c == '\'';
    case PercentEncodeSet::Path:
        return c == ' ' || c == '"' || c == '#' || c == '<' || c == '>' || c == '?' ||
               c == '^' || c == '`' || c == '{' || c == '}';
    case PercentEncodeSet::Userinfo:
        return c == ' ' || c == '"' || c == '#' || c == '<' || c == '>' || c == '?' ||
               c == '^' || c == '`' || c == '{' || c == '}' || c == '/' || c == ':' ||
               c == ';' || c == '=' || c == '@' || c == '[' || c == '\\' || c == ']' || c == '|';
    case PercentEncodeSet::Component:
        return !is_alnum(static_cast<char>(c)) && c != '-' && c != '_' && c != '.' &&
               c != '!' && c != '~' && c != '*' && c != '\'' && c != '(' && c != ')';
    }
    return false;
}
} // namespace detail

inline std::string percent_encode(std::string_view input, PercentEncodeSet set) {
    static constexpr char hex[] = "0123456789ABCDEF";
    std::string out;
    for (char ch : input) {
        auto c = static_cast<unsigned char>(ch);
        if (detail::in_set(set, c)) {
            out.push_back('%');
            out.push_back(hex[c >> 4]);
            out.push_back(hex[c & 0xF]);
        } else {
            out.push_back(ch);
        }
    }
    return out;
}

// Strict percent-decode: a '%' not followed by two hex digits is an
// error (nullopt). '+' is literal — form encoding is not URL
// encoding. Decoded bytes are returned as-is (no UTF-8 validation).
inline std::optional<std::string> percent_decode(std::string_view input) {
    std::string out;
    for (std::size_t i = 0; i < input.size(); ++i) {
        if (input[i] == '%') {
            if (i + 2 >= input.size()) return std::nullopt;
            int hi = detail::hex_value(input[i + 1]);
            int lo = detail::hex_value(input[i + 2]);
            if (hi < 0 || lo < 0) return std::nullopt;
            out.push_back(static_cast<char>(hi * 16 + lo));
            i += 2;
        } else {
            out.push_back(input[i]);
        }
    }
    return out;
}

inline bool is_special_scheme(std::string_view scheme) {
    return scheme == "http" || scheme == "https" || scheme == "ws" || scheme == "wss" ||
           scheme == "ftp" || scheme == "file";
}

inline std::optional<std::uint16_t> default_port(std::string_view scheme) {
    if (scheme == "http" || scheme == "ws") return 80;
    if (scheme == "https" || scheme == "wss") return 443;
    if (scheme == "ftp") return 21;
    return std::nullopt;
}

class URL {
public:
    struct ParseResult; // defined below (holds an optional<URL>)

    URL() = default;

    static ParseResult parse(std::string_view input, const URL* base = nullptr);

    std::string_view scheme() const { return scheme_; }
    std::string_view username() const { return username_; }
    std::string_view password() const { return password_; }
    bool has_password() const { return has_password_; }
    // Serialized host: reg-name lowercased, IPv4 dotted quad, IPv6
    // with brackets. nullopt = no authority (opaque path / plain
    // path); engaged-but-empty = authority with empty host
    // (file:///..., foo:///path).
    std::optional<std::string_view> host() const {
        if (!has_authority_) return std::nullopt;
        return std::string_view(host_);
    }
    std::optional<std::uint16_t> port() const { return port_; }
    std::string_view path() const { return path_; }
    std::optional<std::string_view> query() const {
        if (!query_) return std::nullopt;
        return std::string_view(*query_);
    }
    std::optional<std::string_view> fragment() const {
        if (!fragment_) return std::nullopt;
        return std::string_view(*fragment_);
    }
    bool has_authority() const { return has_authority_; }
    bool cannot_be_a_base() const { return opaque_path_; }
    bool is_special() const { return is_special_scheme(scheme_); }

    std::string serialize() const {
        std::string out(scheme_);
        out.push_back(':');
        if (has_authority_) {
            out.append("//");
            if (!username_.empty() || has_password_) {
                out.append(username_);
                if (has_password_) {
                    out.push_back(':');
                    out.append(password_);
                }
                out.push_back('@');
            }
            out.append(host_);
            if (port_) {
                out.push_back(':');
                append_number(out, *port_);
            }
        }
        // An authority-free path beginning "//" would reparse as an
        // authority; WHATWG serializes it with a "/." prefix.
        if (!has_authority_ && path_.size() >= 2 && path_[0] == '/' && path_[1] == '/')
            out.append("/.");
        out.append(path_);
        if (query_) {
            out.push_back('?');
            out.append(*query_);
        }
        if (fragment_) {
            out.push_back('#');
            out.append(*fragment_);
        }
        return out;
    }

    // WHATWG serialized origin: scheme://host[:port] for tuple
    // origins, "null" for opaque ones (file, opaque paths, ...).
    std::string serialized_origin() const {
        std::string_view scheme = scheme_;
        if (!has_authority_ || scheme == "file" ||
            !(scheme == "http" || scheme == "https" || scheme == "ws" ||
              scheme == "wss" || scheme == "ftp"))
            return "null";
        std::string out(scheme_);
        out.append("://");
        out.append(host_);
        if (port_) {
            out.push_back(':');
            append_number(out, *port_);
        }
        return out;
    }

    template <typename T>
    static bool opt_eq(const std::optional<T>& a, const std::optional<T>& b) {
        if (a.has_value() != b.has_value()) return false;
        return !a || *a == *b;
    }
    friend bool operator==(const URL& a, const URL& b) {
        return a.scheme_ == b.scheme_ && a.username_ == b.username_ &&
               a.password_ == b.password_ && a.has_password_ == b.has_password_ &&
               a.has_authority_ == b.has_authority_ && a.host_ == b.host_ &&
               opt_eq(a.port_, b.port_) && a.path_ == b.path_ &&
               opt_eq(a.query_, b.query_) && opt_eq(a.fragment_, b.fragment_) &&
               a.opaque_path_ == b.opaque_path_;
    }
    friend bool operator!=(const URL& a, const URL& b) { return !(a == b); }

private:
    static void append_number(std::string& out, std::uint32_t n) {
        char buf[10];
        int i = 10;
        do {
            buf[--i] = static_cast<char>('0' + n % 10);
            n /= 10;
        } while (n);
        out.append(buf + i, static_cast<std::size_t>(10 - i));
    }

    std::string scheme_;
    std::string username_;
    std::string password_;
    bool has_password_ = false;
    bool has_authority_ = false;
    std::string host_;
    std::optional<std::uint16_t> port_;
    std::string path_;
    std::optional<std::string> query_;
    std::optional<std::string> fragment_;
    bool opaque_path_ = false;

    friend struct Parser;
};

struct URL::ParseResult {
    std::optional<URL> url;
    ParseError error = ParseError::None;
    explicit operator bool() const { return url.has_value(); }
};

namespace detail {

// WHATWG input preprocessing: strip leading/trailing C0-or-space,
// remove every ASCII tab / LF / CR anywhere.
inline std::string clean_input(std::string_view input) {
    std::size_t begin = 0, end = input.size();
    while (begin < end && static_cast<unsigned char>(input[begin]) <= 0x20) ++begin;
    while (end > begin && static_cast<unsigned char>(input[end - 1]) <= 0x20) --end;
    std::string out;
    for (std::size_t i = begin; i < end; ++i) {
        char c = input[i];
        if (c != '\t' && c != '\n' && c != '\r') out.push_back(c);
    }
    return out;
}

inline std::string lowercased(std::string_view s) {
    std::string out;
    for (char c : s) out.push_back(to_lower(c));
    return out;
}

inline std::size_t rfind_char(std::string_view s, char c) {
    for (std::size_t i = s.size(); i > 0; --i)
        if (s[i - 1] == c) return i - 1;
    return std::string_view::npos;
}

// Lenient percent-decode for hosts: invalid sequences stay literal
// (the '%' is then rejected as a forbidden domain code point).
inline std::string percent_decode_lenient(std::string_view input) {
    std::string out;
    for (std::size_t i = 0; i < input.size(); ++i) {
        if (input[i] == '%' && i + 2 < input.size() && hex_value(input[i + 1]) >= 0 &&
            hex_value(input[i + 2]) >= 0) {
            out.push_back(static_cast<char>(hex_value(input[i + 1]) * 16 + hex_value(input[i + 2])));
            i += 2;
        } else {
            out.push_back(input[i]);
        }
    }
    return out;
}

inline bool is_dot_segment(std::string_view seg) {
    if (seg == ".") return true;
    std::string s = lowercased(seg);
    return std::string_view(s) == "%2e";
}
inline bool is_double_dot_segment(std::string_view seg) {
    std::string s = lowercased(seg);
    std::string_view v(s);
    return v == ".." || v == ".%2e" || v == "%2e." || v == "%2e%2e";
}

// Dot-segment removal over an absolute (leading-'/') or empty path,
// percent-encoding each surviving segment with the path set.
// Empty segments are preserved ("//" in a path stays).
inline std::string normalize_path(std::string_view path) {
    if (path.empty()) return {};
    std::vector<std::string> segments;
    std::size_t i = (path[0] == '/') ? 1 : 0;
    bool trailing_slash = false;
    while (true) {
        std::size_t slash = path.find(std::string_view("/"), i);
        std::string_view seg = (slash == std::string_view::npos)
                                   ? path.substr(i)
                                   : path.substr(i, slash - i);
        bool last = slash == std::string_view::npos;
        if (is_double_dot_segment(seg)) {
            if (!segments.empty()) segments.pop_back();
            trailing_slash = true;
        } else if (is_dot_segment(seg)) {
            trailing_slash = true;
        } else {
            // An empty last segment is represented in `segments`
            // itself; only a terminal dot segment needs a slash
            // appended beyond the join ("/a//." -> "/a//", where
            // the join alone gives "/a/").
            segments.push_back(percent_encode(seg, PercentEncodeSet::Path));
            trailing_slash = false;
        }
        if (last) break;
        i = slash + 1;
    }
    std::string out;
    if (path[0] == '/') out.push_back('/');
    for (std::size_t k = 0; k < segments.size(); ++k) {
        if (k) out.push_back('/');
        out.append(segments[k]);
    }
    if (trailing_slash && !(segments.empty() && std::string_view(out) == "/")) out.push_back('/');
    return out;
}

} // namespace detail

struct Parser {
    using Result = URL::ParseResult;

    static Result fail(ParseError e) { return {std::nullopt, e}; }
    static Result ok(URL u) { return {std::optional<URL>(std::move(u)), ParseError::None}; }

    // Split "?query" off the tail of `rest` into url (fragment was
    // already split by parse()).
    static void split_query(URL& url, std::string_view& rest) {
        std::size_t q = rest.find(std::string_view("?"));
        if (q != std::string_view::npos) {
            auto set = url.is_special() ? PercentEncodeSet::SpecialQuery : PercentEncodeSet::Query;
            url.query_ = percent_encode(rest.substr(q + 1), set);
            rest = rest.substr(0, q);
        }
    }

    static ParseError parse_host(std::string_view raw, bool special, bool is_file,
                                 std::string& out) {
        using namespace detail;
        if (!raw.empty() && raw[0] == '[') {
            // Bracketed IPv6 (the ']' was located by the caller).
            std::string_view inner = raw.substr(1, raw.size() - 2);
            std::uint16_t groups[8];
            if (!parse_ipv6(inner, groups)) return ParseError::InvalidIPv6;
            // Canonical serialization (lowercase, longest zero run
            // compressed), so equivalent spellings compare equal
            // as hosts and in serialized origins.
            out = "[";
            out.append(serialize_ipv6(groups));
            out.push_back(']');
            return ParseError::None;
        }
        if (raw.empty()) {
            if (special && !is_file) return ParseError::MissingHost;
            out.clear();
            return ParseError::None;
        }
        if (!special) {
            // Opaque host: percent escapes are preserved as-is
            // ("h%41" is not "hA", "h%2Fx" is a valid host), so
            // validate and encode the raw input, never a decoded
            // form. Forbidden code points are an error; C0 /
            // non-ASCII bytes percent-encode (C0 control set).
            for (char ch : raw) {
                auto c = static_cast<unsigned char>(ch);
                if (c == 0 || ch == '\t' || ch == '\n' || ch == '\r' || ch == ' ' ||
                    ch == '#' || ch == '/' || ch == ':' || ch == '<' || ch == '>' ||
                    ch == '?' || ch == '@' || ch == '[' || ch == '\\' || ch == ']' ||
                    ch == '^' || ch == '|')
                    return ParseError::InvalidHost;
            }
            out = percent_encode(raw, PercentEncodeSet::C0Control);
            return ParseError::None;
        }
        std::string decoded = percent_decode_lenient(raw);
        // Domain: no IDNA in this subset — non-ASCII is an error.
        for (char ch : decoded) {
            auto c = static_cast<unsigned char>(ch);
            if (c >= 0x80) return ParseError::InvalidHost;
            if (c <= 0x1F || c == 0x7F || ch == ' ' || ch == '#' || ch == '%' ||
                ch == '/' || ch == ':' || ch == '<' || ch == '>' || ch == '?' ||
                ch == '@' || ch == '[' || ch == '\\' || ch == ']' || ch == '^' ||
                ch == '|')
                return ParseError::InvalidHost;
        }
        std::string host = lowercased(decoded);
        if (is_file && std::string_view(host) == "localhost") {
            out.clear();
            return ParseError::None;
        }
        // IPv4 if the last label is numeric. This subset is
        // decimal-only: hex ("0x7f000001") and octal-looking
        // ("0177.0.0.1") forms are rejected explicitly by
        // parse_ipv4 instead of slipping through as reg-names or
        // being read as decimal, either of which would mint a
        // misleading origin.
        if (ends_in_number(host) || last_label_is_hex_number(host)) {
            return parse_ipv4(host, out);
        }
        out = host;
        return ParseError::None;
    }

    // The last label, ignoring one trailing dot (WHATWG
    // ends-in-a-number). A single backward scan of that label
    // only: no recursion, so a long run of trailing dots is O(1)
    // here and a long label is O(label), never quadratic.
    static std::string_view last_label(std::string_view host) {
        std::size_t end = host.size();
        if (end > 0 && host[end - 1] == '.') --end;
        std::size_t start = end;
        while (start > 0 && host[start - 1] != '.') --start;
        return host.substr(start, end - start);
    }

    static bool ends_in_number(std::string_view host) {
        using namespace detail;
        std::string_view last = last_label(host);
        if (last.empty()) return false;
        for (char c : last)
            if (!is_digit(c)) return false;
        return true;
    }

    // "0x" followed by hex digits (possibly none, as WHATWG's IPv4
    // number parser accepts): a numeric form this subset rejects.
    static bool last_label_is_hex_number(std::string_view host) {
        using namespace detail;
        std::string_view last = last_label(host);
        if (last.size() < 2 || last[0] != '0' || last[1] != 'x') return false;
        for (std::size_t i = 2; i < last.size(); ++i)
            if (hex_value(last[i]) < 0) return false;
        return true;
    }

    static ParseError parse_ipv4(std::string_view host, std::string& out) {
        using namespace detail;
        std::uint32_t parts[4];
        std::size_t count = 0;
        std::size_t i = 0;
        while (true) {
            std::size_t dot = host.find(std::string_view("."), i);
            std::string_view part = (dot == std::string_view::npos)
                                        ? host.substr(i)
                                        : host.substr(i, dot - i);
            bool last = dot == std::string_view::npos;
            if (part.empty()) {
                if (last && count > 0) break; // trailing dot
                return ParseError::InvalidIPv4;
            }
            if (count >= 4) return ParseError::InvalidIPv4;
            // Decimal only: a leading zero makes the part an
            // octal form in browsers ("0177" is 127 there, not
            // 177), so reject it rather than misread it.
            if (part.size() > 1 && part[0] == '0') return ParseError::InvalidIPv4;
            std::uint64_t value = 0;
            for (char c : part) {
                if (!is_digit(c)) return ParseError::InvalidIPv4;
                value = value * 10 + static_cast<std::uint64_t>(c - '0');
                if (value > 0xFFFFFFFFull) return ParseError::InvalidIPv4;
            }
            parts[count++] = static_cast<std::uint32_t>(value);
            if (last) break;
            i = dot + 1;
        }
        if (count == 0) return ParseError::InvalidIPv4;
        for (std::size_t k = 0; k + 1 < count; ++k)
            if (parts[k] > 255) return ParseError::InvalidIPv4;
        std::uint64_t limit = 1ull << (8 * (5 - count));
        if (parts[count - 1] >= limit) return ParseError::InvalidIPv4;
        std::uint32_t addr = parts[count - 1];
        for (std::size_t k = 0; k + 1 < count; ++k)
            addr += parts[k] << (8 * (3 - k));
        out.clear();
        for (int shift = 24; shift >= 0; shift -= 8) {
            if (shift != 24) out.push_back('.');
            URL::append_number(out, (addr >> shift) & 0xFF);
        }
        return ParseError::None;
    }

    // Strict dotted quad for an embedded IPv6 tail: exactly four
    // nonempty decimal octets, each at most 255. The general IPv4
    // parser's shortened forms and trailing dot ("::1.2.3.",
    // "::1.2.65535.") are not valid here.
    static bool parse_ipv4_quad(std::string_view s, std::uint16_t& hi, std::uint16_t& lo) {
        using namespace detail;
        std::uint32_t octet[4];
        std::size_t i = 0;
        for (int part = 0; part < 4; ++part) {
            std::size_t start = i;
            std::uint32_t value = 0;
            while (i < s.size() && is_digit(s[i])) {
                value = value * 10 + static_cast<std::uint32_t>(s[i] - '0');
                if (value > 255) return false;
                ++i;
            }
            if (i == start) return false; // empty octet
            octet[part] = value;
            if (part < 3) {
                if (i >= s.size() || s[i] != '.') return false;
                ++i;
            }
        }
        if (i != s.size()) return false;
        hi = static_cast<std::uint16_t>((octet[0] << 8) | octet[1]);
        lo = static_cast<std::uint16_t>((octet[2] << 8) | octet[3]);
        return true;
    }

    static bool parse_ipv6(std::string_view s, std::uint16_t groups[8]) {
        using namespace detail;
        for (int k = 0; k < 8; ++k) groups[k] = 0;
        if (s.empty()) return false;
        std::size_t i = 0;
        int count = 0;       // groups stored so far
        int compress_at = -1; // index where "::" expands, if any
        if (s.substr(0, 2) == "::") {
            compress_at = 0;
            i = 2;
            if (i == s.size()) return true; // "::"
        } else if (s[0] == ':') {
            return false;
        }
        while (i < s.size()) {
            if (count >= 8) return false;
            std::size_t start = i;
            std::uint32_t value = 0;
            while (i < s.size() && hex_value(s[i]) >= 0) {
                value = value * 16 + static_cast<std::uint32_t>(hex_value(s[i]));
                ++i;
            }
            if (i < s.size() && s[i] == '.') {
                // Embedded IPv4 tail counts as two groups and must
                // end the address.
                if (count > 6) return false;
                if (!parse_ipv4_quad(s.substr(start), groups[count], groups[count + 1]))
                    return false;
                count += 2;
                i = s.size();
                break;
            }
            if (i - start == 0 || i - start > 4) return false;
            groups[count++] = static_cast<std::uint16_t>(value);
            if (i == s.size()) break;
            if (s[i] != ':') return false;
            if (i + 1 < s.size() && s[i + 1] == ':') {
                if (compress_at >= 0) return false;
                compress_at = count;
                i += 2;
                if (i == s.size()) break; // trailing "::"
            } else {
                ++i;
                if (i == s.size()) return false; // trailing single ':'
            }
        }
        if (compress_at < 0) return count == 8;
        if (count >= 8) return false; // "::" must compress at least one group
        // Expand: move the tail groups to the end, zero-fill between.
        int tail = count - compress_at;
        // Backward: when "::" expands to fewer groups than the
        // tail holds, source and destination overlap.
        for (int k = tail - 1; k >= 0; --k)
            groups[8 - tail + k] = groups[compress_at + k];
        for (int k = compress_at; k < 8 - tail; ++k) groups[k] = 0;
        return true;
    }

    // WHATWG IPv6 serialization: lowercase hex, no leading zeros,
    // the longest run of two or more zero groups (first on a tie)
    // compressed to "::". Equivalent spellings serialize identically.
    static std::string serialize_ipv6(const std::uint16_t groups[8]) {
        int best_at = -1, best_len = 0;
        for (int i = 0; i < 8;) {
            if (groups[i] != 0) { ++i; continue; }
            int j = i;
            while (j < 8 && groups[j] == 0) ++j;
            if (j - i > best_len) { best_len = j - i; best_at = i; }
            i = j;
        }
        if (best_len < 2) best_at = -1;
        static constexpr char hex[] = "0123456789abcdef";
        std::string out;
        for (int i = 0; i < 8;) {
            if (i == best_at) {
                out.append("::");
                i += best_len;
                continue;
            }
            if (!out.empty() && out[out.size() - 1] != ':') out.push_back(':');
            std::uint16_t v = groups[i];
            if (v == 0) {
                out.push_back('0');
            } else {
                char buf[4];
                int n = 0;
                while (v) { buf[n++] = hex[v & 0xF]; v >>= 4; }
                while (n) out.push_back(buf[--n]);
            }
            ++i;
        }
        return out;
    }

    // Authority = [userinfo@]host[:port]. Fills url's fields.
    static ParseError parse_authority(URL& url, std::string_view authority) {
        using namespace detail;
        std::size_t at = detail::rfind_char(authority, '@');
        std::string_view hostport = authority;
        if (at != std::string_view::npos) {
            std::string_view userinfo = authority.substr(0, at);
            hostport = authority.substr(at + 1);
            std::size_t colon = userinfo.find(std::string_view(":"));
            if (colon == std::string_view::npos) {
                url.username_ = percent_encode(userinfo, PercentEncodeSet::Userinfo);
            } else {
                url.username_ = percent_encode(userinfo.substr(0, colon), PercentEncodeSet::Userinfo);
                url.password_ = percent_encode(userinfo.substr(colon + 1), PercentEncodeSet::Userinfo);
                url.has_password_ = true;
            }
        }
        std::string_view host = hostport;
        std::string_view port_str;
        bool has_port = false;
        if (!hostport.empty() && hostport[0] == '[') {
            std::size_t close = hostport.find(std::string_view("]"));
            if (close == std::string_view::npos) return ParseError::InvalidIPv6;
            host = hostport.substr(0, close + 1);
            if (close + 1 < hostport.size()) {
                if (hostport[close + 1] != ':') return ParseError::InvalidHost;
                has_port = true;
                port_str = hostport.substr(close + 2);
            }
        } else {
            std::size_t colon = hostport.find(std::string_view(":"));
            if (colon != std::string_view::npos) {
                host = hostport.substr(0, colon);
                has_port = true;
                port_str = hostport.substr(colon + 1);
            }
        }
        // A file authority carries neither credentials nor a port
        // (file://user@host/, file://host:80/ are errors, not
        // silently-dropped decoration).
        if (std::string_view(url.scheme_) == "file") {
            if (at != std::string_view::npos) return ParseError::InvalidHost;
            if (has_port) return ParseError::InvalidPort;
        }
        ParseError err = parse_host(host, url.is_special(), std::string_view(url.scheme_) == "file", url.host_);
        if (err != ParseError::None) return err;
        url.has_authority_ = true;
        if (has_port && !port_str.empty()) {
            std::uint32_t value = 0;
            for (char c : port_str) {
                if (!is_digit(c)) return ParseError::InvalidPort;
                value = value * 10 + static_cast<std::uint32_t>(c - '0');
                if (value > 65535) return ParseError::PortOutOfRange;
            }
            auto def = default_port(url.scheme_);
            if (!def || *def != value) url.port_ = static_cast<std::uint16_t>(value);
        }
        return ParseError::None;
    }

    // After an authority: rest is "" or starts with '/' (or '\\' for
    // special schemes, already the caller's concern) and may carry
    // "?query". Sets path/query on url.
    static void finish_path(URL& url, std::string_view rest) {
        split_query(url, rest);
        std::string path(rest);
        if (url.is_special())
            for (char& c : path)
                if (c == '\\') c = '/';
        url.path_ = detail::normalize_path(path);
        if (url.is_special() && url.path_.empty()) url.path_ = "/";
    }

    // Parse "//authority/path?query" (rest starts at the slashes;
    // for special schemes any run of '/' and '\\' is consumed).
    // exact_two_slashes: file URLs, where "file:///path" is an
    // empty host plus "/path". Other special schemes follow
    // WHATWG's ignore-slashes state, so "http:///path" has host
    // "path" (as in browsers), not an empty host.
    static Result parse_authority_url(URL url, std::string_view rest,
                                      bool exact_two_slashes = false) {
        std::size_t i = 0;
        if (exact_two_slashes) {
            i = 2; // "//" or "\\\\", checked by caller
        } else if (url.is_special()) {
            while (i < rest.size() && (rest[i] == '/' || rest[i] == '\\')) ++i;
        } else {
            i = 2; // exactly "//", checked by caller
        }
        std::size_t end = i;
        while (end < rest.size() && rest[end] != '/' && rest[end] != '?' &&
               !(url.is_special() && rest[end] == '\\'))
            ++end;
        ParseError err = parse_authority(url, rest.substr(i, end - i));
        if (err != ParseError::None) return fail(err);
        finish_path(url, rest.substr(end));
        return ok(std::move(url));
    }

    static Result parse_file(std::string_view rest, const URL* base) {
        URL url;
        url.scheme_ = "file";
        // file://host/path, file:///path, file:/path, file:path.
        // (No Windows drive letters in this subset.)
        if (rest.substr(0, 2) == "//" || rest.substr(0, 2) == "\\\\" ||
            rest.substr(0, 2) == "/\\" || rest.substr(0, 2) == "\\/") {
            Result r = parse_authority_url(std::move(url), rest, true);
            if (!r) return r;
            if (r.url->path_.empty()) r.url->path_ = "/";
            return r;
        }
        // Same-scheme reference against a file base resolves
        // relatively, preserving the base host: "file:rel" against
        // file:///a/b is file:///a/rel, and against file://host/a/b
        // keeps host. (Empty and "?query" forms likewise.)
        if (base && std::string_view(base->scheme_) == "file")
            return parse_relative(std::string(rest), *base);
        url.has_authority_ = true; // empty host, serialized file:///
        std::string_view path = rest;
        split_query(url, path);
        std::string p(path);
        for (char& c : p)
            if (c == '\\') c = '/';
        if (p.empty() || p[0] != '/') {
            std::string rooted("/");
            rooted.append(p);
            p = rooted;
        }
        url.path_ = detail::normalize_path(p);
        if (url.path_.empty()) url.path_ = "/";
        return ok(std::move(url));
    }

    static Result parse_absolute(std::string scheme, std::string_view rest, const URL* base) {
        URL url;
        url.scheme_ = scheme;
        if (std::string_view(scheme) == "file") return parse_file(rest, base);
        if (url.is_special()) {
            // "http:foo" against an http base is a relative
            // reference in WHATWG; without a matching base the
            // slashes are simply forgiven ("http:example.com").
            bool slashes = rest.substr(0, 2) == "//" || rest.substr(0, 2) == "\\\\" ||
                           rest.substr(0, 2) == "/\\" || rest.substr(0, 2) == "\\/";
            if (base && base->scheme_ == scheme && !slashes)
                return parse_relative(std::string(rest), *base);
            return parse_authority_url(std::move(url), rest);
        }
        if (rest.substr(0, 2) == "//") return parse_authority_url(std::move(url), rest);
        if (!rest.empty() && rest[0] == '/') {
            // Path-only URL, can be a base: foo:/a/b
            finish_path(url, rest);
            return ok(std::move(url));
        }
        // Opaque path: mailto:, data:, about:, urn:, ...
        std::string_view path = rest;
        split_query(url, path);
        // Opaque-path encode set: C0 controls, space, " < > `
        url.path_ = percent_encode(path, PercentEncodeSet::Fragment);
        url.opaque_path_ = true;
        return ok(std::move(url));
    }

    // Relative reference (no scheme) against a base. `input` has no
    // fragment (split by parse()); the caller reattaches it.
    static Result parse_relative(std::string input, const URL& base) {
        std::string_view rest(input);
        if (base.opaque_path_) {
            if (rest.empty()) return ok(base);
            return fail(ParseError::OpaqueBase);
        }
        URL url = base;
        url.fragment_ = std::nullopt;
        if (rest.empty()) return ok(std::move(url));
        if (rest[0] == '?') {
            url.query_ = percent_encode(
                rest.substr(1),
                base.is_special() ? PercentEncodeSet::SpecialQuery : PercentEncodeSet::Query);
            return ok(std::move(url));
        }
        bool slash_pair = rest.substr(0, 2) == "//" ||
                          (base.is_special() && (rest.substr(0, 2) == "\\\\" ||
                                                 rest.substr(0, 2) == "/\\" ||
                                                 rest.substr(0, 2) == "\\/"));
        if (slash_pair) {
            URL fresh;
            fresh.scheme_ = base.scheme_;
            // File bases keep exact-two-slash parsing: "///path"
            // is an empty host plus "/path", not host "path".
            return parse_authority_url(std::move(fresh), rest,
                                       std::string_view(base.scheme_) == "file");
        }
        if (rest[0] == '/' || (base.is_special() && rest[0] == '\\')) {
            url.query_ = std::nullopt;
            finish_path(url, rest);
            return ok(std::move(url));
        }
        // Merged relative path: base path up to its last '/'.
        std::string_view path_part = rest;
        url.query_ = std::nullopt;
        split_query(url, path_part);
        std::string rel(path_part);
        if (base.is_special())
            for (char& c : rel)
                if (c == '\\') c = '/';
        std::string merged;
        std::size_t last_slash = detail::rfind_char(base.path_, '/');
        if (last_slash != std::string::npos) {
            merged = base.path_.substr(0, last_slash + 1);
        } else if (base.has_authority_) {
            merged = "/";
        }
        merged.append(rel);
        url.path_ = detail::normalize_path(merged);
        if (url.is_special() && url.path_.empty()) url.path_ = "/";
        return ok(std::move(url));
    }

    static Result run(std::string_view raw_input, const URL* base) {
        using namespace detail;
        std::string input = clean_input(raw_input);
        // Fragment: everything after the first '#'.
        std::optional<std::string> fragment;
        std::size_t hash = input.find(std::string_view("#"));
        if (hash != std::string::npos) {
            fragment = percent_encode(std::string_view(input).substr(hash + 1),
                                      PercentEncodeSet::Fragment);
            input.resize(hash);
        }
        Result result = run_no_fragment(input, base);
        if (result) result.url->fragment_ = fragment;
        return result;
    }

    static Result run_no_fragment(const std::string& input, const URL* base) {
        using namespace detail;
        if (input.empty()) {
            if (base) return parse_relative(input, *base);
            return fail(ParseError::EmptyInput);
        }
        // Scheme: alpha (alnum / '+' / '-' / '.')* ':' — a '/', '?'
        // (or end) before any ':' means there is no scheme.
        std::size_t i = 0;
        if (is_alpha(input[0])) {
            i = 1;
            while (i < input.size() &&
                   (is_alnum(input[i]) || input[i] == '+' || input[i] == '-' || input[i] == '.'))
                ++i;
        }
        if (i > 0 && i < input.size() && input[i] == ':') {
            std::string scheme = lowercased(std::string_view(input).substr(0, i));
            return parse_absolute(std::move(scheme),
                                  std::string_view(input).substr(i + 1), base);
        }
        // No (valid) scheme. A ':' in the first segment with no base
        // is an invalid scheme, not a missing one ("1http://x").
        if (!base) {
            std::size_t colon = input.find(std::string_view(":"));
            std::size_t slash = input.find(std::string_view("/"));
            std::size_t qmark = input.find(std::string_view("?"));
            if (colon != std::string::npos &&
                (slash == std::string::npos || colon < slash) &&
                (qmark == std::string::npos || colon < qmark))
                return fail(ParseError::InvalidScheme);
            return fail(ParseError::MissingScheme);
        }
        return parse_relative(input, *base);
    }
};

inline URL::ParseResult URL::parse(std::string_view input, const URL* base) {
    return Parser::run(input, base);
}

} // namespace URL
