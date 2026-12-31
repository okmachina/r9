#!/usr/bin/env python3
"""Build actual PNGWriter + generated PNG-only LibGfx FFI over native std."""
from pathlib import Path
import argparse
import filecmp
import subprocess
from source_pin import checked_source

root = Path(__file__).resolve().parents[3]
here = root / "tools/ladybird"
parser = argparse.ArgumentParser(description=__doc__)
for name in ("mixed-archive", "mixed-generated", "source", "cxx-cache", "ak-headers", "output"):
    parser.add_argument("--" + name, type=Path, required=True)
args = parser.parse_args()
checked_source(root)

def require(path):
    if not path.is_file():
        parser.error(f"missing {path}")
    return path.resolve()

archive = require(args.mixed_archive)
source = args.source.resolve()
generated = args.mixed_generated.resolve()
ak_headers = args.ak_headers.resolve()
rust_ffi = require(generated / "LibGfx/RustFFI.h").read_text()
assert "cbindgen:0.29.2" in rust_ffi.replace(" ", "")
assert "PNGEncodeOptions" in rust_ffi and "png_rust_encode" in rust_ffi
for relative in ["LibGfx/ImageFormats/PNGWriter.cpp", "LibGfx/ImageFormats/PNGWriter.h",
                 "LibMediaCodecs/Color/CodingIndependentCodePoints.cpp", "LibMediaCodecs/Color/CodingIndependentCodePoints.h",
                 "LibGfx/RasterizerData.cpp", "LibGfx/RasterizerData.h"]:
    assert filecmp.cmp(here / "ladybird/Libraries" / relative, source / "Libraries" / relative, shallow=False), relative
output = args.output.resolve()
objects = output.parent / "gfx" / "obj"
objects.mkdir(parents=True, exist_ok=True)
compiler = next(line.split("=", 1)[1] for line in require(args.cxx_cache).read_text().splitlines()
                if line.startswith("R9_CLANG:") and "=" in line)
cxx = [compiler, "--driver-mode=g++"]
resource = subprocess.check_output(cxx + ["-print-resource-dir"], text=True).strip()
flags = ["--target=aarch64-unknown-none", "-ffreestanding", "-fno-exceptions", "-frtti", "-fno-stack-protector",
         "-std=c++23", "-nostdinc", "-nostdinc++", "-isystem", resource + "/include", "-O2",
         "-ffunction-sections", "-fdata-sections", "-femulated-tls", "-Wall", "-Wextra", "-Werror",
         "-Wno-user-defined-literals", "-Wno-unknown-warning-option", "-DSIMDUTF_NO_THREADS=1"]
for path in [generated, here / "libcore_shim", here / "libthreading_shim", ak_headers,
             here / "include", here / "cabi/include", here / "third-party", here / "third-party/simdutf", here / "third-party/zmij",
             here / "ladybird", here / "ladybird/Libraries", source, source / "Libraries"]:
    flags.append("-I" + str(path))
sources = [here / "ak-rust/gfx-probe.cpp", here / "ladybird/Libraries/LibGfx/ImageFormats/PNGWriter.cpp",
           here / "ladybird/Libraries/LibGfx/Bitmap.cpp", here / "ladybird/Libraries/LibGfx/Point.cpp", here / "ladybird/Libraries/LibGfx/Rect.cpp",
           here / "ladybird/Libraries/LibGfx/Size.cpp", here / "ladybird/Libraries/LibGfx/RasterizerData.cpp", here / "ladybird/Libraries/LibCore/AnonymousBuffer.cpp", here / "ladybird/Libraries/LibCore/Handle.cpp",
           here / "libcore_shim/libcore_shim.cpp", here / "libthreading_shim/libthreading_shim.cpp",
           here / "ak_shim.cpp", here / "ak_fly_shim.cpp", here / "cxx_runtime.cpp",
           here / "ak-rust/css-string-ffi.cpp"]
sources.extend(here / f"ladybird/AK/{name}.cpp" for name in ["Error", "kmalloc", "String", "StringBase",
    "StringBuilder", "ByteString", "ByteStringImpl", "StringView", "StringUtils", "Utf8View", "Utf16String",
    "Utf16StringData", "Utf16View", "Utf16StringBuilder", "Utf16FlyString", "Format", "LexicalPath", "ThreadID", "Time", "StringConversions"])
sources.extend([here / "third-party/zmij/zmij.cc", here / "third-party/simdutf/simdutf.cpp"])
# Real native Skia objects use the separately pinned libc++ header profile.
# Only the native rendering and runtime probes' C ABI crosses into AK.
skia = output.parent / "skia" / "raster.a"
subprocess.run(["python3", str(here / "ak-rust/build-skia.py"),
                "--compiler", compiler, "--output", str(skia),
                "--ladybird-source", str(source)], check=True)
compiled = []
for i, path in enumerate(sources):
    obj = objects / f"{i}-{path.name}.o"
    extra = ["-w"] if path.name in {"zmij.cc", "simdutf.cpp"} else []
    if path.name == "ak_shim.cpp":
        extra.append("-DR9_NATIVE_LLVM_PRINTF=1")
    subprocess.run(cxx + flags + extra + ["-c", str(path), "-o", str(obj)], check=True)
    compiled.append(str(obj))
