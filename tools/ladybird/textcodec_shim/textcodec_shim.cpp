// r9 hand-written LibTextCodec FFI shim (#176) — NOT upstream code.
//
// Upstream LibTextCodec's core is the Rust crate vendored
// byte-identical under upstream/LibTextCodec/Rust/, wrapping
// encoding_rs (WHATWG Encoding Standard). That crate uses std
// (catch_unwind, Vec, sync::Once, thread::panicking) plus AK/Rust
// and the Ladybird allocator; r9 has no Rust std target yet (#75),
// so it cannot be compiled for aarch64-unknown-none today. Rather
// than fake the whole Encoding Standard, this shim implements the
// same four FFI functions honestly for the core encodings:
//
//   UTF-8, UTF-16LE, UTF-16BE, windows-1252
//
// with WHATWG label matching (ASCII-whitespace trim, ASCII
// case-insensitive), WHATWG UTF-8 replacement (maximal subpart,
// one U+FFFD per ill-formed subsequence), UTF-16 lone-surrogate /
// trailing-odd-byte replacement, fatal-mode failure with no output
// callback (matching the Rust code), BOM kept (the Rust code uses
// decode_without_bom_handling; BOM sniffing/removal is the C++
// layer's decode_to_utf8/decode_to_utf16), and windows-1252
// encode with unmappable code points reported through on_error.
//
// Every other WHATWG encoding (Shift_JIS, EUC-JP/KR, GBK, Big5,
// ISO-2022-JP, the ISO-8859/windows-125x family other than
// windows-1252, macintosh, x-mac-cyrillic, IBM866, KOI8, UTF-7
// labels, replacement, ...) returns false / no decoder, exactly
// as an unrecognized label does upstream. That is the documented
// gap in upstream/GAPS.md, not a silent stub: callers see failure,
// never wrong bytes. When a Rust std target lands, delete this
// file and link the real crate. — Muse (ok machina)

#include <AK/Types.h>
#include <AK/Vector.h>
#include <RustFFI.h>

namespace {

enum class Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    Windows1252,
};

struct Label {
    char const* label;
    Encoding encoding;
    char const* canonical_name;
};

// WHATWG Encoding Standard label table, restricted to the four
// encodings implemented above. Labels are matched after trimming
// leading/trailing ASCII whitespace, ASCII case-insensitively.
constexpr Label labels[] = {
    { "unicode-1-1-utf-8", Encoding::Utf8, "UTF-8" },
    { "unicode11utf8", Encoding::Utf8, "UTF-8" },
    { "unicode20utf8", Encoding::Utf8, "UTF-8" },
    { "utf-8", Encoding::Utf8, "UTF-8" },
    { "utf8", Encoding::Utf8, "UTF-8" },
    { "x-unicode20utf8", Encoding::Utf8, "UTF-8" },

    { "csunicode", Encoding::Utf16Le, "UTF-16LE" },
    { "iso-10646-ucs-2", Encoding::Utf16Le, "UTF-16LE" },
    { "ucs-2", Encoding::Utf16Le, "UTF-16LE" },
    { "unicode", Encoding::Utf16Le, "UTF-16LE" },
    { "unicode-1-1-ucs-2", Encoding::Utf16Le, "UTF-16LE" },
    { "unicode11ucs2", Encoding::Utf16Le, "UTF-16LE" },
    { "unicode20ucs2", Encoding::Utf16Le, "UTF-16LE" },
    { "unicodefeff", Encoding::Utf16Le, "UTF-16LE" },
    { "utf-16", Encoding::Utf16Le, "UTF-16LE" },
    { "utf-16le", Encoding::Utf16Le, "UTF-16LE" },
    { "x-unicode20ucs2", Encoding::Utf16Le, "UTF-16LE" },

    { "unicodefffe", Encoding::Utf16Be, "UTF-16BE" },
    { "utf-16be", Encoding::Utf16Be, "UTF-16BE" },

    { "ansi_x3.4-1968", Encoding::Windows1252, "windows-1252" },
    { "ascii", Encoding::Windows1252, "windows-1252" },
    { "cp1252", Encoding::Windows1252, "windows-1252" },
    { "csascii", Encoding::Windows1252, "windows-1252" },
    { "csisolatin1", Encoding::Windows1252, "windows-1252" },
    { "ibm819", Encoding::Windows1252, "windows-1252" },
    { "iso-8859-1", Encoding::Windows1252, "windows-1252" },
    { "iso-ir-100", Encoding::Windows1252, "windows-1252" },
    { "iso8859-1", Encoding::Windows1252, "windows-1252" },
    { "iso88591", Encoding::Windows1252, "windows-1252" },
    { "iso_8859-1", Encoding::Windows1252, "windows-1252" },
    { "iso_8859-1:1987", Encoding::Windows1252, "windows-1252" },
    { "l1", Encoding::Windows1252, "windows-1252" },
    { "latin1", Encoding::Windows1252, "windows-1252" },
    { "us-ascii", Encoding::Windows1252, "windows-1252" },
    { "windows-1252", Encoding::Windows1252, "windows-1252" },
    { "x-cp1252", Encoding::Windows1252, "windows-1252" },
};

