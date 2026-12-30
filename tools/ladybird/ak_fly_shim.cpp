// Fly-string interning for vendored upstream AK (#170).
// Hand-written for r9, NOT upstream code: upstream implements this
// table in Rust (ladybird_utf16_fly_string_* FFI, AK/FFIHelpers.h).
// Semantics matched to upstream's weak intern table: the key is the
// canonical UTF-16 code-unit sequence, so the same content interned
// via Latin-1, UTF-8 or UTF-16 entry points gets one identity
// (Utf16FlyString::operator== compares raw identity); the table
// holds NO owning reference — the data is marked IsFlyString, so
// Utf16StringData::unref() calls will_destroy_utf16_fly_string_data
// (ak_remove_fly_string) when the last owner drops and the entry is
// erased before the storage dies. Single-threaded, like the rest of
// the r9 C++ runtime until Dot's threads/TLS (#143/#156).
#include <AK/StringView.h>
#include <AK/Utf16String.h>
#include <AK/Utf16View.h>

#include <string>
#include <utility>
#include <unordered_map>

// No static fly strings are generated for r9 yet (upstream generates
// this table from Meta/static-fly-string-sources.txt); the table is
// empty and no _static_utf16_fly_string literal may be used until
// the generator runs as a recorded build step. See provenance/GAPS.md.
extern "C" unsigned int const g_utf16_static_string_data[] = { 0 };

namespace {
// Canonical key: the decoded UTF-16 code units, storage-independent.
std::unordered_map<std::string, FlatPtr>& table()
{
    static std::unordered_map<std::string, FlatPtr> t;
    return t;
}

// The r9 std::string subset has no u16string; encode each code
// unit as two little-endian bytes in a plain string key.
std::string canonical_key(AK::Utf16View view)
{
    std::string key;
    key.reserve(view.length_in_code_units() * 2);
    auto push_unit = [&key](char16_t unit) {
        key.push_back(static_cast<char>(unit & 0xff));
        key.push_back(static_cast<char>(unit >> 8));
    };
    if (view.has_latin1_storage()) {
        for (auto byte : view.latin1_span())
            push_unit(static_cast<char16_t>(byte));
    } else {
        for (auto unit : view.utf16_span())
            push_unit(unit);
    }
    return key;
}

// Utf16StringDataHeader layout is pinned upstream (static_asserts in
// AK/Utf16StringData.h): reference_count, length, hash, flags — four
// u32s; IsFlyString is flag bit 2. Marking it is what makes the
// final unref remove the weak table entry.
void mark_fly_string(FlatPtr raw)
{
    auto* flags = reinterpret_cast<unsigned int*>(raw + 12);
    *flags |= 1u << 2;
}

FlatPtr intern(AK::Utf16String&& created)
{
    // Short storage is inline and self-identifying; upstream does
    // not intern it either.
    if (!created.has_long_storage())
        return std::move(created).into_raw();
    // Heap storage can still hold short ASCII content (e.g. a
    // builder trimmed down to "a"): the inline entry points bypass
    // the table, so interning the heap pointer would split the
    // identity from from_ascii_without_validation("a"). Normalize
    // to the inline representation first; the heap copy drops.
    auto view = created.utf16_view();
    if (view.length_in_code_units() <= AK::Detail::MAX_SHORT_STRING_BYTE_COUNT && view.is_ascii()) {
        unsigned char bytes[AK::Detail::MAX_SHORT_STRING_BYTE_COUNT];
        size_t length = view.length_in_code_units();
        if (view.has_latin1_storage()) {
            for (size_t i = 0; i < length; ++i)
                bytes[i] = view.latin1_span()[i];
        } else {
            for (size_t i = 0; i < length; ++i)
                bytes[i] = static_cast<unsigned char>(view.utf16_span()[i]);
        }
        return AK::Utf16String::from_ascii_without_validation({ bytes, length }).into_raw();
    }
    auto key = canonical_key(created.utf16_view());
    auto& t = table();
    auto it = t.find(key);
    if (it != t.end()) {
        // Weak hit: fresh reference to the interned data; the
        // duplicate candidate drops unmarked, so no table callback.
        return AK::Utf16String::from_raw(it->second).to_raw_leaked();
    }
    FlatPtr raw = std::move(created).into_raw();
    mark_fly_string(raw);
    t.emplace(std::move(key), raw);
    // The candidate's single reference transfers to the caller; the
    // table's entry is weak and dies with that last owner.
    return raw;
}
} // namespace

extern "C" FlatPtr ladybird_utf16_fly_string_from_latin1(unsigned char const* ptr, size_t length)
{
    // Genuine Latin-1: from_utf16 over a Latin-1 view sets
    // ContainsNonAscii for bytes above U+007F
    // (from_ascii_without_validation would mislabel them ASCII).
    bool is_ascii = true;
    for (size_t i = 0; i < length; ++i)
        is_ascii = is_ascii && ptr[i] < 0x80;
    return intern(AK::Utf16String::from_utf16(
        AK::Utf16View::from_latin1({ ptr, length }, is_ascii)));
}
extern "C" FlatPtr ladybird_utf16_fly_string_from_utf8(unsigned char const* ptr, size_t length)
{
    return intern(AK::Utf16String::from_utf8_without_validation(
        { reinterpret_cast<char const*>(ptr), length }));
}
extern "C" FlatPtr ladybird_utf16_fly_string_from_utf16(unsigned short const* ptr, size_t length)
{
    return intern(AK::Utf16String::from_utf16(
        AK::Utf16View { reinterpret_cast<char16_t const*>(ptr), length }));
}
extern "C" FlatPtr ladybird_utf16_fly_string_from_utf16_string(FlatPtr raw)
{
    // from_raw adds a reference; intern either returns a fresh
    // reference to the existing entry (this copy drops) or adopts
    // this data itself as the interned entry, transferring the
    // added reference to the caller.
    return intern(AK::Utf16String::from_raw(raw));
}
extern "C" void ak_remove_fly_string(FlatPtr data)
{
    auto& t = table();
    for (auto& entry : t) {
        if (entry.second == data) {
            // Local unordered_map subset: erase by key, not iterator.
            std::string key = entry.first;
            t.erase(key);
            return;
        }
    }
}
extern "C" size_t ak_fly_string_count()
{
    return table().size();
}
