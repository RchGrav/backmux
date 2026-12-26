/* console/fx.c - the effects' lifecycle and clock, the same for every effect.
 *
 * The core starts and stops effects, steps them at FX_STEP_MS, and copies
 * the frame for them to paint on. What an effect does to the frame is in
 * its own file (fx_ripple.c, fx_storm.c, fx_burn.c, fx_vortex.c), through
 * struct fx_ops. */
#include "fx_internal.h"
#include <stdlib.h>
#include <string.h>
#include <time.h>

static const struct fx_ops *const kinds[FX_KINDS] = {
    [FX_RIPPLE] = &fx_ripple_ops,
    [FX_STORM] = &fx_storm_ops,
    [FX_BURN] = &fx_burn_ops,
    [FX_VORTEX] = &fx_vortex_ops,
    [FX_CRT_ON] = &fx_crt_on_ops,
    [FX_CRT_OFF] = &fx_crt_off_ops,
    [FX_DECRYPT] = &fx_decrypt_ops,
    [FX_MELT] = &fx_melt_ops,
    [FX_AURORA] = &fx_aurora_ops,
    [FX_SNOW] = &fx_snow_ops,
    [FX_SAND] = &fx_sand_ops,
    [FX_SUN] = &fx_sun_ops,
    [FX_FLOCK] = &fx_flock_ops,
    [FX_DUST] = &fx_dust_ops,
    [FX_FOG] = &fx_fog_ops,
    [FX_BREEZE] = &fx_breeze_ops,
};

struct fx *fx_new(enum fx_kind kind, uint32_t seed) {
    if ((int)kind < 0 || kind >= FX_KINDS) return NULL;
    struct fx *f = calloc(1, sizeof(*f));
    if (!f) return NULL;
    f->ops = kinds[kind];
    f->phase = FX_OFF;
    if (!seed) seed = (uint32_t)time(NULL) ^ (uint32_t)(uintptr_t)f;
    f->rng = seed ? seed : 0x9E3779B9u; /* xorshift stays at 0 forever */
    /* The colors backmux's exports use (screen.h, src/screen/render.c). */
    f->theme_fg = (struct fx_rgb){0xd8, 0xda, 0xdf};
    f->theme_bg = (struct fx_rgb){BACKMUX_THEME_BG_R, BACKMUX_THEME_BG_G, BACKMUX_THEME_BG_B};
    f->sky = (struct bm_sky){.arc = 0.5f, .daylight = 1, .moon = 0.5f};
    f->level = 1.0f;
    f->life_on = true;
    return f;
}

void fx_world(struct fx *f, const uint8_t *borders, bool weather) {
    f->weather = weather;
    f->borders = borders;
}

void fx_set_level(struct fx *f, float level) {
    f->level = fx_clamp01(level);
}

void fx_set_sky(struct fx *f, struct bm_sky sky, const struct bm_divider *lines, size_t count) {
    f->sky = sky;
    f->lines = lines;
    f->line_count = count;
    if (f->ops == &fx_storm_ops) f->strikes_driven = !sky.thunder;
}

void fx_set_water_prefs(struct fx *f, int flow_mode, int drain_mode, bool life) {
    if (!f) return;
    f->flow_mode = flow_mode;
    f->drain_mode = drain_mode;
    f->life_on = life;
}

void fx_set_wind(struct fx *f, float wind) {
    f->wind = fx_clamp01((wind + 1.0f) / 2.0f) * 2.0f - 1.0f;
    f->wind_set = true;
}

void fx_set_rain(struct fx *f, int option) {
    bool report = option == BM_RAIN_REPORT;
    f->steady_rain = option != BM_RAIN_BANDS;
    bool current = f->sky.source == 3 || f->sky.source == 4;
    fx_set_level(f, report ? (current ? f->sky.rain : 0) : bm_rain_option(option).level);
    f->wind_set = false;
    if (current || report) fx_set_wind(f, current ? f->sky.wind : 0);
    f->strikes_driven = report ? !current || !f->sky.thunder : f->level < 0.5f;
}

void fx_strike(struct fx *f) {
    f->strikes_driven = true;
    if (f->phase == FX_RUNNING && f->strikes < 4) f->strikes++;
}

void fx_set_theme(struct fx *f, const uint8_t fg[3], const uint8_t bg[3]) {
    f->theme_fg = (struct fx_rgb){fg[0], fg[1], fg[2]};
    f->theme_bg = (struct fx_rgb){bg[0], bg[1], bg[2]};
    f->theme_known = true;
}

