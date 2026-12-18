/* Airborne rain. The pool takes ownership of each drop exactly once. */
#include "fx_rain.h"
#include <math.h>
#include <stdlib.h>

/* A smaller integration interval for free fall keeps nearby rain legible
 * without slowing the waves, changing impact energy or scaling emission. */
#define FALL_DT 0.36f

void fx_fall(struct fx_drop *d, float wind) {
    float ratio = d->vy / d->terminal;
    d->vy += FALL_DT * 0.24f * (1 - ratio * ratio);
    // Small drops approach the air velocity faster than large ones.
    d->vx += FALL_DT * (0.24f / d->terminal) * (wind - d->vx);
    d->y += FALL_DT * d->vy;
    d->x += FALL_DT * d->vx;
    d->behind = fmaxf(0, d->behind - FALL_DT * d->vy);
}

void fx_rain_areas(struct fx *f, const struct fx_rain_area *areas, size_t count, bool receiving) {
    f->rain_areas = areas;
    f->rain_count = count;
    f->receiving = receiving;
}

bool fx_rain_reserve(struct fx_rain *rain, int count) {
    if (rain->live + count <= rain->capacity) return true;
    int cap = 2 * (rain->live + count) + 64;
    struct fx_drop *p = realloc(rain->drops, (size_t)cap * sizeof(*p));
    if (!p) return false;
    rain->drops = p;
    rain->capacity = cap;
    return true;
}

static bool enters_sea(const struct fx *f, struct fx_drop d) {
    for (size_t i=0; i<f->rain_count; i++) {
        const struct fx_rain_area *a = &f->rain_areas[i];
        if (!a->sea || d.x < 2*a->col || d.x >= 2*(a->col+a->cols) ||
            d.y < 4*a->row || d.y >= 4*(a->row+a->rows)) continue;
        d.x += 2 * (a->sea->view.x - a->col);
        d.y += 4 * (a->sea->view.y - a->row);
        return fx_receive_drop(a->sea, d);
    }
    return false;
}

static void emit(struct fx *f, struct fx_rain *rain, float density, float wind) {
    static const float terminal[] = {1.05f, 1.75f, 2.55f};
    bool sleet = f->sky.air == BM_ICE || f->sky.air == BM_SLEET;
    bool regional = f->ops == &fx_ocean_ops && f->rain_count;
    int cols = regional ? 0 : f->cols;
    if (regional) {
        for (size_t i=0; i<f->rain_count; i++) cols += f->rain_areas[i].cols;
    }
    rain->source += density * cols * 0.044f;
    int release = (int)rain->source;
    rain->source -= release;
    if (!fx_rain_reserve(rain, release)) return;
    while (release-- > 0) {
        uint8_t layer = rain->emitted++ % 3;
        float speed = terminal[layer] * (sleet ? 1.25f : 1.f) * fx_randr(f, 0.86f, 1.12f);
        struct fx_drop *d = &rain->drops[rain->live++];
        float x = fx_randr(f, 0, cols * 2.f), y = fx_randr(f, -6, 0);
        if (regional) {
            // Choose an emitter in proportion to each storm pane's width.
            for (size_t j=0; j<f->rain_count; j++) {
                const struct fx_rain_area *area = &f->rain_areas[j];
                if (x < 2 * area->cols) {
                    x += 2 * (f->view.x + area->col);
                    y = 4 * (f->view.y + area->row);
                    break;
                }
                x -= 2 * area->cols;
            }
        }
        *d = (struct fx_drop){.x = x, .y = y,
                               .vx = wind * 0.45f, .vy = speed * 0.42f, .terminal = speed, .layer = layer};
    }
}

void fx_rain_step(struct fx *f, struct fx_rain *rain, float density, float wind, struct bm_pool *pool,
                  const struct bm_water *water, const uint8_t *solid) {
    float width = f->cols * 2.f;
    for (int k = 0; k < rain->live; k++) {
        struct fx_drop *d = &rain->drops[k];
        float prev = d->y;
        fx_fall(d, wind);
        if (d->x < 0 || d->x >= width) d->x -= floorf(d->x / width) * width;
        if (d->x >= width) d->x = 0;
        int x = fx_floor(d->x), row = fx_floor(d->y / 4);
        if (row < 0) continue;
        if (f->rain_count && f->ops == &fx_storm_ops && enters_sea(f, *d)) {
            rain->transferred++;
            *d = rain->drops[--rain->live];
            k--;
            continue;
        }
        int target = f->rows - 1;
        if (row < f->rows) {
            size_t i = (size_t)row * f->cols * 2 + x;
            if (solid[i / 2]) {
                // A missed drop passes behind the glyph. Test its top edge once.
                d->behind = 6;
                if (!row || solid[i / 2 - f->cols]) continue;
                // Foreground drops always land. More distant drops can
                // fall behind one branch and catch the next exposed edge.
                if (solid[i / 2] != 2) {
                    if (prev >= row * 4) continue;
                    if (!d->layer && !d->passed) {
                        d->passed = true;
                        continue;
                    }
                    if (d->layer < 2 && fx_randf(f) >= (d->layer ? 0.65f : 0.35f)) continue;
                }
                target = row - 1;
            } else {
                // Distant rain can pass behind a wet branch just as it
                // can pass behind a dry one. Test it once at the lip.
                if (d->layer != 2 && (water->cover[i / 2] < 128 ||
                    (row + 1 < f->rows && solid[i / 2 + f->cols]))) continue;
                if (d->y < row * 4 + 4 - water->depth[i]) continue;
                target = row;
            }
        }
        bm_pool_impact(pool, target, x, 1, d->vy);
        rain->collected++;
        *d = rain->drops[--rain->live];
        k--;
    }
    emit(f, rain, density, wind);
}

void fx_rain_paint(const struct fx *f, const struct fx_rain *rain, struct fx_dots *dots, float surge, float flash) {
    static const struct fx_rgb sky = {5, 8, 18}, head = {216, 228, 255}, tail = {138, 164, 200};
    static const float level[] = {0.34f, 0.62f, 1};
    bool ice = f->sky.air == BM_ICE || f->sky.air == BM_SLEET;
    float exposure = (0.34f + 0.82f * fx_clamp01(f->level * surge)) * (ice ? 0.4f : 1);
    for (int i = 0; i < rain->live; i++) {
        const struct fx_drop *d = &rain->drops[i];
        float lv = level[d->layer] * (1 - 0.05f * d->behind);
        float span = exposure * (1 - 0.16f * d->behind);
        float x = d->x + f->fraction * FALL_DT * d->vx;
        float y = d->y + f->fraction * FALL_DT * d->vy;
        fx_dot_line(dots, x, y, x - d->vx * span, y - d->vy * span,
                    fx_lerp(sky, ice ? head : tail, lv + flash * 0.3f), lv * 0.65f);
        fx_dot(dots, x, y, fx_lerp(sky, head, lv), lv);
    }
}
