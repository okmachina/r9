# CMake toolchain skeleton for cross-compiling C/C++ to r9 (aarch64).
# Epic #88 phase 2, issue #119. This is the shape Ladybird's build will
# eventually consume; today it builds only the freestanding hello.
# No sysroot, no libc++ yet — see docs/ladybird-prerequisites.md.

set(CMAKE_SYSTEM_NAME Generic)
set(CMAKE_SYSTEM_PROCESSOR aarch64)

# clang 17+ for C++23 (Ladybird's floor); override with -DR9_CLANG=...
if(NOT DEFINED R9_CLANG)
    find_program(R9_CLANG NAMES clang-23 clang-19 clang-18 clang-17 clang REQUIRED)
endif()
set(CMAKE_C_COMPILER ${R9_CLANG})
set(CMAKE_CXX_COMPILER ${R9_CLANG})
set(CMAKE_CXX_COMPILER_ARG1 --driver-mode=g++)

set(R9_TARGET_TRIPLE aarch64-unknown-none)
# Exceptions OFF, RTTI ON: the Ladybird decision (#141,
# EXCEPTIONS-RTTI.md). Upstream builds -fno-exceptions and relies on
# dynamic_cast in AK/TypeCasts.h, so -fno-rtti would break real AK.
set(R9_COMMON_FLAGS "--target=${R9_TARGET_TRIPLE} -ffreestanding -fno-exceptions -frtti -fno-stack-protector")
set(CMAKE_C_FLAGS_INIT ${R9_COMMON_FLAGS})
set(CMAKE_CXX_FLAGS_INIT ${R9_COMMON_FLAGS})
set(CMAKE_EXE_LINKER_FLAGS_INIT
    "--target=${R9_TARGET_TRIPLE} -nostdlib -static -no-pie -fuse-ld=lld -Wl,-m,aarch64elf -Wl,-zmax-page-size=4096 -T${CMAKE_CURRENT_LIST_DIR}/../../user/lib/user.ld")

set(CMAKE_TRY_COMPILE_TARGET_TYPE STATIC_LIBRARY)
set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)
set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)
