cmake_minimum_required(VERSION 3.25)
project(r9-ladybird-hello CXX)

set(CMAKE_CXX_STANDARD 23)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

# Freestanding C++ subset headers (#125): hand-written for r9, not
# libc++. -nostdinc++ so only these are visible; what works is listed
# in README.md.
add_executable(hello hello.cpp r9_shim.cpp cxx_runtime.cpp)
target_include_directories(hello PRIVATE ${CMAKE_CURRENT_SOURCE_DIR}/include)
target_compile_options(hello PRIVATE -nostdinc++ -Wall -Wextra -Werror)
