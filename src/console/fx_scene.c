/* Adapt pane masks and the Rust weather simulation to compositor cells. */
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
};

static int scene_begin(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    struct scene *s = f->st;
    s->kind = f->ops == &fx_snow_ops ? BM_SNOW : f->ops == &fx_sand_ops ? BM_SAND :
              f->ops == &fx_sun_ops ? BM_SUN : BM_FLOCK;
    s->sim = bm_scene_create(s->kind, fx_rand(f));
    return 0;
}

static void scene_release(struct fx *f) {
    struct scene *s = f->st;
    bm_scene_free(s->sim);
    free(s->mask);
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
    struct fx_rgb fg = fx_lerp((struct fx_rgb){45,74,130}, (struct fx_rgb){169,244,255}, p->tone / 255.0f);
    fx_glyph(out, y, x, 0x2800u + p->dots, fx_lerp(fx_bg_of(f, c), fg, opacity), NULL);
}

static void scene_paint(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                        struct backmux_snapshot *out) {
    (void)under;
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
    if (s->steps) {
        if (s->kind != BM_FLOCK) {
            for (size_t i = 0; i < n; i++) {
                const struct backmux_cell *c = &in->cells[i];
                s->mask[i] = fx_has_text(c) || !c->width || (c->attrs & BACKMUX_ATTR_REVERSE);
            }
        }
        bm_scene_set_sky(s->sim, f->sky);
        s->cells = bm_scene_advance(s->sim, f->rows, f->cols, s->mask, s->steps);
        s->steps = 0;
    }
    if (!s->cells) return;
    static const struct fx_rgb colors[][2] = {
        [BM_SNOW] = {{53,87,136},{222,246,255}}, [BM_SAND] = {{103,49,26},{255,210,114}},
        [BM_FLOCK] = {{106,85,187},{132,255,240}}, [BM_SUN] = {{120,72,38},{255,231,147}},
    };
    float noon = 1 - fabsf(2 * f->sky.arc - 1);
    struct fx_rgb warm = fx_lerp((struct fx_rgb){255,119,63}, colors[BM_SUN][1], noon);
    struct fx_rgb day = fx_lerp(warm, (struct fx_rgb){148,168,194}, f->sky.cloud);
    struct fx_rgb sky = fx_lerp((struct fx_rgb){47,78,161}, day, f->sky.daylight);
    struct fx_rgb cloud = fx_lerp((struct fx_rgb){145,169,206}, (struct fx_rgb){205,217,227}, f->sky.daylight);
    const struct bm_sky_cell *stars = s->kind == BM_SNOW ? fx_stars(f) : NULL;
    float height = (s->kind == BM_SUN || s->kind == BM_SNOW) && !f->sky.rain && f->sky.cloud > 0 ? f->rows * 0.4f : 0;
    float drift = f->t * (fabsf(f->sky.wind) < 0.05f ? 0.3f : 5 * f->sky.wind);
    for (int y = 0; y < f->rows; y++) {
        struct fx_cloud_row row = {0};
        float cover = 0;
        for (int x = 0; x < f->cols; x++) {
            size_t i = (size_t)y*f->cols+x;
            struct backmux_cell *c = &out->cells[i];
            const struct bm_sky_cell *p = &s->cells[i];
            if (p->light && !(c->attrs & BACKMUX_ATTR_REVERSE)) {
                float light = p->light * s->opacity;
                if (!f->theme_known && (c->flags & BACKMUX_CELL_BG_DEFAULT))
                    fx_set_bg(c, fx_lerp(f->theme_bg, sky, light / 550));
                else fx_tint(f, c, sky, 0, light * 0.0017f);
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
                fx_glyph(out, y, x, 0x2800u + p->flakes, colors[BM_SNOW][1], NULL);
                continue;
            }
            if (cover > 0.35f && s->kind == BM_SUN) continue;
            if (!p->dots && stars && stars[i].dots && cover <= 0.35f)
                fx_star(f, out, y, x, &stars[i], s->opacity);
            if (p->dots && s->kind == BM_SUN && f->sky.daylight < 0.5f) {
                fx_star(f, out, y, x, p, s->opacity);
                continue;
            }
            if (!p->dots || fx_has_text(c) || c->width != 1 || (c->attrs & BACKMUX_ATTR_REVERSE)) continue;
            const struct fx_rgb *ramp = colors[s->kind];
            struct fx_rgb fg = fx_lerp(ramp[0], ramp[1], p->tone / 255.0f);
            fx_glyph(out, y, x, 0x2800u + p->dots, fx_lerp(fx_bg_of(f, c), fg, s->opacity), NULL);
        }
    }
}

#define SCENE(label) { .name = label, .state_size = sizeof(struct scene), .cursor_shown = true, \
    .begin = scene_begin, .step = scene_step, .paint = scene_paint, .release = scene_release }
const struct fx_ops fx_snow_ops = SCENE("snow");
const struct fx_ops fx_sand_ops = SCENE("sand");
const struct fx_ops fx_sun_ops = SCENE("sun");
const struct fx_ops fx_flock_ops = SCENE("flock");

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
            backmux_glyph_pixels(c, ink);
            struct fx_rgb fg = fx_raw_fg(f, c);
            src[i].span = c->width == 2 && x + 1 < f->cols ? 2 : 1;
            for (int k = 0; k < src[i].span; k++) {
                memcpy(src[i+k].bits, ink[k], 16);
                src[i+k].rgb[0] = fg.r;
                src[i+k].rgb[1] = fg.g;
                src[i+k].rgb[2] = fg.b;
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
            struct fx_rgb tint = fx_lerp((struct fx_rgb){112,80,211}, ink, k);
            fx_glyph(out, y, x, 0x2800u + p->dots, fx_lerp(fx_bg_of(f, c), tint, k), NULL);
        }
    }
}

const struct fx_ops fx_dust_ops = {
    .name = "disintegrate", .state_size = sizeof(struct dust), .per_cell = true,
    .begin = dust_begin, .step = dust_step, .paint = dust_paint, .release = dust_release,
};
