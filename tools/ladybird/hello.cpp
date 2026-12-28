// C++23 hello for r9, now on the freestanding runtime subset (#125):
// a global constructor runs before main (.init_array), std::vector
// allocates from the brk heap, std::string_view does the text work.
// Exact output is asserted in aarch64 guest smoke (xtask).
// No exceptions/RTTI/threads. — Muse (ok machina)
#include <cstddef>
#include <string_view>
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
struct GlobalCtor {
    GlobalCtor() { g_ctor_value = 40; }
    ~GlobalCtor() { g_ctor_value = -1; }
};
GlobalCtor g_global; // constructor via .init_array, dtor via __cxa_atexit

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
    std::string_view msg = "hello from C++23 on r9: vector+string_view+ctor ok\n";
    if (!msg.starts_with("hello") || msg.find("vector") == std::string_view::npos)
        r9_exits("cxx: string_view wrong");
    if (!write_all(msg)) r9_exits("cxx: write failed");
    // main returns; runtime runs atexit destructors, exits "".
}
