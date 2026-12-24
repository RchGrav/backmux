/* Render the storm's water, Beer-Lambert underwater depth attenuation,
 * plunge foam, parabolic waterfalls, rising bubbles, aquatic inhabitants,
 * post-rain rainbows, and the seven-cell bottom drain indicator. */
#include "fx_internal.h"
#include "backmux_weather.h"
#include <math.h>

static const struct fx_rgb SHALLOW = {30, 84, 124}, DEEP = {22, 55, 89}, ABYSS = {13, 35, 63},
                           CREST = {86, 192, 222}, FOAM = {218, 238, 255}, WHITE = {216, 228, 255},
                           MINNOW = {184, 222, 235}, FOWL = {228, 204, 158}, ICE = {206, 242, 255};

/* Columns beside the drain where letters give way with it. */
#define DRAIN_ROOM 2

static uint8_t classify_cell(const struct backmux_cell *c) {
    if (c->attrs & BACKMUX_ATTR_REVERSE) return 4;
    if (!c->width) return 1;
    if (!fx_has_text(c)) return 0;
    uint32_t ch = c->ch;
    if (ch >= 0x2500u && ch <= 0x259Fu) return 4;
    if ((ch > ' ' && ch <= '~' && (ch < '0' || (ch > '9' && ch < 'A') ||
         (ch > 'Z' && ch < 'a') || ch > 'z')) || ch == 0x00B7u ||
        (ch >= 0x2010 && ch <= 0x2027))
        return 3;
    if (ch >= 'A' && ch <= 'Z') ch += 'a' - 'A';
    if (ch == 'a' || ch == 'e' || ch == 'i' || ch == 'o' || ch == 'u') return 5;
    return 1;
}

/* The open drain pulls straight down through what stands over its button. */
static bool over_drain(const struct fx *f, size_t i) {
    int from = f->outlet.left - DRAIN_ROOM, col = (int)(i % (size_t)f->cols);
    return f->outlet.left > 0 && col >= from && col < from + BM_DRAIN_WIDTH + 2 * DRAIN_ROOM;
}

/* Independent of the obstacle mask. These directions only steer bubbles. */
static uint8_t bubble_path(uint32_t ch) {
    if (ch >= 'A' && ch <= 'Z') ch += 'a' - 'A';
    if (ch < 'a' || ch > 'z')
        return (ch > ' ' && ch < 127 && (ch < '0' || ch > '9')) ||
               ch == 0xb7 || (ch >= 0x2010 && ch <= 0x2027) ? 3 : 0;
    if (ch == 'a' || ch == 'e' || ch == 'i' || ch == 'o' || ch == 'u') return 3;
    return ch <= 'm' ? 1 : 2;
}

static void ocean_ledges(const struct fx *f, const struct bm_water *water, uint8_t *solid,
                         const struct backmux_snapshot *in) {
    // Only Storm can catch rain on dry text above the sea. A submerged
    // prompt or a moving pane divider must never become an underwater wall.
    for (int x = 0; x < f->cols; x++) {
        int top = f->rows;
        while (top && water->cover[(size_t)(top-1)*f->cols+x] > 32) top--;
        for (int y = 0; y + 1 < top; y++) {
            size_t i = (size_t)y*f->cols+x;
            if ((f->borders && f->borders[i]) || !fx_has_text(&in->cells[i])) continue;
            bool exposed = f->receiving;
            for (size_t k=0; !exposed && k<f->rain_count; k++) {
                const struct fx_rain_area *a = &f->rain_areas[k];
                int r = y - f->view.y - a->row, c = x - f->view.x - a->col;
                exposed = r >= 0 && r < a->rows && c >= 0 && c < a->cols;
            }
            if (exposed) solid[i] = classify_cell(&in->cells[i]);
        }
    }
}

