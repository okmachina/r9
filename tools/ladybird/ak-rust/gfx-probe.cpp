// Native C++ PNGWriter fixture. All image encoding and Bitmap methods
// are the original upstream implementations, not r9 replacements.
#include <AK/ByteBuffer.h>
#include <LibGfx/Bitmap.h>
#include <LibGfx/ImageFormats/PNGWriter.h>
#include <LibGfx/RustFFI.h>
#include <errno.h>
#include <stdio.h>
#include <unistd.h>
#include <stdlib.h>

extern "C" bool r9_png_check_readback(u8 const*, size_t);
extern "C" int r9_gfx_probe_open_fd();

static void expect(bool test, char const* message)
{
    if (!test) {
        fputs(message, stderr);
        fputc('\n', stderr);
        abort();
    }
}

static void check(Gfx::BitmapFormat format, Gfx::AlphaType alpha, Gfx::PNGCompression compression, char const* capture_name, u8* bytes)
{
    // The original Bitmap wrapper consumes 2 rows of 12 bytes with padding.
    auto bitmap = Gfx::Bitmap::create_wrapper(format, alpha, { 2, 2 }, 12, bytes);
    expect(!bitmap.is_error(), "PNGWriter bitmap creation");
    Gfx::PNGWriterOptions options;
    options.compression = compression;
    options.cicp = Media::CodingIndependentCodePoints {
        Media::ColorPrimaries::BT709, Media::TransferCharacteristics::SRGB,
        Media::MatrixCoefficients::Identity, Media::VideoFullRangeFlag::Full };
    auto png = Gfx::PNGWriter::encode(*bitmap.value(), options);
    expect(!png.is_error(), "PNGWriter encoding");
    expect(r9_png_check_readback(png.value().data(), png.value().size()), "PNGWriter pixel/metadata readback");
    // Emit the actual verified PNG bytes on the diagnostic serial console.
    // The host only decodes these bytes to an artifact; it never draws pixels.
    expect(png.value().size() <= 4096, "PNG screenshot bound");
    fputs("r9 guest-png ", stdout);
    fputs(capture_name, stdout);
    fputc(' ', stdout);
    constexpr char hex[] = "0123456789abcdef";
    for (auto byte : png.value().bytes()) {
        fputc(hex[byte >> 4], stdout);
        fputc(hex[byte & 15], stdout);
    }
    fputc('\n', stdout);
}

// Actual generated in-process path ABI: independent little-endian v1
// wire for a line, inspect native contours and free the original object.
// Strict peer validation is a separate Rust proof; upstream C++ FFI
// intentionally maps malformed input to empty geometry.
static void check_path()
{
    u8 bytes[] {
        1, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0,
        0, 1, 0, 0,
        0, 0, 128, 63, 0, 0, 0, 64,
        0, 0, 128, 64, 0, 0, 192, 64
    };
    auto* path = Gfx::FFI::path_geometry_decode(bytes, sizeof(bytes));
    expect(path != nullptr, "path FFI decode");
    Gfx::FFI::PathGeometryData data {};
    Gfx::FFI::path_geometry_data(path, &data);
    expect(data.verb_count == 2 && data.point_count == 2 && data.conic_weight_count == 0 && data.fill_rule == 0, "path FFI contour counts");
    expect(data.verbs[0] == 0 && data.verbs[1] == 1, "path FFI verbs");
    expect(data.points[0].x == 1 && data.points[0].y == 2 && data.points[1].x == 4 && data.points[1].y == 6, "path FFI points");
    Gfx::FFI::path_geometry_destroy(path);
    puts("r9 actual C++ Path FFI: native decoded contours and lifetime ok");
}

extern "C" int r9_mixed_main(int, char const* const*)
{
    check_path();
    int fd = r9_gfx_probe_open_fd();
    expect(fd >= 0, "native descriptor open");
    expect(close(fd) == 0, "mixed native close success");
    expect(close(fd) == -1 && errno == EBADF, "mixed native close error");
    int reused = r9_gfx_probe_open_fd();
    expect(reused == fd && close(reused) == 0, "mixed native descriptor reuse");

    u8 rgba[] { 12, 34, 56, 255, 1, 2, 3, 255, 99, 99, 99, 99,
        199, 100, 50, 128, 0, 0, 0, 0, 99, 99, 99, 99 };
    u8 bgra[] { 56, 34, 12, 255, 3, 2, 1, 255, 99, 99, 99, 99,
        25, 50, 100, 128, 99, 99, 99, 0, 99, 99, 99, 99 };
    check(Gfx::BitmapFormat::RGBA8888, Gfx::AlphaType::Unpremultiplied, Gfx::PNGCompression::Default, "bitmap-rgba", rgba);
    check(Gfx::BitmapFormat::BGRA8888, Gfx::AlphaType::Premultiplied, Gfx::PNGCompression::Fast, "bitmap-bgra", bgra);
    puts("r9 actual C++ PNGWriter: Bitmap, generated Rust FFI, decoded pixels, metadata and native close ok");
    return 0;
}
