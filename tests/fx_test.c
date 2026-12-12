/* tests/fx_test.c - unit tests for all eight console visual effects. */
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
        free(out.cells);
        now += FX_STEP_MS;
        steps++;
    }
    assert(fx_phase(f) == FX_COVERED);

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

    fx_key(f, 12, 40);
    assert(fx_due_in(f, now) >= 0);

    for (int i = 0; i < 30; i++) {
        now += FX_STEP_MS;
        assert(fx_draw(f, &in, NULL, &out, now) == 0);
        free(out.cells);
    }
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
    enum fx_kind per_cell[] = {FX_CRT_ON, FX_CRT_OFF, FX_BURN, FX_MELT};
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
    enum fx_kind flex[] = {FX_RIPPLE, FX_STORM, FX_VORTEX, FX_DECRYPT};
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

int main(void) {
    test_names();
    test_self_ending(FX_CRT_ON);
    test_self_ending(FX_DECRYPT);
    test_self_ending(FX_AURORA);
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
