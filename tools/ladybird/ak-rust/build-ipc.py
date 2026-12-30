#!/usr/bin/env python3
"""Build the pinned upstream LibIPC data-wire guest, with no transport."""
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
for name in ("cabi", "native-build-json", "cxx-cache", "ak-headers", "output"):
    parser.add_argument("--" + name, type=Path, required=True)
args = parser.parse_args()
checked_source(root)

def require_file(path, stage):
    if not path.is_file():
        parser.error(f"missing {path}; run {stage} in this checkout first")
    return path.resolve()

archive = require_file(args.cabi, "cargo xtask dist --arch aarch64")
native_build = require_file(args.native_build_json, "tools/rust-std/build-probe.sh")
cxx_cache = require_file(args.cxx_cache, "tools/ladybird/build-hello.sh")
ak_headers = args.ak_headers.resolve()
if not ak_headers.is_dir():
    parser.error(f"missing {ak_headers}; run tools/ladybird/build-hello.sh first")
output = args.output.resolve()
cache = output.parent
out = cache / "ipc"
generated = out / "generated"
objects = out / "obj"
for directory in [generated / "LibIPC", generated / "LibURL", objects]:
    directory.mkdir(parents=True, exist_ok=True)

# The exact std build already verified the pinned submodule checkout and
# generated the real upstream Rust URL ABI header with cbindgen.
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

# No second URL type, no socket definitions. The upstream MessageBuffer
# already uses a forward-declared Transport by reference. For this
# isolated data-wire build, remove only the unnecessary include that
# drags in unavailable sockets, and supply the actual time header that
# the transitive include supplied. Keep all Encoder/Decoder algorithms.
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
# No transport or poster method is defined in this build; calling one
# fails linkage. Every retained MessageBuffer method is byte-identical.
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
    generated, here / "libcore_shim", here / "libthreading_shim", ak_headers,
    source, source / "Libraries", here / "include", here / "cabi/include",
    here / "third-party", here / "third-party/simdutf", here / "third-party/zmij", here / "ladybird", here / "ladybird/Libraries",
]:
    flags.extend(["-I" + str(include)])

# The ordinary CMake build ran the pinned compile_ipc Python generator
# with its original inputs. Verify those vendored sources against the
# pinned submodule checkout, then compile its genuine generated TUs.
for relative in [
    "Meta/Generators/generate_ipc_definitions.py",
    "Meta/Utils/lexer.py", "Meta/Utils/utils.py",
    "Libraries/LibGfx/Color.cpp",
    "Libraries/LibGfx/Point.ipc", "Libraries/LibGfx/Rect.ipc",
    "Libraries/LibGfx/Size.ipc",
    "Libraries/LibWebCommon/PixelUnits.h",
    "Libraries/LibWebCommon/PixelUnits.cpp",
    "Libraries/LibWebCommon/PixelUnits.ipc",
]:
    vendored = here / "ladybird" / relative
    assert filecmp.cmp(vendored, source / relative, shallow=False), relative
geometry_codecs = [
    require_file(ak_headers / f"LibGfx/{name}Codecs.cpp", "tools/ladybird/build-hello.sh")
    for name in ("Point", "Rect", "Size")
]

pixel_codecs = require_file(
    ak_headers / "LibWebCommon/PixelUnitsCodecs.cpp", "tools/ladybird/build-hello.sh"
)

sources = [
    here / "ak-rust/ipc-probe.cpp", out / "MessageWire.cpp",
    here / "ladybird/Libraries/LibGfx/Color.cpp", *geometry_codecs,
    here / "ladybird/Libraries/LibWebCommon/PixelUnits.cpp", pixel_codecs,
    source / "Libraries/LibIPC/Encoder.cpp", source / "Libraries/LibIPC/Decoder.cpp",
    source / "Libraries/LibIPC/Attachment.cpp", source / "AK/MemoryStream.cpp",
    source / "AK/Stream.cpp", here / "libcore_shim/libcore_shim.cpp",
    # Main's AK Format.cpp uses the established single-thread pthread
    # surface for diagnostics; reuse it, never define a parallel shim.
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
symbols = subprocess.check_output(["nm", "-C", str(temporary)], text=True)
for symbol in ("IPC::Encoder::encode_size(", "IPC::Decoder::decode_size(",
               "IPC::MessageBuffer::append_data(", "IPC::MessageHeader::read(",
               "Core::System::close(", "Gfx::Color::from_string(",
               "Gfx::Color::relative_luminance(", "IPC::encode<Gfx::Color>",
               "IPC::decode<Gfx::Point<int>", "IPC::decode<Gfx::Size<int>",
               "IPC::decode<Gfx::Rect<int>", "IPC::decode<Gfx::Point<Web::CSSPixels>",
               "IPC::decode<Gfx::Point<AK::DistinctNumeric<int, Web::__DevicePixels_tag",
               "IPC::decode<Gfx::Size<AK::DistinctNumeric<int, Web::__DevicePixels_tag",
               "IPC::decode<Gfx::Rect<AK::DistinctNumeric<int, Web::__DevicePixels_tag"):
    assert symbol in symbols, f"genuine wire symbol missing: {symbol}"
# This data-wire fixture must not accidentally pull in a Connection,
# platform transport or Rust URL parser replacement.
assert "IPC::Transport::" not in symbols and "IPC::Connection::" not in symbols
assert "rust_url_basic_parse" not in symbols
temporary.replace(output)
print("actual upstream LibIPC C++ data-wire guest: ET_EXEC AArch64")
