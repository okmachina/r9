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
# Ladybird sources are the okmachina/ladybird submodule (#329).
find_package(Python3 REQUIRED COMPONENTS Interpreter)
set(R9_SOURCE_PIN_CHECK
    "${CMAKE_CURRENT_SOURCE_DIR}/ak-rust/source_pin.py")
execute_process(
    COMMAND "${Python3_EXECUTABLE}" "${R9_SOURCE_PIN_CHECK}"
    RESULT_VARIABLE R9_SOURCE_PIN_STATUS
    OUTPUT_QUIET)
if(NOT R9_SOURCE_PIN_STATUS EQUAL 0)
    message(FATAL_ERROR "Ladybird source pin verification failed")
endif()
add_custom_target(ladybird_source_pin_check ALL
    COMMAND "${Python3_EXECUTABLE}" "${R9_SOURCE_PIN_CHECK}"
    VERBATIM)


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
# ladybird/ submodule (BSD-2-Clause; provenance in provenance/README.md, gaps in
# provenance/GAPS.md) plus ak_shim.cpp, the hand-written r9 hook
# surface. -Wno-user-defined-literals -Wno-unknown-warning-option: upstream AK/StringView.h
# defines operator""sv, a reserved suffix upstream accepts; the
# vendored files stay byte-identical to the pinned commit, so the
# warning is silenced here instead of editing upstream.
# Generated AK headers (#170): upstream AK/CMakeLists.txt runs
# configure_file(Debug.h.in Debug.h @ONLY) and likewise Backtrace.h.
# Same recorded generation step here, all *_DEBUG flags unset (0) and
# no Backtrace library found, into the build tree — never hand-edited.
configure_file(ladybird/AK/Debug.h.in ${CMAKE_BINARY_DIR}/generated/AK/Debug.h @ONLY)
configure_file(ladybird/AK/Backtrace.h.in ${CMAKE_BINARY_DIR}/generated/AK/Backtrace.h @ONLY)
# Generated LibWeb export header (#222): upstream ladybird_generate_export_header
# (Meta/CMake/targets.cmake at the pin) runs CMake GenerateExportHeader with
# EXPORT_MACRO_NAME WEB_API plus -fvisibility=hidden. Same recorded step here,
# into generated/LibWeb/Export.h — never hand-written. Other Export.h/RustFFI.h
# families remain ungenerated (provenance/GAPS.md).
# Pinned upstream LibGC cell/pointer header closure (#209):
# ladybird/Libraries/LibGC/*.h byte-identical to the pin, plus libgc_shim/
# (labelled, not upstream): LibGC/Export.h for CMake's
# generate_export_header output and the pre-region registration
# state. No Heap/BlockAllocator/libgc_rust yet — provenance/GAPS.md.
add_executable(akhello akhello.cpp ak_shim.cpp ak_fly_shim.cpp cxx_runtime.cpp
    libgc_shim/libgc_shim.cpp
    ladybird/AK/Error.cpp ladybird/AK/kmalloc.cpp
    ladybird/AK/String.cpp ladybird/AK/StringBase.cpp
    ladybird/AK/StringBuilder.cpp ladybird/AK/ByteString.cpp
    ladybird/AK/ByteStringImpl.cpp ladybird/AK/StringView.cpp
    ladybird/AK/StringUtils.cpp ladybird/AK/Utf8View.cpp
    ladybird/AK/Utf16String.cpp ladybird/AK/Utf16StringData.cpp
    ladybird/AK/Utf16View.cpp ladybird/AK/Utf16StringBuilder.cpp
    ladybird/AK/Utf16FlyString.cpp
    ladybird/AK/Format.cpp ladybird/AK/LexicalPath.cpp
    ladybird/AK/ThreadID.cpp ladybird/AK/Time.cpp
    ladybird/AK/StringConversions.cpp third-party/zmij/zmij.cc
    third-party/simdutf/simdutf.cpp
    # Pinned upstream LibCore file-IO closure (#179), byte-identical:
    # Core::File (File.cpp + FilePosix.cpp), Handle, ElapsedTimer.
    # LibCore/System.cpp is not vendored (it wraps sockets/spawn/
    # mmap/poll/signals in POSIX shape; r9 networking is /net files
    # and readiness is waitread), so libcore_shim/ implements the
    # Core::System subset File/Handle link against, over r9-cabi's
    # Plan 9 fd surface. Its headers are the labelled POSIX-shaped
    # declarations LibCore/System.h includes; LibCore/Export.h there
    # stands in for CMake's generate_export_header (static target).
    # (LibTextCodec C++ wrappers are NOT in akhello: they need the
    # genuine cbindgen RustFFI.h from the mixed native-std build;
    # they link in the stdtextcodec guest, #176.)
    ladybird/AK/Stream.cpp
    ladybird/AK/CircularBuffer.cpp
    ladybird/Libraries/LibCore/File.cpp
    ladybird/Libraries/LibCore/FilePosix.cpp
    ladybird/Libraries/LibCore/Handle.cpp
    ladybird/Libraries/LibCore/ElapsedTimer.cpp
    libcore_shim/libcore_shim.cpp
    # Pinned upstream LibCore EventLoop closure (#184),
    # byte-identical: EventLoop + EventLoopImplementation +
    # EventLoopImplementationUnix + ThreadEventQueue +
    # EventReceiver + Timer + Notifier, plus AK::RWLock's POSIX TU
    # over the pthread_rwlock C ABI in the native archive
    # (user/cabi/src/pthread.rs). The Unix implementation polls
    # through Core::System::poll, which libcore_shim maps onto
    # the native waitread syscall (read readiness only: pipes and
    # /net data/listen files; POLLOUT and unsupported devices are
    # ENOSYS, never faked readiness) with day-chunked deadlines,
    # and Core::System::pipe2 over the native pipe for the wake
    # pipe. Signals have no r9 source (Plan 9 notes are not
    # delivered to a handler), so register_signal fails closed in
    # the shim's signal() rather than silently never firing;
    # register_process stays upstream's VERIFY_NOT_REACHED.
    # Limits in provenance/GAPS.md (#184).
    ladybird/AK/RWLockPOSIX.cpp
    ladybird/Libraries/LibCore/EventLoop.cpp
    ladybird/Libraries/LibCore/EventLoopImplementation.cpp
    ladybird/Libraries/LibCore/EventLoopImplementationUnix.cpp
    ladybird/Libraries/LibCore/ThreadEventQueue.cpp
    ladybird/Libraries/LibCore/EventReceiver.cpp
    ladybird/Libraries/LibCore/Timer.cpp
    ladybird/Libraries/LibCore/Notifier.cpp
    # LibThreading closure (#214, #309): upstream Thread +
    # ThreadPOSIX + AK Mutex/ConditionVariable POSIX TUs + LibCore
    # ThreadQoS, byte-identical at the pin, over the real pthread
    # C ABI in the native archive (user/cabi/src/pthread.rs, RFMEM
    # threads on kernel wordwait/wordwake). ThreadPool.cpp is not
    # linked yet: its worker/queue proof is a follow-up slice.
    ladybird/AK/MutexPOSIX.cpp ladybird/AK/ConditionVariablePOSIX.cpp
    ladybird/Libraries/LibThreading/Thread.cpp ladybird/Libraries/LibThreading/ThreadPOSIX.cpp
    ladybird/Libraries/LibCore/Platform/ThreadQoS.cpp
    # LibGfx groundwork (#233): first LibGfx TU in the guest.
    # RasterizerData.cpp is byte-identical at the pin; its closure
    # is AK Atomic/Once/NonnullOwnPtr/kmalloc (vendored). Color.h
    # is header-only here: Color.cpp needs LibIPC Encoder/Decoder
    # (Dot #216) — GAPS.md.
    ladybird/Libraries/LibGfx/RasterizerData.cpp
    # LibGfx Bitmap closure (#239): Bitmap + Point/Rect/Size +
    # LibCore/AnonymousBuffer, byte-identical at the pin.
    # Point/Rect/Size use genuine generated codec declarations
    # below; codec implementations and Color.cpp link in stdipc,
    # not this ordinary akhello target.
    # ShareableBitmap.cpp is not vendored (LibIPC Encoder/Decoder/
    # File), so Bitmap::to_shareable_bitmap is not linkable, and
    # anon_create/mmap are ENOSYS shims, so create_shareable fails
    # closed — GAPS.md.
    ladybird/Libraries/LibGfx/Bitmap.cpp
    ladybird/Libraries/LibGfx/Point.cpp
    ladybird/Libraries/LibGfx/Rect.cpp
    ladybird/Libraries/LibGfx/Size.cpp
    ladybird/Libraries/LibCore/AnonymousBuffer.cpp)
