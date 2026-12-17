/* tests/fx_test.c - unit tests for console visual effects. */
#include "fx.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static struct backmux_snapshot make_snap(uint16_t rows, uint16_t cols, uint32_t ch) {
    struct backmux_snapshot s;
    memset(&s, 0, sizeof(s));
    s.rows = rows;
    s.cols = cols;
    size_t n = (size_t)rows * (size_t)cols;
    s.cells = calloc(n ? n : 1, sizeof(*s.cells));
    assert(s.cells != NULL);
    for (size_t i = 0; i < n; i++) {
        s.cells[i].ch = ch;
        s.cells[i].width = 1;
        s.cells[i].flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT;
    }
    return s;
}

static void test_names(void) {
    const char *expected[FX_KINDS] = {
        [FX_RIPPLE] = "ripple",
        [FX_STORM] = "storm",
        [FX_BURN] = "burn",
        [FX_VORTEX] = "vortex",
        [FX_CRT_ON] = "crt-on",
        [FX_CRT_OFF] = "crt-off",
        [FX_DECRYPT] = "decrypt",
        [FX_MELT] = "melt",
        [FX_AURORA] = "aurora",
        [FX_SNOW] = "snow",
        [FX_SAND] = "sand",
        [FX_SUN] = "sun",
        [FX_FLOCK] = "flock",
        [FX_DUST] = "disintegrate",
        [FX_FOG] = "fog",
        [FX_BREEZE] = "breeze",
    };
    for (int k = 0; k < FX_KINDS; k++) {
        const char *name = fx_kind_name((enum fx_kind)k);
        assert(name != NULL);
        assert(strcmp(name, expected[k]) == 0);
        assert(fx_kind_of(name) == k);
    }
    assert(fx_kind_name(FX_KINDS) == NULL);
    assert(fx_kind_of("unknown") == -1);
    assert(fx_kind_of(NULL) == -1);
}

static void test_self_ending(enum fx_kind kind) {
    struct backmux_snapshot in = make_snap(24, 80, 'A');
    struct backmux_snapshot out;
    struct fx *f = fx_new(kind, 42);
    assert(f != NULL);
    assert(fx_phase(f) == FX_OFF);
    assert(fx_due_in(f, 0) == -1);

    const uint8_t fg[3] = {0xd8, 0xda, 0xdf};
    const uint8_t bg[3] = {0x16, 0x18, 0x1d};
    fx_set_theme(f, fg, bg);

    int64_t now = 1000;
    fx_start(f, now);
    assert(fx_phase(f) == FX_RUNNING);
    assert(fx_due_in(f, now) == 0);
    assert(fx_cursor_shown(f) == (kind == FX_AURORA));

    int steps = 0;
    while (fx_phase(f) != FX_OFF && steps < 1200) {
        assert(fx_draw(f, &in, NULL, &out, now) == 0);
        assert(out.rows == in.rows && out.cols == in.cols);
        free(out.cells);
        now += FX_STEP_MS;
        steps++;
    }
    assert(fx_phase(f) == FX_OFF);
    assert(fx_due_in(f, now) == -1);

    fx_free(f);
    free(in.cells);
}

