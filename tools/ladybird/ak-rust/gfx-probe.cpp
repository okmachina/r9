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
#include <string.h>

extern "C" bool r9_png_check_readback(u8 const*, size_t);
extern "C" int r9_gfx_probe_open_fd();
extern "C" bool r9_skia_raster_render(u32*, size_t);
extern "C" bool r9_skia_png_check_readback(u8 const*, size_t);
extern "C" bool r9_skia_executor_check();
extern "C" void r9_skia_unsupported_runtime(u32);
extern "C" bool r9_gfx_expect_c_abort(u32, void (*)(u32));
extern "C" bool r9_skia_canvas_render(u32*, size_t);
extern "C" bool r9_actual_replay_fixture(u32*, size_t);
extern "C" bool r9_actual_replay_reject_fixture(u32*, size_t);
extern "C" bool r9_skia_sksl_numeric_check();
extern "C" bool r9_actual_harfbuzz_shape();
extern "C" bool r9_actual_font_unpack();
extern "C" int r9_css_parse_probe();
extern "C" int r9_selector_match_probe();
extern "C" int r9_cascade_match_probe();
extern "C" int r9_fetched_document_probe(u32);
extern "C" bool r9_classic_font_client(u32*, size_t);
extern "C" bool r9_fontsrv_png_check(u8 const*, size_t, u32 const*, size_t);
extern "C" bool r9_actual_font_raster(u32*, size_t);
extern "C" bool r9_font_raster_png_check(u8 const*, size_t, u32 const*, size_t);
extern "C" void r9_skia_unsupported_format(u32);

static void expect(bool test, char const* message)
{
    if (!test) {
        fputs(message, stderr);
        fputc('\n', stderr);
        abort();
    }
}

// Send only the actual upstream PNGWriter output; the independent Rust
// decoder validates every pixel in the guest before the CI capture.
static void emit_png(char const* capture_name, u8 const* data, size_t size)
{
    expect(size <= (strcmp(capture_name, "fontsrv-client") == 0 ? 16384 : 4096), "PNG screenshot bound");
    fputs("r9 guest-png ", stdout);
    fputs(capture_name, stdout);
    fputc(' ', stdout);
    constexpr char hex[] = "0123456789abcdef";
    for (size_t i = 0; i < size; ++i) {
        auto byte = data[i];
        fputc(hex[byte >> 4], stdout);
        fputc(hex[byte & 15], stdout);
    }
    fputc('\n', stdout);
}

static void check_skia()
{
    constexpr int width = 127, height = 61, stride = 131;
    alignas(64) static u32 pixels[stride * height];
    expect(!r9_skia_raster_render(nullptr, stride * height), "Skia null buffer rejection");
    expect(!r9_skia_raster_render(pixels, stride * height - 1), "Skia short buffer rejection");
    expect(r9_skia_raster_render(pixels, stride * height), "actual Skia CPU fill/blend/padding readback");
    auto bitmap = Gfx::Bitmap::create_wrapper(Gfx::BitmapFormat::RGBA8888,
        Gfx::AlphaType::Premultiplied, { width, height }, stride * sizeof(u32),
        reinterpret_cast<u8*>(pixels));
    expect(!bitmap.is_error(), "Skia raster Bitmap wrapping");
    Gfx::PNGWriterOptions options;
    auto png = Gfx::PNGWriter::encode(*bitmap.value(), options);
    expect(!png.is_error(), "Skia raster PNG encoding");
    expect(r9_skia_png_check_readback(png.value().data(), png.value().size()), "Skia PNG independent pixel decode");
    emit_png("skia-raster", png.value().data(), png.value().size());
    puts("r9 actual Skia CPU raster: native solid fill, source-over, odd-width tail, padding and PNG readback ok");
}