void fx_water_mask(const struct fx *f, const struct bm_water *water, uint8_t *solid,
                   const struct backmux_snapshot *in) {
    size_t n = (size_t)f->rows * f->cols;
    uint8_t *paths = solid + n, *bypass = paths + n;
    bool draining = f->outlet.left || f->drain_mode == BM_DRAIN_OPEN || f->outlet.flow > 0;
    for (size_t i = 0; i < (size_t)f->rows * f->cols; i++) {
        const struct backmux_cell *cell = &in->cells[i];
        paths[i] = bubble_path(cell->ch);
        // Once submerged, keep the way open as the vortex draws in
        // air. Reclosing it over the funnel would cut off the discharge.
        bypass[i] = draining && water->cover && i + 2 * f->cols < n &&
                    (fx_horizontal_rule(cell->ch) || (fx_has_text(cell) && over_drain(f, i))) && (water->cover[i + 2 * f->cols] > 192 ||
                    (bypass[i] && (water->cover[i] || water->cover[i + f->cols] || f->outlet.head > 0)));
        if (f->borders && f->borders[i])
            solid[i] = f->flow_mode == BM_FLOW_PANE ? 2 : 0;
        else if (f->ops == &fx_ocean_ops) solid[i] = 0;
        else if (bypass[i]) solid[i] = 0;
        else solid[i] = classify_cell(cell);
    }
    if (f->ops == &fx_ocean_ops) {
        if (!water->cover || (!f->rain_count && !f->receiving)) return;
        ocean_ledges(f, water, solid, in);
    }
    // The solver stops at the top edge of a blocked row. Place that
    // edge at the bottom of the glyph. Pane walls stay in place.
    size_t stride = (size_t)f->cols;
    for (size_t i = (size_t)f->rows * stride; i-- > 0;) {
        if (solid[i] != 2)
            solid[i] = i >= stride && solid[i-stride] != 2 ? solid[i-stride] : 0;
    }
}

static int tracer(const struct bm_outlet *d, int lane) {
    return ((int)d->travel[lane] + 5 * lane) % 16;
}

