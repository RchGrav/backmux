/* Adapt pane masks and the Rust weather, atmosphere, and wildlife simulation
 * to compositor cells without obscuring terminal text. */
#include "fx_internal.h"
#include "backmux_weather.h"
#include <stdlib.h>
#include <math.h>
#include <string.h>

struct scene {
    struct bm_scene *sim;
    const struct bm_sky_cell *cells;
    uint8_t *mask;
    int rows, cols, kind;
    uint32_t steps;
    float opacity;
    bool manual_snow;
};

static int scene_begin(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    struct scene *s = f->st;
    s->kind = f->ops == &fx_snow_ops ? BM_SNOW :
              f->ops == &fx_sand_ops ? BM_SAND :
              f->ops == &fx_sun_ops ? BM_SUN :
              f->ops == &fx_fog_ops ? BM_FOG_SCENE :
              BM_BREEZE_SCENE;
    s->sim = bm_scene_create(s->kind, fx_rand(f));
    return 0;
}

static void scene_release(struct fx *f) {
    struct scene *s = f->st;
    bm_scene_free(s->sim);
    free(s->mask);
}

static void scene_key(struct fx *f, int row, int col) {
    struct scene *s = f->st;
    if (s && s->sim) bm_scene_disturb(s->sim, row, col);
}

static void scene_step(struct fx *f, const struct backmux_snapshot *in) {
    struct scene *s = f->st;
    (void)in;
    s->steps++;
    s->opacity += 0.04f * (f->level - s->opacity);
}

const struct bm_sky_cell *fx_stars(struct fx *f) {
    if (f->sky.daylight >= 1) return NULL;
    if (!f->stars) f->stars = bm_scene_create(BM_SUN, 0);
    return bm_scene_stars(f->stars, f->sky, f->rows, f->cols, f->t);
}

void fx_star(const struct fx *f, struct backmux_snapshot *out, int y, int x, const struct bm_sky_cell *p, float opacity) {
    struct backmux_cell *c = fx_at(out, y, x);
    if (fx_has_text(c) || c->width != 1 || (c->attrs & BACKMUX_ATTR_REVERSE)) return;
    struct fx_rgb fg = p->kind == BM_CELL_MOON
                           ? fx_lerp((struct fx_rgb){168, 178, 202}, (struct fx_rgb){252, 248, 226}, p->tone / 255.0f)
                           : p->kind == BM_CELL_METEOR
                                 ? fx_lerp((struct fx_rgb){120, 210, 255}, (struct fx_rgb){255, 255, 255}, p->tone / 255.0f)
                                 : fx_lerp((struct fx_rgb){45, 74, 130}, (struct fx_rgb){169, 244, 255}, p->tone / 255.0f);
    fx_glyph(out, y, x, 0x2800u + p->dots, fx_lerp(fx_bg_of(f, c), fg, opacity), NULL);
}

static struct fx_rgb tint_palette(uint8_t tint, struct fx_rgb sky_default, float daylight) {
    switch (tint) {
    case BM_TINT_TWILIGHT: return (struct fx_rgb){244, 118, 76};
    case BM_TINT_FOG:      return fx_lerp((struct fx_rgb){84, 98, 118}, (struct fx_rgb){176, 190, 206}, daylight);
    case BM_TINT_HAZE:     return fx_lerp((struct fx_rgb){92, 82, 68}, (struct fx_rgb){198, 174, 132}, daylight);
    case BM_TINT_SMOKE:    return fx_lerp((struct fx_rgb){74, 58, 48}, (struct fx_rgb){152, 116, 86}, daylight);
    case BM_TINT_HEAT:     return (struct fx_rgb){248, 166, 74};
    case BM_TINT_FROST:    return (struct fx_rgb){162, 218, 255};
    case BM_TINT_TORNADO:  return fx_lerp((struct fx_rgb){28, 44, 38}, (struct fx_rgb){68, 96, 82}, daylight);
    default:               return sky_default;
    }
}