static void test_transition(enum fx_kind kind, bool bursts_out) {
    struct backmux_snapshot in = make_snap(24, 80, 'X');
    struct backmux_snapshot under = make_snap(24, 80, 'Y');
    struct backmux_snapshot out;
    struct fx *f = fx_new(kind, 123);
    assert(f != NULL);

    int64_t now = 2000;
    fx_start(f, now);
    assert(fx_phase(f) == FX_RUNNING);

    int steps = 0;
    while (fx_phase(f) == FX_RUNNING && steps < 500) {
        assert(fx_draw(f, &in, &under, &out, now) == 0);
        assert(out.rows == in.rows && out.cols == in.cols);
        if (kind == FX_BURN) {
            for (size_t i = 0; i < (size_t)out.rows * out.cols; i++) {
                uint32_t ch = out.cells[i].ch;
                assert(ch == 'X' || ch == 'Y' || (ch > 0x2800 && ch <= 0x28ff));
            }
        }
        free(out.cells);
        now += FX_STEP_MS;
        steps++;
    }
    assert(fx_phase(f) == FX_COVERED);
    if (kind == FX_BURN) {
        for (int i = 0; i < 100; i++) {
            assert(fx_draw(f, &in, &under, &out, now) == 0);
            if (i == 99) assert(!memcmp(out.cells, under.cells, (size_t)in.rows * in.cols * sizeof(*out.cells)));
            free(out.cells);
            now += FX_STEP_MS;
        }
    }

    fx_stop(f, now);
    if (bursts_out) {
        assert(fx_phase(f) == FX_ENDING);
        steps = 0;
        while (fx_phase(f) != FX_OFF && steps < 300) {
            assert(fx_draw(f, &under, NULL, &out, now) == 0);
            free(out.cells);
            now += FX_STEP_MS;
            steps++;
        }
    }
    assert(fx_phase(f) == FX_OFF);
    assert(fx_due_in(f, now) == -1);

    fx_free(f);
    free(in.cells);
    free(under.cells);
}

static void test_ripple(void) {
    struct backmux_snapshot in = make_snap(24, 80, 'R');
    struct backmux_snapshot out;
    struct fx *f = fx_new(FX_RIPPLE, 7);
    assert(f != NULL);

    int64_t now = 5000;
    fx_start(f, now);
    assert(fx_cursor_shown(f));
    assert(fx_draw(f, &in, NULL, &out, now) == 0);
    free(out.cells);
    /* Still water before any key: idle (-1). */
    assert(fx_due_in(f, now) == -1);

    for (int row = 0; row < in.rows; row++) {
        for (int col = 0; col < in.cols - 2; col++)
            in.cells[(size_t)row * in.cols + col].ch = 'A' + (uint32_t)((row + col) % 26);
        size_t edge = (size_t)(row + 1) * in.cols - 1;
        in.cells[edge - 1].ch = 0x4e2d;
        in.cells[edge - 1].width = 2;
        in.cells[edge].ch = 0;
        in.cells[edge].width = 0;
    }
    for (int i = 0; i < 64; i++) fx_key(f, 10, in.cols - 3);
    fx_key(f, 12, 40);
    assert(fx_due_in(f, now) >= 0);

    bool shaded = false;
    for (int i = 0; i < 30; i++) {
        now += FX_STEP_MS;
        assert(fx_draw(f, &in, NULL, &out, now) == 0);
        for (size_t k = 0; k < (size_t)in.rows * in.cols; k++) {
            assert(out.cells[k].ch == in.cells[k].ch);
            assert(out.cells[k].width == in.cells[k].width);
            if (!(out.cells[k].flags & BACKMUX_CELL_BG_DEFAULT)) shaded = true;
        }
        free(out.cells);
    }
    assert(shaded);
    fx_stop(f, now);
    int steps = 0;
    while (fx_phase(f) != FX_OFF && steps < 1200) {
        now += FX_STEP_MS;
        assert(fx_draw(f, &in, NULL, &out, now) == 0);
        free(out.cells);
        steps++;
    }
    assert(fx_phase(f) == FX_OFF);

    fx_free(f);
    free(in.cells);
}

static void test_storm(void) {
    struct backmux_snapshot in = make_snap(24, 80, 'S');
    struct backmux_snapshot out;
    struct fx *f = fx_new(FX_STORM, 9);
    assert(f != NULL);

    int64_t now = 6000;
    fx_start(f, now);
    assert(fx_cursor_shown(f));
    for (int i = 0; i < 20; i++) {
        assert(fx_draw(f, &in, NULL, &out, now) == 0);
        free(out.cells);
        now += FX_STEP_MS;
    }
    assert(fx_phase(f) == FX_RUNNING);

    fx_stop(f, now);
    assert(fx_phase(f) == FX_ENDING);
    int steps = 0;
    while (fx_phase(f) != FX_OFF && steps < 1200) {
        assert(fx_draw(f, &in, NULL, &out, now) == 0);
        free(out.cells);
        now += FX_STEP_MS;
        steps++;
    }
    assert(fx_phase(f) == FX_OFF);

    fx_free(f);
    free(in.cells);
}