bool is_ascii_whitespace(u8 byte)
{
    return byte == '\t' || byte == '\n' || byte == '\f' || byte == '\r' || byte == ' ';
}

u8 ascii_lower(u8 byte)
{
    if (byte >= 'A' && byte <= 'Z')
        return static_cast<u8>(byte + ('a' - 'A'));
    return byte;
}

// Returns nullptr for a label this shim does not implement,
// including valid WHATWG labels for unsupported encodings.
Label const* lookup_label(u8 const* label, size_t length)
{
    if (label == nullptr && length != 0)
        return nullptr;
    while (length > 0 && is_ascii_whitespace(label[0])) {
        ++label;
        --length;
    }
    while (length > 0 && is_ascii_whitespace(label[length - 1]))
        --length;
    for (auto const& entry : labels) {
        size_t entry_length = 0;
        while (entry.label[entry_length] != '\0')
            ++entry_length;
        if (entry_length != length)
            continue;
        bool matches = true;
        for (size_t i = 0; i < length; ++i) {
            if (ascii_lower(label[i]) != static_cast<u8>(entry.label[i])) {
                matches = false;
                break;
            }
        }
        if (matches)
            return &entry;
    }
    return nullptr;
}

// WHATWG index for windows-1252, bytes 0x80..0x9F. The five bytes
// WHATWG maps to C1 controls (0x81, 0x8D, 0x8F, 0x90, 0x9D) are
// included, so decode/encode round-trips every byte.
constexpr u32 windows_1252_high[32] = {
    0x20AC, 0x0081, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021,
    0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x008D, 0x017D, 0x008F,
    0x0090, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014,
    0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x009D, 0x017E, 0x0178,
};

constexpr u32 replacement_character = 0xFFFD;

