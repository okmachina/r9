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

// Source-relative __dynamic_cast search (#141 review). The result is
// decided by where the actual source subobject sits in the
// most-derived object, not by counting destination subobjects in
// the whole tree:
//
// - If exactly one dst subobject contains the source subobject as
//   a public base (public path from that dst occurrence down to
//   the source at its exact offset), that dst is the result --
//   even when dst occurs repeatedly in the most-derived type
//   (Whole:L,R with L,R:D and D:B: a B obtained through L casts
//   to the D inside L), and even when that dst occurrence is
//   itself non-public in the most-derived type. Conversely
//   dst == most-derived only succeeds when the source is a public
//   base of it; there is no most==dst shortcut.
// - Otherwise it is a cross-cast: the source must be a public
//   base subobject of the most-derived object and dst must be an
//   unambiguous public base of it -- exactly one dst occurrence
//   in total, reached publicly. A second, even non-public, dst
//   occurrence makes the cross-cast ambiguous (unlike the
//   source-relative downcast above, which can still choose the
//   containing occurrence among many).
//
// A virtual-base edge cannot be followed to an offset from
// type_info alone. Skipping one is only sound when its subtree
// contains neither dst nor src type; if it may contain a dst
// candidate, or the source's publicness is otherwise unresolved
// and it may contain src, the cast aborts loudly rather than
// returning a possibly wrong pointer or nullptr. (No virtual
// inheritance upstream; vendored libc++abi replaces this subset.)
struct DstOccurrence {
    long offset;
    bool public_in_most;
    bool contains_src_publicly;
};

struct CastSearch {
    const ClassTI* src;
    const ClassTI* dst;
    long src_offset; // source subobject offset within most-derived
    DstOccurrence dsts[64] = {};
    int dst_count = 0;
    bool src_found = false;  // src type seen at src_offset
    bool src_public = false; // ... by an all-public path
    bool virtual_may_contain_dst = false;
    bool virtual_may_contain_src = false;
    bool overflow = false;
    int visits = 0;
};

// Type-only reachability, following virtual edges too: does the
// hierarchy under `ti` mention `target` at all?
bool type_graph_contains(const ClassTI* ti, const ClassTI* target, int depth, CastSearch& s) {
    if (depth > 64 || ++s.visits > 8192) { s.overflow = true; return false; }
    if (ti_equal(ti, target)) return true;
    switch (ti_kind(ti)) {
    case TiKind::Class:
        return false;
    case TiKind::Single:
        return type_graph_contains(reinterpret_cast<const SiTI*>(ti)->__base_type, target,
                                   depth + 1, s);
    case TiKind::Multiple: {
        const auto* vmi = reinterpret_cast<const VmiTI*>(ti);
        for (unsigned i = 0; i < vmi->__base_count; ++i)
            if (type_graph_contains(vmi->__base_info[i].__base_type, target, depth + 1, s))
                return true;
        return false;
    }
    case TiKind::Unknown:
        s.overflow = true;
        return false;
    }
    return false;
}

// Note a skipped virtual edge to `base_type`: record whether its
// subtree may hold a dst candidate or the source.
void note_virtual_edge(const ClassTI* base_type, int depth, CastSearch& s) {
    if (type_graph_contains(base_type, s.dst, depth, s)) s.virtual_may_contain_dst = true;
    if (type_graph_contains(base_type, s.src, depth, s)) s.virtual_may_contain_src = true;
}