static void assert_valid_wide(const struct backmux_snapshot *s);

static void test_storm_immediate_stop(void) {
    struct backmux_snapshot in = make_snap(24, 80, 'S');
    struct backmux_snapshot out;
    struct fx *f = fx_new(FX_STORM, 42);
    assert(f != NULL);

    int64_t now = 6000;
    fx_start(f, now);
    /* Draw exactly 1 frame at start time so f->begun is true while f->t == 0.0f. */
    assert(fx_draw(f, &in, NULL, &out, now) == 0);
    free(out.cells);
    assert(fx_phase(f) == FX_RUNNING);

    fx_stop(f, now);
    assert(fx_phase(f) == FX_ENDING);

    int steps = 0;
    while (fx_phase(f) != FX_OFF && steps < 300) {
        now += FX_STEP_MS;
        assert(fx_draw(f, &in, NULL, &out, now) == 0);
        free(out.cells);
        steps++;
    }
    assert(fx_phase(f) == FX_OFF);
    assert(steps < 300);

    fx_free(f);
    free(in.cells);
}

static void test_storm_lightning_and_clouds(void) {
    struct backmux_snapshot in = make_snap(24, 80, ' ');
    for (int r = 0; r < in.rows; r++) {
        for (int c = 0; c + 1 < in.cols; c += 8) {
            struct backmux_cell *a = &in.cells[(size_t)r * (size_t)in.cols + (size_t)c];
            struct backmux_cell *b = &in.cells[(size_t)r * (size_t)in.cols + (size_t)(c + 1)];
            a->ch = 0x4E2Du; /* CJK wide character */
            a->width = 2;
            b->ch = 0;
            b->width = 0;
        }
        for (int c = 4; c < in.cols; c += 8) {
            in.cells[(size_t)r * (size_t)in.cols + (size_t)c].ch = 'T';
        }
    }

    struct fx *f = fx_new(FX_STORM, 19);
    assert(f != NULL);
    const uint8_t fg[3] = {0xd8, 0xda, 0xdf};
    const uint8_t bg[3] = {0x16, 0x18, 0x1d};
    fx_set_theme(f, fg, bg);

    int64_t now = 10000;
    fx_start(f, now);

    int overcast_spread = 0;
    int pre_lightning_max_bg = 0;
    int peak_flash_bg = 0;
    int peak_flash_spread = 0;
    bool saw_braille = false;

    /* 260 steps * 16 ms = 4.16 s, well past the 2.2..3.2 s first-bolt window. */
    for (int step = 0; step < 260; step++) {
        struct backmux_snapshot out;
        assert(fx_draw(f, &in, NULL, &out, now) == 0);
        assert(out.rows == in.rows && out.cols == in.cols);
        assert_valid_wide(&out);

        int min_luma = 255 * 3, max_luma = 0;
        size_t n = (size_t)out.rows * (size_t)out.cols;
        for (size_t i = 0; i < n; i++) {
            const struct backmux_cell *c = &out.cells[i];
            if (c->ch >= 0x2800u && c->ch <= 0x28FFu) saw_braille = true;
            if (c->flags & BACKMUX_CELL_BG_DEFAULT) continue;
            int luma = (int)c->bg[0] + (int)c->bg[1] + (int)c->bg[2];
            if (luma < min_luma) min_luma = luma;
            if (luma > max_luma) max_luma = luma;
        }

        if (step == 120) { /* ~1.92 s: overcast clouds built, before first bolt */
            overcast_spread = max_luma - min_luma;
            pre_lightning_max_bg = max_luma;
        }
        if (step > 120 && max_luma > peak_flash_bg) {
            peak_flash_bg = max_luma;
            peak_flash_spread = max_luma - min_luma;
        }

        free(out.cells);
        now += FX_STEP_MS;
    }

    assert(saw_braille);
    /* Multi-layer clouds produce spatial variation even before lightning. */
    assert(overcast_spread > 0);
    /* Lightning fires cleanly, brightly illuminating clouds locally. */
    assert(peak_flash_bg > pre_lightning_max_bg + 60);
    assert(peak_flash_spread > 40);

    fx_free(f);
    free(in.cells);
}

