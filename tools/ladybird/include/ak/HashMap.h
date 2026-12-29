// AK-shaped HashMap for r9 (epic #88, #163). Hand-written in the
// shape of Ladybird's AK::HashMap; no upstream Ladybird code. Own
// open-addressing table over the merged freestanding std subset:
// power-of-two capacity, linear probing, tombstones, rehash when
// used (live + tombstone) load would pass 70%; tombstone-heavy
// churn rehashes at the existing capacity instead of doubling
// forever (same policy as the merged <unordered_map>, #138).
//
// Honest limits vs upstream AK:
// - get() returns std::optional<V*> (the merged <optional> has no
//   reference form), not AK::Optional<V&>. The pointer is borrowed:
//   any set/remove/clear may invalidate it, and iterators too.
// - No HashTable/OrderedHashMap, no heterogeneous lookup (a
//   std::string key is looked up with a std::string, not a view;
//   FlyString interop does not exist yet), no ensure_capacity
//   failure return (impossible sizes abort, no exceptions here).
// - Default traits cover integral, pointer, std::string and
//   std::string_view keys; other key types need a Traits type with
//   static hash(key) -> unsigned and static equals(a, b) -> bool.
// - Iteration order is table order, unspecified. Single-threaded.
// - Keys are mutable through iterators (pair<K, V>); mutating a key
//   in place breaks the table, as with any hash map: don't.
#pragma once
#include <cstddef>
#include <cstdint>
#include <optional>
#include <string>
#include <string_view>
#include <type_traits>
#include <utility>
#include <vector>
#include <stdio.h>
#include <stdlib.h>

namespace AK {

namespace detail {

// splitmix64 finalizer: cheap avalanche for integral/pointer keys
// so sequential keys do not cluster under linear probing.
inline std::uint64_t hash_mix(std::uint64_t x) noexcept {
    x ^= x >> 30;
    x *= 0xbf58476d1ce4e5b9ULL;
    x ^= x >> 27;
    x *= 0x94d049bb133111ebULL;
    x ^= x >> 31;
    return x;
}

// FNV-1a 64 over the bytes; length is mixed in at the end so
// prefix-related keys spread. Hand-written, not upstream's hash.
inline std::uint64_t hash_bytes(const char* data, std::size_t size) noexcept {
    std::uint64_t h = 14695981039346656037ULL;
    for (std::size_t i = 0; i < size; ++i) {
        h ^= static_cast<unsigned char>(data[i]);
        h *= 1099511628211ULL;
    }
    return hash_mix(h ^ size);
}

template <typename T>
unsigned hash_value(const T& key) noexcept {
    using U = std::remove_cv_t<T>;
    if constexpr (std::is_integral_v<U>) {
        return static_cast<unsigned>(
            hash_mix(static_cast<std::uint64_t>(key)));
    } else if constexpr (std::is_same_v<U, std::string>) {
        return static_cast<unsigned>(hash_bytes(key.data(), key.size()));
    } else if constexpr (std::is_same_v<U, std::string_view>) {
        return static_cast<unsigned>(hash_bytes(key.data(), key.size()));
    } else {
        static_assert(sizeof(T) == 0,
                      "AK::HashMap: no default hash for this key type; "
                      "supply a Traits type");
    }
}

template <typename T>
unsigned hash_value(T* key) noexcept {
    return static_cast<unsigned>(
        hash_mix(static_cast<std::uint64_t>(
            reinterpret_cast<std::uintptr_t>(key))));
}

} // namespace detail

template <typename K>
struct DefaultHashTraits {
    static unsigned hash(const K& key) noexcept {
        return detail::hash_value(key);
    }
    static bool equals(const K& a, const K& b) { return a == b; }
};

template <typename K, typename V, typename Traits = DefaultHashTraits<K>>
class HashMap {
    enum class SlotState : std::uint8_t { Empty, Occupied, Tombstone };
    struct Slot {
        SlotState state = SlotState::Empty;
        std::optional<std::pair<K, V>> entry;
    };

public:
    using KeyType = K;
    using ValueType = V;

    HashMap() = default;

    std::size_t size() const noexcept { return m_size; }
    bool is_empty() const noexcept { return m_size == 0; }
    std::size_t capacity() const noexcept { return m_slots.size(); }

    // Insert or replace. Returns true when the key is new.
    // Key/value are taken by value so arguments aliasing entries
    // already in the map survive a rehash during the insert.
    bool set(K key, V value) {
        if (Slot* slot = find_slot(key)) {
            slot->entry->second = std::move(value);
            return false;
        }
        ensure_room_for_one_more();
        insert_fresh(std::move(key), std::move(value));
        return true;
    }

    // Borrowed pointer to the value, or nullopt on a miss.
    std::optional<V*> get(const K& key) {
        Slot* slot = find_slot(key);
        if (!slot) return std::nullopt;
        return &slot->entry->second;
    }
    std::optional<const V*> get(const K& key) const {
        const Slot* slot = find_slot(key);
        if (!slot) return std::nullopt;
        return &slot->entry->second;
    }

    bool contains(const K& key) const { return find_slot(key) != nullptr; }

    bool remove(const K& key) {
        Slot* slot = find_slot(key);
        if (!slot) return false;
        slot->entry.reset();
        slot->state = SlotState::Tombstone;
        --m_size;
        return true;
    }

