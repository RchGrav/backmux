/* Storm rendering, Beer-Lambert depth shading, persistent water, free-position
 * drains, and weather atmosphere / wildlife checks. */
#include "fx.h"
#include <assert.h>
#include <math.h>
#include <stdlib.h>
#include <string.h>

void fx_test_fill(struct fx *, float);
void fx_test_water_budget(const struct fx *, double *, double *);

enum { COLS = 40, ROWS = 12 };
static const uint8_t BAR_BLUE[3] = {22, 55, 89};

static bool is_underwater_blue(const uint8_t bg[3]) {
    /* Beer-Lambert gradient spans sunlit teal shallows {30,84,124} to abyssal {13,35,63}. */
    return bg[2] > bg[1] && bg[1] > bg[0] && bg[2] >= 55 && bg[0] <= 70;
}

static struct backmux_snapshot draw(struct fx *f, struct backmux_snapshot in, int tick) {
    struct backmux_snapshot out;
    assert(fx_draw(f, &in, NULL, &out, tick * FX_STEP_MS) == 0);
    return out;
}

static struct fx *fill(struct backmux_snapshot in, float depth) {
    struct fx *f = fx_new(FX_STORM, 77);
    fx_start(f, 0);
    fx_set_level(f, 0);
    free(draw(f, in, 0).cells);
    free(draw(f, in, 1).cells);
    fx_test_fill(f, depth);
    return f;
}

static void submerged(struct backmux_snapshot in) {
    struct fx *f = fill(in, 20);
    struct backmux_snapshot calm = draw(f, in, 1);
    for (int i = 9 * COLS; i < 11 * COLS; i++) {
        assert(is_underwater_blue(calm.cells[i].bg));
        assert(calm.cells[i].ch == in.cells[i].ch);
    }
    /* Beer-Lambert attenuation: shallow row 8 is brighter than deeper row 11. */
    int luma_top = calm.cells[8 * COLS + 5].bg[0] + calm.cells[8 * COLS + 5].bg[1] + calm.cells[8 * COLS + 5].bg[2];
    int luma_bot = calm.cells[11 * COLS + 5].bg[0] + calm.cells[11 * COLS + 5].bg[1] + calm.cells[11 * COLS + 5].bg[2];
    assert(luma_top > luma_bot);

    fx_key(f, 2, 20);
    struct backmux_snapshot dry = draw(f, in, 1);
    assert(!memcmp(calm.cells, dry.cells, ROWS * COLS * sizeof(*dry.cells)));
    free(dry.cells);
    fx_key(f, 9, 20);
    struct backmux_snapshot ripple = draw(f, in, 1);
    assert(!memcmp(calm.cells, ripple.cells, 6 * COLS * sizeof(*ripple.cells)));
    assert(memcmp(calm.cells + 8 * COLS, ripple.cells + 8 * COLS, 4 * COLS * sizeof(*ripple.cells)));
    for (int i = 0; i < ROWS * COLS; i++) assert(ripple.cells[i].ch == calm.cells[i].ch);
    free(ripple.cells);
    free(calm.cells);
    fx_free(f);

    f = fill(in, 20);
    fx_strike(f);
    for (int i = 2; i <= 40; i++) {
        struct backmux_snapshot bolt = draw(f, in, i);
        for (int j = 9 * COLS; j < ROWS * COLS; j++) {
            if (in.cells[j].ch != ' ') assert(bolt.cells[j].ch == in.cells[j].ch);
            assert(is_underwater_blue(bolt.cells[j].bg));
        }
        free(bolt.cells);
    }
    fx_free(f);
}

static void full_pool(struct backmux_snapshot in) {
    struct fx *f = fill(in, 4 * ROWS);
    fx_strike(f);
    struct backmux_snapshot full = draw(f, in, 2);
    assert(fx_phase(f) == FX_RUNNING);
    for (int i = 0; i < ROWS * COLS; i++) {
        if (in.cells[i].ch != ' ') assert(full.cells[i].ch == in.cells[i].ch);
        if (i >= COLS) assert(is_underwater_blue(full.cells[i].bg));
    }
    fx_key(f, 5, 21);
    struct backmux_snapshot ripple = draw(f, in, 2);
    assert(memcmp(full.cells, ripple.cells, ROWS * COLS * sizeof(*full.cells)));
    free(full.cells);
    free(ripple.cells);
    in.cols -= 3;
    for (int i = 3; i <= 2703; i += 5) {
        if (i == 103) {
            fx_key(f, 4, 15);
            fx_strike(f);
        }
        struct backmux_snapshot frame = draw(f, in, i);
        assert(fx_phase(f) == FX_RUNNING);
        if (i == 2703) assert(is_underwater_blue(frame.cells[0].bg));
        free(frame.cells);
    }
    fx_free(f);
}