static void test_resize_behavior(void) {
    struct backmux_snapshot a = make_snap(24, 80, 'A');
    struct backmux_snapshot b = make_snap(30, 100, 'B');
    struct backmux_snapshot out;

    /* Per-cell effects end cleanly in FX_OFF on resize. */
    enum fx_kind per_cell[] = {FX_DUST, FX_CRT_ON, FX_CRT_OFF, FX_BURN, FX_MELT};
    for (size_t i = 0; i < sizeof(per_cell) / sizeof(per_cell[0]); i++) {
        struct fx *f = fx_new(per_cell[i], 11);
        assert(f != NULL);
        fx_start(f, 100);
        assert(fx_draw(f, &a, NULL, &out, 100) == 0);
        free(out.cells);
        assert(fx_phase(f) == FX_RUNNING);
        assert(fx_draw(f, &b, NULL, &out, 116) == 0);
        assert(out.rows == b.rows && out.cols == b.cols);
        free(out.cells);
        assert(fx_phase(f) == FX_OFF);
        fx_free(f);
    }

    /* Non-per-cell effects follow the new size without failing. */
    enum fx_kind flex[] = {FX_RIPPLE, FX_STORM, FX_VORTEX, FX_DECRYPT, FX_SAND, FX_SUN, FX_SNOW, FX_FLOCK, FX_FOG, FX_BREEZE};
    for (size_t i = 0; i < sizeof(flex) / sizeof(flex[0]); i++) {
        struct fx *f = fx_new(flex[i], 13);
        assert(f != NULL);
        fx_start(f, 100);
        assert(fx_draw(f, &a, NULL, &out, 100) == 0);
        free(out.cells);
        assert(fx_draw(f, &b, NULL, &out, 116) == 0);
        assert(out.rows == b.rows && out.cols == b.cols);
        free(out.cells);
        assert(fx_phase(f) == FX_RUNNING);
        fx_free(f);
    }

    free(a.cells);
    free(b.cells);
}

static void assert_valid_wide(const struct backmux_snapshot *s) {
    for (int r = 0; r < s->rows; r++) {
        for (int c = 0; c < s->cols; c++) {
            const struct backmux_cell *cell = &s->cells[(size_t)r * (size_t)s->cols + (size_t)c];
            if (cell->width == 2) {
                assert(c + 1 < s->cols);
                assert(s->cells[(size_t)r * (size_t)s->cols + (size_t)(c + 1)].width == 0);
            } else if (cell->width == 0) {
                assert(c > 0);
                assert(s->cells[(size_t)r * (size_t)s->cols + (size_t)(c - 1)].width == 2);
            }
        }
    }
}

static void test_small_sizes(void) {
    const uint16_t dims[][2] = {{1, 3}, {2, 4}, {6, 12}};
    for (size_t d = 0; d < sizeof(dims) / sizeof(dims[0]); d++) {
        struct backmux_snapshot in = make_snap(dims[d][0], dims[d][1], 'S');
        struct backmux_snapshot under = make_snap(dims[d][0], dims[d][1], 'U');
        struct backmux_snapshot out;
        for (int k = 0; k < FX_KINDS; k++) {
            struct fx *f = fx_new((enum fx_kind)k, 99);
            assert(f != NULL);
            fx_start(f, 1000);
            assert(fx_draw(f, &in, &under, &out, 1000) == 0);
            assert(out.rows == in.rows && out.cols == in.cols);
            assert_valid_wide(&out);
            free(out.cells);
            fx_key(f, 0, 0);
            assert(fx_draw(f, &in, &under, &out, 1000 + FX_STEP_MS * 3) == 0);
            assert_valid_wide(&out);
            free(out.cells);
            fx_stop(f, 1000 + FX_STEP_MS * 4);
            fx_free(f);
        }
        free(in.cells);
        free(under.cells);
    }
}

