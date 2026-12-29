// AK-shaped compile probe for r9 (epic #88, issue #155).
//
// Hand-written for r9 in the shape of Ladybird's AK::Vector. NOT
// upstream Ladybird code, copies none of it. Storage is the merged
// std::vector (<vector> on main: contiguous, geometric growth,
// checked size arithmetic, aliased append preserved), so growth,
// alignment and OOM behaviour are exactly its: throwing operator
// new aborts on OOM. There is deliberately no try_append() here:
// upstream's fallible append needs a nothrow allocation path
// through the container, which the merged std::vector does not
// have yet — faking ErrorOr success would be a lie. See
// tools/ladybird/README.md for the gap list.
#pragma once
#include <cstddef>
#include <optional>
#include <utility>
#include <vector>

namespace AK {

template <typename T>
class Vector {
  public:
    using ValueType = T;
    static constexpr std::size_t npos = static_cast<std::size_t>(-1);

    Vector() = default;
    explicit Vector(std::size_t size) : storage_(size) {}
    Vector(const Vector&) = default;
    Vector(Vector&&) = default;
    Vector& operator=(const Vector&) = default;
    Vector& operator=(Vector&&) = default;

    std::size_t size() const noexcept { return storage_.size(); }
    std::size_t capacity() const noexcept { return storage_.capacity(); }
    bool is_empty() const noexcept { return storage_.empty(); }
    T* data() noexcept { return storage_.data(); }
    const T* data() const noexcept { return storage_.data(); }
    T* begin() noexcept { return storage_.begin(); }
    T* end() noexcept { return storage_.end(); }
    const T* begin() const noexcept { return storage_.begin(); }
    const T* end() const noexcept { return storage_.end(); }
    // Unchecked, like upstream at()/operator[]: out-of-range is a
    // caller bug, not an Error.
    T& operator[](std::size_t i) noexcept { return storage_[i]; }
    const T& operator[](std::size_t i) const noexcept { return storage_[i]; }
    T& first() noexcept { return storage_.front(); }
    const T& first() const noexcept { return storage_.front(); }
    T& last() noexcept { return storage_.back(); }
    const T& last() const noexcept { return storage_.back(); }

    void ensure_capacity(std::size_t capacity) { storage_.reserve(capacity); }
    void append(const T& value) { storage_.push_back(value); }
    void append(T&& value) { storage_.push_back(std::move(value)); }
    template <typename... Args>
    T& emplace(Args&&... args) {
        return storage_.emplace_back(std::forward<Args>(args)...);
    }
    void clear() noexcept { storage_.clear(); }
    // Move the last element out and remove it. Caller must ensure
    // the vector is not empty.
    T take_last() {
        T out = std::move(storage_.back());
        storage_.pop_back();
        return out;
    }
    bool contains(const T& value) const {
        return find_index(value).has_value();
    }
    // Upstream shape: Optional<size_t>, empty when absent (the
    // merged std::optional stands in for AK::Optional). npos above
    // remains for StringView-style searches.
    std::optional<std::size_t> find_index(const T& value) const {
        for (std::size_t i = 0; i < storage_.size(); ++i)
            if (storage_[i] == value) return i;
        return std::nullopt;
    }
    friend bool operator==(const Vector& a, const Vector& b) {
        if (a.size() != b.size()) return false;
        for (std::size_t i = 0; i < a.size(); ++i)
            if (!(a[i] == b[i])) return false;
        return true;
    }
    friend bool operator!=(const Vector& a, const Vector& b) { return !(a == b); }

  private:
    std::vector<T> storage_;
};

} // namespace AK
