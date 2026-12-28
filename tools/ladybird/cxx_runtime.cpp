// Freestanding C++ runtime subset for r9 aarch64 (#125, epic #88).
// Global constructors (.init_array), __cxa_atexit, and a heap over the
// Plan 9 brk segment backing operator new/delete. No exceptions: a
// failed throwing allocation aborts with a message, it does not throw
// std::bad_alloc. No RTTI, no thread-safe statics guard beyond a plain
// flag (single-threaded programs only). Not libc++abi; the subset that
// works is listed in README.md. — Muse (ok machina)
#include <cstddef>
#include <cstdint>
#include <new>

extern "C" long r9_write(int fd, const void* buf, std::size_t count);
extern "C" [[noreturn]] void r9_exits(const char* status);
extern "C" long r9_brk(void* addr); // in r9_shim.cpp, syscall BRK_ (24)
extern "C" char end;                // linker script: end of bss

namespace {

[[noreturn]] void abort_with(const char* msg) {
    std::size_t n = 0;
    while (msg[n]) ++n;
    r9_write(2, msg, n);
    r9_exits("cxx abort");
}

// --- Heap: first-fit free list over brk growth -------------------------
// Block header precedes payload; sizes include header, 16-byte units.
struct Block {
    std::size_t size; // total block bytes, low bit = in use
    Block* next;      // free list, address ordered
};
constexpr std::size_t kAlign = 16;
constexpr std::size_t kHeader = 16;
constexpr std::size_t kMax = ~std::size_t{0};
Block* g_free = nullptr;
char* g_break = nullptr;

// Overflow-checked arithmetic: a wrapped size must never reach brk or
// the free list, where it would hand back a tiny block for a huge
// request. Callers turn a false here into nullptr (nothrow) or abort
// (throwing operator new), with the heap untouched.
bool add_checked(std::size_t a, std::size_t b, std::size_t* out) {
    if (a > kMax - b) return false;
    *out = a + b;
    return true;
}
// a must be a power of two.
bool round_up_checked(std::size_t n, std::size_t a, std::size_t* out) {
    if (n > kMax - (a - 1)) return false;
    *out = (n + a - 1) & ~(a - 1);
    return true;
}
std::size_t round_up(std::size_t n, std::size_t a) { return (n + a - 1) & ~(a - 1); }

bool grow(std::size_t need) {
    if (!g_break) g_break = reinterpret_cast<char*>(round_up(reinterpret_cast<std::uintptr_t>(&end), kAlign));
    std::size_t chunk = 0;
    if (!round_up_checked(need, 4096, &chunk)) return false;
    if (chunk < 65536) chunk = 65536;
    char* old = g_break;
    // Reject before brk: old + chunk wrapping would ask the kernel to
    // shrink/move the break to a low address and corrupt the heap.
    std::size_t new_break = 0;
    if (!add_checked(reinterpret_cast<std::uintptr_t>(old), chunk, &new_break)) return false;
    if (r9_brk(reinterpret_cast<char*>(new_break)) < 0) return false;
    g_break = reinterpret_cast<char*>(new_break);
    auto* b = reinterpret_cast<Block*>(old);
    b->size = chunk;
    b->next = nullptr;
    // Insert address-ordered, coalescing with neighbours.
    Block** link = &g_free;
    while (*link && *link < b) link = &(*link)->next;
    b->next = *link;
    *link = b;
    if (b->next && reinterpret_cast<char*>(b) + b->size == reinterpret_cast<char*>(b->next) &&
        b->size <= kMax - b->next->size) {
        b->size += b->next->size;
        b->next = b->next->next;
    }
    if (link != &g_free) {
        // Find predecessor to coalesce backwards.
        for (Block* p = g_free; p; p = p->next)
            if (p->next == b && reinterpret_cast<char*>(p) + p->size == reinterpret_cast<char*>(b) &&
                p->size <= kMax - b->size) {
                p->size += b->size;
                p->next = b->next;
                break;
            }
    }
    return true;
}

void* alloc(std::size_t n, std::size_t align) {
    if (align == 0 || (align & (align - 1))) return nullptr; // not a power of two
    if (align < kAlign) align = kAlign;
    // Worst-case layout: aligned payload sits at most align bytes into
    // the block (block starts are kAlign-aligned), header word before
    // it. Every step checked: SIZE_MAX / over-aligned requests fail
    // here, before any brk, leaving the heap usable.
    std::size_t need = 0;
    if (!add_checked(n, kHeader, &need) || !add_checked(need, align, &need) ||
        !round_up_checked(need, kAlign, &need))
        return nullptr;
    for (int attempt = 0; attempt < 2; ++attempt) {
        for (Block** link = &g_free; *link; link = &(*link)->next) {
            Block* b = *link;
            if (b->size < need) continue;
            std::uintptr_t base = reinterpret_cast<std::uintptr_t>(b);
            std::uintptr_t aligned_addr = 0;
            if (!round_up_checked(base + kHeader, align, &aligned_addr)) continue;
            std::size_t offset = static_cast<std::size_t>(aligned_addr - base);
            if (offset < kHeader || offset > b->size || n > b->size - offset) continue;
            std::size_t used = 0;
            if (!round_up_checked(offset + n, kAlign, &used) || used > b->size) continue;
            char* aligned = reinterpret_cast<char*>(aligned_addr);
            if (b->size - used >= kHeader + kAlign) {
                auto* rest = reinterpret_cast<Block*>(reinterpret_cast<char*>(b) + used);
                rest->size = b->size - used;
                rest->next = b->next;
                *link = rest;
                b->size = used;
            } else {
                *link = b->next;
            }
            b->size |= 1;
            reinterpret_cast<std::uintptr_t*>(aligned)[-1] =
                reinterpret_cast<std::uintptr_t>(b);
            return aligned;
        }
        if (!grow(need)) return nullptr;
    }
    return nullptr;
}

void dealloc(void* p) noexcept {
    if (!p) return;
    auto* b = reinterpret_cast<Block*>(reinterpret_cast<std::uintptr_t*>(p)[-1]);
    b->size &= ~std::size_t{1};
    Block** link = &g_free;
    while (*link && *link < b) link = &(*link)->next;
    b->next = *link;
    *link = b;
    if (b->next && reinterpret_cast<char*>(b) + b->size == reinterpret_cast<char*>(b->next) &&
        b->size <= kMax - b->next->size) {
        b->size += b->next->size;
        b->next = b->next->next;
    }
    for (Block* q = g_free; q; q = q->next)
        if (q->next == b && reinterpret_cast<char*>(q) + q->size == reinterpret_cast<char*>(b) &&
            q->size <= kMax - b->size) {
            q->size += b->size;
            q->next = b->next;
            break;
        }
}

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

void* operator new(std::size_t n) {
    void* p = alloc(n ? n : 1, kAlign);
    if (!p) abort_with("operator new: out of memory (no exceptions on r9 yet)\n");
    return p;
}
void* operator new[](std::size_t n) { return operator new(n); }
void* operator new(std::size_t n, const std::nothrow_t&) noexcept { return alloc(n ? n : 1, kAlign); }
void* operator new[](std::size_t n, const std::nothrow_t& t) noexcept { return operator new(n, t); }
void* operator new(std::size_t n, std::align_val_t a) {
    void* p = alloc(n ? n : 1, static_cast<std::size_t>(a));
    if (!p) abort_with("operator new: out of memory (no exceptions on r9 yet)\n");
    return p;
}
void* operator new[](std::size_t n, std::align_val_t a) { return operator new(n, a); }
void* operator new(std::size_t n, std::align_val_t a, const std::nothrow_t&) noexcept {
    return alloc(n ? n : 1, static_cast<std::size_t>(a));
}
void* operator new[](std::size_t n, std::align_val_t a, const std::nothrow_t& t) noexcept {
    return operator new(n, a, t);
}
void operator delete(void* p) noexcept { dealloc(p); }
void operator delete[](void* p) noexcept { dealloc(p); }
void operator delete(void* p, std::size_t) noexcept { dealloc(p); }
void operator delete[](void* p, std::size_t) noexcept { dealloc(p); }
void operator delete(void* p, std::align_val_t) noexcept { dealloc(p); }
void operator delete[](void* p, std::align_val_t) noexcept { dealloc(p); }
void operator delete(void* p, std::size_t, std::align_val_t) noexcept { dealloc(p); }
void operator delete[](void* p, std::size_t, std::align_val_t) noexcept { dealloc(p); }

// Compiler-emitted memory functions.
extern "C" void* memcpy(void* dst, const void* src, std::size_t n) {
    auto* d = static_cast<char*>(dst);
    auto* s = static_cast<const char*>(src);
    for (std::size_t i = 0; i < n; ++i) d[i] = s[i];
    return dst;
}
extern "C" void* memmove(void* dst, const void* src, std::size_t n) {
    auto* d = static_cast<char*>(dst);
    auto* s = static_cast<const char*>(src);
    if (d < s) { for (std::size_t i = 0; i < n; ++i) d[i] = s[i]; }
    else { for (std::size_t i = n; i-- > 0;) d[i] = s[i]; }
    return dst;
}
extern "C" void* memset(void* dst, int c, std::size_t n) {
    auto* d = static_cast<char*>(dst);
    for (std::size_t i = 0; i < n; ++i) d[i] = static_cast<char>(c);
    return dst;
}
extern "C" int memcmp(const void* a, const void* b, std::size_t n) {
    auto* x = static_cast<const unsigned char*>(a);
    auto* y = static_cast<const unsigned char*>(b);
    for (std::size_t i = 0; i < n; ++i)
        if (x[i] != y[i]) return x[i] < y[i] ? -1 : 1;
    return 0;
}

// Run .preinit_array/.init_array, then main, then atexit destructors in
// reverse. Called from _start in r9_shim.cpp.
using InitFn = void (*)();
extern "C" InitFn __preinit_array_start[];
extern "C" InitFn __preinit_array_end[];
extern "C" InitFn __init_array_start[];
extern "C" InitFn __init_array_end[];
extern "C" void main(int argc, const char* const* argv);

extern "C" [[noreturn]] void r9_cxx_start(int argc, const char* const* argv) {
    for (auto* f = __preinit_array_start; f < __preinit_array_end; ++f) (*f)();
    for (auto* f = __init_array_start; f < __init_array_end; ++f) (*f)();
    main(argc, argv);
    while (g_atexit_n) {
        AtExit e = g_atexit[--g_atexit_n];
        e.fn(e.arg);
    }
    r9_exits("");
}
