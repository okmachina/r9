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
    std::string_view msg = "hello from C++23 on r9: vector+string+optional+ctor+rtti ok\n";
    if (!msg.starts_with("hello") || msg.find("vector") == std::string_view::npos)
        fail("cxx: string_view wrong");
    if (!write_all(msg)) fail("cxx: write failed");
    // main returns; runtime runs atexit destructors, exits "".
}
