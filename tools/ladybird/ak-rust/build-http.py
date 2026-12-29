#!/usr/bin/env python3
"""Build the pinned upstream LibHTTP C++ core guest (#193).

Compiles the vendored, byte-identical LibHTTP core TUs
(tools/ladybird/upstream/LibHTTP: HTTP.cpp, Method.cpp,
StructuredFields.cpp) plus the AK closure they need, and links them
against the mixed native-std archive from ak-rust/build.sh, which
contains the genuine libhttp_rust crate (#204). HTTP::is_token calls
upstream FFI::http_is_token through the real cbindgen
LibHTTP/RustFFI.h extracted from that exact Cargo build. No HTTP
logic, token check or FFI declaration is hand-written here; the only
r9 code is the labelled fixture (http-probe.cpp) and the established
AK/libcore/libthreading shims. Header.cpp/HeaderList.cpp are not
linked: they need the LibTextCodec C++ closure (#250). No transport:
client fetch over Plan 9 /net files is #251.
"""
from pathlib import Path
import argparse
import subprocess

root = Path(__file__).resolve().parents[3]
here = root / "tools/ladybird"
parser = argparse.ArgumentParser(description=__doc__)
for name in ("mixed-archive", "mixed-generated", "cxx-cache", "ak-headers", "output"):
    parser.add_argument("--" + name, type=Path, required=True)
args = parser.parse_args()


def require_file(path, stage):
    if not path.is_file():
        parser.error(f"missing {path}; run {stage} in this checkout first")
    return path.resolve()


archive = require_file(args.mixed_archive, "tools/rust-std/build-probe.sh")
mixed_generated = args.mixed_generated.resolve()
rust_ffi = require_file(mixed_generated / "LibHTTP/RustFFI.h", "tools/rust-std/build-probe.sh")
assert "cbindgen:0.29.2" in rust_ffi.read_text().replace(" ", ""), "LibHTTP/RustFFI.h is not genuine cbindgen output"
assert "http_is_token" in rust_ffi.read_text(), "genuine http_is_token declaration missing"
cxx_cache = require_file(args.cxx_cache, "tools/ladybird/build-hello.sh")
ak_headers = args.ak_headers.resolve()
if not ak_headers.is_dir():
    parser.error(f"missing {ak_headers}; run tools/ladybird/build-hello.sh first")
output = args.output.resolve()
objects = output.parent / "http" / "obj"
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
    here / "upstream/simdutf", here / "upstream/zmij", here / "upstream",
]:
    flags.extend(["-I" + str(include)])

sources = [
    here / "ak-rust/http-probe.cpp",
    here / "upstream/LibHTTP/HTTP.cpp",
    here / "upstream/LibHTTP/Method.cpp",
    here / "upstream/LibHTTP/StructuredFields.cpp",
    here / "libcore_shim/libcore_shim.cpp",
    # AK Format.cpp uses the established single-thread pthread surface
    # for diagnostics; reuse it, never define a parallel shim.
    here / "libthreading_shim/libthreading_shim.cpp",
    here / "ak_shim.cpp", here / "ak_fly_shim.cpp", here / "cxx_runtime.cpp",
]
sources.extend(here / f"upstream/AK/{name}.cpp" for name in [
    "Base64", "Error", "kmalloc", "String", "StringBase", "StringBuilder", "ByteString",
    "ByteStringImpl", "StringView", "StringUtils", "Utf8View", "Utf16String",
    "Utf16StringData", "Utf16View", "Utf16StringBuilder", "Utf16FlyString",
    "Format", "LexicalPath", "ThreadID", "Time", "StringConversions",
])
sources.extend([here / "upstream/zmij/zmij.cc", here / "upstream/simdutf/simdutf.cpp"])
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
# The genuine Rust provider symbol, exactly once and defined: this is
# what upstream HTTP::is_token calls. No hand-written replacement.
token_defs = [
    line for line in symbols.splitlines()
    if line.split()[-1:] == ["http_is_token"] and " UND " not in line
]
assert len(token_defs) == 1, f"http_is_token definitions: {token_defs}"
demangled = subprocess.check_output(["nm", "-C", str(temporary)], text=True)
# StructuredFields::parse<T> inlines at -O2, so it has no symbol to
# require; its behaviour is asserted in the guest instead.
for symbol in ("HTTP::is_token(", "HTTP::collect_an_http_quoted_string(",
               "HTTP::normalize_method(", "HTTP::is_forbidden_method(",
               "HTTP::is_method("):
    assert symbol in demangled, f"genuine LibHTTP symbol missing: {symbol}"
# The cpp feature's libcrypto_rust declarations stay uncalled: no
# OpenSSL/EVP/SQLite surface may appear in this guest (#186/#198).
symbol_names = [line.split()[-1] for line in symbols.splitlines() if line.split()]
for forbidden in ("EVP_", "OPENSSL_", "RAND_", "CRYPTO_", "sqlite3_"):
    assert not any(name.startswith(forbidden) for name in symbol_names), \
        f"unexpected crypto/SQLite symbol: {forbidden}"
temporary.replace(output)
print("actual upstream LibHTTP C++ core guest: ET_EXEC AArch64")
