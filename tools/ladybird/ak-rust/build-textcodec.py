#!/usr/bin/env python3
"""Build the pinned upstream LibTextCodec C++ wrapper guest (#176).

Compiles the vendored, byte-identical LibTextCodec C++ TUs
(tools/ladybird/ladybird/Libraries/LibTextCodec: Decoder.cpp, Encoder.cpp)
plus the AK closure they need, and links them against the mixed
native-std archive from ak-rust/build.sh, which contains the
genuine libtextcodec_rust crate (#194). The wrappers call upstream
FFI::textcodec_rust_* through the real cbindgen RustFFI.h extracted
from that exact Cargo build (upstream Decoder.cpp/Encoder.cpp
include <RustFFI.h>); LibTextCodec/Export.h is the CMake
GenerateExportHeader product from tools/ladybird/CMakeLists.txt
(TEXTCODEC_API, as upstream ladybird_lib(LibTextCodec textcodec
EXPLICIT_SYMBOL_EXPORT) generates). No codec, label table, FFI
declaration or export header is hand-written here; the only r9 code
is the labelled fixture (textcodec-cpp-probe.cpp) and the
established AK/libcore/libthreading shims. This unblocks LibHTTP
Header/HeaderList (#250), which need isomorphic_encode.
"""
from pathlib import Path
import argparse
import subprocess
from source_pin import checked_source

root = Path(__file__).resolve().parents[3]
here = root / "tools/ladybird"
parser = argparse.ArgumentParser(description=__doc__)
for name in ("mixed-archive", "mixed-generated", "cxx-cache", "ak-headers", "output"):
    parser.add_argument("--" + name, type=Path, required=True)
args = parser.parse_args()
checked_source(root)


def require_file(path, stage):
    if not path.is_file():
        parser.error(f"missing {path}; run {stage} in this checkout first")
    return path.resolve()


archive = require_file(args.mixed_archive, "tools/rust-std/build-probe.sh")
mixed_generated = args.mixed_generated.resolve()
rust_ffi = require_file(mixed_generated / "RustFFI.h", "tools/rust-std/build-probe.sh")
assert "cbindgen:0.29.2" in rust_ffi.read_text().replace(" ", ""), "RustFFI.h is not genuine cbindgen output"
for symbol in ("textcodec_rust_get_standardized_encoding", "textcodec_rust_decode_to_utf8",
               "textcodec_rust_decode_to_utf16", "textcodec_rust_encode_from_utf8"):
    assert symbol in rust_ffi.read_text(), f"genuine {symbol} declaration missing"
cxx_cache = require_file(args.cxx_cache, "tools/ladybird/build-hello.sh")
ak_headers = args.ak_headers.resolve()
if not ak_headers.is_dir():
    parser.error(f"missing {ak_headers}; run tools/ladybird/build-hello.sh first")
export_h = require_file(ak_headers / "LibTextCodec/Export.h", "tools/ladybird/build-hello.sh")
assert "TEXTCODEC_API" in export_h.read_text(), "generated LibTextCodec/Export.h lacks TEXTCODEC_API"
output = args.output.resolve()
objects = output.parent / "textcodec" / "obj"
objects.mkdir(parents=True, exist_ok=True)

# Use the same compiler and generated AK headers as the real akhello
# CMake build, including locally selected newer clang versions.
compiler = next(
    line.split("=", 1)[1] for line in cxx_cache.read_text().splitlines()
    if line.startswith("R9_CLANG:") and "=" in line
)
cxx = [compiler, "--driver-mode=g++"]
resource = subprocess.check_output(cxx + ["-print-resource-dir"], text=True).strip()
flags = [
    "--target=aarch64-unknown-none", "-ffreestanding", "-fno-exceptions", "-frtti",
    "-fno-stack-protector", "-std=c++23", "-nostdinc", "-nostdinc++",
    "-isystem", resource + "/include",
    "-O2", "-ffunction-sections", "-fdata-sections", "-femulated-tls",
    "-Wall", "-Wextra", "-Werror", "-Wno-user-defined-literals", "-Wno-unknown-warning-option",
    "-DSIMDUTF_NO_THREADS=1",
]
for include in [
    mixed_generated, here / "libcore_shim", here / "libthreading_shim", ak_headers,
    here / "include", here / "cabi/include",
    here / "third-party", here / "third-party/simdutf", here / "third-party/zmij", here / "ladybird", here / "ladybird/Libraries",
]:
    flags.extend(["-I" + str(include)])

