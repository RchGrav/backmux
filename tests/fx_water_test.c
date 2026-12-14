/* Storm rendering and the transition from rain to drying. */
#include "fx.h"
#include <assert.h>
#include <stdlib.h>
#include <string.h>

void fx_test_fill(struct fx *, float);

enum { COLS = 40, ROWS = 12 };
static const uint8_t BLUE[3] = {22, 55, 89};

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
        assert(!memcmp(calm.cells[i].bg, BLUE, 3));
        assert(calm.cells[i].ch == in.cells[i].ch);
    }
    fx_key(f, 2, 20);
    struct backmux_snapshot dry = draw(f, in, 1);
    assert(!memcmp(calm.cells, dry.cells, ROWS * COLS * sizeof(*dry.cells)));
    free(dry.cells);
    fx_key(f, 9, 20);
    struct backmux_snapshot ripple = draw(f, in, 1);
    assert(!memcmp(calm.cells, ripple.cells, 6 * COLS * sizeof(*ripple.cells)));
    assert(memcmp(calm.cells + 8 * COLS, ripple.cells + 8 * COLS, 4 * COLS * sizeof(*ripple.cells)));
    free(ripple.cells);
    free(calm.cells);
    fx_free(f);

    f = fill(in, 20);
    fx_strike(f);
    for (int i = 2; i <= 40; i++) {
        struct backmux_snapshot bolt = draw(f, in, i);
        for (int j = 9 * COLS; j < ROWS * COLS; j++) {
            assert(bolt.cells[j].ch == in.cells[j].ch);
            assert(!memcmp(bolt.cells[j].bg, BLUE, 3));
        }
        free(bolt.cells);
    }
    fx_free(f);
}

static void drying(struct backmux_snapshot in) {
    struct fx *f = fill(in, 4 * ROWS);
    fx_strike(f);
    struct backmux_snapshot full = draw(f, in, 2);
    assert(fx_storm_drying(f));
    for (int i = 0; i < ROWS * COLS; i++) {
        assert(full.cells[i].ch == in.cells[i].ch);
        assert(!memcmp(full.cells[i].bg, BLUE, 3));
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
        if (i == 1303) {
            assert(fx_storm_drying(f));
            assert(frame.cells[0].bg[2] > 29 && frame.cells[0].bg[2] < BLUE[2]);
        }
        if (i == 2703) {
            assert(fx_phase(f) == FX_OFF);
            assert(!fx_storm_drying(f));
            assert(!memcmp(frame.cells, in.cells, in.cols * in.rows * sizeof(*in.cells)));
        }
        free(frame.cells);
    }
    fx_free(f);
}

void test_storm_water(void) {
    struct backmux_cell cells[ROWS * COLS];
    for (int i = 0; i < ROWS * COLS; i++)
        cells[i] = (struct backmux_cell){.ch = ' ', .width = 1, .flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT};
    cells[9 * COLS + 20].ch = 'x';
    cells[9 * COLS + 21].attrs = BACKMUX_ATTR_REVERSE;
    struct backmux_snapshot in = {.rows = ROWS, .cols = COLS, .cells = cells};
    submerged(in);
    drying(in);
    assert(cells[9 * COLS + 21].attrs == BACKMUX_ATTR_REVERSE);
    assert(cells[9 * COLS + 20].flags & BACKMUX_CELL_BG_DEFAULT);
}
