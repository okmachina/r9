#include <stdio.h>
#include <stdlib.h>
#include <string.h>

extern "C" int r9_mixed_probe(int stage);
extern "C" unsigned char* r9_mixed_alloc();
extern "C" void r9_mixed_release(unsigned char*);
namespace {
void expect(bool ok) {
    if (!ok) {
        fputs("mixedstd: FAIL\n", stderr);
        abort();
    }
}
struct Lifecycle {
    Lifecycle() { expect(r9_mixed_probe(1) == 42); puts("mixedstd: ctor"); }
    ~Lifecycle() { expect(r9_mixed_probe(3) == 42); puts("mixedstd: dtor"); }
};
Lifecycle lifecycle;
}
extern "C" int r9_mixed_main(int argc, char const* const* argv) {
    expect(argc == 2 && strcmp(argv[0], "stdmixed") == 0);
    expect(r9_mixed_probe(2) == 42);
    auto* rust = r9_mixed_alloc();
    expect(rust != nullptr);
    rust[63] = 91;
    expect(rust[63] == 91);
    auto rust_address = reinterpret_cast<unsigned long>(rust);
    free(rust);
    auto* c = static_cast<unsigned char*>(malloc(64));
    expect(c != nullptr && reinterpret_cast<unsigned long>(c) == rust_address);
    r9_mixed_release(c);
    puts("mixedstd: shared heap cross-reuse ok");
    puts("mixedstd: main");
    return strcmp(argv[1], "failure") == 0 ? 7 : 0;
}
