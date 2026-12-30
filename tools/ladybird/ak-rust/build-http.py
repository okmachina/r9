#!/usr/bin/env python3
"""Build the pinned upstream LibHTTP C++ core + Header/HeaderList guest.

Compiles the vendored, byte-identical LibHTTP TUs
(tools/ladybird/ladybird/Libraries/LibHTTP: HTTP.cpp, Method.cpp,
StructuredFields.cpp, Header.cpp, HeaderList.cpp; #193/#250) plus the
AK closure they need, and links them against the mixed native-std
archive from ak-rust/build.sh, which contains the genuine
libhttp_rust crate (#204). Header/HeaderList call upstream
FFI::http_* through the real cbindgen LibHTTP/RustFFI.h extracted
from that exact Cargo build; Header::isomorphic_encode calls the
pinned LibTextCodec C++ wrappers (#257) over genuine
libtextcodec_rust. Header.cpp's IPC encode/decode specializations
link the genuine LibIPC Encoder/Decoder data wire from the
pinned submodule checkout, exactly as the stdipc guest
(build-ipc.py, #216) compiles it: codec compatibility only, no
transport, connection or descriptor passing (r9 IPC is 9P). No upstream
header rule, FFI declaration or IPC codec is hand-written. The r9-side
client fetch and strict framing (#251) use the actual upstream method,
status and Header wrappers over native /net files, not a socket shim.
The labelled tests and established AK/libcore/libthreading shims are
r9 code.
"""
from pathlib import Path
from urllib.parse import unquote, urlparse
import argparse
import filecmp
import json
import shutil
import subprocess
from source_pin import checked_source

root = Path(__file__).resolve().parents[3]
here = root / "tools/ladybird"
parser = argparse.ArgumentParser(description=__doc__)
for name in ("mixed-archive", "mixed-generated", "native-build-json", "cxx-cache", "ak-headers", "output"):
    parser.add_argument("--" + name, type=Path, required=True)
args = parser.parse_args()
checked_source(root)


def require_file(path, stage):
    if not path.is_file():
        parser.error(f"missing {path}; run {stage} in this checkout first")
    return path.resolve()


archive = require_file(args.mixed_archive, "tools/rust-std/build-probe.sh")
mixed_generated = args.mixed_generated.resolve()
rust_ffi = require_file(mixed_generated / "LibHTTP/RustFFI.h", "tools/rust-std/build-probe.sh")
assert "cbindgen:0.29.2" in rust_ffi.read_text().replace(" ", ""), "LibHTTP/RustFFI.h is not genuine cbindgen output"
for symbol in ("http_is_token", "http_is_header_value", "http_normalize_header_value",
               "http_is_forbidden_request_header", "http_is_forbidden_response_header_name",
               "http_get_decode_and_split_header_value", "http_extract_header_values",
               "http_convert_header_names_to_a_sorted_lowercase_set",
               "http_parse_single_range_header_value", "http_header_list_sort_and_combine",
               "http_header_list_extract_header_list_values", "http_header_list_extract_length",
               "http_header_list_extract_content_range_values"):
    assert symbol in rust_ffi.read_text(), f"genuine {symbol} declaration missing"
textcodec_ffi = require_file(mixed_generated / "RustFFI.h", "tools/rust-std/build-probe.sh")
assert "cbindgen:0.29.2" in textcodec_ffi.read_text().replace(" ", ""), "LibTextCodec RustFFI.h is not genuine cbindgen output"
cxx_cache = require_file(args.cxx_cache, "tools/ladybird/build-hello.sh")
ak_headers = args.ak_headers.resolve()
if not ak_headers.is_dir():
    parser.error(f"missing {ak_headers}; run tools/ladybird/build-hello.sh first")
export_h = require_file(ak_headers / "LibTextCodec/Export.h", "tools/ladybird/build-hello.sh")
assert "TEXTCODEC_API" in export_h.read_text(), "generated LibTextCodec/Export.h lacks TEXTCODEC_API"
output = args.output.resolve()
cache = output.parent
out = cache / "http"
generated = out / "generated"
objects = out / "obj"
for directory in [generated / "LibIPC", generated / "LibURL", objects]:
    directory.mkdir(parents=True, exist_ok=True)