static void test_wide_chars(void) {
    struct backmux_snapshot in = make_snap(10, 21, ' ');
    for (int r = 0; r < in.rows; r++) {
        for (int c = 0; c + 1 < in.cols; c += 2) {
            struct backmux_cell *a = &in.cells[(size_t)r * (size_t)in.cols + (size_t)c];
            struct backmux_cell *b = &in.cells[(size_t)r * (size_t)in.cols + (size_t)(c + 1)];
            a->ch = 0x4E2Du; /* CJK wide character */
            a->width = 2;
            b->ch = 0;
            b->width = 0;
        }
    }
    struct backmux_snapshot out;
    for (int k = 0; k < FX_KINDS; k++) {
        struct fx *f = fx_new((enum fx_kind)k, 77);
        assert(f != NULL);
        fx_start(f, 2000);
        fx_key(f, 5, 10);
        for (int s = 0; s < 10; s++) {
            assert(fx_draw(f, &in, NULL, &out, 2000 + (int64_t)s * FX_STEP_MS * 5) == 0);
            assert_valid_wide(&out);
            free(out.cells);
        }
        fx_free(f);
    }
    free(in.cells);
}

float fx_test_impact(struct fx *, const struct backmux_snapshot *, int, bool);

float fx_test_rain_band(struct fx *, bool *);

static void test_storm_bands(void) {
    struct backmux_snapshot in = make_snap(12, 40, ' '), out;
    struct fx *f = fx_new(FX_STORM, 42);
    fx_start(f, 0);
    bool light = false, heavy = false, cloud = false, ground = false;
    for (int frame = 0; frame < 1600; frame++) {
        assert(fx_draw(f, &in, NULL, &out, frame * FX_STEP_MS * 5) == 0);
        bool sheet;
        float band = fx_test_rain_band(f, &sheet);
        light |= band < 0.30f;
        heavy |= band > 1.1f;
        cloud |= sheet;
        ground |= !sheet && frame > 50;
        free(out.cells);
    }
    assert(light && heavy && cloud && ground);
    fx_free(f);
    free(in.cells);
}

static void test_glyph_pixels(void) {
    struct backmux_cell c = {.ch = 'A', .width = 1};
    uint8_t ink[2][16], second[2][16], empty[16] = {0};
    backmux_glyph_pixels(&c, ink);
    assert(memcmp(ink[0], empty, 16) && !memcmp(ink[1], empty, 16));
    c.ch = 'B';
    backmux_glyph_pixels(&c, second);
    assert(memcmp(ink, second, sizeof(ink)));
    c.ch = 0x4e2d;
    c.width = 2;
    backmux_glyph_pixels(&c, ink);
    assert(memcmp(ink[0], empty, 16) && memcmp(ink[1], empty, 16));
    c.attrs = BACKMUX_ATTR_CONCEAL;
    backmux_glyph_pixels(&c, ink);
    assert(!memcmp(ink[0], empty, 16) && !memcmp(ink[1], empty, 16));
    c.width = 1;
    c.ch = ' ';
    c.attrs = BACKMUX_ATTR_REVERSE;
    backmux_glyph_pixels(&c, ink);
    for (int i = 0; i < 16; i++) assert(ink[0][i] == 255 && !ink[1][i]);
}

static void test_splash_source(void) {
    struct backmux_snapshot in = make_snap(2, 8, ' ');
    in.cells[9].attrs = BACKMUX_ATTR_REVERSE;
    int splashes = 0;
    for (int i = 0; i < 64; i++) {
        struct fx *f = fx_new(FX_STORM, 73u + i * 1234567u);
        fx_start(f, 0);
        struct backmux_snapshot out;
        fx_draw(f, &in, NULL, &out, 0);
        free(out.cells);
        int layer = i % 3;
        bool full = i % 2;
        float volume = fx_test_impact(f, &in, layer, full);
        if (layer < 2 || full) assert(volume == 0);
        else if (volume > 0) splashes++;
        fx_free(f);
    }
    assert(splashes > 0 && splashes < 11);
    free(in.cells);
}