include(GenerateExportHeader)
# PNGWriter includes LibMediaCodecs' real color metadata header. Run the
# original CMake export-header mechanism; the CICP IPC TU is provenance
# only, never compiled/linked into this data-only graphics fixture.
add_library(libmediacodecs_cicp OBJECT EXCLUDE_FROM_ALL
    ladybird/Libraries/LibMediaCodecs/Color/CodingIndependentCodePoints.cpp)
generate_export_header(libmediacodecs_cicp EXPORT_MACRO_NAME MEDIACODECS_API
    EXPORT_FILE_NAME generated/LibMediaCodecs/Export.h)

# Geometry's original compile_ipc inputs and Python generator are
# pinned verbatim (#235). Use the same library/export arguments as
# Meta/CMake/code_generators.cmake; generate into the build tree.
# The ordinary guest consumes the real declarations, while stdipc
# links the generated compatibility codec TUs over the real wire.
# Upstream ladybird_lib(LibGfx gfx) has no EXPLICIT_SYMBOL_EXPORT,
# so compile_ipc receives an empty LADYBIRD_EXPORT_MACRO at this pin.
file(MAKE_DIRECTORY ${CMAKE_BINARY_DIR}/generated/LibGfx)
set(R9_IPC_GENERATOR ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Generators/generate_ipc_definitions.py)
set(R9_IPC_OUTPUTS)
foreach(type Point Rect Size)
    set(spec ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries/LibGfx/${type}.ipc)
    set(header ${CMAKE_BINARY_DIR}/generated/LibGfx/${type}Codecs.h)
    set(implementation ${CMAKE_BINARY_DIR}/generated/LibGfx/${type}Codecs.cpp)
    add_custom_command(OUTPUT ${header} ${implementation}
        COMMAND ${CMAKE_COMMAND} -E env PYTHONDONTWRITEBYTECODE=1
            ${Python3_EXECUTABLE} ${R9_IPC_GENERATOR}
            --input ${spec} --output ${header} --implementation ${implementation}
            --header-name ${type}Codecs.h --library LibGfx --export-macro=
        DEPENDS ${spec} ${R9_IPC_GENERATOR}
            ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Utils/lexer.py
            ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Utils/utils.py
        VERBATIM)
    list(APPEND R9_IPC_OUTPUTS ${header} ${implementation})
