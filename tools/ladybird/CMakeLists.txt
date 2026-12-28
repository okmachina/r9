cmake_minimum_required(VERSION 3.25)
project(r9-ladybird-hello CXX)

set(CMAKE_CXX_STANDARD 23)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

add_executable(hello hello.cpp r9_shim.cpp)
