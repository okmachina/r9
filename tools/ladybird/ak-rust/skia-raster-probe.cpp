// The actual pinned Skia raster pipeline owns every pixel write. Only the
// C buffer crosses into the separate Ladybird/PNGWriter translation unit;
// no std or Skia C++ object crosses the native C ABI boundary.
#include "include/core/SkColorType.h"
#include "src/base/SkArenaAlloc.h"
#include "src/core/SkRasterPipeline.h"
#include "src/core/SkRasterPipelineOpContexts.h"
#include "src/core/SkRasterPipelineOpList.h"
#include <cstdint>
#include <cstddef>

extern "C" bool r9_skia_raster_render(uint32_t* pixels, size_t count)
{
    constexpr int width = 127, height = 61, stride = 131;
    if (!pixels || count != size_t(stride * height))
        return false;
    constexpr uint32_t sentinel = 0xdeadbeef;
    for (size_t i = 0; i < count; ++i)
        pixels[i] = sentinel;

    SkRasterPipelineContexts::MemoryCtx memory { pixels, stride };
    const auto solid = [&](float const (&rgba)[4], int x, int y, int w, int h) {
        SkArenaAlloc arena(1024);
        SkRasterPipeline pipeline(&arena);
        pipeline.appendConstantColor(&arena, rgba);
        pipeline.appendStore(kRGBA_8888_SkColorType, &memory);
        pipeline.run(x, y, w, h);
    };
    const float blue[] { 0.f, 0.f, 1.f, 1.f };
    const float red[] { 1.f, 0.f, 0.f, 1.f };
    solid(blue, 0, 0, width, height);
    solid(red, 7, 8, 79, 37);

    // Source-over uses the actual Skia load-dst, blend and store stages,
    // with premultiplied green crossing the red/blue boundary.
    SkArenaAlloc blend_arena(1024);
    SkRasterPipeline blend(&blend_arena);
    const float green[] { 0.f, 128.f / 255.f, 0.f, 128.f / 255.f };
    blend.appendConstantColor(&blend_arena, green);
    blend.appendLoadDst(kRGBA_8888_SkColorType, &memory);
    blend.append(SkRasterPipelineOp::srcover);
    blend.appendStore(kRGBA_8888_SkColorType, &memory);
    blend.run(53, 23, 61, 31);

    // Independent coordinate/pixel oracle, including the odd-width SIMD
    // tail and all row padding. Native little-endian RGBA words.
    for (int y = 0; y < height; ++y) {
        for (int x = 0; x < stride; ++x) {
            uint32_t expected = sentinel;
            if (x < width) {
                bool in_red = x >= 7 && x < 86 && y >= 8 && y < 45;
                bool in_green = x >= 53 && x < 114 && y >= 23 && y < 54;
                expected = in_red ? 0xff0000ffU : 0xffff0000U;
                if (in_green)
                    expected = in_red ? 0xff00807fU : 0xff7f8000U;
            }
            if (pixels[y * stride + x] != expected)
                return false;
        }
    }
    return true;
}
