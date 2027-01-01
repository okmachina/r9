// First trusted installed-font backend proof only. Actual pinned HarfBuzz
// outlines and actual native Skia CPU rasterization. A service, not a
// WebContent client, will own these objects. No shared handles.
#include <hb.h>
#include <hb-ot.h>
#include "include/core/SkCanvas.h"
#include "include/core/SkColor.h"
#include "include/core/SkImageInfo.h"
#include "include/core/SkPaint.h"
#include "include/core/SkPath.h"
#include "include/core/SkPathBuilder.h"
#include "include/core/SkSurface.h"
#include <cstdint>
#include <cstddef>
#include <cmath>

namespace {
struct Draw {
    SkPathBuilder builder;
    float scale;
    float x, baseline;
    SkPoint point(float px, float py) const { return SkPoint::Make(x + px * scale, baseline - py * scale); }
};
void move_to(hb_draw_funcs_t*, void* data, hb_draw_state_t*, float x, float y, void*) {
    auto& d = *static_cast<Draw*>(data); d.builder.moveTo(d.point(x, y));
}
void line_to(hb_draw_funcs_t*, void* data, hb_draw_state_t*, float x, float y, void*) {
    auto& d = *static_cast<Draw*>(data); d.builder.lineTo(d.point(x, y));
}
void quad_to(hb_draw_funcs_t*, void* data, hb_draw_state_t*, float x1, float y1, float x2, float y2, void*) {
    auto& d = *static_cast<Draw*>(data); d.builder.quadTo(d.point(x1, y1), d.point(x2, y2));
}
void cubic_to(hb_draw_funcs_t*, void* data, hb_draw_state_t*, float x1, float y1, float x2, float y2, float x3, float y3, void*) {
    auto& d = *static_cast<Draw*>(data); d.builder.cubicTo(d.point(x1,y1),d.point(x2,y2),d.point(x3,y3));
}
void close_path(hb_draw_funcs_t*, void* data, hb_draw_state_t*, void*) {
    static_cast<Draw*>(data)->builder.close();
}
}

// Fixture receives an immutable SFNT produced by the original native WOFF2
// decoder; all HarfBuzz objects are destroyed before returning to owner.
// The actual glyph-ID/advance/outline facts are independently obtained by
// FontTools from the pinned FiraCode Latin test face. Output is actual
// 96x44 RGBA pixels; captured and independently decoded by the guest PNGWriter fixture.
extern "C" bool r9_font_raster_fixture(const uint8_t* font_bytes, size_t bytes_len, uint32_t* pixels, size_t pixel_count)
{
    constexpr int width=96,height=44;
    if (!font_bytes || bytes_len != 57160 || !pixels || pixel_count != size_t(width*height))
        return false;
    auto* blob=hb_blob_create_or_fail(reinterpret_cast<const char*>(font_bytes), static_cast<unsigned>(bytes_len),
        HB_MEMORY_MODE_READONLY, nullptr, nullptr);
    if (!blob) return false;
    auto* face=hb_face_create(blob,0);
    auto* font=hb_font_create(face);
    auto* draw=hb_draw_funcs_create();
    hb_ot_font_set_funcs(font);
    hb_font_set_scale(font,2000,2000);
    hb_draw_funcs_set_move_to_func(draw,move_to,nullptr,nullptr);
    hb_draw_funcs_set_line_to_func(draw,line_to,nullptr,nullptr);
    hb_draw_funcs_set_quadratic_to_func(draw,quad_to,nullptr,nullptr);
    hb_draw_funcs_set_cubic_to_func(draw,cubic_to,nullptr,nullptr);
    hb_draw_funcs_set_close_path_func(draw,close_path,nullptr,nullptr);
    hb_draw_funcs_make_immutable(draw);
    auto surface=SkSurfaces::WrapPixels(SkImageInfo::Make(width,height,kRGBA_8888_SkColorType,kPremul_SkAlphaType),pixels,width*sizeof(uint32_t));
    bool ok=surface && hb_face_get_upem(face)==2000 && hb_face_get_glyph_count(face)==456;
    if (ok) {
        auto* canvas=surface->getCanvas();
        canvas->clear(SK_ColorWHITE);
        SkPaint paint; paint.setColor(SK_ColorBLACK); paint.setAntiAlias(true);
        constexpr struct { unsigned code, id; int xmin,ymax,w,h; } expected[] = {
            {'r',108,211,1076,850,-1076},
            {'9',142,133,1397,895,-1439},
            {'A',1,41,1377,1118,-1377},
        };
        for (unsigned i=0;i<3;++i) {
            hb_codepoint_t glyph=0;
            hb_glyph_extents_t extent {};
            if (!hb_font_get_nominal_glyph(font,expected[i].code,&glyph) || glyph!=expected[i].id
                || hb_font_get_glyph_h_advance(font,glyph)!=1200 || !hb_font_get_glyph_extents(font,glyph,&extent)
                || extent.x_bearing!=expected[i].xmin || extent.y_bearing!=expected[i].ymax
                || extent.width!=expected[i].w || extent.height!=expected[i].h) {
                ok=false; break;
            }
            Draw d{SkPathBuilder(),24.0f/2000.0f, float(7+i*28), 32.0f};
            hb_font_draw_glyph(font,glyph,draw,&d);
            auto path=d.builder.snapshot();
            if (path.isEmpty()) {ok=false;break;}
            canvas->drawPath(path,paint);
        }
        // Distinguish actual coverage from a blank image and verify the
        // expected bounded glyph regions independently and untouched margin.
        for (int i=0;i<3&&ok;++i) {
            int changed=0, antialiased=0;
            for(int y=0;y<height;++y) for(int x=7+i*28;x<7+(i+1)*28;++x) {
                auto pixel=pixels[y*width+x];
                if(pixel!=0xffffffffu) {
                    ++changed;
                    if(pixel!=0xff000000u)++antialiased;
                    if(y<10||y>33)ok=false;
                }
            }
            ok=ok&&changed>20&&antialiased>0;
        }
        for(int y=0;y<height&&ok;++y)
            for(int x=0;x<7;++x) if(pixels[y*width+x]!=0xffffffffu)ok=false;
    }
    hb_draw_funcs_destroy(draw); hb_font_destroy(font); hb_face_destroy(face); hb_blob_destroy(blob);
    return ok;
}