endforeach()
add_custom_target(libgfx_codecs DEPENDS ${R9_IPC_OUTPUTS})
add_dependencies(akhello libgfx_codecs)
# LibHTTP Cookie codecs (#193): the genuine cbindgen LibHTTP/RustFFI.h
# includes LibHTTP/Cookie/Cookie.h, which includes the generated
# CookieCodecs.h. Upstream LibHTTP/CMakeLists.txt runs
# compile_ipc(Cookie/Cookie.ipc Cookie/CookieCodecs.h); same recorded
# step here with the pinned generator and inputs, empty export macro
# (ladybird_lib(LibHTTP http) has no EXPLICIT_SYMBOL_EXPORT), into
# generated/LibHTTP/Cookie/ — never hand-written. Only the header is
# consumed (by the stdhttp guest via build-http.py); no Cookie TU or
# codec implementation is linked yet.
file(MAKE_DIRECTORY ${CMAKE_BINARY_DIR}/generated/LibHTTP/Cookie)
add_custom_command(OUTPUT ${CMAKE_BINARY_DIR}/generated/LibHTTP/Cookie/CookieCodecs.h
        ${CMAKE_BINARY_DIR}/generated/LibHTTP/Cookie/CookieCodecs.cpp
    COMMAND ${CMAKE_COMMAND} -E env PYTHONDONTWRITEBYTECODE=1
        ${Python3_EXECUTABLE} ${R9_IPC_GENERATOR}
        --input ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries/LibHTTP/Cookie/Cookie.ipc
        --output ${CMAKE_BINARY_DIR}/generated/LibHTTP/Cookie/CookieCodecs.h
        --implementation ${CMAKE_BINARY_DIR}/generated/LibHTTP/Cookie/CookieCodecs.cpp
        --header-name Cookie/CookieCodecs.h --library LibHTTP --export-macro=
    DEPENDS ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries/LibHTTP/Cookie/Cookie.ipc
        ${R9_IPC_GENERATOR}
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Utils/lexer.py
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Utils/utils.py
    VERBATIM)
