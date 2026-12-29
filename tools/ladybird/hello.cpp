// C++23 hello for r9, on the freestanding runtime subset (#125) with
// production operator new/delete on the one shared native heap
// (#146): a global constructor runs before main (.init_array, via
// r9-libc's one _start) and allocates from that heap, std::vector
// allocates from it, and the cross-reuse proofs below exchange blocks
// with the C malloc family at exact addresses. Exact output is
// asserted in aarch64 guest smoke (xtask).
// Exceptions off, RTTI on (#141, EXCEPTIONS-RTTI.md); no threads yet.
// Throwing new aborts on OOM, nothrow returns nullptr.
// — Muse (ok machina)
#include <ak/Error.h>
#include <ak/RefPtr.h>
#include <ak/String.h>
#include <ak/Try.h>
#include <ak/Vector.h>
#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <new>
#include <stdio.h>
#include <stdlib.h>
#include <memory>
#include <optional>
#include <span>
#include <string>
#include <string_view>
#include <type_traits>
#include <typeinfo>
#include <utility>
#include <vector>
#include <atomic>
#include <chrono>
#include <functional>
#include <map>
#include <mutex>
#include <unordered_map>

namespace {

bool write_all(std::string_view s) {
    return fwrite(s.data(), 1, s.size(), stdout) == s.size();
}

[[noreturn]] void fail(const char* msg) {
    fputs(msg, stderr);
    fputc('\n', stderr);
    abort();
}

int g_ctor_value = 0;
bool g_second_dtor_ran = false;
bool g_first_dtor_ran = false;
bool g_main_c_atexit_ran = false;

// Registered before the compiler registers g_first's destructor.
void ctor_c_atexit() {
    if (!g_first_dtor_ran || !g_second_dtor_ran || !g_main_c_atexit_ran)
        fail("cxx: ctor C atexit did not run last");
    if (!write_all("cxxhello: shared C/C++ atexit order ok\n"))
        fail("cxx: C atexit write failed");
}

// Registered after both global constructors, hence runs before
// either compiler-generated destructor.
void main_c_atexit() {
    if (g_first_dtor_ran || g_second_dtor_ran || g_main_c_atexit_ran)
        fail("cxx: main C atexit did not run first");
    g_main_c_atexit_ran = true;
}
int* g_ctor_alloc = nullptr; // allocated by a global ctor, freed in main
// Destructors run via __cxa_atexit in reverse construction order after
// main returns. g_first is constructed first, so it is destroyed last:
// its destructor observes g_second's destructor having run and prints
// the exact marker the guest smoke asserts, so disabling the atexit
// loop (or running it in the wrong order) fails the transcript.
struct GlobalFirst {
    GlobalFirst() {
        g_ctor_value = 40;
        if (atexit(ctor_c_atexit) != 0) fail("cxx: ctor C atexit register");
        // Allocation during .init_array, before main: the shared heap
        // needs no init step. main checks the value and releases the
        // block with C free (cross-release of a C++ allocation).
        g_ctor_alloc = new int(1234);
    }
    ~GlobalFirst() {
        if (!g_second_dtor_ran || !g_main_c_atexit_ran || g_ctor_value != -1)
            fail("cxx: atexit destructor order wrong");
        g_first_dtor_ran = true;
        if (!write_all("cxxhello: atexit destructors ok\n"))
            fail("cxx: destructor write failed");
    }
};
struct GlobalSecond {
    ~GlobalSecond() {
        if (!g_main_c_atexit_ran || g_first_dtor_ran)
            fail("cxx: main C atexit/second destructor order wrong");
        g_second_dtor_ran = true;
        g_ctor_value = -1;
    }
};
GlobalFirst g_first;   // constructor via .init_array, dtor via __cxa_atexit
GlobalSecond g_second; // destroyed before g_first

// Destructor poisons the element: if growth destroyed the old storage
// before copying an aliased argument, the copy reads -999.
struct Tracked {
    int x;
    Tracked() : x(0) {}
    explicit Tracked(int v) : x(v) {}
    Tracked(const Tracked& o) : x(o.x) {}
    Tracked(Tracked&& o) noexcept : x(o.x) {}
    ~Tracked() { x = -999; }
};

// Live-object counter: array<Probe, 0> must not construct a Probe.
struct Probe {
    static inline int live = 0;
    Probe() { ++live; }
    Probe(const Probe&) { ++live; }
    Probe(Probe&&) noexcept { ++live; }
    ~Probe() { --live; }
};
struct NoDefault {
    NoDefault() = delete;
    explicit NoDefault(int v) : x(v) {}
    int x;
};

struct alignas(64) Over {
    int v;
    char pad[60];
    Over() : v(0), pad{} {}
    explicit Over(int x) : v(x), pad{} {}
};
static_assert(alignof(Over) == 64 && sizeof(Over) == 64);

// Stateful comparators for map transfer tests (#139 review): every
// default-constructed AltLess alternates ascending/descending, so a
// map copy that default-constructs its comparator instead of
// carrying the source's searches under the opposite order.
int g_alt_counter = 0;
struct AltLess {
    bool descending;
    AltLess() : descending((++g_alt_counter % 2) == 0) {}
    bool operator()(int a, int b) const noexcept {
        return descending ? a > b : a < b;
    }
};
struct DescLess {
    bool descending = true;
    bool operator()(int a, int b) const noexcept {
        return descending ? a > b : a < b;
    }
};

int g_seed_counter = 0;
struct SeedHash {
    std::size_t seed;
    SeedHash() : seed(static_cast<std::size_t>(++g_seed_counter)) {}
    SeedHash(const SeedHash& o) : seed(o.seed) {}
    SeedHash(SeedHash&& o) noexcept : seed(o.seed) {}
    SeedHash& operator=(const SeedHash& o) { seed = o.seed; return *this; }
    SeedHash& operator=(SeedHash&& o) noexcept { seed = o.seed; return *this; }
    std::size_t operator()(int k) const noexcept {
        return static_cast<std::size_t>(k) + seed;
    }
};
int g_eq_counter = 0;
int g_expected_eq = 0;
struct SeedEq {
    int id;
    SeedEq() : id(++g_eq_counter) {}
    SeedEq(const SeedEq& o) : id(o.id) {}
    SeedEq(SeedEq&& o) noexcept : id(o.id) {}
    SeedEq& operator=(const SeedEq& o) { id = o.id; return *this; }
    SeedEq& operator=(SeedEq&& o) noexcept { id = o.id; return *this; }
    bool operator()(int a, int b) const noexcept {
        return a == b && id == g_expected_eq;
    }
};

constexpr std::size_t kMax = static_cast<std::size_t>(-1);

bool heap_usable() {
    int* q = new int(42);
    bool ok = *q == 42;
    delete q;
    std::vector<int> w;
    for (int i = 0; i < 50; ++i) w.push_back(i);
    return ok && w.size() == 50 && w[49] == 49;
}


// RTTI (#141): AK-shaped is<>/as<> over dynamic_cast, like
// AK/TypeCasts.h's fallback for types without fast_is<>.
struct Node {
    virtual ~Node() = default;
    virtual int kind() const { return 0; }
};
struct Element : Node { int kind() const override { return 1; } };
struct Text : Node { int kind() const override { return 2; } };
struct Clickable {
    virtual ~Clickable() = default;
    virtual int click() const { return 7; }
};
struct Button : Element, Clickable {};
struct AmbA { virtual ~AmbA() = default; };
struct AmbB : AmbA {};
struct AmbC : AmbA {};
struct AmbD : AmbB, AmbC, Clickable {}; // two AmbA subobjects

// Factories are noinline so the compiler cannot see the most-derived
// type at the cast sites and fold dynamic_cast away.
__attribute__((noinline)) Node* make_button() { return new Button; }
__attribute__((noinline)) Clickable* make_ambiguous() { return new AmbD; }

// Source-relative casts (#141 review): the destination occurs
// twice in the most-derived type, and only the occurrence
// containing the actual source subobject is the result.
struct RepB { virtual ~RepB() = default; };
struct RepD : RepB {};
struct RepL : RepD {};
struct RepR : RepD {};
struct RepWhole : RepL, RepR {};
__attribute__((noinline)) RepWhole* make_rep() { return new RepWhole; }
// Same shape one level up: A via L casts back to the B inside L,
// not nullptr for the two B subobjects in D.
struct RepA { virtual ~RepA() = default; };
struct RepMid : RepA {};
struct RepLeft : RepMid {};
struct RepRight : RepMid {};
struct RepTop : RepLeft, RepRight {};
__attribute__((noinline)) RepTop* make_rep_top() { return new RepTop; }

// Non-public paths: a private base source casts nowhere, even
// to the most-derived type itself; but a public base of a
// private destination still casts to that destination.
struct PrivB { virtual ~PrivB() = default; };
struct PrivWhole : private PrivB { PrivB* get() { return this; } };
__attribute__((noinline)) PrivWhole* make_priv_whole() { return new PrivWhole; }
struct PrivD : private PrivB { PrivB* get() { return this; } };
struct PrivOuter : PrivD {};
__attribute__((noinline)) PrivOuter* make_priv_outer() { return new PrivOuter; }
struct PubD : PrivB {};
struct PrivHolder : private PubD {
    PrivB* get_b() { return this; }
    PubD* get_d() { return this; }
};
__attribute__((noinline)) PrivHolder* make_priv_holder() { return new PrivHolder; }
// Cross-cast publicness on both sides.
struct CrossL { virtual ~CrossL() = default; };
struct CrossR { virtual ~CrossR() = default; };
struct CrossPrivSrc : private CrossL, public CrossR { CrossL* get() { return this; } };
__attribute__((noinline)) CrossPrivSrc* make_cross_priv_src() { return new CrossPrivSrc; }
struct CrossPrivDst : public CrossL, private CrossR {};
__attribute__((noinline)) CrossPrivDst* make_cross_priv_dst() { return new CrossPrivDst; }
// A virtual base whose subtree holds neither source nor
// destination does not block an unrelated cross-cast; a cast
// that would traverse it aborts loudly (not exercised here).
struct VirtV { virtual ~VirtV() = default; };
struct VirtWhole : CrossL, CrossR, virtual VirtV {};
__attribute__((noinline)) VirtWhole* make_virt_whole() { return new VirtWhole; }
// Cross-cast ambiguity counts every destination occurrence: one
// public and one private D still make Src -> D ambiguous.
struct AmbCrossSrc { virtual ~AmbCrossSrc() = default; };
struct AmbCrossD { virtual ~AmbCrossD() = default; };
struct AmbCrossL : public AmbCrossD {};
struct AmbCrossR : private AmbCrossD {};
struct AmbCrossWhole : AmbCrossSrc, AmbCrossL, AmbCrossR {};
__attribute__((noinline)) AmbCrossWhole* make_amb_cross() { return new AmbCrossWhole; }

template <typename T, typename U> bool is(U* p) { return dynamic_cast<T*>(p) != nullptr; }
template <typename T, typename U> T* as(U* p) { return dynamic_cast<T*>(p); }

// AK-shaped compile probe (#155): hand-written AK::String / Vector /
// ErrorOr / RefPtr headers (include/ak/), no upstream Ladybird code.
// Exercised in main below; exact marker asserted in guest smoke.
struct AkNode : AK::RefCounted<AkNode> {
    int value;
    static int alive;
    explicit AkNode(int v) : value(v) { ++alive; }
    virtual ~AkNode() { --alive; }
};
int AkNode::alive = 0;
struct AkLeaf : AkNode {
    explicit AkLeaf(int v) : AkNode(v) {}
};
// PR #157 review: nested child assignment. The child wrapper lives
// inside the sole-owned parent, so assigning it to the parent's
// own RefPtr destroys the source wrapper during the assignment.
struct AkTree : AK::RefCounted<AkTree> {
    int value;
    static int alive;
    static int destroyed;
    AK::RefPtr<AkTree> child;
    AK::NonnullRefPtr<AkTree>* nn_child = nullptr;
    explicit AkTree(int v) : value(v) { ++alive; }
    virtual ~AkTree() {
        --alive;
        ++destroyed;
        delete nn_child;
    }
};
int AkTree::alive = 0;
int AkTree::destroyed = 0;
// Converting constructors are derived->base only, and a proper
// base conversion requires a virtual destructor on the base so
// deletion through the base destroys the derived object.
struct AkPlain : AK::RefCounted<AkPlain> { ~AkPlain() = default; };
struct AkPlainLeaf : AkPlain {};
template <typename From, typename To>
inline constexpr bool ak_constructible_v = requires(From from) { To(from); };
static_assert(ak_constructible_v<AK::RefPtr<AkLeaf>, AK::RefPtr<AkNode>>);
static_assert(ak_constructible_v<AK::NonnullRefPtr<AkLeaf>, AK::NonnullRefPtr<AkNode>>);
static_assert(ak_constructible_v<AK::NonnullRefPtr<AkLeaf>, AK::RefPtr<AkNode>>);
static_assert(!ak_constructible_v<AK::RefPtr<AkNode>, AK::RefPtr<AkLeaf>>);
static_assert(!ak_constructible_v<AK::NonnullRefPtr<AkNode>, AK::NonnullRefPtr<AkLeaf>>);
static_assert(!ak_constructible_v<AK::NonnullRefPtr<AkNode>, AK::RefPtr<AkLeaf>>);
static_assert(!ak_constructible_v<AK::RefPtr<AkPlainLeaf>, AK::RefPtr<AkPlain>>);
static_assert(!ak_constructible_v<AK::NonnullRefPtr<AkPlainLeaf>, AK::NonnullRefPtr<AkPlain>>);

// ErrorOr + AK_TRY composition: propagate the from_utf8 error, or
// build the greeting. Empty name is this function's own Error.
AK::ErrorOr<AK::String> ak_greeting(AK::StringView name) {
    if (name.is_empty())
        return AK::Error::from_string_literal("ak_greeting: empty name");
    AK::String greeting = AK_TRY(AK::String::from_utf8("hello, "));
    greeting.append(name);
    return std::move(greeting);
}
AK::ErrorOr<void> ak_check(bool ok) {
    if (!ok) return AK::Error::from_string_literal("ak_check: not ok");
    return {};
}

} // namespace

