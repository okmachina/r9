#!/usr/bin/env python3
"""Compile the pinned actual CPU raster/Canvas source graph, not a substitute renderer.

Use only real libc++ headers from a checksum-pinned development archive.
The native shared r9 C ABI and C++ allocation/runtime are linked by
build-gfx.py; no Linux C/C++ binary library is usable by this target.
"""
import argparse
import concurrent.futures
import json
import os
import hashlib
import subprocess
import tarfile
import tempfile
from pathlib import Path
from harfbuzz_build import compile_harfbuzz

root = Path(__file__).resolve().parents[3]
here = root / "tools/ladybird/ak-rust"
SKIA_PIN = "e7c90ecca9444fe09598f1630ab7cee2c0ee027a"
SKIA_SHA512 = "f52286fcac1d1b2b45046d7df72cee384b664f0b512c4b4a76bca743747f2113fef6991059b4e71ad804d0209103003ba0f01aa90afac786de20a52e8484018d"
LIBCXX_DEB = "libc++-22-dev_22.1.8-1~deb13u5_amd64.deb"
LIBCXX_SHA256 = "1b62199f0e97560e7725b48734a296b6138d2d37a677ba62f8eff2058f2159a8"
# Debian's matching upstream source archive, SHA256 from the 22.1.8
# source package .dsc. Every selected source was independently compared
# byte-for-byte to upstream llvmorg-22.1.8 (ca7933e47d3a3451d81e72ac174dcb5aa28b59d1).
LLVM_SOURCE_ARCHIVE = "llvm-toolchain-22_22.1.8.orig.tar.xz"
LLVM_SOURCE_SHA256 = "b49b9277aef97616320b2da259e1f8174c65b0ce2fbe2e8629644a97693402fe"
LLVM_SELECTED_SHA256 = "91eca7294ef9ef781a9051e88829f419a1e9b583a41aeb628128d243f9b85817"
LLVM_PREFIXES = ("libcxx/src/include/", "libcxx/src/ryu/", "libc/shared/",
                 "libc/src/__support/", "libc/hdr/", "libc/include/",
                 "libc/src/stdio/printf_core/", "libc/src/string/memory_utils/")
LLVM_FILES = {"libcxx/src/charconv.cpp", "libcxx/src/string.cpp",
              "libc/src/stdlib/strtof.cpp", "libc/src/stdlib/strtof.h",
              "libc/src/stdlib/strtod.cpp", "libc/src/stdlib/strtod.h",
              "libcxx/src/memory.cpp", "libc/src/stdio/vsnprintf.cpp",
              "libc/src/stdio/vsnprintf.h", "libc/src/stdio/snprintf.cpp",
              "libc/src/stdio/snprintf.h"}



def verified_download(path, url, algo, digest):
    def checksum(file):
        with file.open("rb") as stream:
            return hashlib.file_digest(stream, algo).hexdigest()

    if not path.is_file():
        tmp = path.with_suffix(path.suffix + ".tmp")
        subprocess.run(["curl", "--fail", "--location", "--retry", "3",
                        "--connect-timeout", "30", "--max-time", "180",
                        url, "-o", str(tmp)], check=True)
        if checksum(tmp) != digest:
            tmp.unlink()
            raise ValueError(f"checksum mismatch: {url}")
        tmp.replace(path)
    if checksum(path) != digest:
        raise ValueError(f"checksum mismatch: {path}")


def replace_once(path, before, after):
    text = path.read_text()
    if text.count(before) != 1:
        raise ValueError(f"unexpected pinned platform/config input: {path}")
    path.write_text(text.replace(before, after))