sources = [
    here / "ak-rust/textcodec-cpp-probe.cpp",
    here / "ladybird/Libraries/LibTextCodec/Decoder.cpp",
    here / "ladybird/Libraries/LibTextCodec/Encoder.cpp",
    here / "libcore_shim/libcore_shim.cpp",
    # AK Format.cpp uses the established single-thread pthread surface
    # for diagnostics; reuse it, never define a parallel shim.
    here / "libthreading_shim/libthreading_shim.cpp",
    here / "ak_shim.cpp", here / "ak_fly_shim.cpp", here / "cxx_runtime.cpp",
]
sources.extend(here / f"ladybird/AK/{name}.cpp" for name in [
    "Error", "kmalloc", "String", "StringBase", "StringBuilder", "ByteString",
    "ByteStringImpl", "StringView", "StringUtils", "Utf8View", "Utf16String",
    "Utf16StringData", "Utf16View", "Utf16StringBuilder", "Utf16FlyString",
    "Format", "LexicalPath", "ThreadID", "Time", "StringConversions",
])
sources.extend([here / "third-party/zmij/zmij.cc", here / "third-party/simdutf/simdutf.cpp"])
compiled = []
for i, filename in enumerate(sources):
    obj = objects / f"{i}-{filename.name}.o"
    extra = ["-w"] if filename.name in {"zmij.cc", "simdutf.cpp"} else []
    subprocess.run(cxx + flags + extra + ["-c", str(filename), "-o", str(obj)], check=True)
    compiled.append(str(obj))
temporary = output.with_name(output.name + ".tmp")
subprocess.run(cxx + [
    "--target=aarch64-unknown-none", "-nostdlib", "-static", "-fuse-ld=lld",
    "-Wl,-m,aarch64elf", "-Wl,-zmax-page-size=4096", "-Wl,--gc-sections",
    "-Wl,-u,_start", "-Wl,--strip-debug", "-T" + str(root / "user/lib/user.ld"),
] + compiled + [str(archive), "-o", str(temporary)], check=True)
headers = subprocess.check_output(["readelf", "-h", "-l", str(temporary)], text=True)
assert "EXEC" in headers and "AArch64" in headers and "LOAD" in headers
symbols = subprocess.check_output(["readelf", "-sW", str(temporary)], text=True)
# The genuine Rust provider symbols, exactly once each and defined:
# these are what upstream Decoder.cpp/Encoder.cpp call. No
# hand-written replacement.
for symbol in ("textcodec_rust_get_standardized_encoding", "textcodec_rust_decode_to_utf8",
               "textcodec_rust_decode_to_utf16", "textcodec_rust_encode_from_utf8"):
    defs = [
        line for line in symbols.splitlines()
        if line.split()[-1:] == [symbol] and " UND " not in line
    ]
    assert len(defs) == 1, f"{symbol} definitions: {defs}"
demangled = subprocess.check_output(["nm", "-C", str(temporary)], text=True)
for symbol in ("TextCodec::decoder_for(", "TextCodec::encoder_for(",
               "TextCodec::Decoder::to_utf8(", "TextCodec::Decoder::to_utf16(",
               "TextCodec::Encoder::process(", "TextCodec::isomorphic_encode(",
               "TextCodec::isomorphic_decode(", "TextCodec::decode_to_utf8("):
    assert symbol in demangled, f"genuine LibTextCodec symbol missing: {symbol}"
temporary.replace(output)
print("actual upstream LibTextCodec C++ wrapper guest: ET_EXEC AArch64")