void fx_test_fill(struct fx *, float);

static void test_wet_resize_between_steps(void) {
    struct backmux_snapshot a = make_snap(8, 32, ' '), b = make_snap(8, 48, ' '), out;
    struct fx *f = fx_new(FX_STORM, 65);
    fx_start(f, 0);
    fx_set_level(f, 0);
    assert(fx_draw(f, &a, NULL, &out, 0) == 0);
    free(out.cells);
    assert(fx_draw(f, &a, NULL, &out, FX_STEP_MS) == 0);
    free(out.cells);
    fx_test_fill(f, 2);
    struct backmux_snapshot calm;
    assert(fx_draw(f, &a, NULL, &calm, FX_STEP_MS) == 0);
    for (int tick = 2; tick <= 32; tick++) {
        assert(fx_draw(f, &a, NULL, &out, tick * FX_STEP_MS) == 0);
        assert(!memcmp(out.cells + 7 * 32, calm.cells + 7 * 32, 32 * sizeof(*out.cells)));
        free(out.cells);
    }
    free(calm.cells);
    assert(fx_draw(f, &b, NULL, &out, 32 * FX_STEP_MS + 1) == 0);
    int wet = 0;
    for (int i = 7 * 48; i < 8 * 48; i++)
        if (!(out.cells[i].flags & BACKMUX_CELL_BG_DEFAULT)) wet++;
    assert(wet == 48);
    free(out.cells);
    free(a.cells);
    free(b.cells);
    fx_free(f);
}

static void test_clouds_across_stars(void) {
    struct backmux_snapshot in = make_snap(50, 180, ' '), frames[2];
    in.cells[3].ch = 'X';
    for (int cloud = 0; cloud <= 1; cloud++) {
        struct fx *f = fx_new(FX_SUN, 42);
        fx_set_sky(f, (struct bm_sky){.cloud = cloud, .latitude = 0.68f}, NULL, 0);
        fx_start(f, 1000);
        for (int step = 0; step <= 60; step++) {
            assert(fx_draw(f, &in, NULL, &frames[cloud], 1000 + step * FX_STEP_MS) == 0);
            if (step < 60) free(frames[cloud].cells);
        }
        fx_free(f);
    }
    int hidden = 0, visible = 0;
    for (int i = 0; i < 50 * 180; i++) {
        struct backmux_cell *a = &frames[0].cells[i], *b = &frames[1].cells[i];
        if (i >= 20 * 180) assert(memcmp(a, b, sizeof(*a)) == 0);
        if (a->ch >= 0x2800 && i < 20 * 180) {
            if (b->ch == ' ') hidden++;
            else if (b->ch == a->ch) visible++;
        }
    }
    assert(hidden && visible && frames[1].cells[3].ch == 'X');
    free(frames[0].cells);
    free(frames[1].cells);
    free(in.cells);
}

void test_storm_water(void);

int main(void) {
    test_clouds_across_stars();
    test_storm_water();
    test_wet_resize_between_steps();
    test_splash_source();
    test_storm_bands();
    test_glyph_pixels();
    test_names();
    test_self_ending(FX_CRT_ON);
    test_self_ending(FX_DECRYPT);
    test_self_ending(FX_AURORA);
    test_self_ending(FX_DUST);
    test_transition(FX_CRT_OFF, false);
    test_transition(FX_MELT, false);
    test_transition(FX_BURN, false);
    test_transition(FX_VORTEX, true);
    test_ripple();
    test_storm();
    test_storm_immediate_stop();
    test_storm_lightning_and_clouds();
    test_resize_behavior();
    test_small_sizes();
    test_wide_chars();
    printf("fx_test: all %d effects passed\n", FX_KINDS);
    return 0;
}