// Decode one input into code points, WHATWG error handling.
// Sets had_errors if any replacement was emitted for ill-formed
// input. Returns false only on allocation failure / null input.
bool decode_to_code_points(Encoding encoding, u8 const* input, size_t length,
    AK::Vector<u32>& code_points, bool& had_errors)
{
    had_errors = false;
    if (input == nullptr && length != 0)
        return false;

    auto emit = [&](u32 code_point) {
        return !code_points.try_append(code_point).is_error();
    };

    switch (encoding) {
    case Encoding::Utf8: {
        // WHATWG UTF-8 decoder: bytes_needed/seen plus the
        // lower/upper continuation boundary that rejects overlong
        // forms, surrogates and values above U+10FFFF. On an
        // out-of-boundary continuation, emit one U+FFFD for the
        // maximal subpart consumed so far and reprocess the byte.
        u32 code_point = 0;
        size_t bytes_seen = 0;
        size_t bytes_needed = 0;
        u8 lower_boundary = 0x80;
        u8 upper_boundary = 0xBF;
        size_t i = 0;
        while (i < length) {
            u8 byte = input[i];
            if (bytes_needed == 0) {
                ++i;
                if (byte <= 0x7F) {
                    if (!emit(byte))
                        return false;
                } else if (byte >= 0xC2 && byte <= 0xDF) {
                    bytes_needed = 1;
                    code_point = byte & 0x1F;
                } else if (byte >= 0xE0 && byte <= 0xEF) {
                    if (byte == 0xE0)
                        lower_boundary = 0xA0;
                    if (byte == 0xED)
                        upper_boundary = 0x9F;
                    bytes_needed = 2;
                    code_point = byte & 0x0F;
                } else if (byte >= 0xF0 && byte <= 0xF4) {
                    if (byte == 0xF0)
                        lower_boundary = 0x90;
                    if (byte == 0xF4)
                        upper_boundary = 0x8F;
                    bytes_needed = 3;
                    code_point = byte & 0x07;
                } else {
                    had_errors = true;
                    if (!emit(replacement_character))
                        return false;
                }
                continue;
            }
            if (byte < lower_boundary || byte > upper_boundary) {
                // Ill-formed subsequence: one U+FFFD, reset, and
                // reprocess this byte from the start state.
                code_point = 0;
                bytes_needed = 0;
                bytes_seen = 0;
                lower_boundary = 0x80;
                upper_boundary = 0xBF;
                had_errors = true;
                if (!emit(replacement_character))
                    return false;
                continue;
            }
            ++i;
            lower_boundary = 0x80;
            upper_boundary = 0xBF;
            code_point = (code_point << 6) | (byte & 0x3F);
            if (++bytes_seen == bytes_needed) {
                if (!emit(code_point))
                    return false;
                code_point = 0;
                bytes_needed = 0;
                bytes_seen = 0;
            }
        }
        if (bytes_needed != 0) {
            had_errors = true;
            if (!emit(replacement_character))
                return false;
        }
        return true;
    }
    case Encoding::Utf16Le:
    case Encoding::Utf16Be: {
        bool const little_endian = encoding == Encoding::Utf16Le;
        auto unit_at = [&](size_t index) -> u16 {
            u8 first = input[index];
            u8 second = input[index + 1];
            return little_endian
                ? static_cast<u16>(first | (second << 8))
                : static_cast<u16>((first << 8) | second);
        };
        size_t i = 0;
        while (i + 1 < length) {
            u16 unit = unit_at(i);
            i += 2;
            if (unit >= 0xD800 && unit <= 0xDBFF) {
                if (i + 1 < length) {
                    u16 next = unit_at(i);
                    if (next >= 0xDC00 && next <= 0xDFFF) {
                        i += 2;
                        u32 code_point = 0x10000
                            + ((static_cast<u32>(unit - 0xD800) << 10) | (next - 0xDC00));
                        if (!emit(code_point))
                            return false;
                        continue;
                    }
                }
                had_errors = true;
                if (!emit(replacement_character))
                    return false;
                // WHATWG EOF: a pending high surrogate plus a
                // single trailing byte is ONE error, not two —
                // consume the odd byte with the surrogate.
                if (i < length && i + 1 >= length)
                    i = length;
            } else if (unit >= 0xDC00 && unit <= 0xDFFF) {
                had_errors = true;
                if (!emit(replacement_character))
                    return false;
            } else {
                if (!emit(unit))
                    return false;
            }
        }
        if (i < length) {
            // Trailing odd byte.
            had_errors = true;
            if (!emit(replacement_character))
                return false;
        }
        return true;
    }
    case Encoding::Windows1252: {
        for (size_t i = 0; i < length; ++i) {
            u8 byte = input[i];
            u32 code_point = (byte >= 0x80 && byte <= 0x9F)
                ? windows_1252_high[byte - 0x80]
                : byte;
            if (!emit(code_point))
                return false;
        }
        return true;
    }
    }
    return false;
}

bool append_utf8(AK::Vector<u8>& out, u32 code_point)
{
    if (code_point <= 0x7F)
        return !out.try_append(static_cast<u8>(code_point)).is_error();
    if (code_point <= 0x7FF) {
        return !out.try_append(static_cast<u8>(0xC0 | (code_point >> 6))).is_error()
            && !out.try_append(static_cast<u8>(0x80 | (code_point & 0x3F))).is_error();
    }
    if (code_point <= 0xFFFF) {
        return !out.try_append(static_cast<u8>(0xE0 | (code_point >> 12))).is_error()
            && !out.try_append(static_cast<u8>(0x80 | ((code_point >> 6) & 0x3F))).is_error()
            && !out.try_append(static_cast<u8>(0x80 | (code_point & 0x3F))).is_error();
    }
    return !out.try_append(static_cast<u8>(0xF0 | (code_point >> 18))).is_error()
        && !out.try_append(static_cast<u8>(0x80 | ((code_point >> 12) & 0x3F))).is_error()
        && !out.try_append(static_cast<u8>(0x80 | ((code_point >> 6) & 0x3F))).is_error()
        && !out.try_append(static_cast<u8>(0x80 | (code_point & 0x3F))).is_error();
}

bool append_utf16_unit(AK::Vector<u16>& out, u32 code_point)
{
    if (code_point <= 0xFFFF)
        return !out.try_append(static_cast<u16>(code_point)).is_error();
    u32 value = code_point - 0x10000;
    return !out.try_append(static_cast<u16>(0xD800 + (value >> 10))).is_error()
        && !out.try_append(static_cast<u16>(0xDC00 + (value & 0x3FF))).is_error();
}

} // namespace

extern "C" bool textcodec_rust_get_standardized_encoding(uint8_t const* label, size_t label_len,
    uint8_t const** out_name, size_t* out_name_len)
{
    if (out_name == nullptr || out_name_len == nullptr)
        return false;
    auto const* entry = lookup_label(label, label_len);
    if (entry == nullptr)
        return false;
    size_t length = 0;
    while (entry->canonical_name[length] != '\0')
        ++length;
    *out_name = reinterpret_cast<uint8_t const*>(entry->canonical_name);
    *out_name_len = length;
    return true;
}

