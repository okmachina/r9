// AK-shaped compile probe for r9 (epic #88, issue #155).
//
// Hand-written for r9 in the shape of Ladybird's AK::String /
// AK::StringView. NOT upstream Ladybird code, copies none of it.
// Built only on headers merged on main (<string_view>, <utility>,
// <new>, <cstddef>). Honest scope: byte strings with a validating
// UTF-8 factory; no UTF-16, no Unicode case folding/normalisation,
// no FlyString interning, no StringBuilder. See
// tools/ladybird/README.md for the full gap list.
#pragma once
#include <ak/Error.h>
#include <cstddef>
#include <new>
#include <span>
#include <string_view>
#include <utility>

namespace AK {

// Non-owning view over borrowed bytes, wrapping the merged
// std::string_view. bytes() returns std::span<const char>, the
// merged stand-in for AK::ReadonlyBytes.
class StringView {
  public:
    constexpr StringView() noexcept = default;
    constexpr StringView(const char* s) noexcept : view_(s) {}
    constexpr StringView(const char* s, std::size_t n) noexcept : view_(s, n) {}
    constexpr StringView(std::string_view v) noexcept : view_(v) {}

    constexpr std::size_t length() const noexcept { return view_.size(); }
    constexpr bool is_empty() const noexcept { return view_.empty(); }
    constexpr const char* characters() const noexcept { return view_.data(); }
    constexpr std::span<const char> bytes() const noexcept {
        return {view_.data(), view_.size()};
    }
    constexpr char operator[](std::size_t i) const noexcept { return view_[i]; }
    constexpr const char* begin() const noexcept { return view_.begin(); }
    constexpr const char* end() const noexcept { return view_.end(); }
    constexpr StringView substring_view(std::size_t start,
                                        std::size_t length = std::string_view::npos) const noexcept {
        return StringView(view_.substr(start, length));
    }
    constexpr bool starts_with(StringView p) const noexcept { return view_.starts_with(p.view_); }
    constexpr bool ends_with(StringView p) const noexcept { return view_.ends_with(p.view_); }
    constexpr std::size_t find(StringView needle, std::size_t start = 0) const noexcept {
        return view_.find(needle.view_, start);
    }
    static constexpr std::size_t npos = std::string_view::npos;
    friend constexpr bool operator==(StringView a, StringView b) noexcept { return a.view_ == b.view_; }
    friend constexpr bool operator!=(StringView a, StringView b) noexcept { return !(a == b); }

  private:
    std::string_view view_;
};

// Owning byte string. Small-string optimisation up to 15 bytes
// inline; longer strings heap-allocate through operator new (the
// shared native heap, #146; throwing new aborts on OOM, so the
// infallible-looking operations below are abort-on-OOM, exactly
// like the merged std::vector). Always NUL-terminated, so
// characters() is a valid C string; embedded NULs are preserved in
// length()/bytes() but truncate C-string consumers, as upstream.
class String {
  public:
    String() noexcept { sso_[0] = '\0'; }
    // Unchecked: bytes are stored as-is, no UTF-8 validation.
    // Prefer from_utf8() for untrusted input.
    String(StringView v) : String() { append(v); }
    String(const char* s) : String(StringView(s)) {}
    String(const String& other) : String() { append(other.view()); }
    String(String&& other) noexcept : String() { move_from(other); }
    String& operator=(const String& other) {
        if (this != &other) {
            String copy(other);
            *this = std::move(copy);
        }
        return *this;
    }
    String& operator=(String&& other) noexcept {
        if (this != &other) {
            release_heap();
            size_ = 0;
            capacity_ = kSsoCapacity;
            sso_[0] = '\0';
            move_from(other);
        }
        return *this;
    }
    ~String() { release_heap(); }

    // Validating factory, Ladybird shape: rejects invalid UTF-8
    // (stray/truncated continuations, overlong encodings, UTF-16
    // surrogates, code points above U+10FFFF) with an Error
    // instead of storing mojibake.
    static ErrorOr<String> from_utf8(StringView v) {
        if (!is_valid_utf8(v))
            return Error::from_string_literal("AK::String::from_utf8: invalid UTF-8");
        return String(v);
    }
    static bool is_valid_utf8(StringView v) noexcept {
        std::size_t i = 0;
        while (i < v.length()) {
            unsigned char c = static_cast<unsigned char>(v[i]);
            if (c < 0x80) { ++i; continue; }
            std::size_t extra;
            unsigned int code_point;
            unsigned int minimum;
            if ((c & 0xE0) == 0xC0) { extra = 1; code_point = c & 0x1F; minimum = 0x80; }
            else if ((c & 0xF0) == 0xE0) { extra = 2; code_point = c & 0x0F; minimum = 0x800; }
            else if ((c & 0xF8) == 0xF0) { extra = 3; code_point = c & 0x07; minimum = 0x10000; }
            else return false;
            if (extra > v.length() - i - 1) return false; // truncated
            for (std::size_t k = 1; k <= extra; ++k) {
                unsigned char cc = static_cast<unsigned char>(v[i + k]);
                if ((cc & 0xC0) != 0x80) return false;
                code_point = (code_point << 6) | (cc & 0x3F);
            }
            if (code_point < minimum) return false;              // overlong
            if (code_point > 0x10FFFF) return false;             // out of range
            if (code_point >= 0xD800 && code_point <= 0xDFFF) return false; // surrogate
            i += extra + 1;
        }
        return true;
    }

