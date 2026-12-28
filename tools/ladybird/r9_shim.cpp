// Minimal C ABI shim between clang-compiled C++ and r9 syscalls.
// Numbers from sys/src/lib.rs; aarch64 svc convention from
// user/libc/src/runtime.rs (x8 = number, x0..x5 = args, x0 = result).
// This is a seed for the Lagom platform layer, not a libc.
// Issue #119, epic #88. — Muse (ok machina)

using size_t = __SIZE_TYPE__;
using uint64_t = __UINT64_TYPE__;

namespace {

constexpr uint64_t kExits = 8;
constexpr uint64_t kBrk = 24;
constexpr uint64_t kPwrite = 51;

inline uint64_t syscall6(uint64_t nr, uint64_t a0,
                              uint64_t a1, uint64_t a2,
                              uint64_t a3, uint64_t a4,
                              uint64_t a5) {
    register uint64_t x0 __asm__("x0") = a0;
    register uint64_t x1 __asm__("x1") = a1;
    register uint64_t x2 __asm__("x2") = a2;
    register uint64_t x3 __asm__("x3") = a3;
    register uint64_t x4 __asm__("x4") = a4;
    register uint64_t x5 __asm__("x5") = a5;
    register uint64_t x8 __asm__("x8") = nr;
    __asm__ volatile("svc #0"
                     : "+r"(x0)
                     : "r"(x1), "r"(x2), "r"(x3), "r"(x4), "r"(x5), "r"(x8)
                     : "memory");
    return x0;
}

} // namespace

extern "C" long r9_write(int fd, const void* buf, size_t count) {
    // Plan 9 write is pwrite at the current offset (-1).
    auto r = syscall6(kPwrite, static_cast<uint64_t>(fd),
                      reinterpret_cast<uint64_t>(buf),
                      static_cast<uint64_t>(count),
                      static_cast<uint64_t>(-1), 0, 0);
    return static_cast<long>(r);
}

extern "C" [[noreturn]] void r9_exits(const char* status) {
    syscall6(kExits, reinterpret_cast<uint64_t>(status), 0, 0, 0, 0, 0);
    for (;;) {
    }
}

extern "C" long r9_brk(void* addr) {
    return static_cast<long>(
        syscall6(kBrk, reinterpret_cast<uint64_t>(addr), 0, 0, 0, 0, 0));
}

// The kernel enters at _start with argc/argv in registers (see
// user/libc runtime). Global constructors, heap and atexit live in
// cxx_runtime.cpp (#125).
extern "C" [[noreturn]] void r9_cxx_start(int argc, const char* const* argv);

extern "C" [[noreturn]] void _start(int argc, const char* const* argv) {
    r9_cxx_start(argc, argv);
}