// The replay host gives actual shaped glyph IDs and offsets from its retained
// local font. The native adapter rasterizes their original HarfBuzz outlines
// into the existing SkCanvas; no alternate IPC or remote font identity.
struct R9ReplayGlyph { float x, y; uint32_t glyph_id; };
extern "C" SkCanvas* r9_cpu_canvas_native(void*);
extern "C" bool r9_font_draw_replay_run(void* ctx, const uint8_t* bytes, size_t len,
    const R9ReplayGlyph* glyphs, size_t count, float pixel_size, float x, float baseline,
    float ascent, uint32_t color)
{
    auto* canvas = r9_cpu_canvas_native(ctx);
    if (!canvas || !bytes || len != 57160 || !glyphs || count == 0 || count > 64
        || !std::isfinite(pixel_size) || pixel_size < 8.0f || pixel_size > 32.0f
        || !std::isfinite(x) || !std::isfinite(baseline) || !std::isfinite(ascent))
        return false;
    auto* blob = hb_blob_create_or_fail(reinterpret_cast<const char*>(bytes), static_cast<unsigned>(len),
        HB_MEMORY_MODE_READONLY, nullptr, nullptr);
    if (!blob) return false;
    auto* face = hb_face_create(blob, 0);
    auto* font = hb_font_create(face);
    auto* draw = hb_draw_funcs_create();
    hb_ot_font_set_funcs(font);
    hb_font_set_scale(font, 2000, 2000);
    hb_draw_funcs_set_move_to_func(draw, move_to, nullptr, nullptr);
    hb_draw_funcs_set_line_to_func(draw, line_to, nullptr, nullptr);
    hb_draw_funcs_set_quadratic_to_func(draw, quad_to, nullptr, nullptr);
    hb_draw_funcs_set_cubic_to_func(draw, cubic_to, nullptr, nullptr);
    hb_draw_funcs_set_close_path_func(draw, close_path, nullptr, nullptr);
    hb_draw_funcs_make_immutable(draw);
    bool ok = hb_face_get_upem(face) == 2000 && hb_face_get_glyph_count(face) == 456;
    SkPaint paint;
    paint.setColor(color);
    paint.setAntiAlias(true);
    for (size_t i = 0; i < count && ok; ++i) {
        const auto& g = glyphs[i];
        if (!std::isfinite(g.x) || !std::isfinite(g.y) || g.glyph_id == 0 || g.glyph_id >= 456) {
            ok = false;
            break;
        }
        Draw d { SkPathBuilder(), pixel_size / 2000.0f, x + g.x, baseline + g.y + ascent };
        hb_font_draw_glyph(font, g.glyph_id, draw, &d);
        auto path = d.builder.snapshot();
        if (path.isEmpty()) { ok = false; break; }
        canvas->drawPath(path, paint);
    }
    hb_draw_funcs_destroy(draw);
    hb_font_destroy(font);
    hb_face_destroy(face);
    hb_blob_destroy(blob);
    return ok;
}