# The exact std build already verified the pinned submodule checkout and
# generated the real upstream Rust URL ABI header with cbindgen.
# Locate that verified source tree the same way build-ipc.py does;
# the LibIPC Encoder/Decoder closure is compiled from it, never
# copied or reimplemented.
native_build = require_file(args.native_build_json, "tools/rust-std/build-probe.sh")
builds = [
    item for line in native_build.read_text().splitlines()
    if (item := json.loads(line)).get("reason") == "build-script-executed"
    and "liburl_rust" in item.get("package_id", "")
]
assert len(builds) == 1, "exact LibURL build required; rerun tools/rust-std/build-probe.sh"
build = builds[0]
rust_url = Path(unquote(urlparse(build["package_id"].removeprefix("path+").split("#")[0]).path))
source = rust_url.parents[2]
assert source.parent == cache and source.name.startswith("ladybird-") and len(source.name.split("-")[1]) == 40
assert rust_url == source / "Libraries/LibURL/Rust"
shutil.copyfile(require_file(Path(build["out_dir"]) / "RustFFI.h", "tools/rust-std/build-probe.sh"), generated / "LibURL/RustFFI.h")

# Every vendored LibHTTP/LibTextCodec file this guest compiles must be
# byte-identical to the pinned submodule checkout.
for relative in [
    "Libraries/LibHTTP/Forward.h", "Libraries/LibHTTP/HTTP.h", "Libraries/LibHTTP/HTTP.cpp",
    "Libraries/LibHTTP/Method.h", "Libraries/LibHTTP/Method.cpp", "Libraries/LibHTTP/Status.h",
    "Libraries/LibHTTP/StructuredFields.h", "Libraries/LibHTTP/StructuredFields.cpp",
    "Libraries/LibHTTP/Header.h", "Libraries/LibHTTP/Header.cpp",
    "Libraries/LibHTTP/HeaderList.h", "Libraries/LibHTTP/HeaderList.cpp",
    "Libraries/LibHTTP/RustInterop.h",
    "Libraries/LibTextCodec/Forward.h", "Libraries/LibTextCodec/Decoder.h",
    "Libraries/LibTextCodec/Decoder.cpp", "Libraries/LibTextCodec/Encoder.h",
    "Libraries/LibTextCodec/Encoder.cpp",
]:
    vendored = here / "ladybird" / relative
    assert filecmp.cmp(vendored, source / relative, shallow=False), relative

# No second message type, no socket definitions. The upstream
# MessageBuffer already uses a forward-declared Transport by
# reference. For this isolated data-wire build, remove only the
# unnecessary include that drags in unavailable sockets, and supply
# the actual time header that the transitive include supplied. Keep
# all Encoder/Decoder algorithms. (Same recorded step as
# build-ipc.py; no transport or poster method is defined, so calling
# one fails linkage. Every retained MessageBuffer method is
# byte-identical.)
message = source / "Libraries/LibIPC/Message.h"
header = message.read_text()
assert header.count("#include <LibIPC/Transport.h>\n") == 1
assert header.count("#include <AK/StringView.h>\n") == 1
header = header.replace("#include <LibIPC/Transport.h>\n", "")
header = header.replace("#include <AK/StringView.h>\n", "#include <AK/StringView.h>\n#include <AK/Time.h>\n")
(generated / "LibIPC/Message.h").write_text(header)
wire = (source / "Libraries/LibIPC/Message.cpp").read_text()
assert wire.count("#include <LibIPC/ThreadSafeMessagePoster.h>\n") == 1
boundary = "ErrorOr<void> MessageBuffer::transfer_message(Transport& transport)"
assert wire.count(boundary) == 1
assert wire.index("Message::Message() = default;") > wire.index(boundary)
wire = wire[:wire.index(boundary)].replace("#include <LibIPC/ThreadSafeMessagePoster.h>\n", "") + "}\n"
(out / "MessageWire.cpp").write_text(wire)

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
    mixed_generated, generated, here / "libcore_shim", here / "libthreading_shim", ak_headers,
    source, source / "Libraries", here / "include", here / "cabi/include",
    here / "third-party", here / "third-party/simdutf", here / "third-party/zmij", here / "ladybird", here / "ladybird/Libraries",
]:
    flags.extend(["-I" + str(include)])

