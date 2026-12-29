// Freestanding C++ runtime subset for r9 aarch64 (#125, #141, #146, epic #88).
// Global constructors (.init_array), __cxa_atexit, and operator
// new/delete routed into the one shared native heap (#137/#144): the
// same reclaiming heap behind Rust's GlobalAlloc and the C malloc
// family, reached through the C ABI archive (user/cabi). There is no
// second C++ heap and no second startup: r9-libc's _start is the one
// entry and calls r9_cxx_init/r9_cxx_fini below when this file is
// linked. Minimal Itanium RTTI (type_info + __dynamic_cast) is
// below: exceptions OFF, RTTI ON (EXCEPTIONS-RTTI.md). A block
// from operator new can be released with C free, and
// a malloc block with operator delete; the guest proofs are in
// hello.cpp (cxxhello) and cabi/smoke.cpp (cabismoke).
//
// Exceptions are off (-fno-exceptions, as upstream Ladybird builds):
// a failed throwing allocation aborts with a message, it does not
// throw std::bad_alloc; the nothrow forms return nullptr. No
// thread-safe statics guard beyond a plain flag
// (single-threaded programs only). Not libc++abi; the subset that
// works is listed in README.md. — Muse (ok machina)
#include <cstddef>
#include <cstdint>
#include <new>
#include <stdio.h>
#include <stdlib.h>
#include <typeinfo>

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

// C and C++ share the native C ABI exit registry. Keep only the
// Itanium ABI DSO handle here; __cxa_atexit / __cxa_finalize are in Rust.
} // namespace

extern "C" void* __dso_handle = nullptr;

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
// --- RTTI: type_info + __dynamic_cast (#141) ---------------------------
// Itanium ABI layouts. Compiler-emitted typeinfo objects point at the
// address point (vtable + 2 words) of one of the three __cxxabiv1
// vtables below; defining the key functions (destructors) here emits
// those vtables. Kind is identified by comparing vptrs.
namespace __cxxabiv1 {
struct __class_type_info {
    virtual ~__class_type_info();
    const char* __name;
};
struct __si_class_type_info : __class_type_info {
    ~__si_class_type_info() override;
    const __class_type_info* __base_type;
};
struct __vmi_class_type_info : __class_type_info {
    ~__vmi_class_type_info() override;
    unsigned __flags;
    unsigned __base_count;
    struct __base_class_type_info {
        const __class_type_info* __base_type;
        long __offset_flags; // offset << 8 | flags (1=virtual, 2=public)
    } __base_info[1];
};
__class_type_info::~__class_type_info() {}
__si_class_type_info::~__si_class_type_info() {}
__vmi_class_type_info::~__vmi_class_type_info() {}
} // namespace __cxxabiv1

namespace {

using ClassTI = __cxxabiv1::__class_type_info;
using SiTI = __cxxabiv1::__si_class_type_info;
using VmiTI = __cxxabiv1::__vmi_class_type_info;

// Address points of the three type_info vtables, for kind checks.
const void* ti_vptr(const ClassTI* ti) { return *reinterpret_cast<const void* const*>(ti); }

enum class TiKind { Class, Single, Multiple, Unknown };

// The vptr of a typeinfo object is the address point of the matching
// __cxxabiv1 vtable. We cannot name those vtables portably in C++, so
// identify kind from known exemplars: typeid of the __cxxabiv1 classes
// themselves are si/class typeinfos, and any vmi typeinfo is the one
// whose vptr matches neither. To tell class from si we compare against
// typeid(ClassTI) (a __class_type_info) and typeid(SiTI) (an
// __si_class_type_info); typeid(VmiTI) is also si (single base), so a
// third exemplar is needed for vmi: a local multiple-inheritance type.
struct VmiExemplarBaseA { virtual ~VmiExemplarBaseA(); };
struct VmiExemplarBaseB { virtual ~VmiExemplarBaseB(); };
struct VmiExemplar : VmiExemplarBaseA, VmiExemplarBaseB { ~VmiExemplar() override; };
VmiExemplarBaseA::~VmiExemplarBaseA() {}
VmiExemplarBaseB::~VmiExemplarBaseB() {}
VmiExemplar::~VmiExemplar() {}

TiKind ti_kind(const ClassTI* ti) {
    const void* v = ti_vptr(ti);
    if (v == ti_vptr(reinterpret_cast<const ClassTI*>(&typeid(ClassTI)))) return TiKind::Class;
    if (v == ti_vptr(reinterpret_cast<const ClassTI*>(&typeid(SiTI)))) return TiKind::Single;
    if (v == ti_vptr(reinterpret_cast<const ClassTI*>(&typeid(VmiExemplar))))
        return TiKind::Multiple;
    return TiKind::Unknown;
}

bool name_equal(const char* a, const char* b) {
    while (*a && *a == *b) { ++a; ++b; }
    return *a == *b;
}
int name_compare(const char* a, const char* b) {
    while (*a && *a == *b) { ++a; ++b; }
    auto ua = static_cast<unsigned char>(*a);
    auto ub = static_cast<unsigned char>(*b);
    return ua < ub ? -1 : (ua > ub ? 1 : 0);
}
// Itanium rule: a name starting with '*' is not guaranteed unique, so
// equality is by object identity; otherwise compare names.
bool ti_equal(const ClassTI* a, const ClassTI* b) {
    if (a == b) return true;
    if (!a || !b) return false;
    if (a->__name[0] == '*' || b->__name[0] == '*') return false;
    return name_equal(a->__name, b->__name);
}

struct CastSearch {
    const ClassTI* dst;
    long found_offset = 0;
    int found_count = 0;      // distinct subobject offsets
    bool found_public = false;
    bool saw_virtual_edge = false;
    bool overflow = false;
};

void cast_walk(const ClassTI* ti, long offset, bool public_path, int depth, CastSearch& s) {
    if (depth > 64) { s.overflow = true; return; }
    if (ti_equal(ti, s.dst)) {
        if (s.found_count == 0 || s.found_offset != offset) {
            if (s.found_count == 0) s.found_offset = offset;
            ++s.found_count;
        }
        if (public_path) s.found_public = true;
        return; // dst's own bases are not dst
    }
    switch (ti_kind(ti)) {
    case TiKind::Class:
        return;
    case TiKind::Single: {
        const auto* si = reinterpret_cast<const SiTI*>(ti);
        // Single inheritance in the ABI is always public non-virtual
        // at offset 0 (otherwise it would be __vmi_class_type_info).
        cast_walk(si->__base_type, offset, public_path, depth + 1, s);
        return;
    }
    case TiKind::Multiple: {
        const auto* vmi = reinterpret_cast<const VmiTI*>(ti);
        for (unsigned i = 0; i < vmi->__base_count; ++i) {
            long of = vmi->__base_info[i].__offset_flags;
            if (of & 1) { // virtual base: offset lives in the vtable
                s.saw_virtual_edge = true;
                continue;
            }
            cast_walk(vmi->__base_info[i].__base_type, offset + (of >> 8),
                      public_path && (of & 2), depth + 1, s);
        }
        return;
    }
    case TiKind::Unknown:
        s.overflow = true;
        return;
    }
}

} // namespace

