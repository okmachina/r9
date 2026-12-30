#!/usr/bin/env python3
"""Compile the pinned actual CPU raster-pipeline slice, not a substitute renderer.

Use only real libc++ headers from a checksum-pinned development archive.
The native shared r9 C ABI and C++ allocation/runtime are linked by
build-gfx.py; no Linux C/C++ binary library is usable by this target.
"""
import argparse
import hashlib
import subprocess
import tarfile
import tempfile
from pathlib import Path

root = Path(__file__).resolve().parents[3]
here = root / "tools/ladybird/ak-rust"
SKIA_PIN = "e7c90ecca9444fe09598f1630ab7cee2c0ee027a"
SKIA_SHA512 = "f52286fcac1d1b2b45046d7df72cee384b664f0b512c4b4a76bca743747f2113fef6991059b4e71ad804d0209103003ba0f01aa90afac786de20a52e8484018d"
LIBCXX_DEB = "libc++-22-dev_22.1.8-1~deb13u5_amd64.deb"
LIBCXX_SHA256 = "1b62199f0e97560e7725b48734a296b6138d2d37a677ba62f8eff2058f2159a8"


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


def build(compiler, output, ladybird_source):
    portfile = ladybird_source / "Meta/CMake/vcpkg/overlay-ports/skia/portfile.cmake"
    port = portfile.read_text()
    if f"REF {SKIA_PIN}" not in port or f"SHA512 {SKIA_SHA512}" not in port:
        raise ValueError("Skia source archive no longer matches Ladybird's pinned portfile")
    cache = output.parent
    cache.mkdir(parents=True, exist_ok=True)
    skia_archive = cache / f"skia-{SKIA_PIN}.tar.gz"
    deb_archive = cache / LIBCXX_DEB
    verified_download(skia_archive,
                      f"https://codeload.github.com/google/skia/tar.gz/{SKIA_PIN}",
                      "sha512", SKIA_SHA512)
    verified_download(deb_archive,
                      f"https://deb.debian.org/debian/pool/main/l/llvm-toolchain-22/{LIBCXX_DEB}",
                      "sha256", LIBCXX_SHA256)
    # Always consume fresh verified source/header bytes, not a mutable
    # extracted cache. The archive is the upstream pin selected by Ladybird.
    with tempfile.TemporaryDirectory(prefix=".skia-build-", dir=cache) as scratch:
        scratch = Path(scratch)
        with tarfile.open(skia_archive, "r:gz") as archive:
            archive.extractall(scratch, filter="data")
        source = scratch / f"skia-{SKIA_PIN}"
        subprocess.run(["dpkg-deb", "-x", str(deb_archive), str(scratch / "headers")],
                       check=True)
        headers = scratch / "headers/usr/lib/llvm-22/include/c++/v1"
        config = headers / "__config_site"
        # A deliberately restricted native libc++ header profile: no
        # threads, localization, filesystem, OS entropy or wall-clock.
        # The upstream headers are otherwise unchanged, and no libc++ .a/.so
        # is linked. The selected Skia TUs need only inline header facilities.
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
                 "-isystem", str(root / "tools/ladybird/cabi/include"), "-I" + str(source),
                 "-DSK_BUILD_FOR_R9=1", "-DNDEBUG", "-DSKIA_IMPLEMENTATION=1",
                 "-DSKCMS_DISABLE_HSW", "-DSKCMS_DISABLE_SKX", "-std=c++20",
                 # libc++ explicitly documents this user customization.
                 # The native profile lacks a complete variadic diagnostic
                 # runtime; retain the fatal abort rather than link one.
                 "-D_LIBCPP_VERBOSE_ABORT(...)=__builtin_abort()",
                 "-fno-exceptions", "-fno-rtti", "-fno-stack-protector",
                 "-fPIC", "-fvisibility=hidden", "-fvisibility-inlines-hidden",
                 "-ffp-contract=off", "-O2", "-ffunction-sections", "-fdata-sections", "-Werror"]
        # Source closure selected from the actual pinned GN raster-only
        # target. No SkCanvas/SkSurface, GPU, font, native thread pool or OS-file port.
        files = ["src/core/SkRasterPipeline.cpp", "src/core/SkOpts.cpp",
                 "src/base/SkArenaAlloc.cpp", "src/base/SkMalloc.cpp",
                 "src/base/SkSafeMath.cpp", "src/base/SkContainers.cpp",
                 "src/base/SkLog.cpp", "src/base/SkDebug.cpp",
                 "src/core/SkImageInfo.cpp", "src/base/SkSemaphore.cpp", "src/core/SkExecutor.cpp",
                 "modules/skcms/skcms.cc",
                 "modules/skcms/src/skcms_TransformBaseline.cc",
                 "src/ports/SkMemory_malloc.cpp", "src/ports/SkLog_stdio.cpp"]
        objects = []
        for i, file in enumerate([source / name for name in files] + [here / "skia-raster-probe.cpp",
                                                                   here / "skia-executor-probe.cpp"]):
            obj = scratch / f"{i}-{file.name}.o"
            subprocess.run(cxx + flags + ["-c", str(file), "-o", str(obj)], check=True)
            objects.append(str(obj))
        tmp = output.with_suffix(".tmp")
        tmp.unlink(missing_ok=True)
        subprocess.run(["ar", "rcsD", str(tmp)] + objects, check=True)
        symbols = subprocess.check_output(["nm", "-C", str(tmp)], text=True)
        for symbol in ("SkRasterPipeline::run(", "SkRasterPipeline::appendConstantColor(",
                       "SkRasterPipeline::appendLoadDst(", "SkRasterPipeline::appendStore(",
                       "SkOpts::start_pipeline_lowp", "r9_skia_raster_render",
                       "SkSemaphore::try_wait()", "SkExecutor::GetDefault()",
                       "r9_skia_executor_check", "r9_skia_unsupported_runtime"):
            if symbol not in symbols:
                raise ValueError(f"missing actual Skia symbol: {symbol}")
        tmp.replace(output)
        print("actual pinned Skia CPU raster pipeline + native libc++ inline headers compiled")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--compiler", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--ladybird-source", type=Path, required=True)
    args = parser.parse_args()
    build(args.compiler, args.output.resolve(), args.ladybird_source.resolve())
