/* Storm rendering, Beer-Lambert depth shading, persistent water, free-position
 * drains, and weather atmosphere / wildlife checks. */
#include "fx.h"
#include <assert.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

float fx_test_storm_height(const struct fx *, int row, int col);
float fx_test_ripple_height(const struct fx *, int row, int col);
void fx_test_fill(struct fx *, float);
void fx_test_fill_row(struct fx *, int row, float depth);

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

/* Scrollback stores palette indices without redundant RGB triples. */
static void night_text(struct backmux_snapshot in) {
    int start = 7 * COLS;
    struct backmux_cell *row = in.cells + start;
    struct backmux_cell save[4];
    memcpy(save, row, sizeof(save));
    for (int x = 0; x < 4; x++) {
        row[x].ch = 'A' + x;
        row[x].flags = BACKMUX_CELL_FG_INDEXED | BACKMUX_CELL_BG_DEFAULT;
        row[x].fg_idx = x == 0 ? 33 : 11;
    }
    row[1].attrs = BACKMUX_ATTR_DIM;
    row[2].attrs = BACKMUX_ATTR_REVERSE;
    row[3].flags = BACKMUX_CELL_FG_INDEXED | BACKMUX_CELL_BG_INDEXED;
    row[3].fg_idx = 0;
    row[3].bg_idx = 15;
    struct fx *f = fx_new(FX_STORM, 77);
    fx_set_sky(f, (struct bm_sky){.daylight = 0}, NULL, 0);
    fx_start(f, 0);
    for (int t = 0; t < 48; t++) {
        if (t == 3) fx_strike(f);
        struct backmux_snapshot frame = draw(f, in, t);
        const struct backmux_cell *out = frame.cells + start;
        if (!t) {
            assert((out[0].flags & BACKMUX_CELL_FG_INDEXED) && out[0].fg_idx == 33);
            assert(out[1].attrs & BACKMUX_ATTR_DIM);
        }
        /* Lighting must use the same blue with or without a cached palette value. */
        row[0].fg[1] = 135;
        row[0].fg[2] = 255;
        struct backmux_snapshot cached = draw(f, in, t);
        row[0].fg[1] = row[0].fg[2] = 0;
        for (int x = 0; x < 4; x++) {
            const struct backmux_cell *c = &out[x];
            assert(c->ch == row[x].ch);
            if (c->flags & BACKMUX_CELL_FG_INDEXED) {
                assert(c->fg_idx == row[x].fg_idx);
                continue;
            }
            if (x == 0) assert(!memcmp(c->fg, cached.cells[start].fg, 3));
        }
        free(cached.cells);
        free(frame.cells);
    }
    fx_free(f);
    memcpy(row, save, sizeof(save));
}