void fx_guess_theme(struct fx *f, const uint8_t fg[3], const uint8_t bg[3]) {
    fx_set_theme(f, fg, bg);
    f->theme_known = false;
}

void fx_free(struct fx *f) {
    if (!f) return;
    fx_set_phase(f, FX_OFF);
    free(f);
}

const char *fx_kind_name(enum fx_kind kind) {
    return (int)kind >= 0 && kind < FX_KINDS ? kinds[kind]->name : NULL;
}

int fx_kind_of(const char *name) {
    for (int k = 0; name && k < FX_KINDS; k++)
        if (strcmp(name, kinds[k]->name) == 0) return k;
    return -1;
}

void fx_set_phase(struct fx *f, enum fx_phase phase) {
    f->phase = phase;
    if (phase != FX_OFF) return;
    if (f->begun && f->ops->release) f->ops->release(f);
    fx_free(f->background);
    f->background = NULL;
    f->outlet = (struct bm_outlet){0};
    f->drain_open = false;
    f->drain_step = false;
    bm_scene_free(f->stars);
    f->stars = NULL;
    free(f->st);
    f->st = NULL;
    f->begun = false;
}

void fx_start(struct fx *f, int64_t now) {
    fx_set_phase(f, FX_OFF); /* a start while running starts over */
    if (f->ops->state_size) {
        f->st = calloc(1, f->ops->state_size);
        if (!f->st) return;
    }
    f->phase = FX_RUNNING;
    f->clock = now;
    f->t = 0.0f;
}

void fx_stop(struct fx *f, int64_t now) {
    (void)now;
    if (f->phase == FX_OFF || f->phase == FX_ENDING) return;
    /* Not drawn yet: there is nothing on screen to finish. */
    if (!f->begun || !f->ops->end) fx_set_phase(f, FX_OFF);
    else f->ops->end(f);
}

void fx_key(struct fx *f, int row, int col) {
    if (f->phase == FX_RUNNING && f->begun && f->ops->key) f->ops->key(f, row, col);
    if (f->background && f->background->phase == FX_RUNNING && f->background->begun && f->background->ops->key)
        f->background->ops->key(f->background, row, col);
}

enum fx_phase fx_phase(const struct fx *f) {
    return f->phase;
}

int64_t fx_due_in(const struct fx *f, int64_t now) {
    if (f->phase == FX_OFF) return -1;
    if (!f->begun) return 0; /* it takes its size from the first frame */
    if (f->ops->busy && !f->ops->busy(f)) return -1;
    int64_t step_ms = f->ops->cadence_ms ? f->ops->cadence_ms(f) : FX_STEP_MS;
    int64_t d = f->clock + step_ms - now;
    // Show the in-between positions at low animation speeds without
    // advancing the solver more often or scheduling frames for dry air.
    if (f->interpolate_rain && d > FX_STEP_MS / 4) d = FX_STEP_MS / 4;
    return d < 0 ? 0 : d;
}

bool fx_cursor_shown(const struct fx *f) {
    return f->phase == FX_OFF || f->ops->cursor_shown;
}

/* Take the effect to now, one step at a time. */
static void advance(struct fx *f, const struct backmux_snapshot *in, int64_t now) {
    int64_t cadence = f->ops->cadence_ms ? f->ops->cadence_ms(f) : FX_STEP_MS;
    if (cadence > FX_STEP_MS) {
        if (now < f->clock + cadence) return;
        f->t += (float)(now - f->clock) / 1000.0f;
        if (f->ops->step) f->ops->step(f, in);
        f->clock = now;
        return;
    }
    int64_t steps = (now - f->clock) / FX_STEP_MS;
    if (steps < 0) { /* the clock went back: start counting again from now */
        f->clock = now;
        return;
    }
    if (steps > FX_MAX_STEPS) {
        f->clock = now - (int64_t)FX_MAX_STEPS * FX_STEP_MS;
        steps = FX_MAX_STEPS;
    }
    for (int64_t i = 0; i < steps && f->phase != FX_OFF; i++) {
        f->t += FX_STEP_S;
        if (f->ops->step) f->ops->step(f, in);
        f->clock += FX_STEP_MS;
    }
}

static void paint(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                  struct backmux_snapshot *out, int64_t now);

