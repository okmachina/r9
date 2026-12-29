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

extern "C" int r9_mixed_main(int, char const* const*)
{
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
