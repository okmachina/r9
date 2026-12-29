// AK-shaped compile probe for r9 (epic #88, issue #155). Hand-written,
// not upstream Ladybird code. See tools/ladybird/README.md.
#pragma once
#include <ak/Error.h>

// AK_TRY(expr): evaluate an ErrorOr<T> expression; on error, return
// the error from the enclosing function (which must itself return
// ErrorOr<...>); on success, yield the value. The Ladybird spelling
// is TRY; the AK_ prefix avoids squatting on a bare macro name in a
// probe header. GNU statement expression, as clang accepts it in
// C++23 mode here; the counter keeps nested uses from shadowing.
#define AK_TRY_CONCAT_(a, b) a##b
#define AK_TRY_CONCAT(a, b) AK_TRY_CONCAT_(a, b)
#define AK_TRY(expr) AK_TRY_IMPL_(expr, AK_TRY_CONCAT(_ak_try_result_, __COUNTER__))
#define AK_TRY_IMPL_(expr, result)                                          \
    ({                                                                      \
        auto&& result = (expr);                                             \
        if (result.is_error()) return result.release_error();               \
        result.release_value();                                             \
    })
