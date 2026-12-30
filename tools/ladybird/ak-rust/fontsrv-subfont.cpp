// Native classic fontsrv raster provider for trusted installed SFNT only.
// Based on the original Plan9port fontsrv/x11.c range/packing convention:
// bitmap x offsets are independent of advances; row padding is 32-bit.
// Native HarfBuzz gives design units and actual Skia fills the outlines;
// this is intentionally not FreeType's host-specific hinting algorithm.
#include <hb.h>
#include <hb-ot.h>
#include "include/core/SkCanvas.h"
#include "include/core/SkColor.h"
#include "include/core/SkImageInfo.h"
#include "include/core/SkPaint.h"
#include "include/core/SkPath.h"
#include "include/core/SkPathBuilder.h"
#include "include/core/SkSurface.h"
#include <cstddef>
#include <cstdint>

namespace {
constexpr unsigned count=32;
constexpr unsigned max_width=2048;
constexpr unsigned max_height=127;
struct Glyph {
    unsigned id;
    int left, top, right, bottom, advance;
    bool draw;
};
struct Draw {
    SkPathBuilder path;
    float factor, x, baseline;
    SkPoint point(float px,float py) const { return SkPoint::Make(x+factor*px,baseline-factor*py); }
};
void move(hb_draw_funcs_t*,void* p,hb_draw_state_t*,float x,float y,void*) {
    auto& d=*static_cast<Draw*>(p); d.path.moveTo(d.point(x,y));
}
void line(hb_draw_funcs_t*,void* p,hb_draw_state_t*,float x,float y,void*) {
    auto& d=*static_cast<Draw*>(p); d.path.lineTo(d.point(x,y));
}
void quad(hb_draw_funcs_t*,void* p,hb_draw_state_t*,float a,float b,float x,float y,void*) {
    auto& d=*static_cast<Draw*>(p); d.path.quadTo(d.point(a,b),d.point(x,y));
}
void cubic(hb_draw_funcs_t*,void* p,hb_draw_state_t*,float a,float b,float c,float e,float x,float y,void*) {
    auto& d=*static_cast<Draw*>(p); d.path.cubicTo(d.point(a,b),d.point(c,e),d.point(x,y));
}
void close(hb_draw_funcs_t*,void* p,hb_draw_state_t*,void*) {
    static_cast<Draw*>(p)->path.close();
}
struct Engine {
    hb_blob_t* blob;
    hb_face_t* face;
    hb_font_t* font;
    hb_draw_funcs_t* funcs;
    unsigned units;
    Engine(const uint8_t* bytes,unsigned length)
        : blob(hb_blob_create_or_fail(reinterpret_cast<const char*>(bytes),length,HB_MEMORY_MODE_READONLY,nullptr,nullptr)),
          face(blob?hb_face_create(blob,0):nullptr),font(face?hb_font_create(face):nullptr),
          funcs(hb_draw_funcs_create()),units(face?hb_face_get_upem(face):0)
    {
        if(font && units) {
            hb_ot_font_set_funcs(font);
            hb_font_set_scale(font,static_cast<int>(units),static_cast<int>(units));
        }
        hb_draw_funcs_set_move_to_func(funcs,move,nullptr,nullptr);
        hb_draw_funcs_set_line_to_func(funcs,line,nullptr,nullptr);
        hb_draw_funcs_set_quadratic_to_func(funcs,quad,nullptr,nullptr);
        hb_draw_funcs_set_cubic_to_func(funcs,cubic,nullptr,nullptr);
        hb_draw_funcs_set_close_path_func(funcs,close,nullptr,nullptr);
        hb_draw_funcs_make_immutable(funcs);
    }
    Engine(const Engine&)=delete;
    Engine& operator=(const Engine&)=delete;
    ~Engine() {
        hb_draw_funcs_destroy(funcs);
        if(font) hb_font_destroy(font);
        if(face) hb_face_destroy(face);
        if(blob) hb_blob_destroy(blob);
    }
};
int64_t floor_div(int64_t n,int64_t d) {
    return n/d-(n%d<0?1:0);
}
int64_t ceil_div(int64_t n,int64_t d) {
    return n/d+(n%d>0?1:0);
}
// Fields are native little-endian C ABI. Rust serializes the classic
// six-byte Fontchar itself; no C struct is directly exposed over 9P.
struct Info {uint16_t x;uint8_t top,bottom;int8_t left;uint8_t width;};
static_assert(sizeof(Info)==6);
struct Metrics {uint16_t width;uint8_t height,ascent;};
static_assert(sizeof(Metrics)==4);
}
// Borrowed trusted SFNT; no persistent native engine object escapes.
// Caller supplies bounded scratch RGBA and byte buffers. On failure all
// output must be discarded, not published as a partial subfont.
extern "C" bool r9_classic_subfont(const uint8_t* bytes,size_t length,
    uint32_t first,unsigned points,bool antialias,
    uint32_t* rgba,size_t rgba_capacity,uint8_t* bitmap,size_t bitmap_capacity,
    Info* info,size_t info_count,Metrics* metrics)
{
    if(!bytes||length==0||length>10*1024*1024||!rgba||!bitmap||!info||!metrics
        ||info_count!=count+1||first%count!=0||first>0x110000-count
        ||points==0||points>48) return false;
    Engine engine(bytes,static_cast<unsigned>(length));
    if(!engine.blob||!engine.font||!engine.units||engine.units>16384) return false;
    const int64_t numerator=4*points, denominator=3*engine.units; // 96 dpi
    auto floor_px=[&](int64_t n){return floor_div(n*numerator,denominator);};
    auto ceil_px=[&](int64_t n){return ceil_div(n*numerator,denominator);};
    hb_font_extents_t extents{};
    if(!hb_font_get_h_extents(engine.font,&extents)||extents.ascender<0||extents.descender>0) return false;
    auto ascent=ceil_px(extents.ascender);
    auto descent=ceil_px(-int64_t(extents.descender));
    auto height=ascent+descent;
    if(height<=0||height>max_height||ascent>height) return false;
    Glyph glyphs[count]{};
    unsigned used=0;
    for(unsigned i=0;i<count;++i) {
        auto& g=glyphs[i];
        hb_codepoint_t id=0;
        auto rune=first+i;
        bool exists=hb_font_get_nominal_glyph(engine.font,rune,&id);
        // A genuine .notdef from the installed face provides rune zero
        // when absent (the original x11 provider drew a fallback logo).
        // Other missing glyphs remain zero-advance empty entries.
        if(!exists&&rune!=0) continue;
        auto advance_units=hb_font_get_glyph_h_advance(engine.font,id);
        auto advance=floor_div(2*int64_t(advance_units)*numerator+denominator,2*denominator);
        // The classic Fontchar width is the pen advance, not its
        // bitmap width. A mapped combining mark or fraction slash can
        // have zero advance and an actual outline; preserve that ink.
        if(advance<0||advance>255) return false;
        g.id=id;
        g.advance=static_cast<int>(advance);
        hb_glyph_extents_t ext{};
        if(!hb_font_get_glyph_extents(engine.font,id,&ext)||ext.width==0||ext.height==0) continue;
        if(ext.width<0||ext.height>0) return false;
        auto left=floor_px(ext.x_bearing),right=ceil_px(int64_t(ext.x_bearing)+ext.width);
        auto top=ascent-ceil_px(ext.y_bearing),bottom=ascent-floor_px(int64_t(ext.y_bearing)+ext.height);
        if(left<-128||left>127||right<left||right-left>max_width||top<0||bottom>height||top>=bottom) return false;
        g.left=static_cast<int>(left);g.right=static_cast<int>(right);
        g.top=static_cast<int>(top);g.bottom=static_cast<int>(bottom);
        g.draw=true;
        used+=static_cast<unsigned>(right-left);
        if(used>max_width) return false;
    }
    unsigned align=antialias?4:32;
    unsigned width=((used?used:1)+align-1)&~(align-1);
    size_t pixel_count=size_t(width)*static_cast<unsigned>(height);
    size_t stride=antialias?width:width/8;
    if(width>max_width||pixel_count>rgba_capacity||stride*height>bitmap_capacity) return false;
    auto surface=SkSurfaces::WrapPixels(SkImageInfo::Make(static_cast<int>(width),static_cast<int>(height),
        kRGBA_8888_SkColorType,kPremul_SkAlphaType),rgba,width*sizeof(uint32_t));
    if(!surface) return false;
    auto* canvas=surface->getCanvas();
    canvas->clear(SK_ColorBLACK);
    SkPaint paint;
    paint.setColor(SK_ColorWHITE);
    paint.setAntiAlias(antialias);
    unsigned x=0;
    for(unsigned i=0;i<count;++i) {
        auto& g=glyphs[i];
        info[i]={static_cast<uint16_t>(x),static_cast<uint8_t>(g.top),static_cast<uint8_t>(g.bottom),
            static_cast<int8_t>(g.left),static_cast<uint8_t>(g.advance)};
        if(!g.draw) continue;
        unsigned span=static_cast<unsigned>(g.right-g.left);
        Draw draw{SkPathBuilder(),static_cast<float>(numerator)/static_cast<float>(denominator),
            static_cast<float>(x)-static_cast<float>(g.left),static_cast<float>(ascent)};
        hb_font_draw_glyph(engine.font,g.id,engine.funcs,&draw);
        auto path=draw.path.snapshot();
        if(path.isEmpty()) return false;
        canvas->save();
        canvas->clipRect(SkRect::MakeLTRB(static_cast<float>(x),static_cast<float>(g.top),
            static_cast<float>(x+span),static_cast<float>(g.bottom)),SkClipOp::kIntersect,false);
        canvas->drawPath(path,paint);
        canvas->restore();
        x+=span;
    }
    info[count]={static_cast<uint16_t>(x),0,0,0,0};
    for(size_t i=0;i<stride*height;++i) bitmap[i]=0;
    for(unsigned row=0;row<static_cast<unsigned>(height);++row) for(unsigned col=0;col<width;++col) {
        auto pixel=rgba[size_t(row)*width+col];
        auto grey=static_cast<uint8_t>(pixel);
        if(pixel!=(0xff000000U|uint32_t(grey)*0x010101U)) return false;
        auto at=size_t(row)*stride+(antialias?col:col/8);
        if(antialias) bitmap[at]=grey;
        else {
            if(grey!=0&&grey!=255) return false;
            if(grey) bitmap[at]|=static_cast<uint8_t>(0x80U>>(col%8));
        }
    }
    *metrics={static_cast<uint16_t>(width),static_cast<uint8_t>(height),static_cast<uint8_t>(ascent)};
    return true;
}

