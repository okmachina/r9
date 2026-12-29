// AK-shaped StringBuilder for r9 (epic #88, #163). Hand-written in
// the shape of Ladybird's AK::StringBuilder; no upstream Ladybird
// code. Built only on the merged freestanding std subset.
//
// Honest limits vs upstream AK:
// - to_string() returns the merged std::string, not AK::String
//   (AK::String is still in unmerged #157; rewire when it lands).
// - appendff supports bare "{}" placeholders and "{{"/"}}" escapes
//   only: no format-spec mini-language ({:x}, width, precision,
//   positional indices). Argument types: bool, char, integral
//   (decimal), std::string_view / std::string / const char*, and
//   pointers (0x hex). A placeholder/argument count mismatch aborts
//   (no exceptions in this subset), it does not silently truncate.
// - No UTF-8 code-point append, no append_escaped_for_json etc.
// - Single-threaded; allocation failure aborts via throwing new.
#pragma once
#include <cstddef>
#include <cstdint>
#include <string>
#include <string_view>
#include <type_traits>
#include <utility>
#include <stdio.h>
#include <stdlib.h>

namespace AK {

class StringBuilder {
public:
    StringBuilder() = default;
    explicit StringBuilder(std::string_view initial) { append(initial); }

    void append(std::string_view s) { m_buffer.append(s); }
    void append(const char* s) { m_buffer.append(s); }
    void append(const std::string& s) { m_buffer.append(s); }
    void append(char c) { m_buffer.push_back(c); }

    void append_repeated(char c, std::size_t count) {
        // Go through resize so huge counts hit string's
        // checked-size abort instead of a slow char loop; check
        // the addition first so it cannot wrap into a small size.
        if (count > static_cast<std::size_t>(-1) - m_buffer.size()) {
            ::fputs("ak: StringBuilder::append_repeated size overflow\n",
                    stderr);
            ::abort();
        }
        m_buffer.resize(m_buffer.size() + count, c);
    }

    // AK-shaped formatted append: "{}" placeholders filled left to
    // right, "{{" and "}}" are literal braces. See header comment
    // for the supported argument types and the mismatch policy.
    template <typename... Args>
    void appendff(std::string_view fmt, Args&&... args) {
        appendff_impl(fmt, std::forward<Args>(args)...);
    }

    std::size_t length() const noexcept { return m_buffer.size(); }
    bool is_empty() const noexcept { return m_buffer.empty(); }
    void clear() noexcept { m_buffer.clear(); }

    // Non-owning view of the current contents; invalidated by the
    // next mutating call, as upstream.
    std::string_view string_view() const noexcept {
        return {m_buffer.data(), m_buffer.size()};
    }

    std::string to_string() const& { return m_buffer; }
    std::string to_string() && { return std::move(m_buffer); }

private:
    [[noreturn]] static void format_abort(const char* what) {
        ::fputs("ak: StringBuilder::appendff ", stderr);
        ::fputs(what, stderr);
        ::fputc('\n', stderr);
        ::abort();
    }

    void append_unsigned(std::uint64_t v) {
        char digits[20];
        std::size_t n = 0;
        do {
            digits[n++] = static_cast<char>('0' + v % 10);
            v /= 10;
        } while (v != 0);
        while (n != 0) m_buffer.push_back(digits[--n]);
    }

    void append_signed(std::int64_t v) {
        if (v < 0) {
            m_buffer.push_back('-');
            // -(v + 1) + 1 avoids overflowing at INT64_MIN.
            append_unsigned(static_cast<std::uint64_t>(-(v + 1)) + 1);
        } else {
            append_unsigned(static_cast<std::uint64_t>(v));
        }
    }

    void append_pointer(const void* p) {
        append("0x");
        auto v = reinterpret_cast<std::uintptr_t>(p);
        char digits[2 * sizeof(v)];
        std::size_t n = 0;
        do {
            unsigned d = static_cast<unsigned>(v & 0xf);
            digits[n++] = static_cast<char>(d < 10 ? '0' + d : 'a' + (d - 10));
            v >>= 4;
        } while (v != 0);
        while (n != 0) m_buffer.push_back(digits[--n]);
    }

    // One formatted argument. Overload set is the documented
    // supported-type list; anything else is a compile error.
    void append_arg(bool v) { append(v ? "true" : "false"); }
    void append_arg(char v) { append(v); }
    void append_arg(std::string_view v) { append(v); }
    void append_arg(const std::string& v) { append(v); }
    void append_arg(const char* v) { append(v); }
    void append_arg(const void* v) { append_pointer(v); }
    template <typename T>
        requires std::is_integral_v<T> &&
                 (!std::is_same_v<std::remove_cv_t<T>, bool>) &&
                 (!std::is_same_v<std::remove_cv_t<T>, char>)
    void append_arg(T v) {
        if constexpr (static_cast<T>(-1) < static_cast<T>(0))
            append_signed(static_cast<std::int64_t>(v));
        else
            append_unsigned(static_cast<std::uint64_t>(v));
    }

    // Emit literal text up to the next unescaped "{}" (consuming
    // it) or to the end. Returns the unconsumed remainder and
    // whether a placeholder was consumed.
    struct ScanResult {
        std::string_view rest;
        bool placeholder;
    };
    ScanResult append_literal_until_placeholder(std::string_view fmt) {
        std::size_t i = 0;
        while (i < fmt.size()) {
            char c = fmt[i];
            if (c == '{' && i + 1 < fmt.size() && fmt[i + 1] == '{') {
                append(fmt.substr(0, i));
                append('{');
                fmt = fmt.substr(i + 2);
                i = 0;
            } else if (c == '}' && i + 1 < fmt.size() && fmt[i + 1] == '}') {
                append(fmt.substr(0, i));
                append('}');
                fmt = fmt.substr(i + 2);
                i = 0;
            } else if (c == '{' && i + 1 < fmt.size() && fmt[i + 1] == '}') {
                append(fmt.substr(0, i));
                return {fmt.substr(i + 2), true};
            } else {
                ++i;
            }
        }
        append(fmt);
        return {{}, false};
    }

    void appendff_impl(std::string_view fmt) {
        if (append_literal_until_placeholder(fmt).placeholder)
            format_abort("more placeholders than arguments");
    }

    template <typename First, typename... Rest>
    void appendff_impl(std::string_view fmt, First&& first, Rest&&... rest) {
        ScanResult scan = append_literal_until_placeholder(fmt);
        if (!scan.placeholder)
            format_abort("more arguments than placeholders");
        append_arg(std::forward<First>(first));
        appendff_impl(scan.rest, std::forward<Rest>(rest)...);
    }

    std::string m_buffer;
};

} // namespace AK