add_custom_target(libhttp_cookie_codecs DEPENDS
    ${CMAKE_BINARY_DIR}/generated/LibHTTP/Cookie/CookieCodecs.h)
add_dependencies(akhello libhttp_cookie_codecs)
# LibWebCommon PixelUnits codecs (#266): upstream
# LibWebCommon/CMakeLists.txt runs compile_ipc(PixelUnits.ipc
# PixelUnitsCodecs.h); same recorded step here with the pinned
# generator and inputs. LibWebCommon is EXPLICIT_SYMBOL_EXPORT, so
# compile_ipc receives --export-macro=WEBCOMMON_API (the
# LADYBIRD_EXPORT_MACRO target property upstream). PixelUnits.h
# includes the generated header; only its declarations are consumed
# in akhello. The generated DevicePixel* codec implementations and
# PixelUnits.cpp (CSSPixelPoint encode/decode, includes LibIPC
# Encoder/Decoder) are NOT linked here: that closure exists only in
# the stdipc lane (#216/#235). Upstream codecs are compatibility
# payload only; r9 IPC is 9P file resources (#242).
file(MAKE_DIRECTORY ${CMAKE_BINARY_DIR}/generated/LibWebCommon)
add_custom_command(OUTPUT ${CMAKE_BINARY_DIR}/generated/LibWebCommon/PixelUnitsCodecs.h
        ${CMAKE_BINARY_DIR}/generated/LibWebCommon/PixelUnitsCodecs.cpp
    COMMAND ${CMAKE_COMMAND} -E env PYTHONDONTWRITEBYTECODE=1
        ${Python3_EXECUTABLE} ${R9_IPC_GENERATOR}
        --input ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries/LibWebCommon/PixelUnits.ipc
        --output ${CMAKE_BINARY_DIR}/generated/LibWebCommon/PixelUnitsCodecs.h
        --implementation ${CMAKE_BINARY_DIR}/generated/LibWebCommon/PixelUnitsCodecs.cpp
        --header-name PixelUnitsCodecs.h --library LibWebCommon
        --export-macro=WEBCOMMON_API
    DEPENDS ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries/LibWebCommon/PixelUnits.ipc
        ${R9_IPC_GENERATOR}
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Utils/lexer.py
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Utils/utils.py
    VERBATIM)
add_custom_target(libwebcommon_pixel_units_codecs DEPENDS
    ${CMAKE_BINARY_DIR}/generated/LibWebCommon/PixelUnitsCodecs.h)
add_dependencies(akhello libwebcommon_pixel_units_codecs)
# LibWeb CSS Units generation (#270): upstream
# Meta/CMake/libweb_generators.cmake generate_css_implementation()
# runs invoke_py_generator("Units.cpp",
# "generate_libweb_css_units.py", CSS/Units.json, "CSS/Units.h",
# "CSS/Units.cpp", arguments -j CSS/Units.json). Same recorded step
# here with the pinned generator, its Meta/Utils helpers and
# Units.json vendored byte-identical (provenance/README.md), into
# generated/LibWeb/CSS/ — never checked in or hand-edited. The
# generated TU (LengthUnit names, ratio_between_units, unit
# classification) links into akhello; its only closure is AK
# Utf16FlyString plus the generated LibWeb/Export.h below. No
# Length TU yet (PixelUnits + Serialize), no CSSOM/layout —
# provenance/GAPS.md.
file(MAKE_DIRECTORY ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS)
add_custom_command(OUTPUT ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/Units.h
        ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/Units.cpp
    COMMAND ${CMAKE_COMMAND} -E env PYTHONDONTWRITEBYTECODE=1
        ${Python3_EXECUTABLE}
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Generators/generate_libweb_css_units.py
        -j ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries/LibWeb/CSS/Units.json
        -h ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/Units.h
        -c ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/Units.cpp
    DEPENDS ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries/LibWeb/CSS/Units.json
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Generators/generate_libweb_css_units.py
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Utils/css_dimensions.py
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Utils/utils.py
    VERBATIM)
target_sources(akhello PRIVATE
    ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/Units.cpp)