def extract_llvm_sources(archive, destination):
    # The full source archive expands to over 2 GiB. Stream only the
    # selected original regular files and verify their collective manifest.
    prefix = "llvm-toolchain-22_22.1.8/"
    manifest = {}
    with tarfile.open(archive, "r|xz") as tar:
        for member in tar:
            if not member.name.startswith(prefix):
                continue
            name = member.name[len(prefix):]
            if not (name in LLVM_FILES or name.startswith(LLVM_PREFIXES)) or member.isdir():
                continue
            relative = Path(name)
            if (not member.isfile() or name in manifest or relative.is_absolute()
                    or ".." in relative.parts):
                raise ValueError(f"invalid selected LLVM source member: {member.name}")
            data = tar.extractfile(member).read()
            target = destination / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
            manifest[name] = hashlib.sha256(data).hexdigest()
    canonical = "".join(f"{digest}  {name}\n" for name, digest in sorted(manifest.items()))
    if (len(manifest) != 1149 or not LLVM_FILES <= manifest.keys()
            or hashlib.sha256(canonical.encode()).hexdigest() != LLVM_SELECTED_SHA256):
        raise ValueError("unexpected pinned LLVM source manifest")
    print("Verified 1149 exact pinned LLVM numeric/printf/support sources")
    return destination