static struct fx_rgb cell_kind_color(uint8_t kind, uint8_t tone, const struct fx_rgb default_ramp[2]) {
    float t = tone / 255.0f;
    switch (kind) {
    case BM_CELL_MOON:      return fx_lerp((struct fx_rgb){174, 184, 208}, (struct fx_rgb){254, 250, 228}, t);
    case BM_CELL_METEOR:    return fx_lerp((struct fx_rgb){125, 215, 255}, (struct fx_rgb){255, 255, 255}, t);
    case BM_CELL_FIREFLY:   return fx_lerp((struct fx_rgb){124, 196, 48}, (struct fx_rgb){228, 255, 112}, t);
    case BM_CELL_BAT:       return fx_lerp((struct fx_rgb){92, 84, 128}, (struct fx_rgb){154, 146, 192}, t);
    case BM_CELL_LEAF:      return fx_lerp((struct fx_rgb){168, 92, 42}, (struct fx_rgb){238, 192, 84}, t);
    case BM_CELL_FROST:     return fx_lerp((struct fx_rgb){135, 196, 238}, (struct fx_rgb){232, 250, 255}, t);
    case BM_CELL_MIST:      return fx_lerp((struct fx_rgb){124, 142, 164}, (struct fx_rgb){204, 218, 232}, t);
    case BM_CELL_DUST_MOTE: return fx_lerp((struct fx_rgb){132, 102, 68}, (struct fx_rgb){218, 178, 118}, t);
    case BM_CELL_PORT:      return (struct fx_rgb){222, 74, 66};
    case BM_CELL_STARBOARD: return (struct fx_rgb){60, 196, 126};
    case BM_CELL_FUNNEL:    return fx_lerp((struct fx_rgb){84, 98, 94}, (struct fx_rgb){176, 192, 186}, t);
    default:                return fx_lerp(default_ramp[0], default_ramp[1], t);
    }
}

