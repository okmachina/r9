// Actual pinned HarfBuzz OpenType shaping, not a synthetic glyph mapper.
#include <hb.h>
#include <hb-ot.h>
#include "harfbuzz-test-fonts.h"

struct Expected {
    unsigned glyph, cluster;
    int advance;
};

static bool check_shape(const unsigned char* bytes, unsigned bytes_len, unsigned upem,
    unsigned glyph_count, const char* text, int len, const char* feature,
    const Expected* expected, unsigned expected_len)
{
    auto* blob = hb_blob_create_or_fail(reinterpret_cast<const char*>(bytes), bytes_len,
        HB_MEMORY_MODE_READONLY, nullptr, nullptr);
    if (!blob)
        return false;
    auto* face = hb_face_create(blob, 0);
    auto* font = hb_font_create(face);
    auto* buffer = hb_buffer_create();
    bool ok = hb_blob_get_length(blob) == bytes_len && hb_face_get_upem(face) == upem
        && hb_face_get_glyph_count(face) == glyph_count;
    hb_ot_font_set_funcs(font);
    hb_font_set_scale(font, 1000, 1000);
    hb_buffer_add_utf8(buffer, text, len, 0, len);
    hb_buffer_set_direction(buffer, HB_DIRECTION_LTR);
    hb_buffer_set_script(buffer, HB_SCRIPT_LATIN);
    hb_buffer_set_language(buffer, hb_language_from_string("en", -1));
    hb_feature_t parsed_feature {};
    unsigned feature_count = 0;
    if (feature) {
        ok = ok && hb_feature_from_string(feature, -1, &parsed_feature);
        feature_count = 1;
    }
    hb_shape(font, buffer, &parsed_feature, feature_count);
    unsigned info_len = 0, pos_len = 0;
    const auto* infos = hb_buffer_get_glyph_infos(buffer, &info_len);
    const auto* positions = hb_buffer_get_glyph_positions(buffer, &pos_len);
    ok = ok && hb_buffer_allocation_successful(buffer)
        && hb_buffer_get_content_type(buffer) == HB_BUFFER_CONTENT_TYPE_GLYPHS
        && info_len == expected_len && pos_len == expected_len && infos && positions;
    if (ok) {
        for (unsigned i = 0; i < expected_len; ++i) {
            ok = ok && infos[i].codepoint == expected[i].glyph
                && infos[i].cluster == expected[i].cluster
                && positions[i].x_advance == expected[i].advance
                && positions[i].y_advance == 0
                && positions[i].x_offset == 0 && positions[i].y_offset == 0;
        }
    }
    hb_buffer_destroy(buffer);
    hb_font_destroy(font);
    hb_face_destroy(face);
    hb_blob_destroy(blob);
    return ok;
}

extern "C" bool r9_actual_harfbuzz_shape()
{
    // Unicode text rendering tests GSUB-1, using upstream's original font.
    // Expected IDs and advances independently confirmed by the exact
    // host OpenType backend (not FreeType) at scale 1000.
    constexpr Expected contextual[] = {{2, 0, 500}, {3, 1, 500}, {1, 2, 500}};
    // Adobe OpenType test suite gsub4_1_simple, same original test
    // sequence. "test" substitutes a ligature and collapses its cluster.
    constexpr char ligature_input[] = "\x11\x12\x13\x14\x11\x12\x13\x16\x14";
    constexpr Expected ligature[] = {{17,0,1000}, {23,1,1000}, {17,4,1000},
        {18,5,1000}, {19,6,1000}, {22,7,1000}, {20,8,1000}};
    constexpr Expected disabled[] = {{17,0,1000}, {18,1,1000}, {19,2,1000},
        {20,3,1000}, {17,4,1000}, {18,5,1000}, {19,6,1000}, {22,7,1000}, {20,8,1000}};
    return check_shape(context_font, sizeof context_font, 1000, 4,
               "a a", 3, nullptr, contextual, sizeof contextual / sizeof contextual[0])
        && check_shape(ligature_font, sizeof ligature_font, 1500, 100,
               ligature_input, sizeof ligature_input - 1, "test", ligature,
               sizeof ligature / sizeof ligature[0])
        && check_shape(ligature_font, sizeof ligature_font, 1500, 100,
               ligature_input, sizeof ligature_input - 1, "test=0", disabled,
               sizeof disabled / sizeof disabled[0]);
}
