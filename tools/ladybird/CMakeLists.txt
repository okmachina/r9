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
# surface. -Wno-user-defined-literals -Wno-unknown-warning-option: upstream AK/StringView.h
# defines operator""sv, a reserved suffix upstream accepts; the
# vendored files stay byte-identical to the pinned commit, so the
# warning is silenced here instead of editing upstream.
# Generated AK headers (#170): upstream AK/CMakeLists.txt runs
# configure_file(Debug.h.in Debug.h @ONLY) and likewise Backtrace.h.
# Same recorded generation step here, all *_DEBUG flags unset (0) and
# no Backtrace library found, into the build tree — never hand-edited.
configure_file(upstream/AK/Debug.h.in ${CMAKE_BINARY_DIR}/generated/AK/Debug.h @ONLY)
configure_file(upstream/AK/Backtrace.h.in ${CMAKE_BINARY_DIR}/generated/AK/Backtrace.h @ONLY)
add_executable(akhello akhello.cpp ak_shim.cpp ak_fly_shim.cpp cxx_runtime.cpp
    upstream/AK/Error.cpp upstream/AK/kmalloc.cpp
    upstream/AK/String.cpp upstream/AK/StringBase.cpp
    upstream/AK/StringBuilder.cpp upstream/AK/ByteString.cpp
    upstream/AK/ByteStringImpl.cpp upstream/AK/StringView.cpp
    upstream/AK/StringUtils.cpp upstream/AK/Utf8View.cpp
    upstream/AK/Utf16String.cpp upstream/AK/Utf16StringData.cpp
    upstream/AK/Utf16View.cpp upstream/AK/Utf16StringBuilder.cpp
    upstream/AK/Utf16FlyString.cpp
    upstream/AK/Format.cpp upstream/AK/LexicalPath.cpp
    upstream/AK/ThreadID.cpp upstream/AK/Time.cpp
    upstream/AK/StringConversions.cpp upstream/zmij/zmij.cc
    upstream/simdutf/simdutf.cpp
    # Pinned upstream LibCore file-IO closure (#179), byte-identical:
    # Core::File (File.cpp + FilePosix.cpp), Handle, ElapsedTimer.
    # LibCore/System.cpp is not vendored (it wraps sockets/spawn/
    # mmap/poll/signals in POSIX shape; r9 networking is /net files
    # and readiness is waitread), so libcore_shim/ implements the
    # Core::System subset File/Handle link against, over r9-cabi's
    # Plan 9 fd surface. Its headers are the labelled POSIX-shaped
    # declarations LibCore/System.h includes; LibCore/Export.h there
    # stands in for CMake's generate_export_header (static target).
    # (LibTextCodec is NOT here: its handwritten shim #177 is parked;
    # main carries Dot's native LibTextCodec Rust FFI, #194.)
    upstream/AK/Stream.cpp
    upstream/AK/CircularBuffer.cpp
    upstream/LibCore/File.cpp
    upstream/LibCore/FilePosix.cpp
    upstream/LibCore/Handle.cpp
    upstream/LibCore/ElapsedTimer.cpp
    libcore_shim/libcore_shim.cpp)
target_include_directories(akhello PRIVATE
    ${CMAKE_BINARY_DIR}/generated
    ${CMAKE_CURRENT_SOURCE_DIR}/libcore_shim
    ${CMAKE_CURRENT_SOURCE_DIR}/upstream
    ${CMAKE_CURRENT_SOURCE_DIR}/upstream/simdutf
    ${CMAKE_CURRENT_SOURCE_DIR}/upstream/zmij
    ${CMAKE_CURRENT_SOURCE_DIR}/upstream
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/cabi/include)
target_compile_options(akhello PRIVATE -nostdinc -nostdinc++
    -isystem ${R9_CLANG_RESOURCE}/include -fno-exceptions -frtti
    -Wall -Wextra -Werror -Wno-user-defined-literals -Wno-unknown-warning-option
    -ffunction-sections -fdata-sections -femulated-tls)