// Installed face metadata: use the actual OpenType name and cmap,
// not a fixed table supplied by the browser. A caller may cache these
// immutable facts for the lifetime of its read-only installed face.
extern "C" bool r9_classic_face_info(const uint8_t* bytes,size_t length,unsigned points,
    char* name,unsigned name_capacity,uint32_t* ranges,size_t range_capacity,size_t* range_count,
    uint8_t* height_out,uint8_t* ascent_out)
{
    if(!bytes||length==0||length>10*1024*1024||points==0||points>48||
        !name||name_capacity<2||name_capacity>256||!ranges||range_capacity==0||
        !range_count||!height_out||!ascent_out) return false;
    Engine engine(bytes,static_cast<unsigned>(length));
    if(!engine.blob||!engine.font||!engine.units||engine.units>16384) return false;
    unsigned limit=name_capacity;
    auto wanted=hb_ot_name_get_utf8(engine.face,HB_OT_NAME_ID_POSTSCRIPT_NAME,
        HB_LANGUAGE_INVALID,&limit,name);
    // hb_ot_name_get_utf8 returns the total UTF-8 string length and
    // the actual number of bytes written through limit. Require full
    // output and a canonical, non-path-component PostScript name.
    if(wanted==0||wanted>=name_capacity||limit!=wanted||name[limit]!='\0') return false;
    if((limit==1&&name[0]=='.')||(limit==2&&name[0]=='.'&&name[1]=='.')) return false;
    for(unsigned i=0;i<limit;++i) {
        unsigned char c=static_cast<unsigned char>(name[i]);
        if(c<=32||c>=127||c=='/'||c=='\\') return false;
    }
    hb_font_extents_t extents{};
    if(!hb_font_get_h_extents(engine.font,&extents)||extents.ascender<0||extents.descender>0) return false;
    const int64_t numerator=4*points,denominator=3*engine.units;
    auto ascent=ceil_div(int64_t(extents.ascender)*numerator,denominator);
    auto height=ascent+ceil_div(-int64_t(extents.descender)*numerator,denominator);
    if(height<=0||height>max_height||ascent>height) return false;
    auto* set=hb_set_create();
    hb_face_collect_unicodes(engine.face,set);
    bool ok=hb_set_allocation_successful(set);
    hb_codepoint_t rune=HB_SET_VALUE_INVALID;
    size_t used=1;
    ranges[0]=0; // classic libdraw requires a rune-zero fallback
    while(ok&&hb_set_next(set,&rune)) {
        if(rune>=0x110000|| (rune>=0xd800&&rune<=0xdfff)) continue;
        uint32_t range=rune/count;
        if(range==ranges[used-1]) continue;
        if(used==range_capacity) {ok=false;break;}
        ranges[used++]=range;
    }
    hb_set_destroy(set);
    if(!ok) return false;
    *range_count=used;
    *height_out=static_cast<uint8_t>(height);
    *ascent_out=static_cast<uint8_t>(ascent);
    return true;
}