// Walk every subobject occurrence of the most-derived type,
// recording dst occurrences (by offset; a polymorphic subobject
// is never empty, so offset identifies it) and whether the
// source subobject at src_offset is public in the most-derived
// object. Descends into dst and src occurrences too: dst may
// contain the source, src may contain dst.
void cast_walk(const ClassTI* ti, long offset, bool public_path, int depth, CastSearch& s) {
    if (depth > 64 || ++s.visits > 8192) { s.overflow = true; return; }
    if (ti_equal(ti, s.dst)) {
        int i = 0;
        while (i < s.dst_count && s.dsts[i].offset != offset) ++i;
        if (i == s.dst_count) {
            if (s.dst_count >= 64) { s.overflow = true; return; }
            s.dsts[s.dst_count++] = {offset, public_path, false};
        } else if (public_path) {
            s.dsts[i].public_in_most = true;
        }
    }
    if (ti_equal(ti, s.src) && offset == s.src_offset) {
        s.src_found = true;
        if (public_path) s.src_public = true;
    }
    switch (ti_kind(ti)) {
    case TiKind::Class:
        return;
    case TiKind::Single: {
        // Single inheritance in the ABI is always public non-virtual
        // at offset 0 (otherwise it would be __vmi_class_type_info).
        cast_walk(reinterpret_cast<const SiTI*>(ti)->__base_type, offset, public_path,
                  depth + 1, s);
        return;
    }
    case TiKind::Multiple: {
        const auto* vmi = reinterpret_cast<const VmiTI*>(ti);
        for (unsigned i = 0; i < vmi->__base_count; ++i) {
            long of = vmi->__base_info[i].__offset_flags;
            if (of & 1) { // virtual base: offset lives in the vtable
                note_virtual_edge(vmi->__base_info[i].__base_type, depth + 1, s);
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

// Does a dst occurrence contain the source subobject as a public
// base? Walk dst's own hierarchy for the src type at the exact
// relative offset, by an all-public path from dst.
bool contains_src_publicly(const ClassTI* ti, long offset, long rel_src_offset,
                           bool public_path, int depth, CastSearch& s) {
    if (depth > 64 || ++s.visits > 8192) { s.overflow = true; return false; }
    if (public_path && offset == rel_src_offset && ti_equal(ti, s.src)) return true;
    switch (ti_kind(ti)) {
    case TiKind::Class:
        return false;
    case TiKind::Single:
        return contains_src_publicly(reinterpret_cast<const SiTI*>(ti)->__base_type, offset,
                                     rel_src_offset, public_path, depth + 1, s);
    case TiKind::Multiple: {
        const auto* vmi = reinterpret_cast<const VmiTI*>(ti);
        for (unsigned i = 0; i < vmi->__base_count; ++i) {
            long of = vmi->__base_info[i].__offset_flags;
            if (of & 1) {
                note_virtual_edge(vmi->__base_info[i].__base_type, depth + 1, s);
                continue;
            }
            if (contains_src_publicly(vmi->__base_info[i].__base_type, offset + (of >> 8),
                                      rel_src_offset, public_path && (of & 2), depth + 1, s))
                return true;
        }
        return false;
    }
    case TiKind::Unknown:
        s.overflow = true;
        return false;
    }
    return false;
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
    // hint: it says nothing about which dst occurrence in the
    // most-derived object contains this source, or about public
    // paths, so the source-relative search below always runs.
    (void)src2dst_offset;
    // Most-derived object via the vtable: [-2] offset-to-top,
    // [-1] most-derived typeinfo.
    const void* const* vtable = *reinterpret_cast<const void* const* const*>(sub);
    long offset_to_top = reinterpret_cast<const long*>(vtable)[-2];
    const auto* most = reinterpret_cast<const ClassTI* const*>(vtable)[-1];
    char* top = const_cast<char*>(static_cast<const char*>(sub)) + offset_to_top;
    CastSearch s{src, dst, static_cast<const char*>(sub) - top};
    cast_walk(most, 0, true, 0, s);
    for (int i = 0; i < s.dst_count; ++i)
        s.dsts[i].contains_src_publicly =
            contains_src_publicly(dst, 0, s.src_offset - s.dsts[i].offset, true, 0, s);
    if (s.overflow)
        abort_with("dynamic_cast: unknown type_info kind or hierarchy too deep\n");
    int containing = 0;
    long containing_offset = 0;
    for (int i = 0; i < s.dst_count; ++i)
        if (s.dsts[i].contains_src_publicly) {
            ++containing;
            containing_offset = s.dsts[i].offset;
        }
    if (containing > 1) return nullptr; // ambiguous even source-relative
    if (s.virtual_may_contain_dst)
        abort_with("dynamic_cast: through virtual base not supported yet (see EXCEPTIONS-RTTI.md)\n");
    if (containing == 1) return top + containing_offset;
    // Cross-cast: source public in the most-derived object, and
    // dst an unambiguous public base of it: one dst occurrence
    // in total, public. Counting only public occurrences would
    // wrongly succeed when a second, private dst subobject
    // makes the destination ambiguous.
    if (!s.src_public) {
        if (s.virtual_may_contain_src)
            abort_with(
                "dynamic_cast: through virtual base not supported yet (see EXCEPTIONS-RTTI.md)\n");
        return nullptr;
    }
    if (s.dst_count == 1 && s.dsts[0].public_in_most) return top + s.dsts[0].offset;
    return nullptr; // absent, ambiguous, or non-public destination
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

// Emulated TLS (#170): upstream AK uses thread_local (ThreadID,
// Format windows_errors cache). r9 user programs have no PT_TLS /
// TPIDR setup yet (Dot #156 owns real TLS); until then -femulated-tls
// plus this single-threaded __emutls_get_address gives correct
// semantics for the one thread that exists. When real TLS lands,
// drop -femulated-tls and this function.
namespace {
struct EmutlsControl {
    unsigned long long size;
    unsigned long long align;
    void* object; // offset or pointer, per ABI: if object != 0 after
                  // first call it holds the allocated address
    void* templ;
};
} // namespace
extern "C" void* __emutls_get_address(void* control_ptr)
{
    auto* control = static_cast<EmutlsControl*>(control_ptr);
    if (!control->object) {
        size_t align = control->align ? static_cast<size_t>(control->align) : alignof(void*);
        size_t alloc_align = align < sizeof(void*) ? sizeof(void*) : align;
        size_t alloc_size = control->size ? static_cast<size_t>(control->size) : 1;
        alloc_size = (alloc_size + alloc_align - 1) / alloc_align * alloc_align;
        void* mem = aligned_alloc(alloc_align, alloc_size);
        if (!mem)
            abort();
        if (control->templ)
            __builtin_memcpy(mem, control->templ, static_cast<size_t>(control->size));
        else
            __builtin_memset(mem, 0, static_cast<size_t>(control->size));
        control->object = mem;
    }
    return control->object;
}