    std::size_t length() const noexcept { return size_; }
    bool is_empty() const noexcept { return size_ == 0; }
    const char* characters() const noexcept { return data(); }
    StringView view() const noexcept { return StringView(data(), size_); }
    std::span<const char> bytes() const noexcept { return {data(), size_}; }
    char operator[](std::size_t i) const noexcept { return data()[i]; }
    const char* begin() const noexcept { return data(); }
    const char* end() const noexcept { return data() + size_; }
    bool starts_with(StringView p) const noexcept { return view().starts_with(p); }
    bool ends_with(StringView p) const noexcept { return view().ends_with(p); }

    // FNV-1a over the bytes. Upstream AK hashes differently; the
    // probe only needs a stable, content-based hash for a future
    // HashMap, not upstream-compatible values.
    std::size_t hash() const noexcept {
        std::size_t h = static_cast<std::size_t>(1469598103934665603ULL);
        for (std::size_t i = 0; i < size_; ++i) {
            h ^= static_cast<unsigned char>(data()[i]);
            h *= static_cast<std::size_t>(1099511628211ULL);
        }
        return h;
    }

    void append(StringView v) {
        if (v.is_empty()) return;
        // v may view into this string (s.append(s.view())): growing
        // first would free the source. Remember the offset if the
        // source lies inside our current storage, re-derive after.
        const char* src = v.characters();
        bool aliased = src >= data() && src <= data() + size_;
        std::size_t alias_offset = aliased ? static_cast<std::size_t>(src - data()) : 0;
        std::size_t needed = size_ + v.length();
        if (needed < size_) __builtin_trap(); // length overflow
        ensure_capacity(needed);
        if (aliased) src = data() + alias_offset;
        // Overlap-safe (memmove) copy: an aliased view may extend
        // past size_ (e.g. include the terminating NUL), so the
        // destination range overlaps the source and a forward copy
        // would overwrite source bytes before reading them. The
        // destination starts at size_, ahead of an aliased source
        // starting before it, so copy backwards in that case.
        if (aliased && alias_offset < size_) {
            for (std::size_t i = v.length(); i > 0; --i)
                data()[size_ + i - 1] = src[i - 1];
        } else {
            for (std::size_t i = 0; i < v.length(); ++i) data()[size_ + i] = src[i];
        }
        size_ = needed;
        data()[size_] = '\0';
    }
    void append(char c) { append(StringView(&c, 1)); }

    ErrorOr<String> substring(std::size_t start, std::size_t length) const {
        if (start > size_ || length > size_ - start)
            return Error::from_string_literal("AK::String::substring: out of range");
        return String(StringView(data() + start, length));
    }

    friend bool operator==(const String& a, StringView b) noexcept { return a.view() == b; }
    friend bool operator==(StringView a, const String& b) noexcept { return a == b.view(); }
    friend bool operator==(const String& a, const String& b) noexcept { return a.view() == b.view(); }
    friend bool operator!=(const String& a, StringView b) noexcept { return !(a == b); }
    friend bool operator!=(const String& a, const String& b) noexcept { return !(a == b); }
    friend String operator+(const String& a, StringView b) {
        String out(a);
        out.append(b);
        return out;
    }

  private:
    static constexpr std::size_t kSsoCapacity = 15;
    char* data() noexcept { return capacity_ <= kSsoCapacity ? sso_ : heap_; }
    const char* data() const noexcept { return capacity_ <= kSsoCapacity ? sso_ : heap_; }
    void release_heap() noexcept {
        if (capacity_ > kSsoCapacity) operator delete[](heap_);
    }
    void ensure_capacity(std::size_t needed) {
        if (needed <= capacity_) return;
        std::size_t fresh_capacity = capacity_ * 2;
        if (fresh_capacity < needed) fresh_capacity = needed;
        if (fresh_capacity < needed || fresh_capacity + 1 == 0) __builtin_trap();
        char* fresh = new char[fresh_capacity + 1];
        for (std::size_t i = 0; i < size_; ++i) fresh[i] = data()[i];
        fresh[size_] = '\0';
        release_heap();
        heap_ = fresh;
        capacity_ = fresh_capacity;
    }
    void move_from(String& other) noexcept {
        size_ = other.size_;
        if (other.capacity_ <= kSsoCapacity) {
            capacity_ = kSsoCapacity;
            for (std::size_t i = 0; i <= size_; ++i) sso_[i] = other.sso_[i];
        } else {
            capacity_ = other.capacity_;
            heap_ = other.heap_;
        }
        other.size_ = 0;
        other.capacity_ = kSsoCapacity;
        other.sso_[0] = '\0';
    }

    std::size_t size_ = 0;
    std::size_t capacity_ = kSsoCapacity;
    union {
        char sso_[kSsoCapacity + 1];
        char* heap_;
    };
};

} // namespace AK
