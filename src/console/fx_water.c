/* Render the storm's water after the sky. The depth field excludes solid
 * cells. The cover field includes text below the surface. */
#include "fx_internal.h"
#include "backmux_weather.h"
#include <math.h>

static const struct fx_rgb DEEP = {22, 55, 89}, CREST = {82, 184, 213}, WHITE = {216, 228, 255};

void fx_submerge(const struct fx *f, struct backmux_cell *cell, float fill) {
    if (fill < FX_LIGHT_MIN) return;
    if (fill >= 1 && !(cell->attrs & BACKMUX_ATTR_REVERSE)) fx_set_bg(cell, DEEP);
    else fx_tint(f, cell, DEEP, 0, fill);
    if (!fx_has_text(cell)) return;
    // Keep dark text readable as its original background disappears.
    struct fx_rgb fg = fx_fg_of(f, cell);
    if (2 * fg.r + 5 * fg.g + fg.b < 900) fx_tint(f, cell, WHITE, fill * 0.64f, 0);
}

void fx_water_paint(const struct fx *f, const struct bm_water *water, struct fx_dots *dots,
                    struct backmux_snapshot *out, const float *glow, float flash, float fade) {
    if (!water->cover || fade <= 0) return;
    // Braille bits below the waterline, indexed by depth in each half-cell.
    static const uint8_t wet[2][5] = {{0, 64, 68, 70, 71}, {0, 128, 160, 176, 184}};
    int pw = (f->cols + 1) / 2;
    for (int y = 0; y < f->rows; y++) {
        for (int c = 0; c < f->cols; c++) {
            size_t i = (size_t)y * f->cols + c;
            if (!water->cover[i]) continue;
            fx_submerge(f, &out->cells[i], fade * water->cover[i] / 255.0f);
            bool under = y && water->cover[i - f->cols] > 32;
            const float *depth = &water->depth[2 * i];
            if (water->cover[i] == 255) {
                dots->bits[i] = 0;
                if (under || depth[0] + depth[1] == 0) continue;
            }
            int a = fx_round(depth[0]), b = fx_round(depth[1]);
            dots->bits[i] &= ~(wet[0][a] | wet[1][b]);
            if (!dots->bits[i]) dots->level[i] = 0;
            if (under || !(a || b)) continue;
            float shine = flash * glow[(size_t)y * pw + c / 2];
            if (shine > 0) fx_light(f, &out->cells[i], WHITE, 0, shine * fade * 0.32f);
            struct fx_rgb tint = fx_lerp(CREST, WHITE, shine);
            float light = (0.52f + 0.15f * fx_clamp01(fabsf(depth[0] - depth[1])) + shine * 0.28f) * fade;
            if (a) fx_dot(dots, c * 2, y * 4 + 4 - a, tint, light);
            if (b) fx_dot(dots, c * 2 + 1, y * 4 + 4 - b, tint, light);
        }
    }
}