static struct backmux_snapshot weather_frame(struct backmux_snapshot in, enum fx_kind kind, float light) {
    struct fx *f = fx_new(kind, 77);
    fx_set_sky(f, (struct bm_sky){.latitude = 0.68f, .sidereal = 1.2f, .daylight = light, .moon = 0.0f,
                                 .cloud = kind == FX_SUN ? 0 : 1}, NULL, 0);
    fx_set_water_prefs(f, BM_FLOW_ZONE, BM_DRAIN_MANUAL, false);
    fx_start(f, 0);
    for (int i = 0; i < 45; i++) free(draw(f, in, i).cells);
    struct backmux_snapshot frame = draw(f, in, 45);
    fx_free(f);
    return frame;
}

static void night_precipitation(struct backmux_snapshot in, enum fx_kind kind) {
    struct backmux_snapshot clear = weather_frame(in, FX_SUN, 0);
    struct backmux_snapshot day = weather_frame(in, kind, 1);
    struct backmux_snapshot night = weather_frame(in, kind, 0);
    int stars = 0, weather = 0;
    for (int i = 0; i < ROWS * COLS; i++) {
        if (day.cells[i].ch != ' ') {
            assert(night.cells[i].ch == day.cells[i].ch);
            if (day.cells[i].ch >= 0x2800) weather++;
        } else if (night.cells[i].ch != ' ') {
            assert(night.cells[i].ch == clear.cells[i].ch);
            stars++;
        }
    }
    assert(stars > 5 && weather > 0);
    free(clear.cells);
    free(day.cells);
    free(night.cells);
}

static void outlet(struct backmux_snapshot in) {
    struct fx *f = fill(in, 32);
    fx_world(f, NULL, true);
    fx_set_sky(f, (struct bm_sky){.daylight = 1}, NULL, 0);
    struct bm_outlet d;
    struct backmux_cell bar[BM_DRAIN_WIDTH];
    free(draw(f, in, 2).cells);
    assert(fx_drain(f, 17, false, &d));
    fx_drain_cells(f, bar);
    for (int x = 0; x < BM_DRAIN_WIDTH; x++) {
        assert(bar[x].ch == (uint32_t)FX_DRAIN_LABEL[x]);
        assert(!memcmp(bar[x].bg, BAR_BLUE, 3));
    }
    assert(fx_drain(f, 17, true, &d));
    assert(d.left == 17);
    assert(fx_drain(f, 17, true, &d)); /* toggle closes */
    assert(d.left == 0);

    /* Even with text above button column 17 ('X' at col 24), smart drain placement
     * automatically picks the unobstructed floor basin and develops a funnel! */
    assert(fx_drain(f, 17, true, &d));
    for (int i = 3; i < 65; i++) free(draw(f, in, i).cells);
    assert(fx_drain(f, 17, false, &d) && d.flow > 0 && d.head > 0);

    /* Shifting the bar button column from 17 to 7 keeps the active drain running! */
    assert(fx_drain(f, 7, false, &d) && d.left == 7 && d.flow > 0);
    fx_drain_cells(f, bar);
    assert(bar[0].ch > 0x2800 && bar[6].ch > 0x2800);

    /* Close the drain and verify the pool settles and shows DRAIN label again. */
    assert(fx_drain(f, 7, true, &d) && !d.left);
    for (int tick = 66; tick <= 160; tick++) free(draw(f, in, tick).cells);
    assert(fx_drain(f, 7, false, &d) && !d.left);
    fx_drain_cells(f, bar);
    assert(bar[1].ch == 'D' && !memcmp(bar[3].bg, BAR_BLUE, 3));
    fx_free(f);
}

