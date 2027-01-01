// Native C ABI only; CPU surface retains real Skia objects.
// Internal bounded CPU surface; not an externally exposed frame service.
#include "include/core/SkCanvas.h"
#include "include/core/SkColor.h"
#include "include/core/SkColorSpace.h"
#include "include/core/SkImageInfo.h"
#include "include/core/SkM44.h"
#include "include/core/SkMatrix.h"
#include "include/core/SkPaint.h"
#include "include/core/SkPixmap.h"
#include "include/core/SkRect.h"
#include "include/core/SkSurface.h"
#include "include/core/SkSurfaceProps.h"
#include <cstddef>
#include <cstdint>
#include <cmath>
struct NativeCpuSurface {
    sk_sp<SkSurface> surface;
    uint32_t* pixels;
    int width;
    int height;
    size_t stride;
};
static constexpr uint32_t sentinel=0xdeadbeefU;
extern "C" void* r9_cpu_canvas_new(uint32_t* pixels, size_t count, int width, int height, size_t stride) {
    // The stride is in pixels, including any padding. Bound the complete
    // backing allocation (not just the visible pixels) before touching it.
    constexpr size_t max_pixels = 64 * 1024 * 1024 / sizeof(uint32_t);
    if (!pixels || width <= 0 || height <= 0 || width > 4096 || height > 4096
        || stride < static_cast<size_t>(width) || stride > max_pixels / static_cast<size_t>(height)
        || count != stride * static_cast<size_t>(height))
        return nullptr;
    for(size_t i=0;i<count;++i)pixels[i]=sentinel;
    // Upstream PaintingSurface::wrap_bitmap uses sRGB and ordinary CPU surface props.
    const auto info=SkImageInfo::Make(width,height,kRGBA_8888_SkColorType,kPremul_SkAlphaType,SkColorSpace::MakeSRGB());
    const SkSurfaceProps props(0,kUnknown_SkPixelGeometry);
    auto surface=SkSurfaces::WrapPixels(info,pixels,stride*sizeof(uint32_t),&props);
    if(!surface)return nullptr;
    return new NativeCpuSurface{std::move(surface), pixels, width, height, stride};
}
extern "C" void r9_cpu_canvas_drop(void* ctx){delete static_cast<NativeCpuSurface*>(ctx);}
static SkCanvas* canvas(void* ctx){return static_cast<NativeCpuSurface*>(ctx)->surface->getCanvas();}
static bool finite(float x,float y,float w,float h) {
    return std::isfinite(x)&&std::isfinite(y)&&std::isfinite(w)&&std::isfinite(h)&&w>=0&&h>=0;
}
extern "C" bool r9_cpu_canvas_init(void* ctx){
    auto* native = static_cast<NativeCpuSurface*>(ctx);
    auto* c=canvas(ctx);
    c->resetMatrix();
    c->clipRect(SkRect::MakeWH(native->width,native->height),SkClipOp::kIntersect,false);
    c->clear(SK_ColorTRANSPARENT);
    return true;
}
extern "C" bool r9_cpu_canvas_matrix(void* ctx,const float* m){
    for(int i=0;i<16;++i)if(!std::isfinite(m[i]))return false;
    canvas(ctx)->setMatrix(SkM44(m[0],m[1],m[2],m[3],m[4],m[5],m[6],m[7],m[8],m[9],m[10],m[11],m[12],m[13],m[14],m[15]));
    return true;
}
extern "C" bool r9_cpu_canvas_save(void* ctx){canvas(ctx)->save();return true;}
extern "C" bool r9_cpu_canvas_restore(void* ctx){
    auto* c=canvas(ctx);
    if(c->getSaveCount()<=1)return false;
    c->restore();return true;
}
extern "C" bool r9_cpu_canvas_clip(void* ctx,float x,float y,float w,float h,bool diff,bool aa){
    if(!finite(x,y,w,h))return false;
    canvas(ctx)->clipRect(SkRect::MakeXYWH(x,y,w,h),diff?SkClipOp::kDifference:SkClipOp::kIntersect,aa);
    return true;
}
extern "C" bool r9_cpu_canvas_concat(void* ctx,const float* m){
    for(int i=0;i<6;++i)if(!std::isfinite(m[i]))return false;
    canvas(ctx)->concat(SkMatrix::MakeAll(m[0],m[2],m[4],m[1],m[3],m[5],0,0,1));
    return true;
}
extern "C" bool r9_cpu_canvas_fill(void* ctx,float x,float y,float w,float h,uint32_t argb,bool aa){
    if(!finite(x,y,w,h))return false;
    SkPaint paint;
    paint.setColor(argb);
    paint.setAntiAlias(aa);
    canvas(ctx)->drawRect(SkRect::MakeXYWH(x,y,w,h),paint);
    return true;
}
extern "C" bool r9_cpu_canvas_finish(void* ctx) {
    auto* native = static_cast<NativeCpuSurface*>(ctx);
    SkPixmap pixmap;
    if (native->surface->getCanvas()->getSaveCount() != 1 ||
        !native->surface->peekPixels(&pixmap) || pixmap.width()!=native->width || pixmap.height()!=native->height ||
        pixmap.rowBytes()!=native->stride*sizeof(uint32_t) || pixmap.addr()!=native->pixels)
        return false;
    for (int y = 0; y < native->height; ++y)
        for (size_t x = native->width; x < native->stride; ++x)
            if (native->pixels[y * native->stride + x] != sentinel)return false;
    return true;
}

// Same-process, synchronous bridge for the trusted native outline fixture.
extern "C" SkCanvas* r9_cpu_canvas_native(void* ctx) { return ctx ? canvas(ctx) : nullptr; }