/* After rain, keep the pool and change only the sky behind it. The
 * physics still reads the original frame, so stars never dam the water. */
static void weather_background(struct fx *f, const struct backmux_snapshot *in,
                               struct backmux_snapshot *out, int64_t now) {
    if (!f->background) {
        f->background = fx_new(FX_SUN, f->rng);
        if (!f->background) return;
        fx_start(f->background, now);
    }
    struct fx *bg = f->background;
    bg->theme_known = f->theme_known;
    bg->theme_fg = f->theme_fg;
    bg->theme_bg = f->theme_bg;
    bg->life_on = f->life_on;
    fx_set_sky(bg, f->sky, NULL, 0);
    bg->borders = f->borders;
    bg->pool_depth = fx_storm_depth(f, in->rows, in->cols);
    paint(bg, in, NULL, out, now);
    bg->pool_depth = NULL;
}

/* A blank cell can show the effect even between adjacent words. */
static void preserve_glyphs(const struct backmux_snapshot *in, struct backmux_snapshot *out) {
    for (size_t i = 0; i < (size_t)out->rows * out->cols; i++) {
        const struct backmux_cell *src = &in->cells[i];
        struct backmux_cell *dst = &out->cells[i];
        if (src->ch != dst->ch && (fx_has_text(src) || !src->width || (src->attrs & BACKMUX_ATTR_CONCEAL)))
            *dst = *src;
    }
}

static int draw_over(struct fx *f, const struct backmux_snapshot *in,
                     const struct backmux_snapshot *terminal, const struct backmux_snapshot *under,
                     struct backmux_snapshot *out, int64_t now) {
    memset(out, 0, sizeof(*out));
    if (!in || (!in->cells && in->rows && in->cols)) return -1;
    size_t n = (size_t)in->rows * in->cols;
    struct backmux_cell *cells = malloc((n ? n : 1) * sizeof(*cells));
    if (!cells) return -1;
    *out = *in;
    out->cells = cells;
    if (n) memcpy(cells, in->cells, n * sizeof(*cells));
    if (n) paint(f, terminal, under, out, now);
    return 0;
}

int fx_draw(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
            struct backmux_snapshot *out, int64_t now) {
    return draw_over(f, in, in, under, out, now);
}

int fx_draw_layer(struct fx *f, const struct backmux_snapshot *sky, const struct backmux_snapshot *terminal,
                  const float *depth, struct backmux_snapshot *out, int64_t now) {
    // Only the output inherits painted pixels. Every callback, including
    // resize and first-frame setup, gets the original terminal geometry.
    if (!terminal || !terminal->cells || !sky || terminal->cols != sky->cols || terminal->rows < sky->rows)
        return -1;
    struct backmux_snapshot base = *terminal;
    base.rows = sky->rows;
    f->pool_depth = depth;
    int rc = draw_over(f, sky, &base, NULL, out, now);
    f->pool_depth = NULL;
    return rc;
}

static void paint(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                  struct backmux_snapshot *out, int64_t now) {
    if (f->phase == FX_OFF) return;
    if (f->begun && (in->rows != f->rows || in->cols != f->cols)) {
        if (f->ops->per_cell) { /* its cells are no longer the frame's */
            fx_set_phase(f, FX_OFF);
            return;
        }
        f->rows = in->rows, f->cols = in->cols;
    }
    if (!f->begun) {
        f->rows = in->rows, f->cols = in->cols;
        if (f->ops->begin && f->ops->begin(f, in) != 0) {
            fx_set_phase(f, FX_OFF); /* no room for it: the frame is shown as it is */
            return;
        }
        f->begun = true;
        f->clock = now;
    }
    advance(f, in, now);
    f->fraction = fx_clamp01((now - f->clock) / (float)FX_STEP_MS);
    if (f->phase == FX_OFF) return;
    if (f->ops == &fx_storm_ops && f->weather) {
        weather_background(f, in, out, now);
    } else if (f->sky.daylight < 1 && (f->ops == &fx_storm_ops || f->ops == &fx_snow_ops)) {
        for (size_t i = 0; i < (size_t)in->rows * in->cols; i++)
            fx_tint(f, &out->cells[i], (struct fx_rgb){20, 35, 77}, 0, 0.36f * (1 - f->sky.daylight));
    }
    if (f->ops->paint) f->ops->paint(f, in, under, out);
    if (f->ops->cursor_shown) preserve_glyphs(in, out);
    fx_repair_wide(out);
}