static void atmosphere_and_effects(struct backmux_snapshot in) {
    /* Exercise fog, breeze, and NWS atmospheric modes while verifying glyph preservation. */
    enum bm_air airs[] = {BM_FOG, BM_HAZE, BM_SMOKE, BM_DUST_AIR, BM_HEAT, BM_COLD, BM_ICE, BM_WIND, BM_TORNADO};
    for (size_t a = 0; a < sizeof(airs) / sizeof(airs[0]); a++) {
        struct fx *f = fx_new(FX_SUN, 51);
        fx_set_sky(f, (struct bm_sky){.daylight = 0.8f, .arc = 0.35f, .air = (uint8_t)airs[a]}, NULL, 0);
        fx_start(f, 0);
        struct backmux_snapshot frame = draw(f, in, 12);
        assert(frame.cells[9 * COLS + 20].ch == in.cells[9 * COLS + 20].ch);
        free(frame.cells);
        fx_free(f);
    }
}

static void indexed_background_art(void) {
    /* 256-color background-only art (such as nyancat spaces from a recording
     * snapshot) must retain vivid color under cloud tinting and translucent water. */
    struct backmux_cell cells[ROWS * COLS];
    for (int i = 0; i < ROWS * COLS; i++) {
        uint8_t idx = (i / COLS) < 6 ? 196 : 214; /* bright red & orange 256-color spaces */
        cells[i] = (struct backmux_cell){
            .ch = ' ', .width = 1,
            .flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_INDEXED,
            .bg_idx = idx,
        };
        backmux_palette_rgb(idx, cells[i].bg);
    }
    struct backmux_snapshot in = {.rows = ROWS, .cols = COLS, .cells = cells};
    struct fx *f = fill(in, 16);
    fx_set_level(f, 0.8f);
    struct backmux_snapshot out = draw(f, in, 12);
    /* Upper row (under storm clouds) retains dominant red channel from index 196. */
    assert(out.cells[2 * COLS + 10].bg[0] > 100);
    assert(out.cells[2 * COLS + 10].bg[0] > out.cells[2 * COLS + 10].bg[2]);
    /* Lower row (submerged in pool) blends index 214 orange with underwater blue instead of black/erasure. */
    assert(out.cells[10 * COLS + 10].bg[0] > 70);
    assert(out.cells[10 * COLS + 10].bg[2] > 30);
    free(out.cells);
    fx_free(f);
}

static void water_conservation_budget(void) {
    /* Verify that cumulative sky rain emitted equals airborne drops + fractional
     * splash droplets + pool water + drained water across mixed glyph porosity,
     * wind, lightning strikes, resizes, and active draining. */
    struct backmux_cell cells_a[ROWS * COLS];
    for (int i = 0; i < ROWS * COLS; i++)
        cells_a[i] = (struct backmux_cell){.ch = ' ', .width = 1, .flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT};
    const char *shelf = "...///AAAooouuu###";
    for (int c = 0; shelf[c]; c++) cells_a[5 * COLS + 6 + c].ch = (uint32_t)shelf[c];
    for (int c = 26; c < 34; c++) cells_a[7 * COLS + c].attrs = BACKMUX_ATTR_REVERSE;
    struct backmux_snapshot in_a = {.rows = ROWS, .cols = COLS, .cells = cells_a};

    struct fx *f = fx_new(FX_STORM, 2026);
    fx_set_water_prefs(f, BM_FLOW_POROUS, BM_DRAIN_OVERFLOW, true);
    fx_set_wind(f, 0.55f);
    fx_start(f, 0);

    double emitted = 0.0, accounted = 0.0;
    for (int tick = 0; tick <= 240; tick++) {
        if (tick == 120) fx_strike(f);
        free(draw(f, in_a, tick).cells);
        if (tick % 12 == 0) {
            fx_test_water_budget(f, &emitted, &accounted);
            assert(fabs(emitted - accounted) < 0.05);
        }
    }
    assert(emitted > 15.0);

    /* Resize narrower, then wider, then open manual drain and verify conservation holds. */
    struct backmux_snapshot in_narrow = {.rows = ROWS, .cols = COLS - 6, .cells = cells_a};
    for (int tick = 241; tick <= 280; tick++) {
        free(draw(f, in_narrow, tick).cells);
        fx_test_water_budget(f, &emitted, &accounted);
        assert(fabs(emitted - accounted) < 0.08);
    }
    struct bm_outlet d;
    fx_drain(f, 12, true, &d);
    for (int tick = 281; tick <= 340; tick++) {
        free(draw(f, in_a, tick).cells);
        fx_test_water_budget(f, &emitted, &accounted);
        assert(fabs(emitted - accounted) < 0.08);
    }
    fx_free(f);
}