# simdutf (#170): pinned 9.5.0 amalgamation, matching upstream
# vcpkg.json; no threads on r9 yet, scalar/NEON runtime dispatch is
# simdutf's own. Warnings in vendored code are not ours to fix by
# editing it, so they are silenced for that TU only.
set_source_files_properties(upstream/zmij/zmij.cc PROPERTIES
    COMPILE_OPTIONS "-w")
set_source_files_properties(upstream/simdutf/simdutf.cpp PROPERTIES
    COMPILE_OPTIONS "-w;-DSIMDUTF_NO_THREADS=1;-DSIMDUTF_NO_PORTABILITY_WARNING=1")
target_compile_definitions(akhello PRIVATE SIMDUTF_NO_THREADS=1)

# LibCrypto hashes/HMAC (#186, gated by #198): FAIL CLOSED by
# default. At the Ladybird pin, upstream Hash/HMAC are wrappers
# over OpenSSL EVP (vcpkg override openssl 3.6.5#1) and r9 has no
# vetted crypto. The only implementation in tree is crypto_shim/,
# 708 lines of hand-written, unaudited digest/HMAC code exposing
# production EVP symbol names. That must never be the default:
# comments are not a security boundary. So by default none of
# Hash.cpp/HMAC.cpp/crypto_shim.cpp is compiled, crypto_shim/ is
# not on the include path, no EVP symbols exist in akhello
# (build-hello.sh asserts this), and the guest proof prints that
# hashes are unavailable. Hashes stay unavailable until genuine
# pinned vetted crypto (real OpenSSL on Plan 9 files) lands.
# Turning this ON is an explicit experiment for known-answer
# vectors only; it is not production crypto and must not be used
# for TLS, secrets, or signature verification.
option(R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO
    "EXPERIMENT ONLY: build unaudited hand-written EVP digest/HMAC shim for LibCrypto vectors" OFF)
if(R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO)
    message(WARNING "R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO=ON: linking "
        "UNAUDITED hand-written crypto behind EVP symbols. "
        "Known-answer experiment only; not for TLS/secrets.")
    target_sources(akhello PRIVATE
        upstream/LibCrypto/Hash/Hash.cpp
        upstream/LibCrypto/Authentication/HMAC.cpp
        crypto_shim/crypto_shim.cpp)
    target_include_directories(akhello PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}/crypto_shim)
    target_compile_definitions(akhello PRIVATE
        R9_EXPERIMENTAL_HANDWRITTEN_CRYPTO=1)
endif()
target_link_options(akhello PRIVATE -Wl,--gc-sections)
target_link_libraries(akhello PRIVATE ${R9_CABI_ARCHIVE})

# LibHTTP core + /net client (#193, gated pending #204):
# HTTP.cpp links FFI::http_is_token from the real libhttp_rust
# crate, which Dot's #204 proves in the native guest but which
# is not merged/linkable into akhello yet. The hand-written
# http_shim stand-in for that symbol must not ship by default,
# so by default Method.cpp/HTTP.cpp/http_shim.cpp are not
# compiled, http_shim/ is not on the include path, and
# build-hello.sh asserts akhello contains no http_is_token.
# The experiment flag builds the closure + /net client for
# transport work; delete http_shim's RustFFI stand-in and this
# gate when #204's provider links here.
option(R9_EXPERIMENTAL_HTTP_SHIM
    "EXPERIMENT ONLY: build hand-written http_is_token shim + LibHTTP closure/client" OFF)
if(R9_EXPERIMENTAL_HTTP_SHIM)
    message(WARNING "R9_EXPERIMENTAL_HTTP_SHIM=ON: linking "
        "hand-written http_is_token stand-in. Experiment only; "
        "real provider is Dot's #204.")
    target_sources(akhello PRIVATE
        upstream/LibHTTP/Method.cpp
        upstream/LibHTTP/HTTP.cpp
        http_shim/http_shim.cpp)
    target_include_directories(akhello PRIVATE
        ${CMAKE_CURRENT_SOURCE_DIR}/http_shim)
    target_compile_definitions(akhello PRIVATE
        R9_EXPERIMENTAL_HTTP_SHIM=1)
endif()
