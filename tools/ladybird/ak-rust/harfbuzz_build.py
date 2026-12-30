"""Build the pinned HarfBuzz OpenType library for the actual native r9 guest.

This is intentionally a memory-blob/single-thread profile, not a POSIX font
service or system-library fallback. Use exact original source and test fonts.
"""
import hashlib
import json
import subprocess
import tarfile
from pathlib import Path

VERSION = "10.2.0"
VCPKG_BASELINE = "50148a28eff131ab790ec49383ac5d27ebb2ea59"
# Original vcpkg port at the baseline, git tree 3d1a67e6f25f5a73ebcb436e7b78710a29d40072,
# portfile blob 9aea693fe8f4da4d08605e8873e8e0289e3e649b.
SOURCE_SHA512 = "697205a571bb3d52d83598e8511e2e21e7cd15630aac32d8deb4354e462efda6a5ce46510cf4a1c18365dffe935cf2e4f1fda65d1779f17c9bb60c503315bf5c"
FONTS = {
    "context_font": ("test/shape/data/text-rendering-tests/fonts/TestGSUBOne.otf",
                     "6287c59d5eff504ac6f35a2a13cceb9a805fdc56f5c2a5f849498e17188e2fd3"),
    "ligature_font": ("test/shape/data/aots/fonts/gsub4_1_simple_f1.otf",
                      "c14f88de09e85e5b7977fcb3ac14ea9a639150e7eade91f04ea9d03fcae5367f"),
}
LICENSES = ("COPYING", "test/shape/data/text-rendering-tests/COPYING",
            "test/shape/data/aots/COPYING")


def compile_harfbuzz(cxx, base_flags, cache, scratch, ladybird_source, here, verified_download, skia_source):
    manifest = json.loads((ladybird_source / "vcpkg.json").read_text())
    overrides = [item["version"] for item in manifest["overrides"] if item["name"] == "harfbuzz"]
    if manifest["builtin-baseline"] != VCPKG_BASELINE or overrides != [VERSION + "#0"]:
        raise ValueError("HarfBuzz source no longer matches Ladybird's pinned vcpkg dependency")
    archive = cache / f"harfbuzz-{VERSION}.tar.gz"
    verified_download(archive, f"https://codeload.github.com/harfbuzz/harfbuzz/tar.gz/refs/tags/{VERSION}",
                      "sha512", SOURCE_SHA512)
    source = scratch / "harfbuzz"
    prefix = f"harfbuzz-{VERSION}/"
    selected = {path for path, _ in FONTS.values()} | set(LICENSES)
    files = set()
    with tarfile.open(archive, "r|gz") as tar:
        for member in tar:
            if not member.name.startswith(prefix):
                continue
            name = member.name[len(prefix):]
            if not (name.startswith("src/") or name in selected) or member.isdir():
                continue
            relative = Path(name)
            if (not member.isfile() or name in files or relative.is_absolute()
                    or ".." in relative.parts):
                raise ValueError(f"invalid selected HarfBuzz source member: {member.name}")
            file = source / relative
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(tar.extractfile(member).read())
            files.add(name)
    if not selected <= files or "src/harfbuzz.cc" not in files:
        raise ValueError("missing original HarfBuzz sources, test fonts or licenses")
    # Build a read-only memory blob directly from the exact licensed test
    # font bytes. The license notices remain in the source archive.
    font_header = scratch / "harfbuzz-test-fonts.h"
    with font_header.open("w") as out:
        for name, (relative, expected) in FONTS.items():
            data = (source / relative).read_bytes()
            if hashlib.sha256(data).hexdigest() != expected:
                raise ValueError(f"unexpected pinned shaping test font: {relative}")
            out.write(f"static constexpr unsigned char {name}[] = {{\n")
            for i in range(0, len(data), 16):
                out.write("    " + ", ".join(f"0x{x:02x}" for x in data[i:i+16]) + ",\n")
            out.write("};\n")
    flags = [*base_flags, "-I" + str(source / "src"), "-I" + str(scratch)]
    flags += ["-DHB_NO_MT", "-DHB_NO_MMAP", "-DHB_NO_OPEN", "-DHB_NO_GETENV",
              "-DHB_NO_SETLOCALE", "-DHB_NO_ATEXIT"]
    objects = []
    for file in (source / "src/harfbuzz.cc", here / "harfbuzz-probe.cpp"):
        obj = scratch / f"hb-{file.name}.o"
        subprocess.run(cxx + flags + ["-c", str(file), "-o", str(obj)], check=True)
        objects.append(str(obj))
    # The in-process installed-font raster fixture uses the same native
    # Skia profile and never creates a client-visible font handle.
    for file in ("font-raster-probe.cpp", "fontsrv-subfont.cpp"):
        raster = scratch / (file + ".o")
        subprocess.run(cxx + flags + ["-I" + str(skia_source), "-DSK_BUILD_FOR_R9=1",
                       "-DSK_DISABLE_EFFECT_DESERIALIZATION", "-c",
                       str(here / file), "-o", str(raster)], check=True)
        objects.append(str(raster))
    # Separate, real library archive; dead file APIs cannot be retained by the
    # native link, and missing symbols are never implemented by stubs.
    output = cache / "harfbuzz.a"
    tmp = output.with_suffix(".tmp")
    tmp.unlink(missing_ok=True)
    subprocess.run(["ar", "rcsD", str(tmp)] + objects, check=True)
    symbols = subprocess.check_output(["nm", str(tmp)], text=True)
    for symbol in ("hb_shape", "hb_ot_font_set_funcs", "hb_blob_create_or_fail",
                   "r9_actual_harfbuzz_shape", "r9_font_raster_fixture", "r9_classic_face_info", "r9_classic_subfont"):
        if not any(line.endswith(" T " + symbol) for line in symbols.splitlines()):
            raise ValueError(f"missing actual HarfBuzz symbol: {symbol}")
    tmp.replace(output)
    print("Actual pinned HarfBuzz OpenType C++ source and exact licensed shaping fixtures compiled")