temporary = output.with_name(output.name + ".tmp")
subprocess.run(cxx + ["--target=aarch64-unknown-none", "-nostdlib", "-static", "-fuse-ld=lld", "-Wl,-m,aarch64elf",
    "-Wl,-zmax-page-size=4096", "-Wl,--gc-sections", "-Wl,-u,_start", "-Wl,--strip-debug", "-T" + str(root / "user/lib/user.ld")]
    + compiled + [str(skia.with_name("harfbuzz.a")), str(skia), str(archive), "-o", str(temporary)], check=True)
headers = subprocess.check_output(["readelf", "-h", "-l", str(temporary)], text=True)
assert "EXEC" in headers and "AArch64" in headers and "LOAD" in headers
assert "NEEDED" not in subprocess.check_output(["readelf", "-d", str(temporary)], text=True)
symbols = subprocess.check_output(["nm", "-C", str(temporary)], text=True)
# Private generic Rust replay helpers may be inlined or eliminated in the final link.
# Require the stable C ABI replay fixtures below; guest runtime verifies actual pinned
# LibCompositing replay, rejection without writes, and independently decoded pixels.
for symbol in ("Gfx::PNGWriter::encode(", "Gfx::Bitmap::create_wrapper(", "png_rust_encode", "r9_png_check_readback", "SkRasterPipeline::run(",
               "SkRasterPipeline::appendLoadDst(", "r9_skia_raster_render", "r9_skia_png_check_readback",
               "r9_skia_executor_check", "r9_skia_unsupported_runtime",
               "SkExecutor::GetDefault()", "SkSemaphore::try_wait()", "SkSL::stod(",
               "SkSL::stoi(", "skstd::to_string(", "r9_skia_sksl_numeric_check",
               "SkSurfaces::WrapPixels(", "SkCanvas::drawRect(", "SkSurface::peekPixels(",
               "r9_skia_canvas_render", "r9_actual_replay_fixture", "r9_actual_replay_reject_fixture",
               "r9_cpu_canvas_finish", "vfprintf", "vsnprintf",
               "r9_actual_font_unpack", "r9_css_parse_probe", "libweb_css_parser::css::parser::syntax_parser::parse_shared_stylesheet", "r9_actual_font_raster", "r9_font_raster_fixture",
               "r9_font_raster_png_check", "hb_font_draw_glyph", "SkCanvas::drawPath(", "r9_actual_harfbuzz_shape", "hb_shape", "hb_ot_font_set_funcs", "hb_blob_create_or_fail"):
    assert symbol in symbols, f"genuine graphics symbol missing: {symbol}"
assert sum(line.split()[-1:] == ["close"] and " U " not in line for line in symbols.splitlines()) == 1
assert "IPC::Transport::" not in symbols and "IPC::Connection::" not in symbols
assert "hb_blob_create_from_file" not in symbols, "unsupported host file API retained"
temporary.replace(output)
print("actual upstream C++ PNGWriter + generated FFI: ET_EXEC AArch64")
server_obj = objects / "fontsrv-main.o"
subprocess.run(cxx + flags + ["-c", str(here / "ak-rust/fontsrv-main.cpp"), "-o", str(server_obj)], check=True)
server = output.with_name("fontsrv")
server_tmp = server.with_name("fontsrv.tmp")
# Exclude gfx-probe.cpp (it defines the separate client entry). The
# linker prunes all unused fixture TUs, preserving only true engines.
subprocess.run(cxx + ["--target=aarch64-unknown-none", "-nostdlib", "-static", "-fuse-ld=lld", "-Wl,-m,aarch64elf",
    "-Wl,-zmax-page-size=4096", "-Wl,--gc-sections", "-Wl,-u,_start", "-Wl,--strip-debug", "-T" + str(root / "user/lib/user.ld")]
    + [str(server_obj)] + compiled[1:] + [str(skia.with_name("harfbuzz.a")), str(skia), str(archive), "-o", str(server_tmp)], check=True)
headers = subprocess.check_output(["readelf", "-h", "-l", str(server_tmp)], text=True)
assert "EXEC" in headers and "AArch64" in headers and "LOAD" in headers
assert "NEEDED" not in subprocess.check_output(["readelf", "-d", str(server_tmp)], text=True)
symbols = subprocess.check_output(["nm", "-C", str(server_tmp)], text=True)
for symbol in ("r9_fontsrv_main", "ladybird_gfx_process_next_font_id", "font_rust_unref", "ladybird_gfx_rasterizer_data_destroy", "r9_classic_subfont", "r9_classic_face_info", "hb_font_draw_glyph", "SkCanvas::drawPath(", "jetstream_9p::core::decode_tframe"):
    assert symbol in symbols, f"missing native fontsrv symbol: {symbol}"
assert "IPC::Transport::" not in symbols and "IPC::Connection::" not in symbols
server_tmp.replace(server)
print("native installed fontsrv JetStream 9P service: ET_EXEC AArch64")