# LibWeb CSS Keyword generation (#276): upstream
# generate_css_implementation() runs invoke_py_generator("Keyword.cpp",
# "generate_libweb_css_keyword.py", CSS/Keywords.json, "CSS/Keyword.h",
# "CSS/Keyword.cpp", arguments -j CSS/Keywords.json, dependencies
# Meta/Utils/utils.py). Same recorded step here with the pinned
# generator + Keywords.json vendored byte-identical
# (provenance/README.md; utils.py already vendored by #235), into
# generated/LibWeb/CSS/ — never checked in or hand-edited. The
# generated TU (keyword_from_string/string_from_keyword/
# utf16_fly_string_from_keyword over the full Keywords.json table)
# links into akhello; its closure is AK Traits/StringView/
# Utf16FlyString/Utf16View/Assertions/CharacterTypes plus the
# generated LibWeb/Export.h below, all already native. No CSS
# parser/CSSOM/style/layout — provenance/GAPS.md.
add_custom_command(OUTPUT ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/Keyword.h
        ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/Keyword.cpp
    COMMAND ${CMAKE_COMMAND} -E env PYTHONDONTWRITEBYTECODE=1
        ${Python3_EXECUTABLE}
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Generators/generate_libweb_css_keyword.py
        -j ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries/LibWeb/CSS/Keywords.json
        -h ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/Keyword.h
        -c ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/Keyword.cpp
    DEPENDS ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries/LibWeb/CSS/Keywords.json
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Generators/generate_libweb_css_keyword.py
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Utils/utils.py
    VERBATIM)
target_sources(akhello PRIVATE
    ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/Keyword.cpp)
# LibWeb CSS PseudoElement generation (#281): upstream runs the pinned
# generator twice over CSS/PseudoElements.json — LibWebCommon's
# CMakeLists.txt invoke_py_header_generator("PseudoElement.h",
# "generate_libweb_css_pseudo_element.py", ..., "CSS/PseudoElement.h",
# arguments --enum-only -j ..., dependencies Meta/Utils/utils.py) for
# the LibWebCommon enum header, and generate_css_implementation()
# invoke_py_generator("PseudoElement.cpp", same generator, ...,
# "CSS/PseudoElement.h", "CSS/PseudoElement.cpp", arguments -j ...)
# for the LibWeb header/TU. Same two recorded steps here with the
# pinned generator + PseudoElements.json vendored byte-identical
# (provenance/README.md; utils.py already vendored by #235), into
# generated/LibWebCommon/CSS/ and generated/LibWeb/CSS/ — never
# checked in or hand-edited. The generated TU (pseudo_element_name /
# is_highlight_pseudo_element over the full PseudoElements.json
# table) links into akhello; its closure is AK Types/StringView plus
# the generated LibWeb/Export.h below, all already native. No CSS
# parser/CSSOM/style/layout — provenance/GAPS.md.
file(MAKE_DIRECTORY ${CMAKE_BINARY_DIR}/generated/LibWebCommon/CSS)
add_custom_command(OUTPUT ${CMAKE_BINARY_DIR}/generated/LibWebCommon/CSS/PseudoElement.h
    COMMAND ${CMAKE_COMMAND} -E env PYTHONDONTWRITEBYTECODE=1
        ${Python3_EXECUTABLE}
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Generators/generate_libweb_css_pseudo_element.py
        --enum-only
        -j ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries/LibWeb/CSS/PseudoElements.json
        -h ${CMAKE_BINARY_DIR}/generated/LibWebCommon/CSS/PseudoElement.h
    DEPENDS ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries/LibWeb/CSS/PseudoElements.json
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Generators/generate_libweb_css_pseudo_element.py
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Utils/utils.py
    VERBATIM)
add_custom_command(OUTPUT ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/PseudoElement.h
        ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/PseudoElement.cpp
    COMMAND ${CMAKE_COMMAND} -E env PYTHONDONTWRITEBYTECODE=1
        ${Python3_EXECUTABLE}
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Generators/generate_libweb_css_pseudo_element.py
        -j ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries/LibWeb/CSS/PseudoElements.json
        -h ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/PseudoElement.h
        -c ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/PseudoElement.cpp
    DEPENDS ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries/LibWeb/CSS/PseudoElements.json
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Generators/generate_libweb_css_pseudo_element.py
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Utils/utils.py
        ${CMAKE_BINARY_DIR}/generated/LibWebCommon/CSS/PseudoElement.h
    VERBATIM)