static void scene_paint(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                        struct backmux_snapshot *out) {
    (void)under;
    const struct backmux_cell *base = in->cells;
    struct scene *s = f->st;
    size_t n = (size_t)f->rows * f->cols;
    if (s->rows != f->rows || s->cols != f->cols) {
        uint8_t *mask = calloc(n, 1);
        if (!mask) {
            fx_set_phase(f, FX_OFF);
            return;
        }
        free(s->mask);
        s->mask = mask;
        s->rows = f->rows;
        s->cols = f->cols;
        s->cells = NULL;
    }
    /* A manual stop can make the sky idle immediately. Drop the cached
     * snow even if there will be no subsequent scheduled frame. */
    if (s->manual_snow && !f->sky.snow && !s->steps) s->steps = 1;
    if (s->steps) {
        s->manual_snow = f->sky.snow == 2;
        for (size_t i = 0; i < n; i++) {
            const struct backmux_cell *c = &base[i];
            bool border = f->borders && f->borders[i];
            s->mask[i] = border ? 2 : (fx_has_text(c) || !c->width || (c->attrs & BACKMUX_ATTR_REVERSE));
        }
        bm_scene_set_sky(s->sim, f->sky);
        bm_scene_set_life(s->sim, f->life_on);
        s->cells = bm_scene_advance(s->sim, f->rows, f->cols, s->mask, f->pool_depth, s->steps);
        s->steps = 0;
    }
    if (!s->cells) return;
    static const struct fx_rgb colors[][2] = {
        [BM_SNOW] = {{53, 87, 136}, {222, 246, 255}},
        [BM_SAND] = {{103, 49, 26}, {255, 210, 114}},
        [BM_SUN] = {{120, 72, 38}, {255, 231, 147}},
        [BM_FOG_SCENE] = {{116, 134, 156}, {206, 220, 234}},
        [BM_BREEZE_SCENE] = {{152, 98, 46}, {236, 198, 96}},
    };
    float noon = 1 - fabsf(2 * f->sky.arc - 1);
    struct fx_rgb warm = fx_lerp((struct fx_rgb){255, 119, 63}, colors[BM_SUN][1], noon);
    struct fx_rgb day = fx_lerp(warm, (struct fx_rgb){148, 168, 194}, f->sky.cloud);
    struct fx_rgb sky = fx_lerp((struct fx_rgb){47, 78, 161}, day, f->sky.daylight);
    struct fx_rgb cloud = fx_lerp((struct fx_rgb){145, 169, 206}, (struct fx_rgb){205, 217, 227}, f->sky.daylight);
    const struct bm_sky_cell *stars = s->kind == BM_SNOW ? fx_stars(f) : NULL;
    float height = (s->kind == BM_SUN || s->kind == BM_SNOW) && !f->sky.rain && f->sky.cloud > 0 ? f->rows * 0.4f : 0;
    float drift = f->t * (fabsf(f->sky.wind) < 0.05f ? 0.3f : 5 * f->sky.wind);

    for (int y = 0; y < f->rows; y++) {
        struct fx_cloud_row row = {0};
        float cover = 0;
        for (int x = 0; x < f->cols; x++) {
            size_t i = (size_t)y * f->cols + x;
            struct backmux_cell *c = &out->cells[i];
            const struct bm_sky_cell *p = &s->cells[i];
            if (s->kind != BM_SAND && f->pool_depth &&
                f->pool_depth[2*i] + f->pool_depth[2*i+1] >= 4) continue;
            if (p->light && !(c->attrs & BACKMUX_ATTR_REVERSE)) {
                struct fx_rgb bg_hue = tint_palette(p->tint, sky, f->sky.daylight);
                float scale = p->tint == BM_TINT_FOG ? 0.00125f : 0.0017f;
                float light = p->light * s->opacity;
                if (!f->theme_known && (c->flags & BACKMUX_CELL_BG_DEFAULT))
                    fx_set_bg(c, fx_lerp(f->theme_bg, bg_hue, light * scale));
                else fx_tint(f, c, bg_hue, 0, light * scale);
            }
            if (p->kind == BM_CELL_FIREFLY && p->dots && !(c->attrs & BACKMUX_ATTR_REVERSE) && f->theme_known) {
                fx_light(f, c, (struct fx_rgb){176, 240, 76}, 0, (p->tone / 255.0f) * 0.09f * s->opacity);
            }
            if (y < height && !(x & 1)) {
                struct fx_cloud layer = fx_cloud_sample(&row, x / 2, y, (y + 0.5f) / height,
                                                        f->sky.cloud, drift, f->t * 0.04f);
                cover = fx_cloud_cover(layer);
            }
            if (cover > 0 && !(c->attrs & BACKMUX_ATTR_REVERSE)) {
                fx_set_bg(c, fx_lerp(fx_bg_of(f, c), cloud, cover * s->opacity * 0.36f));
            }
            if (p->flakes && !fx_has_text(c) && c->width == 1 && !(c->attrs & BACKMUX_ATTR_REVERSE)) {
                fx_glyph(out, y, x, 0x2800u + p->flakes, fx_lerp(colors[BM_SNOW][0], colors[BM_SNOW][1], p->snow_tone / 255.0f), NULL);
                continue;
            }
            if (cover > 0.35f && s->kind == BM_SUN && p->kind <= BM_CELL_METEOR) continue;
            if (!p->dots && stars && stars[i].dots && cover <= 0.35f)
                fx_star(f, out, y, x, &stars[i], s->opacity);
            if (p->dots && s->kind == BM_SUN && f->sky.daylight < 0.5f && p->kind <= BM_CELL_METEOR) {
                fx_star(f, out, y, x, p, s->opacity);
                continue;
            }
            const struct backmux_cell *surface = s->kind == BM_SAND ? &base[i] : c;
            if (!p->dots || fx_has_text(surface) || surface->width != 1 || (surface->attrs & BACKMUX_ATTR_REVERSE)) continue;
            struct fx_rgb fg = cell_kind_color(p->kind, p->tone, colors[s->kind]);
            if (s->kind == BM_SAND && f->pool_depth) {
                float depth = f->pool_depth[i * 2] + f->pool_depth[i * 2 + 1];
                fg = fx_lerp(fg, fx_bg_of(f, c), 0.45f * fx_clamp01(depth / 8));
            }
            fx_glyph(out, y, x, 0x2800u + p->dots, fx_lerp(fx_bg_of(f, c), fg, s->opacity), NULL);
        }
    }
}