static void check_canvas()
{
    constexpr int width=127,height=61,stride=131;
    alignas(64) static u32 pixels[stride*height];
    expect(!r9_skia_canvas_render(nullptr, stride*height), "Canvas null rejection");
    expect(!r9_skia_canvas_render(pixels, stride*height-1), "Canvas short buffer rejection");
    expect(r9_skia_canvas_render(pixels, stride*height), "actual SkSurface Canvas readback");
    auto bitmap=Gfx::Bitmap::create_wrapper(Gfx::BitmapFormat::RGBA8888,
        Gfx::AlphaType::Premultiplied,{width,height},stride*sizeof(u32),
        reinterpret_cast<u8*>(pixels));
    expect(!bitmap.is_error(), "Canvas bitmap wrapping");
    Gfx::PNGWriterOptions options;
    auto png=Gfx::PNGWriter::encode(*bitmap.value(),options);
    expect(!png.is_error(), "Canvas actual PNG encoding");
    expect(r9_skia_png_check_readback(png.value().data(),png.value().size()), "Canvas independent pixel decode");
    emit_png("skia-canvas",png.value().data(),png.value().size());
    puts("r9 actual SkSurface/SkCanvas native full clip/translate/paint/PNG pixel readback ok");
}

static void check_replay()
{
    constexpr int width=127,height=61,stride=131;
    alignas(64) static u32 pixels[stride*height];
    for (auto& pixel : pixels)
        pixel = 0xdeadbeefU;
    expect(r9_actual_replay_reject_fixture(pixels, stride*height), "Replay rejects valid unsupported and malformed tape");
    for (auto pixel : pixels)
        expect(pixel == 0xdeadbeefU, "Rejected tape must not touch surface");
    expect(!r9_actual_replay_fixture(nullptr, stride*height), "Replay null rejection");
    expect(!r9_actual_replay_fixture(pixels, stride*height-1), "Replay short buffer rejection");
    expect(r9_actual_replay_fixture(pixels, stride*height), "actual upstream replay readback");
    auto bitmap=Gfx::Bitmap::create_wrapper(Gfx::BitmapFormat::RGBA8888,
        Gfx::AlphaType::Premultiplied,{width,height},stride*sizeof(u32),
        reinterpret_cast<u8*>(pixels));
    expect(!bitmap.is_error(), "Replay bitmap wrapping");
    Gfx::PNGWriterOptions options;
    auto png=Gfx::PNGWriter::encode(*bitmap.value(),options);
    expect(!png.is_error(), "Replay actual PNG encoding");
    expect(r9_skia_png_check_readback(png.value().data(),png.value().size()), "Replay independent pixel decode");
    emit_png("skia-replay",png.value().data(),png.value().size());
    puts("r9 actual upstream LibCompositing replay + SkCanvas native full clip/translate/paint/PNG pixel readback ok");
}

static void check_font_raster()
{
    constexpr int width = 96, height = 44;
    alignas(64) static u32 pixels[width * height];
    expect(!r9_actual_font_raster(nullptr, width * height), "font raster null rejection");
    expect(!r9_actual_font_raster(pixels, width * height - 1), "font raster short rejection");
    expect(r9_actual_font_raster(pixels, width * height), "actual font glyph metrics and raster bounds");
    auto bitmap = Gfx::Bitmap::create_wrapper(Gfx::BitmapFormat::RGBA8888,
        Gfx::AlphaType::Premultiplied, { width, height }, width * sizeof(u32),
        reinterpret_cast<u8*>(pixels));
    expect(!bitmap.is_error(), "font raster bitmap wrapping");
    Gfx::PNGWriterOptions options;
    auto png = Gfx::PNGWriter::encode(*bitmap.value(), options);
    expect(!png.is_error(), "font raster PNG encoding");
    expect(r9_font_raster_png_check(png.value().data(), png.value().size(), pixels, width * height),
        "font raster independent decoded pixel check");
    emit_png("font-glyph-raster", png.value().data(), png.value().size());
    puts("r9 actual HarfBuzz glyph outlines + Skia font raster: metrics, antialias coverage and PNG readback ok");
}

