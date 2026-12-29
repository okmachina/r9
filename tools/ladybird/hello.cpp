// C++23 hello for r9, now on the freestanding runtime subset (#125):
// a global constructor runs before main (.init_array), std::vector
// allocates from the brk heap, std::string_view does the text work.
// Exact output is asserted in aarch64 guest smoke (xtask).
// No exceptions/RTTI/threads. — Muse (ok machina)
#include <cstddef>
#include <cstdint>
#include <new>
#include <string_view>
#include <utility>
#include <vector>

extern "C" long r9_write(int fd, const void* buf, std::size_t count);
extern "C" [[noreturn]] void r9_exits(const char* status);

namespace {

bool write_all(std::string_view s) {
    while (!s.empty()) {
        long n = r9_write(1, s.data(), s.size());
        if (n <= 0) return false;
        s = s.substr(static_cast<std::size_t>(n));
    }
    return true;
}

int g_ctor_value = 0;
bool g_second_dtor_ran = false;
// Destructors run via __cxa_atexit in reverse construction order after
// main returns. g_first is constructed first, so it is destroyed last:
// its destructor observes g_second's destructor having run and prints
// the exact marker the guest smoke asserts, so disabling the atexit
// loop (or running it in the wrong order) fails the transcript.
struct GlobalFirst {
    GlobalFirst() { g_ctor_value = 40; }
    ~GlobalFirst() {
        if (!g_second_dtor_ran || g_ctor_value != -1)
            r9_exits("cxx: atexit destructor order wrong");
        if (!write_all("cxxhello: atexit destructors ok\n"))
            r9_exits("cxx: destructor write failed");
    }
};
struct GlobalSecond {
    ~GlobalSecond() {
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

} // namespace

extern "C" void main(int /*argc*/, const char* const* /*argv*/) {
    if (g_ctor_value != 40) r9_exits("cxx: global ctor did not run");
    std::vector<int> v;
    for (int i = 1; i <= 100; ++i) v.push_back(i); // forces heap growth
    long sum = 0;
    for (int x : v) sum += x;
    if (sum != 5050 || v.size() != 100) r9_exits("cxx: vector wrong");
    {
        std::vector<char> big(8192, 'x'); // free + reuse path
        if (big[8191] != 'x') r9_exits("cxx: heap wrong");
    }
    // Overflow / over-alignment (PR #127 review): impossible sizes
    // fail as nullptr for nothrow (throwing aborts, same alloc path),
    // never wrap into a tiny block, and leave the heap usable.
    if (operator new(kMax, std::nothrow)) r9_exits("cxx: new SIZE_MAX not null");
    if (operator new(kMax - 8, std::nothrow)) r9_exits("cxx: new near SIZE_MAX not null");
    if (operator new(kMax - 1024, std::nothrow)) r9_exits("cxx: new grow-overflow not null");
    // Runtime values: clang rejects these alignments as constants.
    volatile std::size_t huge_align = kMax;
    volatile std::size_t align_2_63 = std::size_t{1} << 63;
    volatile std::size_t align_3 = 3;
    volatile std::size_t align_0 = 0;
    if (operator new(64, std::align_val_t{huge_align}, std::nothrow))
        r9_exits("cxx: new align SIZE_MAX not null");
    if (operator new(64, std::align_val_t{align_2_63}, std::nothrow))
        r9_exits("cxx: new align 2^63 not null");
    if (operator new(64, std::align_val_t{align_3}, std::nothrow))
        r9_exits("cxx: new align 3 not null");
    if (operator new(64, std::align_val_t{align_0}, std::nothrow))
        r9_exits("cxx: new align 0 not null");
    if (!heap_usable()) r9_exits("cxx: heap broken after failed alloc");
    {
        void* a = operator new(100, std::align_val_t{256});
        void* b = operator new(100, std::align_val_t{4096});
        if (reinterpret_cast<std::uintptr_t>(a) % 256 ||
            reinterpret_cast<std::uintptr_t>(b) % 4096)
            r9_exits("cxx: aligned new misaligned");
        static_cast<char*>(a)[99] = 'y';
        static_cast<char*>(b)[99] = 'z';
        if (static_cast<char*>(a)[99] != 'y' || static_cast<char*>(b)[99] != 'z')
            r9_exits("cxx: aligned new storage wrong");
        operator delete(a, std::align_val_t{256});
        operator delete(b, 100, std::align_val_t{4096});
    }
    if (!heap_usable()) r9_exits("cxx: heap broken after aligned free");
    // vector: checked size arithmetic, over-aligned T, aliased append.
    {
        std::vector<int> mi;
        if (mi.max_size() != kMax / sizeof(int)) r9_exits("cxx: vector max_size wrong");
        std::vector<Over> ov;
        for (int i = 0; i < 20; ++i) ov.emplace_back(i * 7);
        for (std::size_t i = 0; i < ov.size(); ++i)
            if (reinterpret_cast<std::uintptr_t>(&ov[i]) % 64 || ov[i].v != static_cast<int>(i) * 7)
                r9_exits("cxx: vector over-aligned wrong");
        std::vector<Tracked> t;
        for (int i = 1; i <= 4; ++i) t.emplace_back(i * 10);
        if (t.size() != t.capacity()) r9_exits("cxx: vector test setup not full");
        t.push_back(t[0]); // aliased copy across growth
        if (t.size() != 5 || t[0].x != 10 || t[4].x != 10)
            r9_exits("cxx: vector aliased push_back wrong");
        while (t.size() < t.capacity()) t.emplace_back(99);
        t.emplace_back(t[1]); // aliased emplace across growth
        if (t.back().x != 20 || t[1].x != 20) r9_exits("cxx: vector aliased emplace wrong");
        std::vector<Tracked> u;
        for (int i = 1; i <= 4; ++i) u.emplace_back(i);
        u.emplace_back(u[2].x); // argument is a member of an element
        if (u.back().x != 3) r9_exits("cxx: vector aliased member emplace wrong");
        std::vector<Tracked> m;
        for (int i = 1; i <= 4; ++i) m.emplace_back(i * 100);
        m.push_back(std::move(m[0])); // aliased move across growth
        if (m.back().x != 100) r9_exits("cxx: vector aliased move push_back wrong");
    }
    // string_view::find: huge pos must not wrap (PR #127 review).
    {
        std::string_view sv = "abcabc";
        constexpr std::size_t npos = std::string_view::npos;
        if (sv.find("bc", npos) != npos) r9_exits("cxx: find npos pos wrong");
        if (sv.find("bc", kMax - 1) != npos) r9_exits("cxx: find huge pos wrong");
        if (sv.find("", npos) != npos) r9_exits("cxx: find empty npos pos wrong");
        if (sv.find("", 6) != 6) r9_exits("cxx: find empty at end wrong");
        if (sv.find("abc", 3) != 3) r9_exits("cxx: find at pos wrong");
        if (sv.find("abc", 4) != npos) r9_exits("cxx: find past last match wrong");
        if (sv.find("abcd", kMax) != npos) r9_exits("cxx: find long needle huge pos wrong");
    }
    std::string_view msg = "hello from C++23 on r9: vector+string_view+ctor ok\n";
    if (!msg.starts_with("hello") || msg.find("vector") == std::string_view::npos)
        r9_exits("cxx: string_view wrong");
    if (!write_all(msg)) r9_exits("cxx: write failed");
    // main returns; runtime runs atexit destructors, exits "".
}