#define SCENE(label) { .name = label, .state_size = sizeof(struct scene), .cursor_shown = true, \
    .begin = scene_begin, .key = scene_key, .step = scene_step, .paint = scene_paint, .release = scene_release }
const struct fx_ops fx_snow_ops = SCENE("snow");
const struct fx_ops fx_sand_ops = SCENE("sand");
const struct fx_ops fx_sun_ops = SCENE("sun");

const struct fx_ops fx_fog_ops = SCENE("fog");
const struct fx_ops fx_breeze_ops = SCENE("breeze");

struct dust { struct bm_dust *sim; };

static int dust_begin(struct fx *f, const struct backmux_snapshot *in) {
    struct dust *s = f->st;
    struct bm_ink *src = calloc((size_t)f->rows * f->cols, sizeof(*src));
    if (!src) return -1;
    for (int y = 0; y < f->rows; y++) {
        for (int x = 0; x < f->cols; x++) {
            size_t i = (size_t)y * f->cols + x;
            const struct backmux_cell *c = &in->cells[i];
            if (!c->width || (!fx_has_text(c) && !(c->attrs & (BACKMUX_ATTR_REVERSE | BACKMUX_ATTR_UNDERLINE | BACKMUX_ATTR_STRIKE)))) continue;
            uint8_t ink[2][16];
            backmux_glyph_pixels(&c[0], ink);
            struct fx_rgb fg = fx_raw_fg(f, c);
            src[i].span = c->width == 2 && x + 1 < f->cols ? 2 : 1;
            for (int k = 0; k < src[i].span; k++) {
                memcpy(src[i + k].bits, ink[k], 16);
                src[i + k].rgb[0] = fg.r;
                src[i + k].rgb[1] = fg.g;
                src[i + k].rgb[2] = fg.b;
            }
        }
    }
    s->sim = bm_dust_create(f->rows, f->cols, src, fx_rand(f));
    free(src);
    return 0;
}

static void dust_release(struct fx *f) {
    bm_dust_free(((struct dust *)f->st)->sim);
}

static void dust_step(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    if (f->t >= 4.4f) fx_set_phase(f, FX_OFF);
}

static void dust_paint(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                       struct backmux_snapshot *out) {
    (void)in, (void)under;
    const struct bm_fragment *frame = bm_dust_draw(((struct dust *)f->st)->sim, f->t);
    for (int y = 0; y < f->rows; y++) {
        for (int x = 0; x < f->cols; x++) {
            size_t i = (size_t)y * f->cols + x;
            const struct bm_fragment *p = &frame[i];
            struct backmux_cell *c = &out->cells[i];
            if (p->erase) *c = fx_blank();
            if (!p->dots || fx_has_text(c) || c->width != 1 || (c->attrs & BACKMUX_ATTR_REVERSE)) continue;
            struct fx_rgb ink = {p->rgb[0], p->rgb[1], p->rgb[2]};
            float k = p->tone / 255.0f;
            struct fx_rgb tint = fx_lerp((struct fx_rgb){112, 80, 211}, ink, k);
            fx_glyph(out, y, x, 0x2800u + p->dots, fx_lerp(fx_bg_of(f, c), tint, k), NULL);
        }
    }
}

const struct fx_ops fx_dust_ops = {
    .name = "disintegrate", .state_size = sizeof(struct dust), .per_cell = true,
    .begin = dust_begin, .step = dust_step, .paint = dust_paint, .release = dust_release,
};

static struct bm_scene *snow_scene(struct fx *f) {
    if (f && f->ops == &fx_storm_ops) f = f->background;
    if (!f || !f->begun || (f->ops != &fx_sun_ops && f->ops != &fx_snow_ops)) return NULL;
    return ((struct scene *)f->st)->sim;
}

void fx_snow_pointer(struct fx *f, int b, int x, int y, bool release, uint64_t now) {
    struct bm_scene *sim = snow_scene(f);
    if (sim) bm_scene_pointer(sim, b, x, y, release, now);
}

void fx_snow_scroll(struct fx *f, int left, int top, int width, int height, unsigned lines) {
    struct bm_scene *sim = snow_scene(f);
    if (sim) bm_scene_scroll(sim, left, top, width, height, lines);
}
