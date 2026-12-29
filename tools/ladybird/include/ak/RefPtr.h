// AK-shaped compile probe for r9 (epic #88, issue #155).
//
// Hand-written for r9 in the shape of Ladybird's AK::RefPtr /
// AK::NonnullRefPtr / AK::RefCounted. NOT upstream Ladybird code,
// copies none of it. The refcount is a plain unsigned: r9 C++ has
// no threads and no <atomic> on main yet (#139 unmerged, threads
// are #143), so these pointers are single-threaded only and say
// so. No WeakPtr yet. See tools/ladybird/README.md.
#pragma once
#include <ak/Error.h>
#include <cstddef>
#include <new>
#include <type_traits>
#include <utility>

namespace AK {

namespace detail {
// Converting constructors are derived->base only: U* must convert
// implicitly to T* (no Base->Derived downcast, no private or
// ambiguous base), and deleting a U through a T* must be safe, so
// a proper base conversion requires a virtual destructor on T.
// Same-type conversion needs neither. Compiler trait intrinsics
// are used because the std subset has no <type_traits>
// is_convertible yet; clang (guest) and gcc (host checks) both
// provide __is_convertible and __has_virtual_destructor.
template <typename U, typename T>
inline constexpr bool ref_ptr_convertible_v =
    __is_convertible(U*, T*) &&
    (std::is_same_v<U, T> || __has_virtual_destructor(T));
} // namespace detail

// Intrusive refcount base. A freshly constructed object has a
// refcount of 1, owned by whoever adopts it (adopt_ref /
// make_ref_counted); wrapping a raw pointer in RefPtr adds a
// reference. Heap objects only for adopt_ref: when the count
// reaches zero the object is deleted through T.
template <typename T>
class RefCounted {
  public:
    void ref() const noexcept { ++ref_count_; }
    // Returns true when the last reference went away and the
    // caller must delete the object.
    bool unref() const noexcept { return --ref_count_ == 0; }
    unsigned ref_count() const noexcept { return ref_count_; }

  protected:
    RefCounted() = default;
    ~RefCounted() = default;
    RefCounted(const RefCounted&) = delete;
    RefCounted& operator=(const RefCounted&) = delete;

  private:
    mutable unsigned ref_count_ = 1;
};

template <typename T>
class NonnullRefPtr;

template <typename T>
class RefPtr {
  public:
    RefPtr() noexcept = default;
    RefPtr(std::nullptr_t) noexcept {}
    // Adds a reference. For taking over the initial reference of
    // a fresh object, use adopt_ref() instead.
    RefPtr(T* ptr) noexcept : ptr_(ptr) { ref_if_present(); }
    RefPtr(const RefPtr& other) noexcept : ptr_(other.ptr_) { ref_if_present(); }
    RefPtr(RefPtr&& other) noexcept : ptr_(other.ptr_) { other.ptr_ = nullptr; }
    template <typename U,
              typename = std::enable_if_t<detail::ref_ptr_convertible_v<U, T>>>
    RefPtr(const RefPtr<U>& other) noexcept : ptr_(other.ptr()) { ref_if_present(); }
    template <typename U,
              typename = std::enable_if_t<detail::ref_ptr_convertible_v<U, T>>>
    RefPtr(const NonnullRefPtr<U>& other) noexcept : ptr_(other.ptr()) {
        ref_if_present();
    }
    // Assignment is aliasing-safe when the source wrapper lives
    // inside the sole-owned current pointee (`p = p->child`,
    // `p = std::move(p->child)`): releasing the old pointee
    // destroys that wrapper, so snapshot (and ref / steal) the
    // incoming pointer and switch ptr_ before releasing the old
    // one. Nothing reads `other` after the release.
    RefPtr& operator=(const RefPtr& other) noexcept {
        if (this != &other) {
            T* new_ptr = other.ptr_;
            if (new_ptr) new_ptr->ref();
            T* old_ptr = ptr_;
            ptr_ = new_ptr;
            if (old_ptr && old_ptr->unref()) delete old_ptr;
        }
        return *this;
    }
    RefPtr& operator=(RefPtr&& other) noexcept {
        if (this != &other) {
            T* new_ptr = other.ptr_;
            other.ptr_ = nullptr; // steal before any destruction
            T* old_ptr = ptr_;
            ptr_ = new_ptr;
            if (old_ptr && old_ptr->unref()) delete old_ptr;
        }
        return *this;
    }
    RefPtr& operator=(std::nullptr_t) noexcept {
        clear();
        return *this;
    }
    ~RefPtr() { unref_if_present(); }

