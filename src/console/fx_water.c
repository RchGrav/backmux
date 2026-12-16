/* Render the storm's water after the sky. The depth field excludes solid
 * cells. The cover field includes text below the surface. */
#include "fx_internal.h"
#include "backmux_weather.h"
#include <math.h>

static const struct fx_rgb DEEP = {22, 55, 89}, CREST = {82, 184, 213}, WHITE = {216, 228, 255};

/* Follow a parcel down an exposed wall. Each lane advances by exactly
 * the volume that crossed its lip. The same parcel passes through the bar. */
static int tracer(const struct bm_outlet *d, int lane) {
    return ((int)d->travel[lane] + 5 * lane) % 16;
}

/* Continue each half-column into the bar. A steady jet has a solid
 * interior. Only its water-air boundaries catch the crest light. */
void fx_drain_cells(const struct fx *f, struct backmux_cell cells[BM_DRAIN_WIDTH]) {
    static const uint8_t dots[2][4] = {{1, 2, 4, 64}, {8, 16, 32, 128}};
    const struct bm_outlet *d = &f->outlet;
    for (int col = 0; col < BM_DRAIN_WIDTH; col++) {
        struct backmux_cell *c = &cells[col];
        *c = (struct backmux_cell){.ch = FX_DRAIN_LABEL[col], .width = 1};
        if (!d->left) {
            c->attrs = BACKMUX_ATTR_BOLD;
            fx_set_bg(c, DEEP);
            fx_set_fg(c, CREST);
            continue;
        }
        unsigned bits = 0, total = 0;
        for (int y = 0; y < 4; y++) {
            const uint8_t *row = d->stream[y];
            for (int half = 0; half < 2; half++) {
                int x = col * 2 + half;
                total += row[x];
                if (row[x] && (!x || x + 1 == 2 * BM_DRAIN_WIDTH || !row[x - 1] || !row[x + 1] ||
                               (y && !d->stream[y - 1][x]) || tracer(d, x) == y))
                    bits |= dots[half][y];
            }
        }
        float fill = fx_clamp01(total / (8.f * 128.f));
        c->ch = bits ? 0x2800 + bits : ' ';
        fx_set_bg(c, fx_lerp(f->theme_bg, DEEP, fill));
        fx_set_fg(c, fx_lerp(DEEP, CREST, fill * 0.65f));
    }
}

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
            /* A falling sample travels one row per step. Trace its path
             * down from the ledge until it meets the pool or a glyph. */
            if (f->line_count && y + 1 < f->rows && water->cover[i + f->cols] < 128 &&
                !fx_has_text(&out->cells[i + f->cols])) {
                for (int half = 0; half < 2; half++) {
                    if (depth[half] < 0.08f) continue;
                    int x = 2 * c + half;
                    float k = fx_clamp01(depth[half]) * fade;
                    fx_dot_line(dots, x, 4 * y, x, 4 * y + 3, CREST, 0.8f * k);
                }
            }
            if (water->cover[i] == 255) {
                dots->bits[i] = 0;
                if ((under && !f->outlet.head) || depth[0] + depth[1] == 0) continue;
            }
            int a = fx_round(depth[0]), b = fx_round(depth[1]);
            dots->bits[i] &= ~(wet[0][a] | wet[1][b]);
            if (!dots->bits[i]) dots->level[i] = 0;
            const struct bm_outlet *d = &f->outlet;
            if (under && d->head > 0 && c >= d->left && c < d->left + BM_DRAIN_WIDTH) {
                for (int half = 0; half < 2; half++) {
                    int lane = 2 * (c - d->left) + half;
                    int inward = lane < BM_DRAIN_WIDTH ? 1 : -1;
                    if (!d->stream[0][lane] || water->depth[2 * i + half + inward] >= 0.5f) continue;
                    int dy = (tracer(d, lane) + 4 * (f->rows - y)) % 16;
                    if (dy < 4 && dy >= 4 - depth[half])
                        fx_dot(dots, c * 2 + half, y * 4 + dy, CREST, fade * d->stream[0][lane] / 255.f);
                }
            }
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
