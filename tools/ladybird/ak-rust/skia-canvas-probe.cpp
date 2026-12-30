#include "include/core/SkCanvas.h"
#include "include/core/SkColor.h"
#include "include/core/SkImageInfo.h"
#include "include/core/SkPaint.h"
#include "include/core/SkPixmap.h"
#include "include/core/SkRect.h"
#include "include/core/SkSurface.h"
#include <cstddef>
#include <cstdint>
#include <cstdio>
extern "C" bool r9_skia_canvas_render(uint32_t* pixels, size_t count) {
    constexpr int width = 127, height = 61, stride = 131;
    constexpr uint32_t sentinel = 0xdeadbeef;
    if (!pixels || count != size_t(stride*height)) return false;
    for (size_t i=0;i<count;++i) pixels[i]=sentinel;
    auto info = SkImageInfo::Make(width, height, kRGBA_8888_SkColorType, kPremul_SkAlphaType);
    auto surface = SkSurfaces::WrapPixels(info, pixels, stride * sizeof(uint32_t));
    if (!surface) return false;
    auto* canvas = surface->getCanvas();
    canvas->clear(SK_ColorBLUE);
    SkPaint red;
    red.setColor(SK_ColorRED);
    red.setAntiAlias(false);
    canvas->save();
    canvas->clipRect(SkRect::MakeXYWH(7,8,79,37), SkClipOp::kIntersect, false);
    canvas->translate(7,8);
    canvas->drawRect(SkRect::MakeWH(100,50),red);
    canvas->restore();
    SkPaint green;
    green.setColor(SkColorSetARGB(128,0,255,0));
    green.setAntiAlias(false);
    canvas->drawRect(SkRect::MakeXYWH(53,23,61,31),green);
    SkPixmap pm;
    if (!surface->peekPixels(&pm) || pm.width()!=width || pm.height()!=height
        || pm.rowBytes()!=stride*sizeof(uint32_t) || pm.addr()!=pixels)
        return false;
    for (int y=0;y<height;++y) {
        for (int x=0;x<stride;++x) {
            uint32_t expected=sentinel;
            if (x<width) {
                bool red=x>=7&&x<86&&y>=8&&y<45;
                bool green=x>=53&&x<114&&y>=23&&y<54;
                expected=red?0xff0000ffU:0xffff0000U;
                if (green) expected=red?0xff00807fU:0xff7f8000U;
            }
            if (pixels[y*stride+x]!=expected) {
                printf("Canvas own readback mismatch x=%d y=%d actual=%x expected=%x\n",
                       x,y,pixels[y*stride+x],expected);
                return false;
            }
        }
    }
    puts("r9 actual SkSurface/SkCanvas clip translation drawRect and readback: ok");
    return true;
}