sources = [
    here / "ak-rust/http-probe.cpp",
    here / "ak-rust/http-net.cpp",
    here / "ak-rust/http-net-probe.cpp",
    here / "ladybird/Libraries/LibHTTP/HTTP.cpp",
    here / "ladybird/Libraries/LibHTTP/Method.cpp",
    here / "ladybird/Libraries/LibHTTP/StructuredFields.cpp",
    here / "ladybird/Libraries/LibHTTP/Header.cpp",
    here / "ladybird/Libraries/LibHTTP/HeaderList.cpp",
    here / "ladybird/Libraries/LibTextCodec/Decoder.cpp",
    here / "ladybird/Libraries/LibTextCodec/Encoder.cpp",
    out / "MessageWire.cpp",
    source / "Libraries/LibIPC/Encoder.cpp", source / "Libraries/LibIPC/Decoder.cpp",
    source / "Libraries/LibIPC/Attachment.cpp", source / "AK/MemoryStream.cpp",
    source / "AK/Stream.cpp",
    here / "libcore_shim/libcore_shim.cpp",
    # AK Format.cpp uses the established single-thread pthread surface
    # for diagnostics; reuse it, never define a parallel shim.
    here / "libthreading_shim/libthreading_shim.cpp",
    here / "ak_shim.cpp", here / "ak_fly_shim.cpp", here / "cxx_runtime.cpp",
]
sources.extend(here / f"ladybird/AK/{name}.cpp" for name in [
    "Base64", "Error", "kmalloc", "String", "StringBase", "StringBuilder", "ByteString",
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
# these are what upstream Header.cpp/HeaderList.cpp/HTTP.cpp call.
# No hand-written replacement.
for symbol in ("http_is_token", "http_is_header_value", "http_normalize_header_value",
               "http_is_forbidden_request_header", "http_is_forbidden_response_header_name",
               "http_get_decode_and_split_header_value", "http_extract_header_values",
               "http_convert_header_names_to_a_sorted_lowercase_set",
               "http_parse_single_range_header_value", "http_header_list_sort_and_combine",
               "http_header_list_extract_header_list_values", "http_header_list_extract_length",
               "http_header_list_extract_content_range_values"):
    defs = [
        line for line in symbols.splitlines()
        if line.split()[-1:] == [symbol] and " UND " not in line
    ]
    assert len(defs) == 1, f"{symbol} definitions: {defs}"
# The native bridge is part of r9-cabi, not a transport socket ABI.
for symbol in ("r9_http_valid_host", "r9_http_dial", "r9_http_read",
               "r9_http_write", "r9_http_close"):
    defs = [line for line in symbols.splitlines()
            if line.split()[-1:] == [symbol] and " UND " not in line]
    assert len(defs) == 1, f"{symbol} definitions: {defs}"
demangled = subprocess.check_output(["nm", "-C", str(temporary)], text=True)
# StructuredFields::parse<T> inlines at -O2, so it has no symbol to
# require; its behaviour is asserted in the guest instead.
for symbol in ("HTTP::is_token(", "HTTP::collect_an_http_quoted_string(",
               "HTTP::normalize_method(", "HTTP::is_forbidden_method(",
               "HTTP::is_method(", "HTTP::is_header_name(", "HTTP::is_header_value(",
               "HTTP::normalize_header_value(", "HTTP::is_forbidden_request_header(",
               "HTTP::is_forbidden_response_header_name(", "HTTP::parse_single_range_header_value(",
               "HTTP::Header::isomorphic_encode(", "HTTP::Header::extract_header_values(",
               "HTTP::HeaderList::append(", "HTTP::HeaderList::get(", "HTTP::HeaderList::set(",
               "HTTP::HeaderList::combine(", "HTTP::HeaderList::sort_and_combine(",
               "HTTP::HeaderList::extract_length(", "HTTP::HeaderList::extract_header_list_values(",
               "TextCodec::isomorphic_encode(", "IPC::encode<HTTP::Header>",
               "IPC::decode<HTTP::Header>", "IPC::Decoder::decode_size("):
    assert symbol in demangled, f"genuine LibHTTP/LibIPC symbol missing: {symbol}"
# Codec compatibility only: no LibIPC transport/connection may appear
# in this guest (r9 IPC is 9P), and the cpp feature's libcrypto_rust
# declarations stay uncalled: no OpenSSL/EVP/SQLite surface (#186/#198).
assert "IPC::Transport::" not in demangled and "IPC::Connection::" not in demangled
symbol_names = [line.split()[-1] for line in symbols.splitlines() if line.split()]
for forbidden in ("EVP_", "OPENSSL_", "RAND_", "CRYPTO_", "sqlite3_"):
    assert not any(name.startswith(forbidden) for name in symbol_names), \
        f"unexpected crypto/SQLite symbol: {forbidden}"
temporary.replace(output)
print("actual upstream LibHTTP C++ core and Header/HeaderList guest: ET_EXEC AArch64")