namespace std {
type_info::~type_info() {}
const char* type_info::name() const noexcept { return __name; }
bool type_info::before(const type_info& other) const noexcept {
    if (__name[0] == '*' || other.__name[0] == '*')
        return __name < other.__name;
    return name_compare(__name, other.__name) < 0;
}
std::size_t type_info::hash_code() const noexcept {
    // FNV-1a over the name; stable within the process, which is all
    // the standard requires.
    std::size_t h = static_cast<std::size_t>(1469598103934665603ull);
    for (const char* p = __name; *p; ++p) {
        h ^= static_cast<unsigned char>(*p);
        h *= static_cast<std::size_t>(1099511628211ull);
    }
    return h;
}
bool type_info::operator==(const type_info& other) const noexcept {
    return ti_equal(reinterpret_cast<const ClassTI*>(this),
                    reinterpret_cast<const ClassTI*>(&other));
}
bad_cast::bad_cast() noexcept {}
bad_cast::~bad_cast() {}
const char* bad_cast::what() const noexcept { return "std::bad_cast"; }
bad_typeid::bad_typeid() noexcept {}
bad_typeid::~bad_typeid() {}
const char* bad_typeid::what() const noexcept { return "std::bad_typeid"; }
} // namespace std

extern "C" void* __dynamic_cast(const void* sub, const ClassTI* src, const ClassTI* dst,
                                long src2dst_offset) {
    if (!sub) return nullptr;
    if (ti_equal(src, dst)) return const_cast<void*>(sub);
    // src2dst_offset is the offset of the src subobject within dst
    // (-1 unknown, -2 src is not a public base of dst). It is only a
    // hint: a downcast with offset 0 still fails when the most-derived
    // type is a sibling, so the search below always runs.
    (void)src2dst_offset;
    // Most-derived object via the vtable: [-2] offset-to-top,
    // [-1] most-derived typeinfo.
    const void* const* vtable = *reinterpret_cast<const void* const* const*>(sub);
    long offset_to_top = reinterpret_cast<const long*>(vtable)[-2];
    const auto* most = reinterpret_cast<const ClassTI* const*>(vtable)[-1];
    char* top = const_cast<char*>(static_cast<const char*>(sub)) + offset_to_top;
    if (ti_equal(most, dst)) return top;
    CastSearch s{dst};
    cast_walk(most, 0, true, 0, s);
    if (s.overflow)
        abort_with("dynamic_cast: unknown type_info kind or hierarchy too deep\n");
    if (s.found_count == 1 && s.found_public) return top + s.found_offset;
    if (s.found_count == 0 && s.saw_virtual_edge)
        abort_with("dynamic_cast: through virtual base not supported yet (see EXCEPTIONS-RTTI.md)\n");
    return nullptr; // not a base, ambiguous, or non-public
}

// Deliberate-abort paths (#141): with -fno-exceptions the compiler
// emits none of these; they make wrongly-built objects and failed
// reference casts fail loudly instead of unwinding into nothing.
extern "C" [[noreturn]] void __cxa_bad_cast() {
    abort_with("std::bad_cast: failed reference dynamic_cast (no exceptions on r9)\n");
}
extern "C" [[noreturn]] void __cxa_bad_typeid() {
    abort_with("std::bad_typeid: typeid of null (no exceptions on r9)\n");
}
extern "C" [[noreturn]] void __cxa_throw(void*, void*, void (*)(void*)) {
    abort_with("__cxa_throw: exceptions are off for Ladybird on r9 (see EXCEPTIONS-RTTI.md)\n");
}
extern "C" [[noreturn]] void __cxa_rethrow() {
    abort_with("__cxa_rethrow: exceptions are off for Ladybird on r9 (see EXCEPTIONS-RTTI.md)\n");
}
extern "C" [[noreturn]] int __gxx_personality_v0(int, int, std::uint64_t, void*, void*) {
    abort_with("__gxx_personality_v0: exceptions are off for Ladybird on r9\n");
}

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
    __cxa_finalize(nullptr);
}