static void check_classic_font_service()
{
    constexpr int width = 272, height = 22;
    alignas(64) static u32 pixels[width * height];
    expect(r9_classic_font_client(pixels, width * height), "actual separate fontsrv/client mounted 9P");
    auto bitmap = Gfx::Bitmap::create_wrapper(Gfx::BitmapFormat::RGBA8888,
        Gfx::AlphaType::Premultiplied, { width, height }, width * sizeof(u32),
        reinterpret_cast<u8*>(pixels));
    expect(!bitmap.is_error(), "fontsrv client bitmap wrapping");
    Gfx::PNGWriterOptions options;
    auto png = Gfx::PNGWriter::encode(*bitmap.value(), options);
    expect(!png.is_error(), "fontsrv client PNG encoding");
    expect(r9_fontsrv_png_check(png.value().data(), png.value().size(), pixels, width * height),
        "fontsrv client independent PNG readback");
    emit_png("fontsrv-client", png.value().data(), png.value().size());
    puts("r9 actual classic fontsrv: native separate JetStream 9P service/client, read-only glyph files, partial reads, metrics, pixels and teardown ok");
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
    emit_png(capture_name, png.value().data(), png.value().size());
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

extern "C" int r9_compositor_child(char const*, bool);
extern "C" bool r9_private_scanout_probe();
extern "C" bool r9_compositor_probe();

extern "C" int r9_mixed_main(int argc, char const* const* argv)
{
    if (argc == 3 && strcmp(argv[1], "compositor-fixture") == 0)
        return r9_compositor_child(argv[2], false);
    if (argc == 3 && strcmp(argv[1], "compositor-scanout-fixture") == 0)
        return r9_compositor_child(argv[2], true);
    if (argc == 2 && strcmp(argv[1], "private-scanout") == 0)
        return r9_private_scanout_probe() ? 0 : 1;
    // The array index is the Rust trusted document fixture mode.
    static constexpr char const* fetched_modes[] = {
        "fetched", "fetched-multi", "fetched-boxes", "fetched-fixed",
        "fetched-ua", "color-input", "color-ref", "hwb-input",
        "hwb-ref", "fetched-borders", "fetched-margins", "fetched-sizing",
        "fetched-minmax", "oklch-input", "oklch-ref", "fetched-auto-margins",
        "fetched-aligned",
    };
    constexpr u32 fetched_mode_count = sizeof(fetched_modes) / sizeof(fetched_modes[0]);
    u32 mode = fetched_mode_count;
    if (argc == 2) {
        for (u32 candidate = 0; candidate < fetched_mode_count; ++candidate) {
            if (strcmp(argv[1], fetched_modes[candidate]) == 0) {
                mode = candidate;
                break;
            }
        }
    }
    if (mode < fetched_mode_count) {
        auto result = r9_fetched_document_probe(mode);
        expect(result == 0 || result == 1, "native fetched document fixture");
        if (mode == 16)
            puts(result == 1
                ? "r9 fetched aligned document: mounted tab HTML, native wrapped line alignment and replay ok"
                : "r9 fetched aligned document: unseeded rejected before open");
        else if (mode == 15)
            puts(result == 1
                ? "r9 fetched auto margins document: mounted tab HTML, native horizontal auto margins and replay ok"
                : "r9 fetched auto margins document: unseeded rejected before open");
        else if (mode == 13)
            puts(result == 1
                ? "r9 upstream oklch input: original fetched HTML, native layout and replay ok"
                : "r9 upstream oklch input: unseeded rejected before open");
        else if (mode == 14)
            puts(result == 1
                ? "r9 upstream oklch reference: original fetched HTML, native layout and replay ok"
                : "r9 upstream oklch reference: unseeded rejected before open");
        else if (mode == 12)
            puts(result == 1
                ? "r9 fetched minmax document: mounted tab HTML, native definite constraints and replay ok"
                : "r9 fetched minmax document: unseeded rejected before open");
        else if (mode == 11)
            puts(result == 1
                ? "r9 fetched sizing document: mounted tab HTML, native border box percentages and replay ok"
                : "r9 fetched sizing document: unseeded rejected before open");
        else if (mode == 10)
            puts(result == 1
                ? "r9 fetched margins document: mounted tab HTML, native signed sibling collapse and replay ok"
                : "r9 fetched margins document: unseeded rejected before open");
        else if (mode == 9)
            puts(result == 1
                ? "r9 fetched borders document: mounted tab HTML, native solid border geometry and replay ok"
                : "r9 fetched borders document: unseeded rejected before open");
        else if (mode == 7)
            puts(result == 1
                ? "r9 upstream hwb input: original fetched HTML, native layout and replay ok"
                : "r9 upstream hwb input: unseeded rejected before open");
        else if (mode == 8)
            puts(result == 1
                ? "r9 upstream hwb reference: original fetched HTML, native layout and replay ok"
                : "r9 upstream hwb reference: unseeded rejected before open");
        else if (mode == 5)
            puts(result == 1
                ? "r9 upstream color input: original fetched HTML, native layout and replay ok"
                : "r9 upstream color input: unseeded rejected before open");
        else if (mode == 6)
            puts(result == 1
                ? "r9 upstream color reference: original fetched HTML, native layout and replay ok"
                : "r9 upstream color reference: unseeded rejected before open");
        else if (mode == 4)
            puts(result == 1
                ? "r9 fetched UA document: pinned default CSS, author override and native layout ok"
                : "r9 fetched UA document: unseeded rejected before open");
        else if (mode == 3)
            puts(result == 1
                ? "r9 fetched fixed document: mounted tab HTML, definite text height and replay ok"
                : "r9 fetched fixed document: unseeded rejected before open");
        else if (mode == 2)
            puts(result == 1
                ? "r9 fetched boxes document: mounted tab HTML, native variable viewport and replay ok"
                : "r9 fetched boxes document: unseeded rejected before open");
        else if (mode == 1)
            puts(result == 1
                ? "r9 fetched multi-font document: mounted tab HTML, native layout and replay ok"
                : "r9 fetched multi-font document: unseeded rejected before open");
        else
            puts(result == 1
                ? "r9 fetched document: mounted tab HTML, native layout and replay ok"
                : "r9 fetched document: unseeded rejected before open");
        return 0;
    }
    check_path();
    check_skia();
    expect(r9_skia_executor_check(), "actual Skia immediate executor and semaphore counter");
    for (u32 mode = 0; mode < 6; ++mode)
        expect(r9_gfx_expect_c_abort(mode, r9_skia_unsupported_runtime),
            "Skia unavailable runtime must terminate child");
    puts("r9 actual Skia runtime: immediate executor, semaphore fast path and unsupported child aborts ok");
    expect(r9_skia_sksl_numeric_check(), "actual SkSL numeric C-locale reference");
    expect(r9_gfx_expect_c_abort(0, r9_skia_unsupported_format),
        "unsupported SkSL formatter must fail closed");
    puts("r9 actual SkSL numeric: pinned classic-locale reference and bounded format failure ok");
    check_canvas();
    check_replay();
    expect(r9_compositor_probe(), "actual trusted native compositor file service");
    expect(r9_actual_harfbuzz_shape(), "actual HarfBuzz OpenType glyph shaping");
    puts("r9 actual HarfBuzz OpenType: memory font, GSUB ligature and native glyph advances ok");
    expect(r9_actual_font_unpack(), "actual Rust SFNT WOFF and WOFF2 decoding");
    puts("r9 actual LibGfx font containers: WOFF/WOFF2 decoded SFNT and bounded owned output ok");
    check_font_raster();
    check_classic_font_service();
    auto css = r9_css_parse_probe();
    expect(css == 0 || css == 1, "native CSS parser fixture");
    puts(css == 1
        ? "r9 actual CSS parser: typed properties, selector specificity and recovery ok"
        : "r9 actual CSS parser: unseeded rejected before parsing");
    auto selector = r9_selector_match_probe();
    expect(selector == css, "native CSS selector fixture entropy and match result");
    puts(selector == 1
        ? "r9 actual selector evaluator: parsed DOM and CSS, ordinary matches and unsupported refusal ok"
        : "r9 actual selector evaluator: unseeded rejected before parsing");
    auto cascade = r9_cascade_match_probe();
    expect(cascade == css, "native CSS cascade fixture entropy and winner result");
    puts(cascade == 1
        ? "r9 actual CSS longhand cascade: matched declarations, priority and rollback ok"
        : "r9 actual CSS longhand cascade: unseeded rejected before parsing");
    puts(cascade == 1
        ? "r9 actual CSS length computation: typed cascade winners, unit and viewport dependency ok"
        : "r9 actual CSS length computation: unseeded rejected before parsing");
    puts(cascade == 1
        ? "r9 actual CSS math: composed lengths and deferred percentage basis ok"
        : "r9 actual CSS math: unseeded rejected before parsing");
    puts(cascade == 1
        ? "r9 actual CSS colors: parsed winners, color functions and contextual color ok"
        : "r9 actual CSS colors: unseeded rejected before parsing");
    puts(cascade == 1
        ? "r9 actual retained CSS sizing: live cloned handles and lazy percentage/calc reads ok"
        : "r9 actual retained CSS sizing: unseeded rejected before parsing");
    puts(cascade == 1
        ? "r9 actual retained sizing group: upstream publication, sharing, clone and release ok"
        : "r9 actual retained sizing group: unseeded rejected before parsing");
    if (cascade == 0) {
        puts("r9 actual CSS cascade paint: unseeded rejected before parsing");
        puts("r9 actual CSS layout primitives: unseeded rejected before parsing");
        puts("r9 actual layout column: unseeded rejected before parsing");
        puts("r9 actual layout shape writes: unseeded rejected before parsing");
        puts("r9 actual layout box generation: unseeded rejected before parsing");
        puts("r9 actual retained surround style group: unseeded rejected before parsing");
        puts("r9 actual retained box style group: unseeded rejected before parsing");
        puts("r9 actual style bit words: unseeded rejected before parsing");
        puts("r9 actual retained alignment group: unseeded rejected before parsing");
        puts("r9 actual retained visual groups: unseeded rejected before parsing");
        puts("r9 actual retained inherited groups: unseeded rejected before parsing");
        puts("r9 actual retained content and anchor groups: unseeded rejected before parsing");
        puts("r9 actual retained text-reset and mask groups: unseeded rejected before parsing");
        puts("r9 actual retained misc-layout group: unseeded rejected before parsing");
        puts("r9 actual retained SVG reset and interaction groups: unseeded rejected before parsing");
        puts("r9 actual retained inherited SVG and text groups: unseeded rejected before parsing");
        puts("r9 actual retained effects and animation groups: unseeded rejected before parsing");
        puts("r9 actual retained transform group: unseeded rejected before parsing");
        puts("r9 actual retained grid group: unseeded rejected before parsing");
        puts("r9 actual layout axis equation and collapsed margins: unseeded rejected before parsing");
        puts("r9 actual layout box alignment: unseeded rejected before parsing");
        puts("r9 actual complete GroupValueLayout: unseeded rejected before parsing");
        puts("r9 actual complete native default group allocation: unseeded rejected before parsing");
        puts("r9 actual custom property store: unseeded rejected before parsing");
        puts("r9 actual group value facts: unseeded rejected before parsing");
        puts("r9 actual StyleGroups: unseeded rejected before parsing");
        puts("r9 actual StyleGroups upstream writer and ownership tests: unseeded rejected before parsing");
        puts("r9 actual GroupValuesWriter: unseeded rejected before parsing");
        puts("r9 actual descriptor GroupBuilder: unseeded rejected before parsing");
        puts("r9 actual descriptor retained groups: unseeded rejected before parsing");
        puts("r9 actual inherited computed values: unseeded rejected before parsing");
    }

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