void fx_drain_cells(const struct fx *f, struct backmux_cell cells[BM_DRAIN_WIDTH]) {
    static const uint8_t dots[2][4] = {{1, 2, 4, 64}, {8, 16, 32, 128}};
    const struct bm_outlet *d = &f->outlet;
    bool open = d->left > 0 || f->drain_mode == BM_DRAIN_OPEN ||
                (f->drain_mode == BM_DRAIN_OVERFLOW && d->opening > 0);
    for (int col = 0; col < BM_DRAIN_WIDTH; col++) {
        struct backmux_cell *c = &cells[col];
        *c = (struct backmux_cell){.ch = FX_DRAIN_LABEL[col], .width = 1};
        if (!open) {
            c->attrs = BACKMUX_ATTR_BOLD;
            fx_set_bg(c, DEEP);
            fx_set_fg(c, CREST);
            continue;
        }
        // Preserve a visible control through pauses between discharges.
        if (col >= 2 && col <= 5) {
            c->ch = "OPEN"[col - 2];
            fx_set_bg(c, ABYSS);
            fx_set_fg(c, FOAM);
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
        fx_set_fg(c, fx_lerp(DEEP, CREST, fill * 0.72f));
    }
}

static struct fx_rgb depth_color(uint8_t sub_dots, float caustic, float foam) {
    /* Beer-Lambert optical attenuation from sunlit teal shallows to deep ocean blue. */
    struct fx_rgb body = sub_dots < 12
                             ? fx_lerp(SHALLOW, DEEP, sub_dots / 12.0f)
                             : fx_lerp(DEEP, ABYSS, fx_clamp01((sub_dots - 12) / 56.0f));
    if (caustic > 0.005f) body = fx_lerp(body, CREST, fx_clamp01(caustic));
    if (foam > 0.01f) body = fx_lerp(body, FOAM, fx_clamp01(foam * 0.42f));
    return body;
}

static void submerge_at(const struct fx *f, struct backmux_cell *cell, struct fx_rgb water_bg, float fill) {
    if (fill < FX_LIGHT_MIN) return;
    if (fill >= 1.0f && !(cell->attrs & BACKMUX_ATTR_REVERSE)) fx_set_bg(cell, water_bg);
    else fx_tint(f, cell, water_bg, 0, fill);
    if (!fx_has_text(cell)) return;
    struct fx_rgb fg = fx_fg_of(f, cell);
    if (2 * fg.r + 5 * fg.g + fg.b < 920) fx_tint(f, cell, WHITE, fill * 0.66f, 0);
}

void fx_submerge(const struct fx *f, struct backmux_cell *cell, float fill) {
    submerge_at(f, cell, DEEP, fill);
}

static struct fx_rgb wfx_color(uint8_t kind) {
    switch (kind) {
    case BM_WFX_BUBBLE: return FOAM;
    case BM_WFX_FISH:   return MINNOW;
    case BM_WFX_FOWL:   return FOWL;
    case BM_WFX_ICE:    return ICE;
    case BM_WFX_GRASS:  return (struct fx_rgb){132, 182, 91};
    case BM_WFX_OCTOPUS: return (struct fx_rgb){188, 112, 255};
    case BM_WFX_GLASS:   return (struct fx_rgb){71, 238, 202};
    case BM_WFX_FIRE:    return (struct fx_rgb){255, 123, 39};
    case BM_WFX_SMOKE:   return (struct fx_rgb){181, 190, 201};
    case BM_WFX_BALL:    return (struct fx_rgb){254, 244, 219};
    case BM_WFX_TRUNK:   return (struct fx_rgb){188, 122, 67};
    case BM_WFX_ROD:     return (struct fx_rgb){212, 196, 156};
    case BM_WFX_LINE:    return (struct fx_rgb){189, 218, 225};
    case BM_WFX_SAND:    return (struct fx_rgb){235, 175, 96};
    case BM_WFX_PALM:    return (struct fx_rgb){100, 211, 132};
    case BM_WFX_ANGLER:  return (struct fx_rgb){246, 225, 187};
    case BM_WFX_LURE:    return (struct fx_rgb){255, 116, 81};
    case BM_WFX_CRICKET:return (struct fx_rgb){255, 201, 104};
    default:            return CREST;
    }
}

void fx_water_paint(const struct fx *f, const struct bm_water *water, struct fx_dots *dots, const uint8_t *solid,
                    const struct backmux_snapshot *in, struct backmux_snapshot *out,
                    const float *glow, float flash, float fade) {
    if (!water->cover || fade <= 0) return;
    static const uint8_t wet[2][5] = {{0, 64, 68, 70, 71}, {0, 128, 160, 176, 184}};
    int pw = (f->cols + 1) / 2;

    for (int y = 0; y < f->rows; y++) {
        float remainder = 0;
        for (int c = 0; c < f->cols; c++) {
            size_t i = (size_t)y * f->cols + c;
            uint8_t cov = water->cover[i];
            if (!cov) remainder = 0;
            // Clear the sky layer's stray dots behind the island. The
            // original program glyph and the cursor remain in front.
            if (f->ops == &fx_ocean_ops && water->fx_dots[i] && !fx_has_text(&in->cells[i]) &&
                in->cells[i].width == 1 && !(in->cells[i].attrs & BACKMUX_ATTR_REVERSE))
            {
                out->cells[i].ch = in->cells[i].ch;
                // Rain falls behind the castaway and his props.
                dots->bits[i] = 0;
                dots->level[i] = 0;
            }

            /* Render airborne waterfall arcs and paddling waterfowl even in cells above `cover`. */
            if (!cov) {
                if (water->fx_dots && water->fx_dots[i] && !fx_has_text(&out->cells[i])) {
                    dots->bits[i] |= water->fx_dots[i];
                    float lv = fade * (0.45f + 0.55f * (water->fx_tone[i] / 255.0f));
                    if (lv >= dots->level[i]) {
                        dots->level[i] = lv;
                        dots->color[i] = wfx_color(water->fx_kind[i]);
                    }
                }
                continue;
            }

            uint8_t sub = water->sub_depth ? water->sub_depth[i] : 12;
            float foam = water->foam && sub < 6 ? water->foam[i] / 255.0f * (1 - sub / 6.f) : 0.0f;
            const float *depth = &water->depth[2 * i];
            float slope = fabsf(depth[0] - depth[1]);
            if (c > 0 && c + 1 < f->cols)
                slope = fx_max(slope, 0.5f * fabsf(water->depth[2 * i + 2] - water->depth[2 * i - 1]));

            /* Subtle subsurface caustic shimmer near the top three submerged rows. */
            float caustic = 0.0f;
            if (sub > 0 && sub < 18) {
                float wave = sinf((float)c * 0.55f + f->t * 4.2f + (float)y * 0.9f);
                caustic = (1.0f - sub / 18.0f) * (0.045f + 0.045f * wave) * f->sky.daylight;
            }

            struct fx_rgb wbg = depth_color(sub, caustic, foam);
            bool has_text = fx_has_text(&out->cells[i]);
            bool under = y && water->cover[i - f->cols] > 32;
            float fill = fade * (cov / 255.0f);

            bool ledge = y + 1 < f->rows && solid[i + f->cols] && solid[i + f->cols] != 2;
            bool film = !under && y + 1 < f->rows &&
                        (ledge || (f->ops != &fx_ocean_ops && water->cover[i + f->cols] < 32));
            if (!film) remainder = 0;
            if (film) {
                float shallow = fminf(depth[0], depth[1]);
                fill *= shallow < 2 ? 0 : fx_smoothstep(1.f, 4.f, shallow);
            }
            else if (cov < 220 && !under && !has_text) fill *= 0.62f;
            if (under && sub < 20 && water->sub_depth && c > 0 && c + 1 < f->cols) {
                // Reflections follow the slope of the passing wave and fade with depth.
                float tilt = (float)water->sub_depth[i + 1] - water->sub_depth[i - 1];
                float light = (1 - sub / 20.f) * fminf(0.14f, 0.038f * fabsf(tilt));
                wbg = fx_lerp(wbg, tilt > 0 ? CREST : ABYSS, light);
            }
            submerge_at(f, &out->cells[i], wbg, fill);

            if (cov == 255) {
                dots->bits[i] = 0;
                dots->level[i] = 0;
            } else {
                int a = fx_round(depth[0]), b = fx_round(depth[1]);
                dots->bits[i] &= (uint8_t)~(wet[0][a] | wet[1][b]);
                if (!dots->bits[i]) dots->level[i] = 0;
            }

            /* Composite Rust-simulated underwater bubbles, schooling fish, waterfowl, & stream dots. */
            if (water->fx_dots && water->fx_dots[i] && !has_text &&
                !(out->cells[i].attrs & BACKMUX_ATTR_REVERSE)) {
                dots->bits[i] |= water->fx_dots[i];
                float lv = fade * (0.48f + 0.52f * (water->fx_tone[i] / 255.0f));
                if (lv >= dots->level[i]) {
                    dots->level[i] = lv;
                    dots->color[i] = wfx_color(water->fx_kind[i]);
                }
            }

            /* Use the background alone for the submerged body. Full-block
             * glyphs would also receive foreground lighting in later layers. */
            if (cov == 255 && depth[0] + depth[1] == 0) continue;
            if (under) continue;

            int a = fx_round(depth[0]), b = fx_round(depth[1]);
            if (film) {
                // Carry sub-dot water along the ledge. One drop spread
                // over several letters still paints a single dot.
                float left = remainder + depth[0];
                a = fx_floor(left + 0.5f);
                float right = left - a + depth[1];
                b = fx_floor(right + 0.5f);
                remainder = right - b;
            }
            if (!(a || b)) continue;

            // A terminal cell cannot show a glyph and a Braille dot
            // together. Show only the glint in the gap above the glyph.
            if (film && ledge && has_text && y && !water->cover[i - f->cols] &&
                !fx_has_text(&out->cells[i - f->cols]) && !(out->cells[i - f->cols].attrs & BACKMUX_ATTR_REVERSE)) {
                float level = (0.45f + 0.12f * fx_clamp01(slope)) * fade;
                if (a) fx_dot(dots, c * 2, y * 4 - 1, CREST, level);
                if (b) fx_dot(dots, c * 2 + 1, y * 4 - 1, CREST, level);
                continue;
            }
            float shine = flash * glow[(size_t)y * pw + c / 2];
            float whitecap = fx_clamp01(foam * 1.15f + (slope > 1.1f ? (slope - 1.1f) * 0.35f : 0.0f));
            if (!film && (shine > 0 || whitecap > 0.15f))
                fx_light(f, &out->cells[i], WHITE, 0, (shine * 0.32f + whitecap * 0.22f) * fade);

            struct fx_rgb tint = fx_lerp(CREST, FOAM, fx_clamp01(shine + whitecap * 0.85f));
            float light = (0.54f + 0.18f * fx_clamp01(slope) + shine * 0.28f + whitecap * 0.22f) * fade;
            if (a) fx_dot(dots, (float)(c * 2), (float)(y * 4 + 4 - a), tint, light);
            if (b) fx_dot(dots, (float)(c * 2 + 1), (float)(y * 4 + 4 - b), tint, light);
            /* Fill sub-crest body dot in text-free surface cells so waves look solid, not hollow lines. */
            if (!has_text && a >= 2) fx_dot(dots, (float)(c * 2), (float)(y * 4 + 5 - a), CREST, light * 0.65f);
            if (!has_text && b >= 2) fx_dot(dots, (float)(c * 2 + 1), (float)(y * 4 + 5 - b), CREST, light * 0.65f);
        }
    }
}

/* Faint translucent spectral rainbow arching across the sky when sunlight
 * breaks through during a light sun-shower or over wet post-storm ground. */
void fx_rainbow_paint(const struct fx *f, struct backmux_snapshot *out, bool has_water,
                      float rain_rate, float fade) {
    if (!has_water || f->rows < 8 || f->cols < 20 || fade <= 0.0f) return;
    if (f->sky.daylight < 0.48f || f->sky.cloud > 0.80f || rain_rate > 0.30f) return;
    float sun_clear = (1.0f - f->sky.cloud) * f->sky.daylight * (1.0f - rain_rate * 2.2f);
    float strength = fx_clamp01(sun_clear * 0.34f) * fade;
    if (strength < FX_LIGHT_MIN) return;

    /* Anti-solar point lies opposite the sun's horizontal azimuth. */
    float cx = (0.5f - 0.36f * cosf(f->sky.arc * FX_PI)) * (float)f->cols;
    float cy = (float)f->rows * 0.92f;
    float radius = fminf((float)f->cols * 0.44f, (float)f->rows * FX_ASPECT * 0.78f);
    float band_w = fmaxf(2.2f, radius * 0.095f);

    static const struct fx_rgb spectrum[7] = {
        {148, 82, 225}, {75, 118, 240}, {62, 198, 232},
        {86, 218, 128}, {238, 224, 92}, {246, 152, 72}, {238, 86, 86}
    };

    int max_r = (int)(f->rows * 0.78f);
    for (int r = 0; r < max_r; r++) {
        float dy = ((float)r + 0.5f - cy) * FX_ASPECT;
        float horizon_fade = 1.0f - fx_smoothstep((float)max_r * 0.65f, (float)max_r, (float)r);
        for (int c = 0; c < f->cols; c++) {
            struct backmux_cell *cell = fx_at(out, r, c);
            if (!cell || (cell->attrs & BACKMUX_ATTR_REVERSE)) continue;
            if (!f->theme_known && (cell->flags & BACKMUX_CELL_BG_DEFAULT)) continue;
            float dx = (float)c + 0.5f - cx;
            float dist = hypotf(dx, dy);
            float u = (dist - (radius - band_w * 0.5f)) / band_w;
            if (u <= 0.0f || u >= 1.0f) continue;
            float bell = sinf(u * FX_PI);
            float pos = u * 6.0f;
            int idx = (int)pos < 6 ? (int)pos : 5;
            struct fx_rgb hue = fx_lerp(spectrum[idx], spectrum[idx + 1], pos - (float)idx);
            fx_tint(f, cell, hue, 0.0f, strength * bell * horizon_fade * 0.42f);
        }
    }
}