    void clear() noexcept {
        for (auto& slot : m_slots) {
            slot.entry.reset();
            slot.state = SlotState::Empty;
        }
        m_size = 0;
        m_used = 0;
    }

    // Grow (never shrink) so `count` live entries fit under the
    // 70% load bound. Impossible counts abort explicitly instead
    // of wrapping the capacity arithmetic.
    void ensure_capacity(std::size_t count) {
        std::size_t cap = capacity() ? capacity() : kInitialCapacity;
        while (!fits(count, cap)) {
            if (cap > max_capacity() / 2) capacity_abort();
            cap *= 2;
        }
        if (cap != capacity()) rehash(cap);
    }

    template <bool Const>
    class IteratorImpl {
    public:
        using SlotT = std::conditional_t<Const, const Slot, Slot>;
        using EntryT =
            std::conditional_t<Const, const std::pair<K, V>, std::pair<K, V>>;

        IteratorImpl() = default;
        IteratorImpl(SlotT* pos, SlotT* end) : m_pos(pos), m_end(end) {
            skip_unoccupied();
        }

        EntryT& operator*() const { return *m_pos->entry; }
        EntryT* operator->() const { return &*m_pos->entry; }
        IteratorImpl& operator++() {
            ++m_pos;
            skip_unoccupied();
            return *this;
        }
        bool operator==(const IteratorImpl& o) const noexcept {
            return m_pos == o.m_pos;
        }
        bool operator!=(const IteratorImpl& o) const noexcept {
            return m_pos != o.m_pos;
        }

    private:
        void skip_unoccupied() {
            while (m_pos != m_end && m_pos->state != SlotState::Occupied)
                ++m_pos;
        }
        SlotT* m_pos = nullptr;
        SlotT* m_end = nullptr;
    };

    using Iterator = IteratorImpl<false>;
    using ConstIterator = IteratorImpl<true>;

    Iterator begin() { return {m_slots.data(), m_slots.data() + m_slots.size()}; }
    Iterator end() {
        auto* e = m_slots.data() + m_slots.size();
        return {e, e};
    }
    ConstIterator begin() const {
        return {m_slots.data(), m_slots.data() + m_slots.size()};
    }
    ConstIterator end() const {
        const auto* e = m_slots.data() + m_slots.size();
        return {e, e};
    }

private:
    static constexpr std::size_t kInitialCapacity = 8;

    [[noreturn]] static void capacity_abort() {
        ::fputs("ak: HashMap capacity overflow\n", stderr);
        ::abort();
    }

    static constexpr std::size_t usable(std::size_t cap) noexcept {
        return cap / 10 * 7 + (cap % 10) * 7 / 10;
    }
    static constexpr bool fits(std::size_t count, std::size_t cap) noexcept {
        return count <= usable(cap);
    }
    static constexpr std::size_t max_capacity() noexcept {
        std::size_t limit = static_cast<std::size_t>(-1) / sizeof(Slot);
        std::size_t cap = kInitialCapacity;
        if (cap > limit) return 0;
        while (cap <= limit / 2) cap *= 2;
        return cap;
    }

    const Slot* find_slot(const K& key) const {
        if (m_slots.empty()) return nullptr;
        std::size_t mask = m_slots.size() - 1;
        std::size_t i = Traits::hash(key) & mask;
        while (true) {
            const Slot& slot = m_slots[i];
            if (slot.state == SlotState::Empty) return nullptr;
            if (slot.state == SlotState::Occupied &&
                Traits::equals(slot.entry->first, key))
                return &slot;
            i = (i + 1) & mask;
        }
    }
    Slot* find_slot(const K& key) {
        return const_cast<Slot*>(
            static_cast<const HashMap*>(this)->find_slot(key));
    }

    void ensure_room_for_one_more() {
        if (m_slots.empty()) {
            rehash(kInitialCapacity);
            return;
        }
        if (fits(m_used + 1, capacity())) return;
        // Used load is over the bound. If live entries alone fit
        // comfortably, this is tombstone churn: rehash in place
        // rather than doubling forever.
        if (fits(m_size + 1, capacity())) {
            rehash(capacity());
            return;
        }
        if (capacity() > max_capacity() / 2) capacity_abort();
        rehash(capacity() * 2);
    }

    // Insert a key known to be absent, with room guaranteed.
    void insert_fresh(K key, V value) {
        std::size_t mask = m_slots.size() - 1;
        std::size_t i = Traits::hash(key) & mask;
        while (m_slots[i].state == SlotState::Occupied) i = (i + 1) & mask;
        Slot& slot = m_slots[i];
        if (slot.state == SlotState::Empty) ++m_used;
        slot.state = SlotState::Occupied;
        slot.entry.emplace(std::move(key), std::move(value));
        ++m_size;
    }

    void rehash(std::size_t new_capacity) {
        std::vector<Slot> old = std::move(m_slots);
        m_slots.clear();
        m_slots.resize(new_capacity);
        m_size = 0;
        m_used = 0;
        for (auto& slot : old) {
            if (slot.state == SlotState::Occupied)
                insert_fresh(std::move(slot.entry->first),
                             std::move(slot.entry->second));
        }
    }

    std::vector<Slot> m_slots;
    std::size_t m_size = 0; // live entries
    std::size_t m_used = 0; // live + tombstones
};

} // namespace AK