target_sources(akhello PRIVATE
    ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/PseudoElement.cpp)
# LibWeb CSS TransformFunctions generation (#288): upstream
# generate_css_implementation() runs invoke_py_header_generator(
# "TransformFunctions.h", "generate_libweb_css_transform_functions.py",
# CSS/TransformFunctions.json, "CSS/TransformFunctions.h", arguments
# -j CSS/TransformFunctions.json). Same recorded step here with the
# pinned generator + TransformFunctions.json vendored byte-identical
# (provenance/README.md; the generator is self-contained, no
# Meta/Utils helper), into generated/LibWeb/CSS/ — never checked in
# or hand-edited. Header-only upstream: the generated header is the
# 21-entry TransformFunction enum with no includes and no TU exists;
# the JSON parameter metadata is not generated into C++ upstream.
# Chosen ahead of PseudoClass (72-entry header-only enum needing
# utils.py) as the smallest closure, and DescriptorID, whose
# generated header includes LibWeb/Forward.h and thus the generated
# LibWeb/Bindings/Forward.h absent from the pinned tree. No CSS
# parser/CSSOM/style/layout/transform application — provenance/GAPS.md.
add_custom_command(OUTPUT ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/TransformFunctions.h
    COMMAND ${CMAKE_COMMAND} -E env PYTHONDONTWRITEBYTECODE=1
        ${Python3_EXECUTABLE}
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Generators/generate_libweb_css_transform_functions.py
        -j ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries/LibWeb/CSS/TransformFunctions.json
        -h ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/TransformFunctions.h
    DEPENDS ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries/LibWeb/CSS/TransformFunctions.json
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Generators/generate_libweb_css_transform_functions.py
    VERBATIM)
add_custom_target(libweb_css_transform_functions DEPENDS
    ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/TransformFunctions.h)
add_dependencies(akhello libweb_css_transform_functions)
# LibWeb CSS PseudoClass generation (#290): upstream
# generate_css_implementation() runs invoke_py_header_generator(
# "PseudoClass.h", "generate_libweb_css_pseudo_class.py",
# CSS/PseudoClasses.json, "CSS/PseudoClass.h", arguments
# -j CSS/PseudoClasses.json). Same recorded step here with the
# pinned generator + PseudoClasses.json vendored byte-identical
# (provenance/README.md; the generator imports Meta/Utils/utils.py
# title_casify, already vendored byte-identical by #235), into
# generated/LibWeb/CSS/ — never checked in or hand-edited.
# Header-only upstream: the generated header is the 72-entry
# PseudoClass enum (75 JSON entries minus 3 legacy aliases the
# generator skips, plus trailing __Count) with no includes and no
# TU exists; the JSON argument/style-engine-state metadata is not
# generated into C++ upstream. Last unclaimed CSS generator table:
# Enums (#272) and PropertyID (#278) are Dot's, and DescriptorID's
# generated header includes LibWeb/Forward.h and thus the generated
# LibWeb/Bindings/Forward.h absent from the pinned tree. No CSS
# parser/CSSOM/selector matching/style/layout — provenance/GAPS.md.
add_custom_command(OUTPUT ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/PseudoClass.h
    COMMAND ${CMAKE_COMMAND} -E env PYTHONDONTWRITEBYTECODE=1
        ${Python3_EXECUTABLE}
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Generators/generate_libweb_css_pseudo_class.py
        -j ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries/LibWeb/CSS/PseudoClasses.json
        -h ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/PseudoClass.h
    DEPENDS ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries/LibWeb/CSS/PseudoClasses.json
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Generators/generate_libweb_css_pseudo_class.py
        ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Meta/Utils/utils.py
    VERBATIM)
add_custom_target(libweb_css_pseudo_class DEPENDS
    ${CMAKE_BINARY_DIR}/generated/LibWeb/CSS/PseudoClass.h)
