// Freestanding C++ runtime subset for r9 aarch64 (#125, #146, epic #88).
// Global constructors (.init_array), __cxa_atexit, and operator
// new/delete routed into the one shared native heap (#137/#144): the
// same reclaiming heap behind Rust's GlobalAlloc and the C malloc
// family, reached through the C ABI archive (user/cabi). There is no
// second C++ heap and no second startup: r9-libc's _start is the one
// entry and calls r9_cxx_init/r9_cxx_fini below when this file is
// linked. A block from operator new can be released with C free, and
// a malloc block with operator delete; the guest proofs are in
// hello.cpp (cxxhello) and cabi/smoke.cpp (cabismoke).
//
// Exceptions are off (-fno-exceptions, as upstream Ladybird builds):
// a failed throwing allocation aborts with a message, it does not
// throw std::bad_alloc; the nothrow forms return nullptr. No RTTI
// yet, no thread-safe statics guard beyond a plain flag
// (single-threaded programs only). Not libc++abi; the subset that
// works is listed in README.md. — Muse (ok machina)
#include <cstddef>
#include <cstdint>
#include <new>
#include <stdio.h>
#include <stdlib.h>

namespace {

[[noreturn]] void abort_with(const char* msg) {
    fputs(msg, stderr);
    abort();
}

// --- Allocation: forward to the shared heap's C ABI --------------------
// Fundamental alignment on the 64-bit r9 C ABI is 16 bytes (malloc's
// guarantee); larger alignments go through aligned_alloc, whose size
// must be a multiple of the alignment, so round up (checked: a wrapped
// size must never hand back a tiny block for a huge request). Invalid
// alignment (zero, not a power of two) and impossible sizes fail here
// as nullptr, with the heap untouched; the throwing forms below turn
// that nullptr into the documented abort.
constexpr std::size_t kAlign = 16;
constexpr std::size_t kMax = ~std::size_t{0};

void* alloc(std::size_t n, std::size_t align) noexcept {
    if (align == 0 || (align & (align - 1))) return nullptr;
    if (n == 0) n = 1; // distinct non-null result for zero size
    if (align <= kAlign) return malloc(n);
    if (n > kMax - (align - 1)) return nullptr;
    std::size_t rounded = (n + align - 1) & ~(align - 1);
    return aligned_alloc(align, rounded);
}

void dealloc(void* p) noexcept { free(p); } // free(nullptr) is a no-op

// --- __cxa_atexit registry ---------------------------------------------
struct AtExit { void (*fn)(void*); void* arg; };
AtExit g_atexit[64];
std::size_t g_atexit_n = 0;

} // namespace

extern "C" void* __dso_handle = nullptr;

extern "C" int __cxa_atexit(void (*fn)(void*), void* arg, void*) {
    if (g_atexit_n >= 64) return -1;
    g_atexit[g_atexit_n++] = {fn, arg};
    return 0;
}

extern "C" void __cxa_pure_virtual() { abort_with("pure virtual call\n"); }

// Function-local statics: single-threaded guard only (documented limit).
extern "C" int __cxa_guard_acquire(std::uint64_t* g) {
    if (*reinterpret_cast<char*>(g)) return 0;
    return 1;
}
extern "C" void __cxa_guard_release(std::uint64_t* g) { *reinterpret_cast<char*>(g) = 1; }
extern "C" void __cxa_guard_abort(std::uint64_t*) {}

// Throwing forms abort on OOM (exceptions off, documented above); they
// share the nothrow allocation path, so the guest nothrow nullptr
// proofs cover the failure detection and only the abort differs.
void* operator new(std::size_t n) {
    void* p = alloc(n, kAlign);
    if (!p) abort_with("operator new: out of memory (exceptions off on r9)\n");
    return p;
}
void* operator new[](std::size_t n) { return operator new(n); }
void* operator new(std::size_t n, const std::nothrow_t&) noexcept { return alloc(n, kAlign); }
void* operator new[](std::size_t n, const std::nothrow_t& t) noexcept { return operator new(n, t); }
void* operator new(std::size_t n, std::align_val_t a) {
    void* p = alloc(n, static_cast<std::size_t>(a));
    if (!p) abort_with("operator new: out of memory (exceptions off on r9)\n");
    return p;
}
void* operator new[](std::size_t n, std::align_val_t a) { return operator new(n, a); }
void* operator new(std::size_t n, std::align_val_t a, const std::nothrow_t&) noexcept {
    return alloc(n, static_cast<std::size_t>(a));
}
void* operator new[](std::size_t n, std::align_val_t a, const std::nothrow_t& t) noexcept {
    return operator new(n, a, t);
}
// Sized and aligned delete ignore the size/alignment: the shared heap
// records each block's span in its own metadata, which is also what
// makes cross-release with C free/malloc exact.
void operator delete(void* p) noexcept { dealloc(p); }
void operator delete[](void* p) noexcept { dealloc(p); }
void operator delete(void* p, std::size_t) noexcept { dealloc(p); }
void operator delete[](void* p, std::size_t) noexcept { dealloc(p); }
void operator delete(void* p, std::align_val_t) noexcept { dealloc(p); }
void operator delete[](void* p, std::align_val_t) noexcept { dealloc(p); }
void operator delete(void* p, std::size_t, std::align_val_t) noexcept { dealloc(p); }
void operator delete[](void* p, std::size_t, std::align_val_t) noexcept { dealloc(p); }

// Startup composition: r9-libc's _start (the one entry, in the C ABI
// archive) calls these weak hooks around main. Global constructors may
// allocate: the shared heap grows its first arena on demand, so no
// heap initialisation step is needed before .init_array runs.
using InitFn = void (*)();
extern "C" InitFn __preinit_array_start[];
extern "C" InitFn __preinit_array_end[];
extern "C" InitFn __init_array_start[];
extern "C" InitFn __init_array_end[];

extern "C" void r9_cxx_init() {
    for (auto* f = __preinit_array_start; f < __preinit_array_end; ++f) (*f)();
    for (auto* f = __init_array_start; f < __init_array_end; ++f) (*f)();
}

extern "C" void r9_cxx_fini() {
    while (g_atexit_n) {
        AtExit e = g_atexit[--g_atexit_n];
        e.fn(e.arg);
    }
}