    T* ptr() const noexcept { return ptr_; }
    bool is_null() const noexcept { return ptr_ == nullptr; }
    explicit operator bool() const noexcept { return ptr_ != nullptr; }
    T* operator->() const noexcept { return ptr_; }
    T& operator*() const noexcept { return *ptr_; }
    void clear() noexcept {
        // Switch before releasing: the pointee's destructor may
        // observe this wrapper, and must see it already null.
        T* old_ptr = ptr_;
        ptr_ = nullptr;
        if (old_ptr && old_ptr->unref()) delete old_ptr;
    }
    // Hand the held reference to a NonnullRefPtr without changing
    // the count. Traps on null: that is a caller bug, and there
    // are no exceptions to throw.
    NonnullRefPtr<T> release_nonnull();
    friend bool operator==(const RefPtr& a, const RefPtr& b) noexcept { return a.ptr_ == b.ptr_; }
    friend bool operator!=(const RefPtr& a, const RefPtr& b) noexcept { return !(a == b); }
    friend bool operator==(const RefPtr& a, std::nullptr_t) noexcept { return a.is_null(); }
    friend bool operator!=(const RefPtr& a, std::nullptr_t) noexcept { return !a.is_null(); }

  private:
    void ref_if_present() const noexcept {
        if (ptr_) ptr_->ref();
    }
    void unref_if_present() noexcept {
        if (ptr_ && ptr_->unref()) delete ptr_;
    }
    T* ptr_ = nullptr;
};

// A RefPtr that is never null: construction requires a reference,
// and there is no null state to check at use sites. Deviation from
// upstream, stated plainly: moving a NonnullRefPtr copies it (adds
// a reference and leaves the source valid), because a moved-from
// null would break the non-null invariant this type exists for.
// Code that needs transfer-without-refcount-churn should pass by
// reference or use RefPtr.
template <typename T>
class NonnullRefPtr {
  public:
    // Adds a reference.
    explicit NonnullRefPtr(T& object) noexcept : ptr_(&object) { ptr_->ref(); }
    NonnullRefPtr(const NonnullRefPtr& other) noexcept : ptr_(other.ptr_) { ptr_->ref(); }
    NonnullRefPtr(NonnullRefPtr&& other) noexcept : ptr_(other.ptr_) { ptr_->ref(); }
    template <typename U,
              typename = std::enable_if_t<detail::ref_ptr_convertible_v<U, T>>>
    NonnullRefPtr(const NonnullRefPtr<U>& other) noexcept : ptr_(other.ptr()) {
        ptr_->ref();
    }
    // Aliasing-safe like RefPtr assignment: the source may be a
    // member of the sole-owned current pointee, which releasing
    // the old pointer destroys. Snapshot and ref the incoming
    // pointer and switch ptr_ before releasing the old one.
    NonnullRefPtr& operator=(const NonnullRefPtr& other) noexcept {
        if (this != &other) {
            T* new_ptr = other.ptr_;
            new_ptr->ref();
            T* old_ptr = ptr_;
            ptr_ = new_ptr;
            if (old_ptr->unref()) delete old_ptr;
        }
        return *this;
    }
    NonnullRefPtr& operator=(NonnullRefPtr&& other) noexcept {
        return *this = other; // move is copy, see class comment
    }
    ~NonnullRefPtr() {
        if (ptr_->unref()) delete ptr_;
    }

    T* ptr() const noexcept { return ptr_; }
    T* operator->() const noexcept { return ptr_; }
    T& operator*() const noexcept { return *ptr_; }
    friend bool operator==(const NonnullRefPtr& a, const NonnullRefPtr& b) noexcept {
        return a.ptr_ == b.ptr_;
    }
    friend bool operator!=(const NonnullRefPtr& a, const NonnullRefPtr& b) noexcept {
        return !(a == b);
    }

  private:
    struct AdoptTag {};
    NonnullRefPtr(AdoptTag, T& object) noexcept : ptr_(&object) {}
    template <typename U>
    friend NonnullRefPtr<U> adopt_ref(U&) noexcept;
    template <typename U>
    friend class RefPtr;
    T* ptr_;
};

template <typename T>
NonnullRefPtr<T> RefPtr<T>::release_nonnull() {
    if (!ptr_) __builtin_trap();
    T* ptr = ptr_;
    ptr_ = nullptr;
    return NonnullRefPtr<T>(typename NonnullRefPtr<T>::AdoptTag{}, *ptr);
}

// Take over the initial reference (count already 1) without
// adding another. For fresh heap objects only.
template <typename T>
NonnullRefPtr<T> adopt_ref(T& object) noexcept {
    return NonnullRefPtr<T>(typename NonnullRefPtr<T>::AdoptTag{}, object);
}

template <typename T, typename... Args>
NonnullRefPtr<T> make_ref_counted(Args&&... args) {
    return adopt_ref(*new T(std::forward<Args>(args)...));
}

// Fallible factory in Ladybird shape: nothrow allocation, Error
// instead of the abort throwing operator new would do on OOM.
template <typename T, typename... Args>
ErrorOr<NonnullRefPtr<T>> try_make_ref_counted(Args&&... args) {
    T* object = new (std::nothrow) T(std::forward<Args>(args)...);
    if (!object)
        return Error::from_string_literal("AK::try_make_ref_counted: out of memory");
    return adopt_ref(*object);
}

} // namespace AK
