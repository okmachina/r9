cmake_minimum_required(VERSION 3.25)
project(r9-ladybird-hello CXX)

set(CMAKE_CXX_STANDARD 23)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

# The one native archive (#146): r9-libc's _start (the single startup,
# calling the C++ init/fini hooks), the shared heap behind Rust
# GlobalAlloc + C malloc + operator new/delete, and the C ABI surface.
# build-hello.sh builds it with cargo or takes xtask's copy.
if(NOT DEFINED R9_CABI_ARCHIVE)
    message(FATAL_ERROR "R9_CABI_ARCHIVE not set; use tools/ladybird/build-hello.sh")
endif()

# Freestanding C++ subset headers (#125): hand-written for r9, not
# libc++. -nostdinc++ so only these are visible; what works is listed
# in README.md. Exceptions OFF, RTTI ON (#141, EXCEPTIONS-RTTI.md);
# repeated in compile options below so a build bypassing the
# toolchain still gets -fno-exceptions -frtti, not defaults.
# C headers come only from the r9 C ABI (cabi/include)
# plus clang's freestanding resource headers: -nostdinc keeps the
# host's libc headers out, as in cabi/build-smoke.sh.
execute_process(COMMAND ${CMAKE_CXX_COMPILER} -print-resource-dir
    OUTPUT_VARIABLE R9_CLANG_RESOURCE OUTPUT_STRIP_TRAILING_WHITESPACE)
add_executable(hello hello.cpp cxx_runtime.cpp)
target_include_directories(hello PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/cabi/include)
target_compile_options(hello PRIVATE -nostdinc -nostdinc++
    -isystem ${R9_CLANG_RESOURCE}/include -fno-exceptions -frtti -Wall -Wextra -Werror)
target_link_libraries(hello PRIVATE ${R9_CABI_ARCHIVE})

# Real upstream Ladybird AK (#166): the pinned, unmodified subset in
# upstream/ (BSD-2-Clause; provenance in upstream/README.md, gaps in
# upstream/GAPS.md) plus ak_shim.cpp, the hand-written r9 hook
# surface. -Wno-user-defined-literals: upstream AK/StringView.h
# defines operator""sv, a reserved suffix upstream accepts; the
# vendored files stay byte-identical to the pinned commit, so the
# warning is silenced here instead of editing upstream.
add_executable(akhello akhello.cpp ak_shim.cpp cxx_runtime.cpp
    upstream/AK/Error.cpp upstream/AK/kmalloc.cpp)
target_include_directories(akhello PRIVATE
    ${CMAKE_CURRENT_SOURCE_DIR}/upstream
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/cabi/include)
target_compile_options(akhello PRIVATE -nostdinc -nostdinc++
    -isystem ${R9_CLANG_RESOURCE}/include -fno-exceptions -frtti
    -Wall -Wextra -Werror -Wno-user-defined-literals)
target_link_libraries(akhello PRIVATE ${R9_CABI_ARCHIVE})
