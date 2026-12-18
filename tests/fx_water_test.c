/* Storm rendering, Beer-Lambert depth shading, persistent water, free-position
 * drains, and weather atmosphere / wildlife checks. */
#include "fx.h"
#include <assert.h>
#include <stdlib.h>
#include <string.h>

void fx_test_fill(struct fx *, float);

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

static void sand_through_weather(struct backmux_snapshot in) {
    struct fx *world = fill(in, 20);
    struct fx *sand = fx_new(FX_SAND, 42);
    fx_start(sand, 0);
    free(draw(sand, in, 0).cells);
    fx_key(sand, 4, 5);
    struct backmux_snapshot sky = draw(world, in, 1);
    /* A continuous row of painted lightning would trap every grain if
     * the solver mistook the weather for terminal content. */
    for (int x = 0; x < COLS; x++) sky.cells[6 * COLS + x].ch = 0x28ff;
    bool sunk = false;
    for (int tick = 1; tick <= 120; tick++) {
        struct backmux_snapshot out;
        assert(fx_draw_layer(sand, &sky, &in, world, &out, tick * FX_STEP_MS) == 0);
        for (int x = 0; x < 12; x++) {
            int i = (ROWS - 1) * COLS + x;
            sunk |= out.cells[i].ch > 0x2800 && out.cells[i].ch != sky.cells[i].ch;
        }
        assert(out.cells[9 * COLS + 20].ch == 'x');
        free(out.cells);
    }
    assert(sunk);
    free(sky.cells);
    fx_free(sand);
    fx_free(world);
}

static void typing_across_rules(struct backmux_snapshot in) {
    struct fx *f = fx_new(FX_RIPPLE, 9);
    fx_start(f, 0);
    fx_set_theme(f, (uint8_t[]){210, 215, 220}, (uint8_t[]){30, 35, 40});
    for (int x = 0; x < COLS; x++) {
        in.cells[2 * COLS + x].ch = 0x2500;
        in.cells[9 * COLS + x].attrs = BACKMUX_ATTR_REVERSE;
    }
    free(draw(f, in, 0).cells);
    fx_key(f, 6, COLS / 2);
    bool above = false, below = false;
    for (int t = 1; t <= 24; t++) {
        struct backmux_snapshot out = draw(f, in, t);
        above |= !(out.cells[COLS / 2].flags & BACKMUX_CELL_BG_DEFAULT);
        below |= !(out.cells[11 * COLS + COLS / 2].flags & BACKMUX_CELL_BG_DEFAULT);
        assert(out.cells[2 * COLS + COLS / 2].ch == 0x2500);
        free(out.cells);
    }
    assert(above && below);
    fx_free(f);
}

void test_storm_water(void) {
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
    sand_through_weather(in);
    typing_across_rules(in);
}