add_dependencies(akhello libweb_css_pseudo_class)
# LibWeb Forward-closure subset (#293): no generator step — four
# headers from the okmachina/ladybird submodule at the pin
# (Libraries/LibWebCommon/Forward.h, Libraries/LibCompositing/Forward.h,
# Libraries/LibWeb/CSS/StyleEngineIdentifiers.h,
# Libraries/LibWeb/CSS/StyleRecordID.h) on the existing submodule
# include path, exercised header-only in akhello. They are the
# compilable remainder of LibWeb/Forward.h's closure, which the
# generated DescriptorID.h includes; LibWeb/Forward.h itself stays
# unused because it includes generated LibWeb/Bindings/Forward.h
# (full IDL bindings generation, absent from the pinned tree), so
# DescriptorID remains blocked and was not hand-faked.
# LibWebCommon/Forward.h's only non-AK include beyond
# LibIPC/Forward.h is the generated LibWebCommon/Export.h below.
# No CSS parser/CSSOM/style/layout — provenance/GAPS.md.
# First real LibWeb TU (#222): byte-identical vendored MutationType.cpp as an
# OBJECT library (GenerateExportHeader requires a library target, as upstream
# LibWeb is one); only the three mutation-type fly strings, no DOM runs.
add_library(libweb_mutation_type OBJECT ladybird/Libraries/LibWeb/DOM/MutationType.cpp)
generate_export_header(libweb_mutation_type EXPORT_MACRO_NAME WEB_API
    EXPORT_FILE_NAME generated/LibWeb/Export.h)
# First LibWebCommon TU (#228): byte-identical vendored
# CSS/PreferredColorScheme.cpp as an OBJECT library; upstream
# ladybird_lib(LibWebCommon webcommon EXPLICIT_SYMBOL_EXPORT) runs
# ladybird_generate_export_header, i.e. GenerateExportHeader with
# EXPORT_MACRO_NAME WEBCOMMON_API. Same recorded step here, into
# generated/LibWebCommon/Export.h â never hand-written. Only the
# preferred-color-scheme name mapping; no CSSOM/preference plumbing.
# CSS/SystemColor.cpp (#266) joins the same OBJECT library: canvas/
# canvas_text/inactive_highlight/selection colours over vendored
# LibGfx Color + PreferredColorScheme. HTML/AutoplayPolicy.cpp
# (#296) joins it too: the smallest remaining LibWebCommon TU whose
# closure (AK Optional/Types/Utf16View + generated Export.h) is
# already native; name mapping only, no media/autoplay decision.
# PixelUnits.h (#266) is
# header-only in akhello (CSSPixels/DevicePixels arithmetic);
# PixelUnits.cpp is vendored but not linked (LibIPC Encoder/Decoder
# closure, see the PixelUnitsCodecs generation above). No layout,
# style computation, painting or rendering runs yet.
add_library(libwebcommon_preferred_color_scheme OBJECT
    ladybird/Libraries/LibWebCommon/CSS/PreferredColorScheme.cpp
    ladybird/Libraries/LibWebCommon/CSS/SystemColor.cpp
    ladybird/Libraries/LibWebCommon/HTML/AutoplayPolicy.cpp)
generate_export_header(libwebcommon_preferred_color_scheme
    EXPORT_MACRO_NAME WEBCOMMON_API
    EXPORT_FILE_NAME generated/LibWebCommon/Export.h)
# LibTextCodec C++ wrappers (#176): upstream
# ladybird_lib(LibTextCodec textcodec EXPLICIT_SYMBOL_EXPORT) runs
# ladybird_generate_export_header, i.e. GenerateExportHeader with
# EXPORT_MACRO_NAME TEXTCODEC_API. Same recorded step here, into
# generated/LibTextCodec/Export.h — never hand-written. The OBJECT
# target is EXCLUDE_FROM_ALL and never built in this lane: upstream
# Decoder.cpp/Encoder.cpp include <RustFFI.h>, the genuine cbindgen
# header from the mixed native-std Cargo build (#194), which does
# not exist yet when akhello is configured. The TUs themselves are
# compiled and linked in the stdtextcodec guest by
# ak-rust/build-textcodec.py against that archive; this target
# exists only so GenerateExportHeader has a library target, as
# upstream LibTextCodec is one.
add_library(libtextcodec_wrappers OBJECT EXCLUDE_FROM_ALL
    ladybird/Libraries/LibTextCodec/Decoder.cpp ladybird/Libraries/LibTextCodec/Encoder.cpp)
generate_export_header(libtextcodec_wrappers
    EXPORT_MACRO_NAME TEXTCODEC_API
    EXPORT_FILE_NAME generated/LibTextCodec/Export.h)
