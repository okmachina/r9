// AK-shaped compile probe for r9 (epic #88, issue #155).
//
// Hand-written for r9 in the shape of Ladybird's AK layer. This is
// NOT upstream Ladybird code and copies none of it: it exists to
// prove the AK programming model (value-or-error returns, no
// exceptions) compiles and runs on the std-subset headers merged on
// main, and to make the gap list concrete. See
// tools/ladybird/README.md for the honest limits.
#pragma once
#include <cstddef>
#include <new> // placement new in ErrorOr storage below
#include <utility>

namespace AK {

// A failure value: an integer code plus a borrowed, NUL-terminated
// message. The message is never owned or freed, so it must outlive
// the Error (string literals and static text are the intended
// source, as with AK::Error::from_string_literal upstream).
class Error {
  public:
    constexpr Error(int code, const char* message) noexcept
        : code_(code), message_(message ? message : "") {}
    static constexpr Error from_string_literal(const char* message) noexcept {
        return Error(0, message);
    }
    constexpr int code() const noexcept { return code_; }
    constexpr const char* message() const noexcept { return message_; }

  private:
    int code_;
    const char* message_;
};

// Value-or-error return type, Ladybird style: functions return
// ErrorOr<T> instead of throwing (r9 C++ has exceptions OFF, see
// tools/ladybird/EXCEPTIONS-RTTI.md). T must be move-constructible.
// Reading value() from an error (or error() from a value) traps:
// there is no exception to throw and silently inventing a value
// would hide the bug. Use AK_TRY (<ak/Try.h>) to propagate.
template <typename T>
class ErrorOr {
  public:
    ErrorOr(T&& value) : state_(State::Value) { new (&storage_.value) T(std::move(value)); }
    ErrorOr(const T& value) : state_(State::Value) { new (&storage_.value) T(value); }
    ErrorOr(Error error) noexcept : state_(State::Error) { new (&storage_.error) Error(error); }
    ErrorOr(ErrorOr&& other) : state_(other.state_) {
        if (state_ == State::Value) new (&storage_.value) T(std::move(other.storage_.value));
        if (state_ == State::Error) new (&storage_.error) Error(other.storage_.error);
        other.destroy();
    }
    ErrorOr(const ErrorOr&) = delete;
    ErrorOr& operator=(const ErrorOr&) = delete;
    ErrorOr& operator=(ErrorOr&& other) {
        if (this != &other) {
            destroy();
            state_ = other.state_;
            if (state_ == State::Value) new (&storage_.value) T(std::move(other.storage_.value));
            if (state_ == State::Error) new (&storage_.error) Error(other.storage_.error);
            other.destroy();
        }
        return *this;
    }
    ~ErrorOr() { destroy(); }

    bool is_error() const noexcept { return state_ == State::Error; }
    bool is_value() const noexcept { return state_ == State::Value; }
    explicit operator bool() const noexcept { return is_value(); }

    const T& value() const& {
        if (!is_value()) __builtin_trap();
        return storage_.value;
    }
    T& value() & {
        if (!is_value()) __builtin_trap();
        return storage_.value;
    }
    Error error() const {
        if (!is_error()) __builtin_trap();
        return storage_.error;
    }
    // Move the value out; this ErrorOr is left empty (neither value
    // nor error) and only destruction/assignment remain valid.
    T release_value() {
        if (!is_value()) __builtin_trap();
        T out = std::move(storage_.value);
        destroy();
        return out;
    }
    Error release_error() {
        if (!is_error()) __builtin_trap();
        Error out = storage_.error;
        destroy();
        return out;
    }

  private:
    enum class State { Value, Error, Empty };
    void destroy() noexcept {
        if (state_ == State::Value) storage_.value.~T();
        state_ = State::Empty;
    }
    union Storage {
        T value;
        Error error;
        Storage() noexcept {}
        ~Storage() {}
    };
    State state_;
    Storage storage_;
};

template <>
class ErrorOr<void> {
  public:
    ErrorOr() noexcept : error_(0, nullptr), is_error_(false) {}
    ErrorOr(Error error) noexcept : error_(error), is_error_(true) {}
    bool is_error() const noexcept { return is_error_; }
    bool is_value() const noexcept { return !is_error_; }
    explicit operator bool() const noexcept { return !is_error_; }
    Error error() const {
        if (!is_error_) __builtin_trap();
        return error_;
    }
    Error release_error() {
        if (!is_error_) __builtin_trap();
        is_error_ = false;
        return error_;
    }
    // So AK_TRY works on ErrorOr<void> as a statement too.
    void release_value() {
        if (is_error_) __builtin_trap();
    }

  private:
    Error error_;
    bool is_error_;
};

} // namespace AK