extern "C" bool textcodec_rust_decode_to_utf8(uint8_t const* encoding_label, size_t encoding_label_len,
    uint8_t const* input, size_t input_len, bool fatal, void* ctx,
    void (*on_bytes)(void* ctx, uint8_t const* data, size_t len))
{
    auto const* entry = lookup_label(encoding_label, encoding_label_len);
    if (entry == nullptr || on_bytes == nullptr)
        return false;
    AK::Vector<u32> code_points;
    bool had_errors = false;
    if (!decode_to_code_points(entry->encoding, input, input_len, code_points, had_errors))
        return false;
    // Matches the Rust code: fatal mode fails before any output.
    if (fatal && had_errors)
        return false;
    AK::Vector<u8> out;
    for (u32 code_point : code_points.span()) {
        if (!append_utf8(out, code_point))
            return false;
    }
    static u8 const empty = 0;
    on_bytes(ctx, out.is_empty() ? &empty : out.data(), out.size());
    return true;
}

extern "C" bool textcodec_rust_decode_to_utf16(uint8_t const* encoding_label, size_t encoding_label_len,
    uint8_t const* input, size_t input_len, void* ctx,
    void (*on_utf16)(void* ctx, uint16_t const* data, size_t len))
{
    auto const* entry = lookup_label(encoding_label, encoding_label_len);
    if (entry == nullptr || on_utf16 == nullptr)
        return false;
    AK::Vector<u32> code_points;
    bool had_errors = false;
    if (!decode_to_code_points(entry->encoding, input, input_len, code_points, had_errors))
        return false;
    AK::Vector<u16> out;
    for (u32 code_point : code_points.span()) {
        if (!append_utf16_unit(out, code_point))
            return false;
    }
    static u16 const empty = 0;
    on_utf16(ctx, out.is_empty() ? &empty : out.data(), out.size());
    return true;
}

extern "C" bool textcodec_rust_encode_from_utf8(uint8_t const* encoding_label, size_t encoding_label_len,
    uint8_t const* input, size_t input_len, void* ctx,
    void (*on_bytes)(void* ctx, uint8_t const* data, size_t len),
    void (*on_error)(void* ctx, uint32_t code_point))
{
    auto const* entry = lookup_label(encoding_label, encoding_label_len);
    if (entry == nullptr || on_bytes == nullptr || on_error == nullptr)
        return false;
    // The Rust code requires valid UTF-8 input (str::from_utf8).
    AK::Vector<u32> code_points;
    bool had_errors = false;
    if (!decode_to_code_points(Encoding::Utf8, input, input_len, code_points, had_errors))
        return false;
    if (had_errors)
        return false;

    // Encode into a byte buffer, flushing through on_bytes before
    // each on_error so byte/error ordering matches the Rust
    // streaming encoder. (The C++ Encoder::process only reaches
    // here for output encodings other than UTF-8, i.e.
    // windows-1252 in this shim; UTF-8/UTF-16 are implemented for
    // FFI completeness and direct callers.)
    AK::Vector<u8> out;
    auto flush = [&]() {
        if (!out.is_empty())
            on_bytes(ctx, out.data(), out.size());
        out.clear();
    };
    for (u32 code_point : code_points.span()) {
        bool appended = true;
        switch (entry->encoding) {
        case Encoding::Utf8:
            appended = append_utf8(out, code_point);
            break;
        case Encoding::Utf16Le:
        case Encoding::Utf16Be: {
            AK::Vector<u16> units;
            appended = append_utf16_unit(units, code_point);
            for (u16 unit : units.span()) {
                u8 low = static_cast<u8>(unit & 0xFF);
                u8 high = static_cast<u8>(unit >> 8);
                bool const little_endian = entry->encoding == Encoding::Utf16Le;
                appended = appended
                    && !out.try_append(little_endian ? low : high).is_error()
                    && !out.try_append(little_endian ? high : low).is_error();
            }
            break;
        }
        case Encoding::Windows1252: {
            if (code_point <= 0x7F || (code_point >= 0xA0 && code_point <= 0xFF)) {
                appended = !out.try_append(static_cast<u8>(code_point)).is_error();
                break;
            }
            bool found = false;
            for (size_t i = 0; i < 32; ++i) {
                if (windows_1252_high[i] == code_point) {
                    appended = !out.try_append(static_cast<u8>(0x80 + i)).is_error();
                    found = true;
                    break;
                }
            }
            if (!found) {
                flush();
                on_error(ctx, code_point);
            }
            break;
        }
        }
        if (!appended)
            return false;
    }
    flush();
    return true;
}