static void persistent_horizontal_aurora(void) {
    struct backmux_cell cells[ROWS * COLS];
    for (int i = 0; i < ROWS * COLS; i++)
        cells[i] = (struct backmux_cell){.ch = ' ', .width = 1, .flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT};
    cells[2 * COLS + 10].ch = 'H';
    cells[10 * COLS + 10].ch = 'F';
    struct backmux_snapshot in = {.rows = ROWS, .cols = COLS, .cells = cells};

    /* 1. Standalone aurora runs persistently across the horizontal upper sky until stopped. */
    struct fx *a = fx_new(FX_AURORA, 91);
    fx_start(a, 0);
    for (int tick = 0; tick < 200; tick++) free(draw(a, in, tick).cells);
    struct backmux_snapshot sky_frame = draw(a, in, 200);
    assert(fx_phase(a) == FX_RUNNING);
    assert(sky_frame.cells[2 * COLS + 10].ch == 'H' && sky_frame.cells[10 * COLS + 10].ch == 'F');
    /* Upper sky is lit horizontally across left, middle, and right columns; lower floor stays unlit. */
    assert(!(sky_frame.cells[2 * COLS + 4].flags & BACKMUX_CELL_BG_DEFAULT));
    assert(!(sky_frame.cells[2 * COLS + 20].flags & BACKMUX_CELL_BG_DEFAULT));
    assert(!(sky_frame.cells[2 * COLS + 35].flags & BACKMUX_CELL_BG_DEFAULT));
    assert(sky_frame.cells[10 * COLS + 20].flags & BACKMUX_CELL_BG_DEFAULT);
    free(sky_frame.cells);

    fx_stop(a, 200 * FX_STEP_MS);
    assert(fx_phase(a) == FX_ENDING);
    for (int tick = 201; tick <= 250 && fx_phase(a) != FX_OFF; tick++) free(draw(a, in, tick).cells);
    assert(fx_phase(a) == FX_OFF);
    fx_free(a);

    /* 2. Weather overlay: auto-lights horizontal aurora when sky.aurora > 0, suppressed when BM_AURORA_OFF. */
    struct fx *w_auto = fx_new(FX_STORM, 91), *w_off = fx_new(FX_STORM, 91);
    struct bm_sky aur_sky = {.daylight = 0.0f, .aurora = 0.85f, .latitude = 1.13f};
    fx_world(w_auto, NULL, true);
    fx_world(w_off, NULL, true);
    fx_set_level(w_auto, 0.0f);
    fx_set_level(w_off, 0.0f);
    fx_set_sky(w_auto, aur_sky, NULL, 0);
    fx_set_sky(w_off, aur_sky, NULL, 0);
    fx_set_aurora_mode(w_auto, BM_AURORA_AUTO);
    fx_set_aurora_mode(w_off, BM_AURORA_OFF);
    fx_start(w_auto, 0);
    fx_start(w_off, 0);
    struct backmux_snapshot fa = draw(w_auto, in, 30), fo = draw(w_off, in, 30);
    assert(fa.cells[2 * COLS + 20].bg[1] > fo.cells[2 * COLS + 20].bg[1] + 15);
    free(fa.cells);
    free(fo.cells);
    fx_free(w_auto);
    fx_free(w_off);
}

void test_storm_water(void) {
    persistent_horizontal_aurora();
    water_conservation_budget();
    indexed_background_art();
    struct backmux_cell cells[ROWS * COLS];
    for (int i = 0; i < ROWS * COLS; i++)
        cells[i] = (struct backmux_cell){.ch = ' ', .width = 1, .flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT};
    cells[9 * COLS + 20].ch = 'x';
    cells[9 * COLS + 21].attrs = BACKMUX_ATTR_REVERSE;
    struct backmux_snapshot in = {.rows = ROWS, .cols = COLS, .cells = cells};
    night_precipitation(in, FX_STORM);
    night_precipitation(in, FX_SNOW);
    atmosphere_and_effects(in);
    cells[9 * COLS + 20].ch = ' ';
    cells[9 * COLS + 21].attrs = 0;
    cells[9 * COLS + 24].ch = 'X';
    outlet(in);
    cells[9 * COLS + 24].ch = ' ';
    cells[9 * COLS + 20].ch = 'x';
    cells[9 * COLS + 21].attrs = BACKMUX_ATTR_REVERSE;
    submerged(in);
    full_pool(in);
    assert(cells[9 * COLS + 21].attrs == BACKMUX_ATTR_REVERSE);
    assert(cells[9 * COLS + 20].flags & BACKMUX_CELL_BG_DEFAULT);
}