target_include_directories(akhello PRIVATE
    ${CMAKE_BINARY_DIR}/generated
    ${CMAKE_CURRENT_SOURCE_DIR}/libcore_shim
    ${CMAKE_CURRENT_SOURCE_DIR}/libthreading_shim
    ${CMAKE_CURRENT_SOURCE_DIR}/ladybird
    ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries
    ${CMAKE_CURRENT_SOURCE_DIR}/third-party/simdutf
    ${CMAKE_CURRENT_SOURCE_DIR}/third-party
    ${CMAKE_CURRENT_SOURCE_DIR}/third-party/zmij
    ${CMAKE_CURRENT_SOURCE_DIR}/libgc_shim
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/cabi/include)
target_compile_options(akhello PRIVATE -nostdinc -nostdinc++
    -isystem ${R9_CLANG_RESOURCE}/include -fno-exceptions -frtti
    -Wall -Wextra -Werror -Wno-user-defined-literals -Wno-unknown-warning-option
    # LibGC/Cell.h (#209) uses offsetof on the non-standard-layout
    # Cell for its embedder offsets; upstream silences the same
    # warning in Cell.cpp. Vendored files stay byte-identical.
    -Wno-invalid-offsetof
    -fvisibility=hidden
    -ffunction-sections -fdata-sections -femulated-tls)
# simdutf (#170): pinned 9.5.0 amalgamation, matching upstream
# vcpkg.json; no threads on r9 yet, scalar/NEON runtime dispatch is
# simdutf's own. Warnings in vendored code are not ours to fix by
# editing it, so they are silenced for that TU only.
set_source_files_properties(third-party/zmij/zmij.cc PROPERTIES
    COMPILE_OPTIONS "-w")
set_source_files_properties(third-party/simdutf/simdutf.cpp PROPERTIES
    COMPILE_OPTIONS "-w;-DSIMDUTF_NO_THREADS=1;-DSIMDUTF_NO_PORTABILITY_WARNING=1")
target_compile_definitions(akhello PRIVATE SIMDUTF_NO_THREADS=1)
target_link_options(akhello PRIVATE -Wl,--gc-sections)
target_include_directories(libweb_mutation_type PRIVATE
    ${CMAKE_BINARY_DIR}/generated
    ${CMAKE_CURRENT_SOURCE_DIR}/ladybird
    ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/cabi/include)
target_compile_options(libweb_mutation_type PRIVATE -nostdinc -nostdinc++
    -isystem ${R9_CLANG_RESOURCE}/include -fno-exceptions -frtti
    -Wall -Wextra -Werror -Wno-user-defined-literals -Wno-unknown-warning-option
    -fvisibility=hidden -ffunction-sections -fdata-sections -femulated-tls)
target_include_directories(libwebcommon_preferred_color_scheme PRIVATE
    ${CMAKE_BINARY_DIR}/generated
    ${CMAKE_CURRENT_SOURCE_DIR}/ladybird
    ${CMAKE_CURRENT_SOURCE_DIR}/ladybird/Libraries
    ${CMAKE_CURRENT_SOURCE_DIR}/include
    ${CMAKE_CURRENT_SOURCE_DIR}/cabi/include)
target_compile_options(libwebcommon_preferred_color_scheme PRIVATE -nostdinc -nostdinc++
    -isystem ${R9_CLANG_RESOURCE}/include -fno-exceptions -frtti
    -Wall -Wextra -Werror -Wno-user-defined-literals -Wno-unknown-warning-option
    -fvisibility=hidden -ffunction-sections -fdata-sections -femulated-tls)
target_link_libraries(akhello PRIVATE libweb_mutation_type
    libwebcommon_preferred_color_scheme ${R9_CABI_ARCHIVE})


# Every native build and direct generator target must pass source verification.
add_dependencies(akhello ladybird_source_pin_check)
add_dependencies(libgfx_codecs ladybird_source_pin_check)
add_dependencies(libhttp_cookie_codecs ladybird_source_pin_check)
add_dependencies(libwebcommon_pixel_units_codecs ladybird_source_pin_check)
add_dependencies(libweb_css_transform_functions ladybird_source_pin_check)
add_dependencies(libweb_css_pseudo_class ladybird_source_pin_check)