/* Compare the same animation frame with and without program text. */
static void background_behind_text(enum fx_kind kind) {
    struct backmux_cell text[ROWS * COLS], blank[ROWS * COLS];
    for (int i = 0; i < ROWS * COLS; i++) {
        text[i] = (struct backmux_cell){.width = 1, .flags = BACKMUX_CELL_BG_DEFAULT};
        if (i % 2) {
            text[i].ch = 'A';
            text[i].flags |= BACKMUX_CELL_FG_INDEXED;
            text[i].fg_idx = 33;
        } else {
            text[i].ch = 0x28ff;
            memset(text[i].fg, 102, 3);
        }
        blank[i] = text[i];
        blank[i].ch = ' ';
    }
    struct backmux_snapshot in = {.rows = ROWS, .cols = COLS, .cells = text};
    struct backmux_snapshot empty = in;
    empty.cells = blank;
    struct fx *f = fx_new(kind, 77);
    fx_set_theme(f, (uint8_t[]){216, 218, 223}, (uint8_t[]){31, 31, 31});
    fx_set_sky(f, (struct bm_sky){.arc = 0.5f, .daylight = kind == FX_SUN}, NULL, 0);
    fx_set_water_prefs(f, BM_FLOW_ZONE, BM_DRAIN_MANUAL, false);
    fx_start(f, 0);
    bool lit[2] = {false, false};
    for (int t = 0; t < 90; t++) {
        struct backmux_snapshot sky = draw(f, empty, t);
        struct backmux_snapshot frame = draw(f, in, t);
        for (int i = 0; i < ROWS * COLS; i++) {
            const struct backmux_cell *c = &frame.cells[i];
            assert(c->ch == text[i].ch && c->attrs == text[i].attrs);
            assert(c->fg_idx == text[i].fg_idx && !memcmp(c->fg, text[i].fg, 3));
            assert(c->flags == sky.cells[i].flags);
            assert((c->flags & BACKMUX_CELL_FG_INDEXED) == (text[i].flags & BACKMUX_CELL_FG_INDEXED));
            assert(!memcmp(c->bg, sky.cells[i].bg, 3));
            lit[i % 2] |= !(c->flags & BACKMUX_CELL_BG_DEFAULT);
        }
        free(sky.cells);
        free(frame.cells);
    }
    assert(lit[0] && lit[1]);
    fx_free(f);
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

    /* Text stands above the button at column 17 ('X' at col 24). The drain
     * pulls straight down through it, and the funnel opens over the button. */
    assert(fx_drain(f, 17, true, &d));
    for (int i = 3; i < 65; i++) free(draw(f, in, i).cells);
    assert(fx_drain(f, 17, false, &d) && d.flow > 0 && d.head > 0);

    /* The active drain slides after the button from column 17 to 7,
     * one column on every second step. */
    assert(fx_drain(f, 7, false, &d) && d.left == 17 && d.flow > 0);
    for (int i = 1; i <= 22; i++) {
        free(draw(f, in, 64 + i).cells);
        assert(fx_drain(f, 7, false, &d) && d.left == (i < 20 ? 17 - (i + 1) / 2 : 7) && d.flow > 0);
    }
    fx_drain_cells(f, bar);
    assert(bar[0].ch > 0x2800 && bar[6].ch > 0x2800);

    /* Close the drain and verify the pool settles and shows DRAIN label again. */
    assert(fx_drain(f, 7, true, &d) && !d.left);
    for (int tick = 87; tick <= 181; tick++) free(draw(f, in, tick).cells);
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
        assert(fx_draw_layer(sand, &sky, &in, fx_storm_depth(world, ROWS, COLS), &out, tick * FX_STEP_MS) == 0);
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

/* Compare the first wave across one row with the same key in open space. */
static float typing_peak(enum fx_kind kind, uint32_t glyph, bool reversed, int direction) {
    enum { W = 81, H = 35, X = W / 2, BAR = H / 2 };
    struct backmux_snapshot in = {.rows = H, .cols = W, .cells = calloc(W * H, sizeof(*in.cells))};
    assert(in.cells);
    for (int i = 0; i < W * H; i++)
        in.cells[i] = (struct backmux_cell){.width = 1, .ch = i / W == BAR ? glyph : ' ',
                                           .attrs = i / W == BAR && reversed ? BACKMUX_ATTR_REVERSE : 0};
    bool storm = kind == FX_STORM;
    struct fx *f = storm ? fill(in, H * 4) : fx_new(kind, 7);
    if (!storm) {
        fx_start(f, 0);
        free(draw(f, in, 0).cells);
    }
    fx_set_water_prefs(f, BM_FLOW_ZONE, BM_DRAIN_MANUAL, false);
    struct backmux_snapshot calm = draw(f, in, 1);
    fx_key(f, BAR - direction * 5, X);
    float peak = 0;
    bool visible = false;
    int target = BAR + direction * 5;
    for (int tick = 2; tick <= (storm ? 60 : 45); tick++) {
        struct backmux_snapshot out = draw(f, in, tick);
        float height = storm ? fx_test_storm_height(f, target, X) : fx_test_ripple_height(f, target, X);
        peak = fmaxf(peak, fabsf(height));
        visible |= memcmp(out.cells[target * W + X].bg, calm.cells[target * W + X].bg, 3) != 0;
        if (glyph != ' ') assert(out.cells[BAR * W + X].ch == glyph);
        free(out.cells);
    }
    free(calm.cells);
    if (peak > 0) assert(visible);
    free(in.cells);
    fx_free(f);
    return peak;
}

static void typing_bars(enum fx_kind kind) {
    for (int dir = -1; dir <= 1; dir += 2) {
        float open = typing_peak(kind, ' ', false, dir);
        assert(open > 0);
        uint32_t bars[] = {0x2500, 0x2501, 0x254c, 0x2550, 0x2588, ' '};
        for (size_t i = 0; i < sizeof(bars) / sizeof(bars[0]); i++) {
            float ratio = typing_peak(kind, bars[i], bars[i] == ' ', dir) / open;
            assert(ratio >= 0.49f && ratio <= 0.51f);
        }
        assert(typing_peak(kind, 0x2502, false, dir) == 0);
    }
}

static void prompt_between_bars(enum fx_kind kind) {
    struct backmux_cell cells[COLS * ROWS];
    const char prompt[] = "> hello this is typed in the waves";
    for (int i = 0; i < COLS * ROWS; i++) {
        int x = i % COLS, y = i / COLS;
        uint32_t ch = y == 6 && x < (int)sizeof(prompt) - 1 ? prompt[x] : ' ';
        if (y == 5 || y == 7) ch = 0x2500;
        cells[i] = (struct backmux_cell){.width = 1, .ch = ch, .fg = {218, 219, 221}, .bg = {32, 32, 32}};
    }
    struct backmux_snapshot in = {.rows = ROWS, .cols = COLS, .cells = cells};
    struct fx *f = kind == FX_STORM ? fill(in, ROWS * 4) : fx_new(kind, 1);
    if (kind == FX_RIPPLE) {
        fx_start(f, 0);
        free(draw(f, in, 0).cells);
    }
    assert(fx_cursor_shown(f));
    bool crossed = false;
    for (int tick = 2; tick < 115; tick++) {
        if (tick % 3 == 0 && tick / 3 < (int)sizeof(prompt)) fx_key(f, 6, tick / 3);
        struct backmux_snapshot out = draw(f, in, tick);
        for (int x = 0; x < COLS; x++) {
            int i = 6 * COLS + x;
            if (cells[i].ch != ' ') {
                assert(out.cells[i].ch == cells[i].ch);
                assert(!memcmp(out.cells[i].fg, cells[i].fg, 3));
                assert(out.cells[i].bg[2] < 145);
            }
            float h = kind == FX_STORM ? fx_test_storm_height(f, 3, x) : fx_test_ripple_height(f, 3, x);
            crossed |= fabsf(h) > 0.05f;
        }
        free(out.cells);
    }
    assert(crossed);
    fx_free(f);
}

static void stacked_bars(struct backmux_snapshot in) {
    for (int x = 0; x < COLS; x++) {
        in.cells[4 * COLS + x].ch = 0x2500;
        in.cells[6 * COLS + x].attrs = BACKMUX_ATTR_REVERSE;
    }
    struct fx *f = fill(in, 0);
    fx_test_fill_row(f, 4, 4);
    struct backmux_snapshot fresh = draw(f, in, 1);
    assert(is_underwater_blue(fresh.cells[4 * COLS].bg));
    assert(!is_underwater_blue(fresh.cells[11 * COLS].bg));
    free(fresh.cells);
    for (int tick = 2; tick < 850; tick++) free(draw(f, in, tick).cells);
    struct backmux_snapshot settled = draw(f, in, 850);
    const float *depth = fx_storm_depth(f, ROWS, COLS);
    assert(depth);
    for (int i = 0; i < 2 * COLS * ROWS; i++)
        assert(fabsf(depth[i] - (i / (2 * COLS) == 4 ? 4.f : 0.f)) < 0.001f);
    for (int x = 0; x < COLS; x++) {
        assert(is_underwater_blue(settled.cells[4 * COLS + x].bg));
        assert(!is_underwater_blue(settled.cells[3 * COLS + x].bg));
    }
    free(settled.cells);
    struct bm_outlet outlet;
    assert(fx_drain(f, 12, true, &outlet));
    free(draw(f, in, 851).cells);
    depth = fx_storm_depth(f, ROWS, COLS);
    assert(depth);
    float held = 0;
    for (int x = 0; x < 2 * COLS; x++) held += depth[8 * COLS + x];
    assert(held > 0.9f * 8 * COLS);
    assert(fx_drain(f, 12, true, &outlet));
    fx_set_water_prefs(f, BM_FLOW_POROUS, BM_DRAIN_MANUAL, false);
    for (int tick = 852; tick < 1000; tick++) free(draw(f, in, tick).cells);
    struct backmux_snapshot runoff = draw(f, in, 1000);
    int wet = 0;
    for (int x = 0; x < COLS; x++) {
        assert(!is_underwater_blue(runoff.cells[4 * COLS + x].bg));
        wet += is_underwater_blue(runoff.cells[11 * COLS + x].bg);
        in.cells[4 * COLS + x].ch = ' ';
        in.cells[6 * COLS + x].attrs = 0;
    }
    assert(wet >= COLS * 3 / 4);
    free(runoff.cells);
    fx_free(f);
}

double fx_test_balance(struct fx *f);

static void conserved_rain(struct backmux_snapshot in) {
    struct fx *f = fx_new(FX_STORM, 73);
    fx_start(f, 0);
    fx_set_wind(f, 0.45f);
    free(draw(f, in, 0).cells);
    for (int t = 1; t <= 330; t++) {
        if (t == 140) in.cols -= 4;
        if (t == 220) fx_set_level(f, 0);
        free(draw(f, in, t).cells);
        assert(fabs(fx_test_balance(f)) < 0.001);
        // Painting the paused clock cannot collect a particle twice.
        free(draw(f, in, t).cells);
        assert(fabs(fx_test_balance(f)) < 0.001);
    }
    fx_free(f);
}

/* Compare the same animation over open space and gaps in Braille art and text. */
static void particles_between_words(enum fx_kind kind) {
    struct backmux_cell blank[ROWS * COLS], text[ROWS * COLS];
    const uint32_t pattern[] = {0x28ff, ' ', 0x28ff, 'A', ' ', ' ', 'B', 'C'};
    for (int i = 0; i < ROWS * COLS; i++) {
        blank[i] = (struct backmux_cell){.ch = ' ', .width = 1, .flags = BACKMUX_CELL_BG_DEFAULT};
        text[i] = blank[i];
        text[i].ch = pattern[i % 8];
    }
    struct backmux_snapshot empty = {.rows = ROWS, .cols = COLS, .cells = blank};
    struct backmux_snapshot in = {.rows = ROWS, .cols = COLS, .cells = text};
    struct fx *f = fx_new(kind, 77);
    fx_start(f, 0);
    /* Use stars and dusk bats to exercise gaps without daytime birds. */
    if (kind == FX_SUN || kind == FX_FOG) fx_set_sky(f, (struct bm_sky){.daylight = kind == FX_FOG ? 0.36f : 0}, NULL, 0);
    bool art = false, words = false;
    for (int t = 0; t < 180; t++) {
        struct backmux_snapshot sky = draw(f, empty, t);
        struct backmux_snapshot frame = draw(f, in, t);
        for (int i = 0; i < ROWS * COLS; i++) {
            const struct backmux_cell *c = &frame.cells[i], *open = &sky.cells[i];
            if (text[i].ch != ' ') {
                assert(c->ch == text[i].ch);
                continue;
            }
            assert(c->ch == open->ch);
            assert(c->flags == open->flags && !memcmp(c->bg, open->bg, 3));
            if (open->ch != ' ') {
                art |= i % 8 == 1;
                words |= i % 8 == 4 || i % 8 == 5;
            }
        }
        free(frame.cells);
        free(sky.cells);
    }
    if (!art || !words) fprintf(stderr, "missing particles for effect %d art=%d words=%d\n", kind, art, words);
    assert(art && words);
    fx_free(f);
}

/* Render the same storm with different numbers of simulation steps per
 * frame. A continuous line of text must leave rain visible below it. */
static void rain_across_text(void) {
    enum { W = 86, H = 32 };
    struct backmux_cell cells[H * W];
    for (int i = 0; i < H * W; i++)
        cells[i] = (struct backmux_cell){.width = 1, .ch = i/W == 4 || i/W == 8 ? 'x' : ' '};
    struct backmux_snapshot in = {.cols = W, .rows = H, .cells = cells};
    struct fx *slow = fx_new(FX_STORM, 77), *fast = fx_new(FX_STORM, 77);
    fx_start(slow, 0);
    fx_start(fast, 0);
    fx_set_wind(slow, 0);
    fx_set_wind(fast, 0);
    int frames = 0;
    for (int t = 0; t <= 240; t++) {
        struct backmux_snapshot a = draw(slow, in, t);
        if (t % 3 == 0) {
            struct backmux_snapshot b = draw(fast, in, t);
            int rain = 0;
            for (int i = 0; i < W * H; i++) {
                assert(a.cells[i].ch == b.cells[i].ch);
                if (cells[i].ch == 'x') assert(a.cells[i].ch == 'x');
                if (i/W >= 16 && i/W < 26 && a.cells[i].ch > 0x2800 && a.cells[i].ch <= 0x28ff)
                    rain++;
            }
            if (t >= 120 && rain >= 10) frames++;
            free(b.cells);
        }
        free(a.cells);
    }
    assert(frames >= 30);
    fx_free(slow);
    fx_free(fast);
}

void test_storm_water(void) {
    rain_across_text();
    typing_bars(FX_RIPPLE);
    typing_bars(FX_STORM);
    prompt_between_bars(FX_STORM);
    prompt_between_bars(FX_RIPPLE);
    struct backmux_cell cells[ROWS * COLS];
    for (int i = 0; i < ROWS * COLS; i++)
        cells[i] = (struct backmux_cell){.ch = ' ', .width = 1, .flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT};
    cells[9 * COLS + 20].ch = 'x';
    cells[9 * COLS + 21].attrs = BACKMUX_ATTR_REVERSE;
    struct backmux_snapshot in = {.rows = ROWS, .cols = COLS, .cells = cells};
    const enum fx_kind particles[] = {FX_STORM, FX_SNOW, FX_SAND, FX_SUN, FX_FOG, FX_BREEZE};
    for (size_t i = 0; i < sizeof(particles) / sizeof(particles[0]); i++) particles_between_words(particles[i]);
    conserved_rain(in);
    background_behind_text(FX_FOG);
    background_behind_text(FX_SUN);
    night_text(in);
    stacked_bars(in);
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
    cells[9 * COLS + 18].ch = 'X'; /* The full water cell between X and x must remain solid. */
    submerged(in);
    cells[9 * COLS + 18].ch = ' ';
    full_pool(in);
    assert(cells[9 * COLS + 21].attrs == BACKMUX_ATTR_REVERSE);
    assert(cells[9 * COLS + 20].flags & BACKMUX_CELL_BG_DEFAULT);
    sand_through_weather(in);
    typing_across_rules(in);
}