extern "C" void main(int /*argc*/, const char* const* /*argv*/) {
    if (g_ctor_value != 40) fail("cxx: global ctor did not run");
    if (atexit(main_c_atexit) != 0) fail("cxx: main C atexit register");
    if (!g_ctor_alloc || *g_ctor_alloc != 1234) fail("cxx: ctor allocation wrong");
    // Shared-heap cross-reuse (#146), first allocations in main so the
    // exact addresses are deterministic best-fit reuse, not luck:
    // operator new -> C free -> malloc reuses the block, then
    // operator delete -> operator new reuses it again.
    {
        void* a = operator new(128);
        static_cast<char*>(a)[127] = 'a';
        free(a); // C free of a C++ block
        void* b = malloc(128);
        if (b != a) fail("cxx: malloc did not reuse operator new block");
        operator delete(b); // operator delete of a malloc block
        void* c = operator new(128, std::nothrow);
        if (c != a) fail("cxx: operator new did not reuse freed block");
        operator delete(c, 128); // sized delete
        void* d = operator new[](256);
        operator delete[](d, 256); // sized array delete
        void* e = malloc(256);
        if (e != d) fail("cxx: malloc did not reuse operator new[] block");
        free(e);
        void* f = malloc(64);
        operator delete(f, 64); // sized delete of a malloc block
        void* g = operator new(64);
        if (g != f) fail("cxx: operator new did not reuse sized-delete block");
        operator delete(g);
        // Aligned new honoured, released with plain C free, and the
        // exact block reused by the next aligned new.
        void* h = operator new(100, std::align_val_t{256});
        if (reinterpret_cast<std::uintptr_t>(h) % 256) fail("cxx: aligned new misaligned");
        static_cast<char*>(h)[99] = 'h';
        free(h);
        void* i = operator new(100, std::align_val_t{256}, std::nothrow);
        if (i != h) fail("cxx: aligned new did not reuse freed block");
        operator delete(i, 100, std::align_val_t{256});
        // Language-level array new/delete and nullptr deletes.
        int* arr = new int[10];
        for (int k = 0; k < 10; ++k) arr[k] = k * 3;
        if (arr[9] != 27) fail("cxx: array new wrong");
        delete[] arr;
        operator delete(nullptr);
        operator delete[](nullptr, 0);
        free(g_ctor_alloc); // ctor's C++ block, released by C free
        g_ctor_alloc = nullptr;
        if (!write_all("cxxhello: shared heap cross-reuse ok\n"))
            fail("cxx: cross-reuse marker write failed");
    }
    std::vector<int> v;
    for (int i = 1; i <= 100; ++i) v.push_back(i); // forces heap growth
    long sum = 0;
    for (int x : v) sum += x;
    if (sum != 5050 || v.size() != 100) fail("cxx: vector wrong");
    {
        std::vector<char> big(8192, 'x'); // free + reuse path
        if (big[8191] != 'x') fail("cxx: heap wrong");
    }
    // Overflow / over-alignment (PR #127 review): impossible sizes
    // fail as nullptr for nothrow (throwing aborts, same alloc path),
    // never wrap into a tiny block, and leave the heap usable.
    if (operator new(kMax, std::nothrow)) fail("cxx: new SIZE_MAX not null");
    if (operator new(kMax - 8, std::nothrow)) fail("cxx: new near SIZE_MAX not null");
    if (operator new(kMax - 1024, std::nothrow)) fail("cxx: new grow-overflow not null");
    // Runtime values: clang rejects these alignments as constants.
    volatile std::size_t huge_align = kMax;
    volatile std::size_t align_2_63 = std::size_t{1} << 63;
    volatile std::size_t align_3 = 3;
    volatile std::size_t align_0 = 0;
    if (operator new(64, std::align_val_t{huge_align}, std::nothrow))
        fail("cxx: new align SIZE_MAX not null");
    if (operator new(64, std::align_val_t{align_2_63}, std::nothrow))
        fail("cxx: new align 2^63 not null");
    if (operator new(64, std::align_val_t{align_3}, std::nothrow))
        fail("cxx: new align 3 not null");
    if (operator new(64, std::align_val_t{align_0}, std::nothrow))
        fail("cxx: new align 0 not null");
    if (!heap_usable()) fail("cxx: heap broken after failed alloc");
    {
        void* a = operator new(100, std::align_val_t{256});
        void* b = operator new(100, std::align_val_t{4096});
        if (reinterpret_cast<std::uintptr_t>(a) % 256 ||
            reinterpret_cast<std::uintptr_t>(b) % 4096)
            fail("cxx: aligned new misaligned");
        static_cast<char*>(a)[99] = 'y';
        static_cast<char*>(b)[99] = 'z';
        if (static_cast<char*>(a)[99] != 'y' || static_cast<char*>(b)[99] != 'z')
            fail("cxx: aligned new storage wrong");
        operator delete(a, std::align_val_t{256});
        operator delete(b, 100, std::align_val_t{4096});
    }
    if (!heap_usable()) fail("cxx: heap broken after aligned free");
    // vector: checked size arithmetic, over-aligned T, aliased append.
    {
        std::vector<int> mi;
        if (mi.max_size() != kMax / sizeof(int)) fail("cxx: vector max_size wrong");
        std::vector<Over> ov;
        for (int i = 0; i < 20; ++i) ov.emplace_back(i * 7);
        for (std::size_t i = 0; i < ov.size(); ++i)
            if (reinterpret_cast<std::uintptr_t>(&ov[i]) % 64 || ov[i].v != static_cast<int>(i) * 7)
                fail("cxx: vector over-aligned wrong");
        std::vector<Tracked> t;
        for (int i = 1; i <= 4; ++i) t.emplace_back(i * 10);
        if (t.size() != t.capacity()) fail("cxx: vector test setup not full");
        t.push_back(t[0]); // aliased copy across growth
        if (t.size() != 5 || t[0].x != 10 || t[4].x != 10)
            fail("cxx: vector aliased push_back wrong");
        while (t.size() < t.capacity()) t.emplace_back(99);
        t.emplace_back(t[1]); // aliased emplace across growth
        if (t.back().x != 20 || t[1].x != 20) fail("cxx: vector aliased emplace wrong");
        std::vector<Tracked> u;
        for (int i = 1; i <= 4; ++i) u.emplace_back(i);
        u.emplace_back(u[2].x); // argument is a member of an element
        if (u.back().x != 3) fail("cxx: vector aliased member emplace wrong");
        std::vector<Tracked> m;
        for (int i = 1; i <= 4; ++i) m.emplace_back(i * 100);
        m.push_back(std::move(m[0])); // aliased move across growth
        if (m.back().x != 100) fail("cxx: vector aliased move push_back wrong");
    }
    // string_view::find: huge pos must not wrap (PR #127 review).
    {
        std::string_view sv = "abcabc";
        constexpr std::size_t npos = std::string_view::npos;
        if (sv.find("bc", npos) != npos) fail("cxx: find npos pos wrong");
        if (sv.find("bc", kMax - 1) != npos) fail("cxx: find huge pos wrong");
        if (sv.find("", npos) != npos) fail("cxx: find empty npos pos wrong");
        if (sv.find("", 6) != 6) fail("cxx: find empty at end wrong");
        if (sv.find("abc", 3) != 3) fail("cxx: find at pos wrong");
        if (sv.find("abc", 4) != npos) fail("cxx: find past last match wrong");
        if (sv.find("abcd", kMax) != npos) fail("cxx: find long needle huge pos wrong");
    }

    // RTTI: downcast, failed cast, cross-cast, ambiguous, typeid.
    {
        Node* node = make_button();
        if (!is<Element>(node) || is<Text>(node)) fail("cxx: rtti is<> wrong");
        Element* el = as<Element>(node);
        if (!el || el->kind() != 1) fail("cxx: rtti downcast wrong");
        Clickable* click = as<Clickable>(node); // cross-cast via most-derived
        if (!click || click->click() != 7) fail("cxx: rtti cross-cast wrong");
        if (as<Text>(node)) fail("cxx: rtti failed cast not null");
        if (static_cast<void*>(click) == static_cast<void*>(node) ||
            dynamic_cast<void*>(click) != static_cast<void*>(node))
            fail("cxx: rtti most-derived wrong");
        Clickable* amb_click = make_ambiguous();
        // AmbA appears twice in the most-derived type: ambiguous.
        if (dynamic_cast<AmbA*>(amb_click)) fail("cxx: rtti ambiguous cast not null");
        if (!(typeid(*node) == typeid(Button))) fail("cxx: typeid equality wrong");
        if (typeid(*node) == typeid(Element)) fail("cxx: typeid inequality wrong");
        if (!typeid(Button).name() || !typeid(Button).name()[0])
            fail("cxx: typeid name empty");
        if (typeid(Button).hash_code() != typeid(Button).hash_code())
            fail("cxx: typeid hash unstable");
        if (typeid(Button).before(typeid(Button))) fail("cxx: typeid before reflexive");
        delete node; // virtual destructor through base
        delete amb_click;
    }
    // Source-relative downcasts with repeated destinations, and
    // non-public source/destination paths. Expected pointers are
    // the exact subobjects, not just non-null.
    {
        RepWhole* whole = make_rep();
        RepB* b = static_cast<RepL*>(whole);
        if (dynamic_cast<RepD*>(b) != static_cast<RepD*>(static_cast<RepL*>(whole)))
            fail("cxx: rtti repeated-target downcast wrong");
        if (dynamic_cast<RepWhole*>(b) != whole)
            fail("cxx: rtti repeated-target most-derived wrong");
        if (dynamic_cast<RepR*>(b) != static_cast<RepR*>(whole))
            fail("cxx: rtti repeated-target cross-cast wrong");
        RepB* b_right = static_cast<RepR*>(whole);
        if (dynamic_cast<RepD*>(b_right) != static_cast<RepD*>(static_cast<RepR*>(whole)))
            fail("cxx: rtti repeated-target right downcast wrong");
        delete whole;
        RepTop* top = make_rep_top();
        RepA* a = static_cast<RepLeft*>(top);
        if (dynamic_cast<RepMid*>(a) != static_cast<RepMid*>(static_cast<RepLeft*>(top)))
            fail("cxx: rtti source-relative mid downcast wrong");
        delete top;
        PrivWhole* priv = make_priv_whole();
        if (dynamic_cast<PrivWhole*>(priv->get()))
            fail("cxx: rtti private source to most-derived not null");
        delete priv;
        PrivOuter* outer = make_priv_outer();
        if (dynamic_cast<PrivD*>(outer->get()) || dynamic_cast<PrivOuter*>(outer->get()))
            fail("cxx: rtti private source in dst not null");
        delete outer;
        PrivHolder* holder = make_priv_holder();
        if (dynamic_cast<PubD*>(holder->get_b()) != holder->get_d())
            fail("cxx: rtti public source in private dst wrong");
        if (dynamic_cast<PrivHolder*>(holder->get_b()))
            fail("cxx: rtti source in private dst to most not null");
        delete holder;
        CrossPrivSrc* priv_src = make_cross_priv_src();
        if (dynamic_cast<CrossR*>(priv_src->get()))
            fail("cxx: rtti private source cross-cast not null");
        delete priv_src;
        CrossPrivDst* priv_dst = make_cross_priv_dst();
        CrossL* cross_l = priv_dst;
        if (dynamic_cast<CrossR*>(cross_l))
            fail("cxx: rtti private destination cross-cast not null");
        delete priv_dst;
        VirtWhole* virt = make_virt_whole();
        CrossL* virt_l = virt;
        if (dynamic_cast<CrossR*>(virt_l) != static_cast<CrossR*>(virt))
            fail("cxx: rtti unrelated virtual base cross-cast wrong");
        delete virt;
        AmbCrossWhole* amb_cross = make_amb_cross();
        AmbCrossSrc* amb_src = amb_cross;
        if (dynamic_cast<AmbCrossD*>(amb_src))
            fail("cxx: rtti public+private dst cross-cast not null");
        delete amb_cross;
    }
    // Phase 2/3 surface (#131): array/span/optional/unique_ptr/
    // algorithm/string, the shapes AK code is written in.
    std::array<int, 5> arr{5, 3, 4, 1, 2};
    std::sort(arr.begin(), arr.end());
    if (arr[0] != 1 || arr[4] != 5) fail("cxx: sort wrong");
    std::span<int> sp(arr.data(), arr.size());
    if (sp.subspan(3).size() != 2 || sp.subspan(99).size() != 0) fail("cxx: span wrong");
    std::optional<std::string> opt;
    if (opt.has_value() || opt.value_or(std::string("fallback")) != "fallback")
        fail("cxx: optional wrong");
    opt.emplace("ladybird");
    if (!opt || opt->size() != 8) fail("cxx: optional emplace wrong");
    auto owned = std::make_unique<std::string>("r9");
    *owned += " p9";
    if (*owned != "r9 p9") fail("cxx: unique_ptr/string wrong");
    std::string text = "tab";
    text += '/';
    text.append(std::string_view("1/url"));
    text += text; // aliased append across growth
    if (text != "tab/1/urltab/1/url" || !text.starts_with("tab/"))
        fail("cxx: string append wrong");
    if (std::find(arr.begin(), arr.end(), 4) == arr.end()) fail("cxx: find wrong");
    static_assert(std::is_integral_v<int> && !std::is_integral_v<double>);
    // PR #135 review: is_integral itself is cv-insensitive and covers
    // the character integral types, not just the _v wrapper.
    static_assert(std::is_integral<const int>::value);
    static_assert(std::is_integral<volatile unsigned long>::value);
    static_assert(std::is_integral<const volatile char>::value);
    static_assert(std::is_integral<wchar_t>::value);
    static_assert(std::is_integral<char8_t>::value);
    static_assert(std::is_integral<char16_t>::value);
    static_assert(std::is_integral<const char32_t>::value);
    static_assert(!std::is_integral<const double>::value);
    static_assert(!std::is_integral<int*>::value);
    // PR #135 review: zero-length appends on unallocated strings are
    // no-ops, not writes through a null ptr_.
    {
        std::string e;
        e += "";
        e += std::string_view{};
        e.append("");
        e.append(std::string_view{});
        if (!e.empty() || e.size() != 0 || e.c_str()[0] != '\0')
            fail("cxx: empty string append wrong");
        std::string moved_from = "x";
        std::string moved_to = static_cast<std::string&&>(moved_from);
        moved_from += "";
        moved_from += std::string_view{};
        if (!moved_from.empty() || moved_to != "x")
            fail("cxx: moved-from string append wrong");
        std::string empty_copy = e;
        empty_copy += "";
        if (!empty_copy.empty()) fail("cxx: empty-copy string append wrong");
    }
    // PR #135 review: s[s.size()] is valid terminator access even
    // for empty strings, in both overloads (was a null dereference
    // for default/empty-copy/moved-from strings).
    {
        const std::string empty_const;
        if (empty_const[0] != '\0' || empty_const[empty_const.size()] != '\0')
            fail("cxx: empty const string terminator index wrong");
        std::string empty_mut;
        if (empty_mut[0] != '\0' || empty_mut[empty_mut.size()] != '\0')
            fail("cxx: empty mutable string terminator index wrong");
        empty_mut[0] = '\0'; // the one write permitted at size()
        if (&empty_mut[0] != empty_mut.data() ||
            empty_mut.data() != empty_mut.c_str() ||
            empty_mut.begin() != empty_mut.end())
            fail("cxx: empty string data/begin wrong");
        std::string empty_copy = empty_const;
        if (empty_copy[0] != '\0' || empty_copy[empty_copy.size()] != '\0')
            fail("cxx: empty-copy string terminator index wrong");
        std::string moved_from = "x";
        std::string moved_to = static_cast<std::string&&>(moved_from);
        if (moved_to != "x" || moved_from[0] != '\0' ||
            moved_from[moved_from.size()] != '\0')
            fail("cxx: moved-from string terminator index wrong");
        moved_from[0] = '\0';
        std::string term; // appending an empty string's own terminator
        term.append(term.c_str(), 1);
        if (term.size() != 1 || term[0] != '\0' || term[1] != '\0')
            fail("cxx: append empty terminator wrong");
    }
    // PR #135 review: array<T, 0> constructs no T at all.
    {
        constexpr std::array<int, 0> cz{};
        static_assert(cz.size() == 0 && cz.empty() && cz.begin() == cz.end());
        int before = Probe::live;
        {
            std::array<Probe, 0> zero;
            std::array<Probe, 0> zero_init{};
            std::array<Probe, 0> zero_copy = zero;
            if (Probe::live != before)
                fail("cxx: array<Probe,0> constructed an element");
            if (!zero.empty() || zero.size() != 0 ||
                zero.begin() != zero.end() || !zero_init.empty() ||
                !zero_copy.empty())
                fail("cxx: array<Probe,0> shape wrong");
            int iterated = 0;
            for (const Probe& probe : zero) { (void)probe; ++iterated; }
            if (iterated != 0) fail("cxx: array<Probe,0> iterated elements");
            Probe probe;
            zero.fill(probe); // no elements to fill, no extra Probe
            if (Probe::live != before + 1)
                fail("cxx: array<Probe,0> fill constructed an element");
        }
        if (Probe::live != before)
            fail("cxx: array<Probe,0> destroyed an element");
        std::array<NoDefault, 0> nd; // T not default-constructible
        std::array<NoDefault, 0> nd_init{};
        if (!nd.empty() || nd.size() != 0 || nd.begin() != nd.end() ||
            !nd_init.empty())
            fail("cxx: array<NoDefault,0> wrong");
    }
    // PR #135 review: aliased append including the terminating NUL,
    // with and without growth, at full capacity. The appended range
    // must be the source as it was before the append (memmove).
    {
        std::string a = "abc"; // spare capacity: no growth
        a.append(a.c_str(), a.size() + 1);
        if (a.size() != 7 || a[3] != 'a' || a[5] != 'c' || a[6] != '\0' ||
            a.c_str()[7] != '\0')
            fail("cxx: string append incl NUL (no growth) wrong");
        std::string b(15, 'x'); // size == capacity: growth frees source
        if (b.size() != b.capacity()) fail("cxx: string test setup not full");
        b.append(b.c_str() + b.size(), 1); // append the terminator itself
        if (b.size() != 16 || b[14] != 'x' || b[15] != '\0' || b.c_str()[16] != '\0')
            fail("cxx: string append terminator at full capacity wrong");
        std::string c(15, 'y'); // full capacity, whole range incl NUL
        c.append(c.c_str(), c.size() + 1);
        if (c.size() != 31 || c[15] != 'y' || c[29] != 'y' || c[30] != '\0' ||
            c.c_str()[31] != '\0')
            fail("cxx: string append incl NUL at full capacity wrong");
        std::string d = "abcd"; // partial overlap through the NUL
        d.append(d.c_str() + 2, 3);
        if (d.size() != 7 || d[4] != 'c' || d[5] != 'd' || d[6] != '\0')
            fail("cxx: string append partial overlap wrong");
        std::string f = "abcdef"; // aliased assign from inside itself
        f = f.c_str() + 2;
        if (f != "cdef") fail("cxx: string aliased assign wrong");
    }
    // Containers/chrono/atomic (#138).
    {
        std::string u = "hello";
        u = std::string_view(u).substr(1); // aliased assign via substr copy
        if (u != "ello") fail("cxx: aliased assign wrong");
        std::function<int(int)> f = [](int x) { return x * 3; };
        std::function<int(int)> g = f; // copy
        int base = 10;
        std::function<int(int)> h = [base](int x) { return base + x; };
        struct Big { char pad[64]; int v; int operator()(int x) const { return v + x; } };
        std::function<int(int)> big = Big{{}, 5}; // heap path
        std::function<int(int)> big_copy = big;
        if (f(4) != 12 || g(4) != 12 || h(1) != 11 || big(2) != 7 || big_copy(2) != 7)
            fail("cxx: function wrong");
        std::map<std::string, int> m;
        m["tabs"] = 1; m["url"] = 2; m["body"] = 3; m["tabs"] = 9;
        if (m.size() != 3 || m["tabs"] != 9 || !m.contains("url") || m.contains("nope"))
            fail("cxx: map wrong");
        auto mit = m.begin();
        if (mit->first != "body" || mit->second != 3) fail("cxx: map order wrong");
        if (m.erase("url") != 1 || m.erase("url") != 0 || m.size() != 2)
            fail("cxx: map erase wrong");
        // PR #139 review: map copy/assignment carry comparator state.
        {
            g_alt_counter = 0; // source ascending, next default descending
            std::map<int, int, AltLess> src;
            src[3] = 30; src[1] = 10; src[2] = 20;
            if (!src.contains(1) || !src.contains(3) || src.begin()->first != 1)
                fail("cxx: alt map setup wrong");
            std::map<int, int, AltLess> copied = src;
            if (copied.size() != 3 || !copied.contains(1) ||
                !copied.contains(2) || !copied.contains(3) ||
                copied[2] != 20 || copied.begin()->first != 1)
                fail("cxx: map copy lost comparator state");
            copied[0] = 0; // insert under the carried ordering
            if (!copied.contains(0) || copied.begin()->first != 0)
                fail("cxx: map copy insert under wrong comparator");
            std::map<int, int, AltLess> assigned; // opposite default state
            assigned[99] = 99;
            assigned = src;
            if (assigned.size() != 3 || assigned.contains(99) ||
                !assigned.contains(1) || !assigned.contains(3) ||
                assigned.begin()->first != 1)
                fail("cxx: map copy-assign lost comparator state");
            assigned[4] = 40;
            if (!assigned.contains(4) || assigned[4] != 40)
                fail("cxx: map assigned insert under wrong comparator");
            // Explicit descending state, assigned over ascending.
            std::map<int, int, DescLess> dsrc(DescLess{});
            dsrc[1] = 10; dsrc[2] = 20; dsrc[3] = 30;
            std::map<int, int, DescLess> dcopy = dsrc;
            if (!dcopy.contains(1) || !dcopy.contains(3) ||
                dcopy.begin()->first != 3)
                fail("cxx: descending map copy lost comparator state");
            dcopy[0] = 0;
            int order[4] = {0, 0, 0, 0};
            int oi = 0;
            for (auto& kv : dcopy) order[oi++] = kv.first;
            if (oi != 4 || order[0] != 3 || order[1] != 2 ||
                order[2] != 1 || order[3] != 0)
                fail("cxx: descending map copy order wrong");
            std::map<int, int, DescLess> dassigned(DescLess{false});
            dassigned = dsrc;
            if (!dassigned.contains(1) || !dassigned.contains(3) ||
                dassigned.begin()->first != 3)
                fail("cxx: descending map assign lost comparator state");
        }
        std::unordered_map<std::string, int> um;
        for (int i = 0; i < 200; ++i) um[std::string("k") + std::string(1, static_cast<char>('a' + i % 26)) + std::string(1, static_cast<char>('0' + i / 26))] = i;
        if (um.size() != 200) fail("cxx: unordered_map size wrong");
        long usum = 0;
        for (auto& kv : um) usum += kv.second;
        if (usum != 19900) fail("cxx: unordered_map sum wrong");
        if (um.erase("ka0") != 1 || um.contains("ka0")) fail("cxx: unordered_map erase wrong");
        std::unordered_map<int, int> ui;
        for (int i = 0; i < 100; ++i) ui[i * 7 % 100] = i;
        if (ui.size() != 100 || ui[0] != 0) fail("cxx: unordered_map int wrong");
        using namespace std::chrono;
        auto t0 = steady_clock::now();
        auto t1 = steady_clock::now();
        if (t1 < t0) fail("cxx: steady_clock went backwards");
        if (duration_cast<milliseconds>(seconds(2)).count() != 2000) fail("cxx: duration_cast wrong");
        if (duration_cast<seconds>(milliseconds(2500)).count() != 2) fail("cxx: duration_cast trunc wrong");
        if ((t0 + milliseconds(5)) - t0 != duration_cast<nanoseconds>(milliseconds(5)))
            fail("cxx: time_point arithmetic wrong");
        std::atomic<int> counter{41};
        if (++counter != 42 || counter.fetch_add(8) != 42 || counter.load() != 50)
            fail("cxx: atomic wrong");
        int expected = 50;
        if (!counter.compare_exchange_strong(expected, 51) || counter.load() != 51)
            fail("cxx: atomic cas wrong");
        if (!counter.is_lock_free()) fail("cxx: atomic not lock free");
        std::atomic_flag flag{};
        if (flag.test_and_set() || !flag.test()) fail("cxx: atomic_flag wrong");
        flag.clear();
        if (flag.test()) fail("cxx: atomic_flag clear wrong");
        std::mutex mu;
        {
            std::lock_guard<std::mutex> lock(mu);
            if (mu.try_lock()) fail("cxx: mutex try_lock while held wrong");
        }
        if (!mu.try_lock()) fail("cxx: mutex relock wrong");
        mu.unlock();
        // PR #139 review: unordered_map reserve overflow is checked
        // (capacity computation is constexpr, so the impossible case
        // is asserted here; reserve itself aborts on it), and a
        // satisfiable reserve preserves contents.
        static_assert(std::detail::unordered_map_capacity_for(kMax, 16) == 0);
        static_assert(std::detail::unordered_map_capacity_for(0, 16) == 8);
        static_assert(std::detail::unordered_map_capacity_for(5, 16) == 8);
        static_assert(std::detail::unordered_map_capacity_for(6, 16) == 16);
        static_assert(std::detail::unordered_map_capacity_for(11, 16) == 16);
        static_assert(std::detail::unordered_map_capacity_for(12, 16) == 32);
        if (um.max_size() == 0 || um.max_size() >= kMax / 2)
            fail("cxx: unordered_map max_size wrong");
        um.reserve(1000);
        if (um.bucket_count() < 2048 || um.size() != 199 || !um.contains("kb1"))
            fail("cxx: unordered_map reserve wrong");
        // PR #139 review: Hash/Eq state travels with the buckets on
        // move, copy, assignment and swap.
        {
            g_seed_counter = 0;
            g_eq_counter = 0;
            g_expected_eq = 1;
            using SeedMap = std::unordered_map<int, int, SeedHash, SeedEq>;
            SeedMap src;
            src[42] = 7;
            src[43] = 8;
            if (!src.contains(42) || !src.contains(43))
                fail("cxx: seed map setup wrong");
            SeedMap moved = static_cast<SeedMap&&>(src);
            if (moved.size() != 2 || !moved.contains(42) || moved[42] != 7 ||
                !moved.contains(43))
                fail("cxx: unordered_map move lost hash/eq state");
            SeedMap copied = moved;
            if (!copied.contains(42) || copied[43] != 8)
                fail("cxx: unordered_map copy lost hash/eq state");
            SeedMap assigned;
            assigned = moved;
            if (!assigned.contains(42) || assigned[42] != 7)
                fail("cxx: unordered_map copy-assign lost hash/eq state");
            SeedMap move_assigned;
            move_assigned = static_cast<SeedMap&&>(copied);
            if (!move_assigned.contains(43) || move_assigned[43] != 8)
                fail("cxx: unordered_map move-assign lost hash/eq state");
            std::unordered_map<int, int, SeedHash> a, b;
            a[10] = 1;
            b[20] = 2;
            a.swap(b);
            if (!a.contains(20) || a[20] != 2 || !b.contains(10) || b[10] != 1)
                fail("cxx: unordered_map swap lost hash state");
        }
        // PR #139 review: unordered_map growth is driven by live
        // load, not tombstones. Sustained insert/erase churn with
        // at most one live element must keep bucket_count bounded
        // (rehash at the existing capacity), and lookup must keep
        // working through collision clusters and tombstones.
        {
            using std::detail::unordered_map_insert_action;
            using std::detail::unordered_map_insert_plan;
            using std::detail::unordered_map_max_capacity;
            using std::detail::unordered_map_usable;
            // The insert plan itself, including the maximum-
            // capacity tombstone case (cannot be allocated here):
            // tombstone-heavy at max capacity rehashes in place,
            // only a full live load there is overflow.
            constexpr std::size_t kCap8 = 8;
            static_assert(unordered_map_insert_plan(4, 4, kCap8, 16) ==
                          unordered_map_insert_action::none);
            static_assert(unordered_map_insert_plan(5, 1, kCap8, 16) ==
                          unordered_map_insert_action::rehash_same);
            static_assert(unordered_map_insert_plan(5, 5, kCap8, 16) ==
                          unordered_map_insert_action::grow);
            constexpr std::size_t kMaxCap = unordered_map_max_capacity(16);
            static_assert(unordered_map_insert_plan(
                              unordered_map_usable(kMaxCap), 1, kMaxCap, 16) ==
                          unordered_map_insert_action::rehash_same);
            static_assert(unordered_map_insert_plan(
                              unordered_map_usable(kMaxCap),
                              unordered_map_usable(kMaxCap), kMaxCap, 16) ==
                          unordered_map_insert_action::overflow);
            static_assert(unordered_map_insert_plan(
                              unordered_map_usable(kMaxCap / 2),
                              unordered_map_usable(kMaxCap / 2),
                              kMaxCap / 2, 16) ==
                          unordered_map_insert_action::grow);
            // One live element at a time, distinct keys: the old
            // used_-driven growth doubled the table every few
            // iterations (8192 buckets after 10000 rounds).
            std::unordered_map<int, int> churn;
            for (int i = 0; i < 10000; ++i) {
                churn[i] = i * 2;
                if (churn.size() != 1 || churn[i] != i * 2 ||
                    churn.bucket_count() != 8)
                    fail("cxx: unordered_map churn grew on tombstones");
                if (churn.erase(i) != 1 || churn.contains(i))
                    fail("cxx: unordered_map churn erase wrong");
            }
            if (!churn.empty() || churn.bucket_count() != 8)
                fail("cxx: unordered_map churn final state wrong");
            // Tombstone-heavy with a survivor: fill to the usable
            // bound, erase all but one, then insert -- same
            // capacity, survivor and newcomer both findable.
            std::unordered_map<int, int> tomb;
            for (int i = 0; i < 5; ++i) tomb[i] = i + 100;
            for (int i = 0; i < 4; ++i) tomb.erase(i);
            tomb[100] = 200; // used_ at bound, live load 1
            if (tomb.bucket_count() != 8 || tomb.size() != 2 ||
                tomb[4] != 104 || tomb[100] != 200 ||
                tomb.contains(0) || tomb.contains(3))
                fail("cxx: unordered_map tombstone rehash wrong");
            // Live load still grows: the 6th live element in an
            // 8-bucket table (usable 5) doubles it.
            std::unordered_map<int, int> live;
            for (int i = 0; i < 5; ++i) live[i] = i;
            if (live.bucket_count() != 8)
                fail("cxx: unordered_map grew before live bound");
            live[5] = 5;
            if (live.bucket_count() != 16 || live.size() != 6 ||
                live[0] != 0 || live[5] != 5)
                fail("cxx: unordered_map live-load growth wrong");
            // Collisions: every key in one cluster. Lookup must
            // probe past tombstones left inside the cluster, and
            // churn around live anchors must stay bounded.
            struct CollideHash {
                std::size_t operator()(int) const noexcept { return 0; }
            };
            std::unordered_map<int, int, CollideHash> coll;
            for (int i = 0; i < 5; ++i) coll[i] = i * 10;
            coll.erase(1);
            coll.erase(3);
            if (coll.size() != 3 || !coll.contains(0) ||
                !coll.contains(2) || !coll.contains(4) ||
                coll[2] != 20 || coll[4] != 40 ||
                coll.contains(1) || coll.contains(99))
                fail("cxx: unordered_map lookup through tombstones wrong");
            coll[5] = 50;
            coll[6] = 60;
            if (coll.bucket_count() != 8 || coll.size() != 5 ||
                coll[0] != 0 || coll[5] != 50 || coll[6] != 60)
                fail("cxx: unordered_map collision insert wrong");
            std::unordered_map<int, int> anchored;
            anchored[0] = 0;
            anchored[8] = 8;   // same home slot as 0 and 16
            anchored[16] = 16;
            for (int i = 0; i < 5000; ++i) {
                int k = 1000 + i;
                anchored[k] = k;
                if (anchored.bucket_count() != 8 ||
                    anchored.size() != 4)
                    fail("cxx: unordered_map anchored churn grew");
                if (i % 997 == 0 &&
                    (anchored[0] != 0 || anchored[8] != 8 ||
                     anchored[16] != 16 || anchored[k] != k))
                    fail("cxx: unordered_map anchored lookup wrong");
                anchored.erase(k);
            }
            if (anchored.size() != 3 || anchored[0] != 0 ||
                anchored[8] != 8 || anchored[16] != 16 ||
                anchored.bucket_count() != 8)
                fail("cxx: unordered_map anchored final state wrong");
        }
        // PR #139 review: atomic<T*> arithmetic scales by sizeof(T).
        {
            int arr[4] = {10, 20, 30, 40};
            std::atomic<int*> p(arr);
            if (p.fetch_add(1) != arr || p.load() != arr + 1 || *p.load() != 20)
                fail("cxx: atomic<int*> fetch_add not scaled");
            if (p.fetch_add(2) != arr + 1 || p.load() != arr + 3)
                fail("cxx: atomic<int*> fetch_add(2) wrong");
            if (p.fetch_sub(3) != arr + 3 || p.load() != arr)
                fail("cxx: atomic<int*> fetch_sub not scaled");
            if (++p != arr + 1 || p++ != arr + 1 || p.load() != arr + 2 ||
                --p != arr + 1 || (p += 2) != arr + 3 || (p -= 3) != arr)
                fail("cxx: atomic<int*> ++/--/+=/-= wrong");
            long long big[2] = {1, 2};
            std::atomic<long long*> q(big);
            if (q.fetch_add(1) != big || q.load() != big + 1)
                fail("cxx: atomic<long long*> fetch_add not scaled");
            struct Pair { long long a, b; };
            Pair pairs[2] = {{1, 2}, {3, 4}};
            std::atomic<Pair*> r(pairs);
            if (r.fetch_add(1) != pairs || r.load() != pairs + 1 ||
                r.fetch_sub(1) != pairs + 1 || r.load() != pairs)
                fail("cxx: atomic<Pair*> fetch_add/sub not scaled");
        }
        // PR #139 review: signed atomic prefix ++/-- wrap at the
        // representable limits instead of signed-overflowing.
        {
            std::atomic<int> ai{2147483647}; // INT_MAX
            if (++ai != -2147483647 - 1 || ai.load() != -2147483647 - 1)
                fail("cxx: atomic<int> ++INT_MAX did not wrap");
            if (--ai != 2147483647 || ai.load() != 2147483647)
                fail("cxx: atomic<int> --INT_MIN did not wrap");
            std::atomic<int> bi{-2147483647 - 1}; // INT_MIN
            if (--bi != 2147483647 || bi.load() != 2147483647)
                fail("cxx: atomic<int> --INT_MIN (fresh) did not wrap");
            if (bi++ != 2147483647 || bi.load() != -2147483647 - 1)
                fail("cxx: atomic<int> postfix at INT_MAX wrong");
            std::atomic<long long> al{9223372036854775807LL};
            if (++al != -9223372036854775807LL - 1 ||
                al.load() != -9223372036854775807LL - 1)
                fail("cxx: atomic<long long> ++LLONG_MAX did not wrap");
            if (--al != 9223372036854775807LL)
                fail("cxx: atomic<long long> --LLONG_MIN did not wrap");
            std::atomic<signed char> ac{static_cast<signed char>(127)};
            if (++ac != -128 || ac.load() != -128)
                fail("cxx: atomic<signed char> ++127 did not wrap");
            std::atomic<unsigned int> au{4294967295u};
            if (++au != 0u || au.load() != 0u)
                fail("cxx: atomic<unsigned> ++max did not wrap");
            if (--au != 4294967295u)
                fail("cxx: atomic<unsigned> --0 did not wrap");
        }
        // PR #139 review: mixed-period duration comparisons are
        // exact in both operand orders (no truncating conversion).
        if (!(seconds(1) < milliseconds(1500)) ||
            !(milliseconds(1500) > seconds(1)) ||
            !(seconds(2) > milliseconds(1500)) ||
            !(milliseconds(1500) < seconds(2)) ||
            !(seconds(1) == milliseconds(1000)) ||
            !(milliseconds(1000) == seconds(1)) ||
            !(seconds(1) <= milliseconds(1000)) ||
            !(milliseconds(1000) >= seconds(1)) ||
            !(seconds(1) != milliseconds(1500)) ||
            !(milliseconds(1500) != seconds(1)))
            fail("cxx: chrono mixed-period comparison wrong");
        if (!(seconds(-1) > milliseconds(-1500)) ||
            !(milliseconds(-1500) < seconds(-1)) ||
            !(seconds(-2) < milliseconds(-1500)) ||
            !(hours(1) == minutes(60)) || !(minutes(60) == seconds(3600)) ||
            !(nanoseconds(1000000000) == seconds(1)) ||
            !(microseconds(1500) > milliseconds(1)) ||
            !(milliseconds(1) < microseconds(1500)))
            fail("cxx: chrono mixed-period comparison (neg/other) wrong");
        {
            constexpr std::int64_t kMin = -9223372036854775807LL - 1;
            static_assert(std::chrono::detail::mul_div(kMin, 1, 1) == kMin);
            if (duration_cast<seconds>(seconds(kMin)).count() != kMin ||
                duration_cast<seconds>(milliseconds(kMin)).count() != kMin / 1000)
                fail("cxx: chrono INT64_MIN conversion wrong");
        }
        // PR #139 review: mixed-period duration operator+/- return
        // the common precision type in both operand orders; the
        // finer operand is never truncated to the left type.
        {
            static_assert(std::is_same_v<decltype(seconds(1) +
                                                  milliseconds(1)),
                                         milliseconds>);
            static_assert(std::is_same_v<decltype(milliseconds(1) +
                                                  seconds(1)),
                                         milliseconds>);
            static_assert(std::is_same_v<decltype(seconds(1) -
                                                  milliseconds(1)),
                                         milliseconds>);
            static_assert(std::is_same_v<decltype(hours(1) + minutes(1)),
                                         minutes>);
            static_assert(std::is_same_v<decltype(minutes(1) - hours(1)),
                                         minutes>);
            static_assert(std::is_same_v<decltype(nanoseconds(1) +
                                                  microseconds(1)),
                                         nanoseconds>);
            static_assert(std::is_same_v<decltype(seconds(1) + seconds(1)),
                                         seconds>);
            static_assert((seconds(1) + milliseconds(500)).count() == 1500);
            static_assert((milliseconds(500) + seconds(1)).count() == 1500);
            static_assert((seconds(2) - milliseconds(500)).count() == 1500);
            static_assert((milliseconds(500) - seconds(2)).count() == -1500);
            if ((seconds(1) + milliseconds(500)).count() != 1500 ||
                (milliseconds(500) + seconds(1)).count() != 1500 ||
                (seconds(2) - milliseconds(500)).count() != 1500 ||
                (milliseconds(500) - seconds(2)).count() != -1500 ||
                (seconds(-1) + milliseconds(-500)).count() != -1500 ||
                (milliseconds(-500) + seconds(-1)).count() != -1500 ||
                (seconds(-1) - milliseconds(-1500)).count() != 500 ||
                (milliseconds(-1500) - seconds(-1)).count() != -500 ||
                (hours(1) + minutes(30)).count() != 90 ||
                (minutes(30) + hours(1)).count() != 90 ||
                (minutes(30) - hours(1)).count() != -30 ||
                (hours(1) - minutes(90)).count() != -30 ||
                (microseconds(1500) + milliseconds(1)).count() != 2500 ||
                (milliseconds(1) + microseconds(1500)).count() != 2500 ||
                (milliseconds(1) - microseconds(1500)).count() != -500 ||
                (nanoseconds(1) + seconds(1)).count() != 1000000001 ||
                (seconds(1) + nanoseconds(1)).count() != 1000000001)
                fail("cxx: chrono mixed-period arithmetic wrong");
            // Compound assignment into a finer duration is exact.
            milliseconds cm(500);
            cm += seconds(1);
            if (cm.count() != 1500) fail("cxx: chrono += mixed wrong");
            cm -= seconds(2);
            if (cm.count() != -500) fail("cxx: chrono -= mixed wrong");
            // Mixed-precision time_point arithmetic: common
            // precision result, both orders, negative differences,
            // and exact mixed comparisons.
            using tp_s = time_point<steady_clock, seconds>;
            using tp_ms = time_point<steady_clock, milliseconds>;
            static_assert(std::is_same_v<decltype(tp_s(seconds(1)) +
                                                  milliseconds(1)),
                                         tp_ms>);
            static_assert(std::is_same_v<decltype(milliseconds(1) +
                                                  tp_s(seconds(1))),
                                         tp_ms>);
            static_assert(std::is_same_v<decltype(tp_s(seconds(1)) -
                                                  tp_ms(milliseconds(1))),
                                         milliseconds>);
            if ((tp_s(seconds(1)) + milliseconds(500))
                        .time_since_epoch().count() != 1500 ||
                (milliseconds(500) + tp_s(seconds(1)))
                        .time_since_epoch().count() != 1500 ||
                (tp_s(seconds(2)) - milliseconds(500))
                        .time_since_epoch().count() != 1500 ||
                (tp_s(seconds(-1)) + milliseconds(-500))
                        .time_since_epoch().count() != -1500 ||
                (tp_s(seconds(2)) - tp_ms(milliseconds(500))).count() !=
                    1500 ||
                (tp_ms(milliseconds(500)) - tp_s(seconds(2))).count() !=
                    -1500 ||
                (tp_ms(milliseconds(-1500)) - tp_s(seconds(-1))).count() !=
                    -500 ||
                (tp_s(seconds(-1)) - tp_ms(milliseconds(-1500))).count() !=
                    500)
                fail("cxx: chrono mixed time_point arithmetic wrong");
            if (!(tp_s(seconds(1)) < tp_ms(milliseconds(1500))) ||
                !(tp_ms(milliseconds(1500)) > tp_s(seconds(1))) ||
                !(tp_s(seconds(1)) == tp_ms(milliseconds(1000))) ||
                !(tp_ms(milliseconds(1000)) == tp_s(seconds(1))) ||
                !(tp_s(seconds(-1)) > tp_ms(milliseconds(-1500))))
                fail("cxx: chrono mixed time_point comparison wrong");
            tp_ms converted = tp_s(seconds(2)); // exact widening
            if (converted.time_since_epoch().count() != 2000)
                fail("cxx: chrono time_point conversion wrong");
            tp_ms tpm(milliseconds(500));
            tpm += seconds(1);
            if (tpm.time_since_epoch().count() != 1500)
                fail("cxx: chrono time_point += mixed wrong");
            tpm -= seconds(2);
            if (tpm.time_since_epoch().count() != -500)
                fail("cxx: chrono time_point -= mixed wrong");
            // steady_clock's own precision still round-trips.
            if ((t0 + seconds(1)) - t0 != seconds(1) ||
                (t0 + milliseconds(5)) - t0 != milliseconds(5))
                fail("cxx: steady_clock mixed arithmetic wrong");
        }
        // PR #139 review: a typed null function pointer constructs
        // (and assigns) an empty std::function.
        {
            int (*null_fp)(int) = nullptr;
            std::function<int(int)> empty1 = null_fp;
            std::function<int(int)> empty2(null_fp);
            if (empty1 || empty2) fail("cxx: function from null fp not empty");
            std::function<int(int)> was = [](int x) { return x + 1; };
            was = null_fp;
            if (was) fail("cxx: function assigned null fp not empty");
            int (*null_noexcept)(int) noexcept = nullptr;
            std::function<int(int)> empty3 = null_noexcept;
            if (empty3) fail("cxx: function from null noexcept fp not empty");
            int (*real_fp)(int) = [](int x) { return x * 2; };
            std::function<int(int)> real = real_fp;
            if (!real || real(21) != 42) fail("cxx: function from fp wrong");
        }
    }
    // AK probe (#155): String/Vector/ErrorOr/RefPtr shapes on the
    // merged std subset. Every check fail()s with its own message;
    // the marker prints only if all of it held in the guest.
    {
        // String: SSO, heap, copy independence, move, append alias.
        AK::String small("r9");
        if (small.length() != 2 || small != AK::StringView("r9") || small.characters()[2] != '\0')
            fail("ak: String SSO wrong");
        AK::String big("a string well past the fifteen byte SSO limit");
        if (big.length() != 45 || !big.starts_with("a string") || !big.ends_with("limit"))
            fail("ak: String heap wrong");
        AK::String big_copy = big;
        big.append("!");
        if (big_copy.length() != 45 || big.length() != 46)
            fail("ak: String copy not independent");
        AK::String moved = std::move(big);
        if (!big.is_empty() || moved.length() != 46 || moved[45] != '!')
            fail("ak: String move wrong");
        AK::String alias("abcd");
        alias.append(alias.view());
        if (alias != AK::StringView("abcdabcd")) fail("ak: String aliased append wrong");
        AK::String alias_heap("0123456789abcdef"); // 16 bytes: heap
        alias_heap.append(alias_heap.view().substring_view(14));
        if (alias_heap != AK::StringView("0123456789abcdefef"))
            fail("ak: String heap aliased append wrong");
        AK::String alias_grow("0123456789abcde"); // 15 bytes: SSO edge
        alias_grow.append(alias_grow.view());     // grows to heap, aliased
        if (alias_grow.length() != 30 ||
            alias_grow.view().substring_view(15) != AK::StringView("0123456789abcde"))
            fail("ak: String SSO-to-heap aliased append wrong");
        // PR #157 Codex review: aliased append including the
        // terminating NUL overlaps the destination; the appended
        // bytes must retain their original values (memmove), with
        // and without SSO-to-heap growth.
        AK::String alias_nul("abc");
        alias_nul.append(AK::StringView(alias_nul.characters(), alias_nul.length() + 1));
        if (alias_nul.length() != 7 || alias_nul[3] != 'a' || alias_nul[5] != 'c' ||
            alias_nul[6] != '\0' || alias_nul.characters()[7] != '\0')
            fail("ak: String aliased append incl NUL wrong");
        AK::String alias_nul_grow("0123456789abcde"); // 15 bytes: SSO edge
        alias_nul_grow.append(
            AK::StringView(alias_nul_grow.characters(), alias_nul_grow.length() + 1));
        if (alias_nul_grow.length() != 31 || alias_nul_grow[15] != '0' ||
            alias_nul_grow[29] != 'e' || alias_nul_grow[30] != '\0')
            fail("ak: String aliased append incl NUL across growth wrong");
        AK::String alias_partial("abcd");
        alias_partial.append(AK::StringView(alias_partial.characters() + 2, 3));
        if (alias_partial.length() != 7 || alias_partial[4] != 'c' ||
            alias_partial[5] != 'd' || alias_partial[6] != '\0')
            fail("ak: String aliased partial append incl NUL wrong");
        if (AK::String("same").hash() != AK::String("same").hash() ||
            AK::String("same").hash() == AK::String("diff").hash())
            fail("ak: String hash wrong");
        auto sub = moved.substring(2, 6);
        if (sub.is_error() || sub.value() != AK::StringView("string"))
            fail("ak: String substring wrong");
        if (!moved.substring(40, 99).is_error()) fail("ak: String substring OOB not error");

        // from_utf8: valid multibyte accepted, invalid rejected.
        auto utf8 = AK::String::from_utf8("caf\xc3\xa9 \xf0\x9f\x98\x80");
        if (utf8.is_error() || utf8.value().length() != 10) fail("ak: from_utf8 valid rejected");
        if (!AK::String::from_utf8("\xff").is_error()) fail("ak: from_utf8 0xff accepted");
        if (!AK::String::from_utf8("\xc0\xaf").is_error()) fail("ak: from_utf8 overlong accepted");
        if (!AK::String::from_utf8("\xed\xa0\x80").is_error())
            fail("ak: from_utf8 surrogate accepted");
        if (!AK::String::from_utf8("\xe2\x82").is_error()) fail("ak: from_utf8 truncated accepted");
        if (!AK::String::from_utf8("\xf4\x90\x80\x80").is_error())
            fail("ak: from_utf8 >U+10FFFF accepted");

        // ErrorOr + AK_TRY: success and error propagation.
        auto greeting = ak_greeting("r9");
        if (greeting.is_error() || greeting.release_value() != AK::StringView("hello, r9"))
            fail("ak: greeting wrong");
        auto no_greeting = ak_greeting("");
        if (!no_greeting.is_error() || !no_greeting.error().message()[0])
            fail("ak: greeting error wrong");
        if (ak_check(true).is_error() || !ak_check(false).is_error())
            fail("ak: ErrorOr<void> wrong");
        AK::ErrorOr<int> answer = 42;
        if (!answer || answer.value() != 42) fail("ak: ErrorOr<int> wrong");

        // Vector: append/growth/iterate/find/take_last, of String.
        AK::Vector<int> numbers;
        for (int i = 1; i <= 100; ++i) numbers.append(i);
        long total = 0;
        for (int n : numbers) total += n;
        if (total != 5050 || numbers.size() != 100 || numbers.first() != 1 || numbers.last() != 100)
            fail("ak: Vector<int> wrong");
        if (!numbers.contains(77) || numbers.find_index(77).value_or(AK::Vector<int>::npos) != 76 ||
            numbers.find_index(101).has_value())
            fail("ak: Vector find wrong");
        if (numbers.take_last() != 100 || numbers.size() != 99) fail("ak: Vector take_last wrong");
        AK::Vector<AK::String> words;
        words.append(AK::String("plan"));
        words.emplace("nine");
        words.append(words[0]); // aliased append of an element
        if (words.size() != 3 || words[2] != AK::StringView("plan") ||
            words[1] != AK::StringView("nine"))
            fail("ak: Vector<String> wrong");

        // RefPtr/NonnullRefPtr: counts, conversion, destruction.
        if (AkNode::alive != 0) fail("ak: AkNode alive baseline wrong");
        {
            AK::RefPtr<AkNode> empty;
            if (!empty.is_null() || empty) fail("ak: RefPtr null wrong");
            auto node = AK::make_ref_counted<AkNode>(7);
            if (node->value != 7 || node->ref_count() != 1 || AkNode::alive != 1)
                fail("ak: make_ref_counted wrong");
            {
                AK::RefPtr<AkNode> copy = node; // Nonnull -> RefPtr
                if (copy->ref_count() != 2) fail("ak: RefPtr copy count wrong");
                copy.clear();
                if (node->ref_count() != 1 || AkNode::alive != 1)
                    fail("ak: RefPtr clear wrong");
            }
            auto leaf = AK::make_ref_counted<AkLeaf>(9);
            AK::NonnullRefPtr<AkNode> as_base = leaf; // derived -> base
            if (as_base->value != 9 || leaf->ref_count() != 2)
                fail("ak: NonnullRefPtr base conversion wrong");
            auto tried = AK::try_make_ref_counted<AkNode>(11);
            if (tried.is_error()) fail("ak: try_make_ref_counted failed");
            AK::NonnullRefPtr<AkNode> tried_node = tried.release_value();
            if (tried_node->value != 11 || tried_node->ref_count() != 1)
                fail("ak: try_make_ref_counted value wrong");
            AK::Vector<AK::NonnullRefPtr<AkNode>> nodes;
            nodes.append(node);
            nodes.append(tried_node);
            if (nodes.size() != 2 || nodes[0]->value != 7 || nodes[1]->value != 11)
                fail("ak: Vector<NonnullRefPtr> wrong");
            nodes.clear();
            if (AkNode::alive != 3) fail("ak: Vector clear destroyed shared nodes");
            AK::RefPtr<AkNode> released = node;
            AK::NonnullRefPtr<AkNode> back = released.release_nonnull();
            if (!released.is_null() || back->value != 7) fail("ak: release_nonnull wrong");
        }
        if (AkNode::alive != 0) fail("ak: RefPtr destruction leaked");

        // PR #157 review regressions: assigning a child stored
        // inside the sole-owned current pointee. Releasing the
        // parent destroys the source wrapper, so assignment must
        // snapshot/ref (or steal) before releasing it. Each case
        // checks the parent was destroyed exactly once, the child
        // survived with a single reference, and nothing leaked.
        if (AkTree::alive != 0) fail("ak: AkTree alive baseline wrong");
        {
            int destroyed_before = AkTree::destroyed;
            AK::RefPtr<AkTree> p = AK::make_ref_counted<AkTree>(1);
            p->child = AK::make_ref_counted<AkTree>(2);
            p = p->child; // copy from inside sole-owned pointee
            if (p->value != 2 || p->ref_count() != 1 || AkTree::alive != 1 ||
                AkTree::destroyed != destroyed_before + 1)
                fail("ak: RefPtr copy assign from own child wrong");
        }
        {
            int destroyed_before = AkTree::destroyed;
            AK::RefPtr<AkTree> p = AK::make_ref_counted<AkTree>(3);
            p->child = AK::make_ref_counted<AkTree>(4);
            p = std::move(p->child); // move from inside pointee
            if (p->value != 4 || p->ref_count() != 1 || AkTree::alive != 1 ||
                AkTree::destroyed != destroyed_before + 1)
                fail("ak: RefPtr move assign from own child wrong");
        }
        {
            int destroyed_before = AkTree::destroyed;
            AK::NonnullRefPtr<AkTree> q = AK::make_ref_counted<AkTree>(5);
            q->nn_child = new AK::NonnullRefPtr<AkTree>(AK::make_ref_counted<AkTree>(6));
            q = *q->nn_child;
            if (q->value != 6 || q->ref_count() != 1 || AkTree::alive != 1 ||
                AkTree::destroyed != destroyed_before + 1)
                fail("ak: NonnullRefPtr copy assign from own child wrong");
        }
        {
            int destroyed_before = AkTree::destroyed;
            AK::NonnullRefPtr<AkTree> q = AK::make_ref_counted<AkTree>(7);
            q->nn_child = new AK::NonnullRefPtr<AkTree>(AK::make_ref_counted<AkTree>(8));
            q = std::move(*q->nn_child); // Nonnull move is copy
            if (q->value != 8 || q->ref_count() != 1 || AkTree::alive != 1 ||
                AkTree::destroyed != destroyed_before + 1)
                fail("ak: NonnullRefPtr move assign from own child wrong");
        }
        {
            // Grandchild: releasing the parent cascades through
            // the middle node before the assignment completes.
            int destroyed_before = AkTree::destroyed;
            AK::RefPtr<AkTree> p = AK::make_ref_counted<AkTree>(9);
            p->child = AK::make_ref_counted<AkTree>(10);
            p->child->child = AK::make_ref_counted<AkTree>(11);
            p = p->child->child;
            if (p->value != 11 || p->ref_count() != 1 || AkTree::alive != 1 ||
                AkTree::destroyed != destroyed_before + 2)
                fail("ak: RefPtr copy assign from grandchild wrong");
        }
        {
            AK::RefPtr<AkTree> p = AK::make_ref_counted<AkTree>(12);
            AK::RefPtr<AkTree>& self = p; // via alias: -Wself-assign
            p = self;            // self copy-assign preserves
            p = std::move(self); // self move-assign preserves
            if (p.is_null() || p->value != 12 || p->ref_count() != 1 ||
                AkTree::alive != 1)
                fail("ak: RefPtr self-assign wrong");
        }
        if (AkTree::alive != 0) fail("ak: AkTree destruction leaked");
        if (!write_all("cxxhello: ak probe ok (String+Vector+ErrorOr+RefPtr)\n"))
            fail("ak: marker write failed");
    }
    std::string_view msg = "hello from C++23 on r9: vector+string+optional+ctor+rtti ok\n";
    if (!msg.starts_with("hello") || msg.find("vector") == std::string_view::npos)
        fail("cxx: string_view wrong");
    if (!write_all(msg)) fail("cxx: write failed");
    // main returns; runtime runs atexit destructors, exits "".
}