def build(compiler, output, ladybird_source):
    portfile = ladybird_source / "Meta/CMake/vcpkg/overlay-ports/skia/portfile.cmake"
    port = portfile.read_text()
    if f"REF {SKIA_PIN}" not in port or f"SHA512 {SKIA_SHA512}" not in port:
        raise ValueError("Skia source archive no longer matches Ladybird's pinned portfile")
    cache = output.parent
    cache.mkdir(parents=True, exist_ok=True)
    skia_archive = cache / f"skia-{SKIA_PIN}.tar.gz"
    deb_archive = cache / LIBCXX_DEB
    llvm_archive = cache / LLVM_SOURCE_ARCHIVE
    verified_download(skia_archive,
                      f"https://codeload.github.com/google/skia/tar.gz/{SKIA_PIN}",
                      "sha512", SKIA_SHA512)
    verified_download(deb_archive,
                      f"https://deb.debian.org/debian/pool/main/l/llvm-toolchain-22/{LIBCXX_DEB}",
                      "sha256", LIBCXX_SHA256)
    verified_download(llvm_archive,
                      f"https://deb.debian.org/debian/pool/main/l/llvm-toolchain-22/{LLVM_SOURCE_ARCHIVE}",
                      "sha256", LLVM_SOURCE_SHA256)
    # Always consume fresh verified source/header bytes, not a mutable
    # extracted cache. The archive is the upstream pin selected by Ladybird.
    with tempfile.TemporaryDirectory(prefix=".skia-build-", dir=cache) as scratch:
        scratch = Path(scratch)
        with tarfile.open(skia_archive, "r:gz") as archive:
            archive.extractall(scratch, filter="data")
        source = scratch / f"skia-{SKIA_PIN}"
        llvm = extract_llvm_sources(llvm_archive, scratch / "llvm-source")
        # Header-facing native additions are private to the actual LLVM
        # numeric provider. C float conversion uses the existing r9 errno;
        # fenv constants are the original shared LLVM libc header, not
        # a pretend native fenv function interface.
        llvm_headers = scratch / "llvm-native-include"
        llvm_headers.mkdir()
        (llvm_headers / "stdlib.h").write_text("""#include_next <stdlib.h>
#ifdef __cplusplus
extern "C" {
#endif
float strtof(const char*, char**);
double strtod(const char*, char**);
#ifdef __cplusplus
}
#endif
""")
        (llvm_headers / "fenv.h").write_text('#include "include/llvm-libc-types/fenv_t.h"\n'
                                             '#include "include/llvm-libc-macros/fenv-macros.h"\n')
        # Actual basic_string external instantiations and to_string formatting.
        # Exclude unrelated std::sto* wrappers whose C surface is not ported.
        string_source = (llvm / "libcxx/src/string.cpp").read_text()
        end_instantiations = "namespace {\n\ninline void throw_from_string_out_of_range"
        format_start = "// to_string"
        if string_source.count(end_instantiations) != 1 or string_source.count(format_start) != 1:
            raise ValueError("unexpected pinned LLVM string instantiations")
        string_instantiations = scratch / "string-instantiations.cpp"
        string_instantiations.write_text(string_source.split(end_instantiations)[0]
                                         + string_source[string_source.index(format_start):])
        # Actual original SkSL string routines, narrow C-locale source
        # adaptation. Apply to the checksum-verified pin with no fuzz.
        subprocess.run(["patch", "--batch", "--fuzz=0", "-p1", "-i",
                        str(here / "skia-sksl-r9.patch")], cwd=source, check=True)
        subprocess.run(["patch", "--batch", "--fuzz=0", "-p1", "-i",
                        str(here / "skia-canvas-r9.patch")], cwd=source, check=True)
        subprocess.run(["dpkg-deb", "-x", str(deb_archive), str(scratch / "headers")],
                       check=True)
        headers = scratch / "headers/usr/lib/llvm-22/include/c++/v1"
        config = headers / "__config_site"
        # A deliberately restricted native libc++ header profile: no
        # threads, localization, filesystem, OS entropy or wall-clock.
        # The upstream headers are otherwise unchanged, and no libc++ .a/.so
        # is linked. The numeric sources and actual string instantiations
        # are compiled from the verified upstream source instead.
        for feature in ("THREADS", "MONOTONIC_CLOCK", "TERMINAL", "FILESYSTEM",
                        "RANDOM_DEVICE", "LOCALIZATION", "WIDE_CHARACTERS",
                        "TIME_ZONE_DATABASE"):
            replace_once(config, f"#define _LIBCPP_HAS_{feature} 1",
                         f"#define _LIBCPP_HAS_{feature} 0")
        replace_once(config, "/* #undef _LIBCPP_PSTL_BACKEND_SERIAL */",
                     "#define _LIBCPP_PSTL_BACKEND_SERIAL")
        replace_once(config, "#define _LIBCPP_PSTL_BACKEND_STD_THREAD",
                     "/* #undef _LIBCPP_PSTL_BACKEND_STD_THREAD */")
        # Unknown platforms would default to Mac; explicit r9 excludes
        # that detection. SkMemory_malloc's conservative, upstream
        # requested-size fallback is valid without malloc introspection.
        replace_once(source / "include/private/base/SkFeatures.h",
                     "!defined(SK_BUILD_FOR_UNIX) && !defined(SK_BUILD_FOR_MAC)",
                     "!defined(SK_BUILD_FOR_UNIX) && !defined(SK_BUILD_FOR_MAC) && !defined(SK_BUILD_FOR_R9)")
        # Keep the upstream atomic semaphore fast path and immediate
        # executor. Thread creation or a blocking semaphore call cannot
        # make progress in this explicitly single-threaded profile;
        # terminate rather than pretend to create a thread or wake a waiter.
        replace_once(source / "src/base/SkSemaphore.cpp",
                     "#if defined(SK_BUILD_FOR_MAC) || defined(SK_BUILD_FOR_IOS)",
                     """#if defined(SK_BUILD_FOR_R9)
    #include <cstdlib>
    struct SkSemaphore::OSSemaphore {
        void signal(int) { std::abort(); }
        void wait() { std::abort(); }
    };
#elif defined(SK_BUILD_FOR_MAC) || defined(SK_BUILD_FOR_IOS)""")
        executor = source / "src/core/SkExecutor.cpp"
        replace_once(executor, "#include <thread>",
                     """#if !defined(SK_BUILD_FOR_R9)
#include <thread>
#else
#include <cstdlib>
#endif""")
        replace_once(executor, "#if defined(SK_BUILD_FOR_WIN)\n    #include",
                     "#if defined(SK_BUILD_FOR_R9)\n"
                     "// Real native thread pool support is not available yet.\n"
                     "#elif defined(SK_BUILD_FOR_WIN)\n    #include")
        # Leave the actual default/trivial executor and every other
        # upstream target unchanged; explicitly reject thread factories.
        original = executor.read_text()
        anchor = "// We'll always push_back() new work, but pop from the front of deques or the back of SkTArray."
        if original.count(anchor) != 1:
            raise ValueError("unexpected pinned SkExecutor implementation")
        prefix, _, threaded = original.partition(anchor)
        executor.write_text(prefix + "#if !defined(SK_BUILD_FOR_R9)\n" + anchor + threaded + """
#else
std::unique_ptr<SkExecutor> SkExecutor::MakeFIFOThreadPool(int, bool) {
    std::abort();
}
std::unique_ptr<SkExecutor> SkExecutor::MakeLIFOThreadPool(int, bool) {
    std::abort();
}
std::unique_ptr<SkExecutor> SkExecutor::MakeMultiListFIFOThreadPool(int, int, bool) {
    std::abort();
}
std::unique_ptr<SkExecutor> SkExecutor::MakeMultiListLIFOThreadPool(int, int, bool) {
    std::abort();
}
#endif
""")
        cxx = [compiler, "--driver-mode=g++"]
        resource = subprocess.check_output(cxx + ["-print-resource-dir"], text=True).strip()
        flags = ["--target=aarch64-unknown-none", "-ffreestanding", "-nostdinc", "-nostdinc++",
                 "-isystem", str(headers), "-isystem", resource + "/include",
                 "-isystem", str(llvm_headers), "-isystem", str(root / "tools/ladybird/cabi/include"),
                 "-I" + str(source), "-I" + str(llvm / "libc"),
                 "-DSK_BUILD_FOR_R9=1", "-DSK_DISABLE_EFFECT_DESERIALIZATION",
                 "-Wno-attributes", "-std=c++20",
                 # libc++ explicitly documents this user customization.
                 # Keep libc++'s documented fatal-abort hook; no host runtime.
                 "-D_LIBCPP_VERBOSE_ABORT(...)=__builtin_abort()",
                 "-fno-exceptions", "-fno-rtti", "-fno-stack-protector",
                 "-fPIC", "-fvisibility=hidden", "-fvisibility-inlines-hidden",
                 "-ffp-contract=off", "-O2", "-ffunction-sections", "-fdata-sections", "-Werror"]
        # Exact pinned GN source graph. Compile every admitted original TU;
        # exclusions are explicit rather than inferred from compiler failures.
        graph = json.loads((here / "skia-raster-gn-sources.json").read_text())
        names = graph["sources"]
        exclusions = graph["excluded"]
        if (len(names) != 495 or len(set(names)) != len(names)
                or not exclusions.keys() <= set(names)
                or not graph["per_source_defines"].keys() <= set(names)):
            raise ValueError("unexpected native GN source graph")
        units = [(source / name, graph["common_defines"] +
                  graph["per_source_defines"].get(name, graph["skia_defines"]))
                 for name in names if name not in exclusions]
        units += [(source / name, graph["common_defines"] + graph["skia_defines"])
                  for name in graph["native_platform_sources"]]
        units += [(here / name, graph["common_defines"] + graph["skia_defines"])
                  for name in ("skia-raster-probe.cpp", "skia-executor-probe.cpp",
                               "skia-sksl-numeric-probe.cpp", "skia-canvas-probe.cpp", "skia-replay-canvas.cpp")]

        def compile_unit(item):
            i, (file, defines) = item
            obj = scratch / f"{i}-{file.name}.o"
            subprocess.run(cxx + flags + defines + ["-c", str(file), "-o", str(obj)], check=True)
            return str(obj)

        with concurrent.futures.ThreadPoolExecutor(max_workers=min(4, os.cpu_count() or 1)) as pool:
            objects = list(pool.map(compile_unit, enumerate(units)))
        llvm_flags = [flag for flag in flags if flag != "-std=c++20"] + [
            "-std=c++23", "-I" + str(llvm / "libcxx/src")]
        llvm_sources = [llvm / f"libcxx/src/{name}.cpp" for name in
                        ("charconv", "ryu/d2fixed", "ryu/d2s", "ryu/f2s")]
        llvm_sources += [string_instantiations, llvm / "libcxx/src/memory.cpp"] + [
            llvm / f"libc/src/stdlib/{name}.cpp" for name in ("strtof", "strtod")]
        llvm_sources += [llvm / "libc/src/stdio/vsnprintf.cpp",
                         llvm / "libc/src/stdio/snprintf.cpp",
                         llvm / "libc/src/__support/StringUtil/error_to_string.cpp",
                         here / "native-llvm-vfprintf.cpp"]
        for i, file in enumerate(llvm_sources):
            obj = scratch / f"llvm-{i}-{file.name}.o"
            extra = ["-D_LIBCPP_BUILDING_LIBRARY=1"] if file in (string_instantiations, llvm / "libcxx/src/memory.cpp") else []
            if file.name in ("strtof.cpp", "strtod.cpp", "vsnprintf.cpp", "snprintf.cpp",
                             "error_to_string.cpp", "native-llvm-vfprintf.cpp"):
                extra += ["-DLIBC_NAMESPACE=__llvm_libc", "-DLIBC_COPT_PUBLIC_PACKAGING=1",
                          "-DLIBC_ERRNO_MODE=LIBC_ERRNO_MODE_SYSTEM_INLINE"]
            if file.name in ("vsnprintf.cpp", "snprintf.cpp", "error_to_string.cpp", "native-llvm-vfprintf.cpp"):
                # No public native fenv implementation. IEEE default rounding;
                # no floating exception or math errno side effects in printf.
                extra += ["-DLIBC_MATH_HAS_NO_EXCEPT", "-DLIBC_MATH_HAS_NO_ERRNO"]
            subprocess.run(cxx + llvm_flags + extra + ["-c", str(file), "-o", str(obj)], check=True)
            objects.append(str(obj))
        tmp = output.with_suffix(".tmp")
        tmp.unlink(missing_ok=True)
        subprocess.run(["ar", "rcsD", str(tmp)] + objects, check=True)
        symbols = subprocess.check_output(["nm", "-C", str(tmp)], text=True)
        for symbol in ("SkRasterPipeline::run(", "SkRasterPipeline::appendConstantColor(",
                       "SkRasterPipeline::appendLoadDst(", "SkRasterPipeline::appendStore(",
                       "SkOpts::start_pipeline_lowp", "r9_skia_raster_render",
                       "SkSemaphore::try_wait()", "SkExecutor::GetDefault()",
                       "r9_skia_executor_check", "r9_skia_unsupported_runtime",
                       "skstd::to_string(", "SkSL::stod(", "SkSL::stoi(",
                       "r9_skia_sksl_numeric_check", "strtof", "strtod",
                       "SkSurfaces::WrapPixels(", "SkCanvas::drawRect(",
                       "SkSurface::peekPixels(", "r9_skia_canvas_render", "r9_cpu_canvas_finish", "vsnprintf", "vfprintf"):
            if symbol not in symbols:
                raise ValueError(f"missing actual Skia symbol: {symbol}")
        tmp.replace(output)
        print("actual pinned Skia CPU raster/Canvas and native LLVM numeric/printf objects compiled")
        # Reuse the exact restricted libc++ header profile; HarfBuzz is
        # an independent pinned library, not part of Skia's GN graph.
        hb_flags = [flag for flag in flags if flag not in (
            "-I" + str(source), "-I" + str(llvm / "libc"),
            "-DSK_BUILD_FOR_R9=1", "-DSK_DISABLE_EFFECT_DESERIALIZATION")]
        compile_harfbuzz(cxx, hb_flags, cache, scratch, ladybird_source, here, verified_download, source)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compiler", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--ladybird-source", type=Path, required=True)
    args = parser.parse_args()
    build(args.compiler, args.output.resolve(), args.ladybird_source.resolve())
