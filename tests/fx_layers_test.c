/* Keep simulation inputs independent of painted cells in stacked effects. */
#include "fx.h"
#include <assert.h>
#include <stdlib.h>
#include <string.h>

enum { W = 68, H = 22 };

static struct fx *start(enum fx_kind kind) {
    struct fx *f = fx_new(kind, 77);
    fx_start(f, 0);
    fx_set_wind(f, 0);
    fx_set_water_prefs(f, BM_FLOW_ZONE, BM_DRAIN_MANUAL, false);
    return f;
}

static void independent_layers(enum fx_kind kind) {
    struct backmux_cell cells[W * H], ink[W * H];
    for (int i = 0; i < W * H; i++)
        cells[i] = (struct backmux_cell){.ch = i/W == 9 && i%W < 30 ? 'F' : ' ', .width = 1};
    struct backmux_snapshot in = {.rows = H, .cols = W, .cells = cells}, painted = in;
    painted.cells = ink;
    struct fx *a = start(kind), *b = start(kind);
    float depth[2 * W * H] = {0};
    for (int i = 2 * W * 15; i < 2 * W * H; i++) depth[i] = 4;
    bool grains = false, wet = false;
    for (int tick = 0; tick <= 240; tick++) {
        for (int i = 0; i < W * H; i++) {
            ink[i] = cells[i];
            if (tick % 4 && ink[i].ch == ' ') ink[i].ch = 0x2801 + (i + tick) % 255;
        }
        if (tick == 90) in.cols = painted.cols = W - 8;
        if (tick == 110) in.cols = painted.cols = W;
        struct backmux_snapshot out_a, out_b;
        assert(!fx_draw_layer(a, &in, &in, depth, &out_a, tick * FX_STEP_MS));
        assert(!fx_draw_layer(b, &painted, &in, depth, &out_b, tick * FX_STEP_MS));
        if (kind == FX_STORM) {
            const float *da = fx_storm_depth(a, H, in.cols), *db = fx_storm_depth(b, H, in.cols);
            assert(!!da == !!db);
            if (da) {
                wet = true;
                assert(!memcmp(da, db, 2 * in.cols * H * sizeof(float)));
            }
        }
        if (tick % 4 == 0) {
            assert(!memcmp(out_a.cells, out_b.cells, in.cols * H * sizeof(*cells)));
            for (int i = (H - 1) * in.cols; i < H * in.cols; i++)
                grains |= out_b.cells[i].ch > 0x2800;
        }
        free(out_a.cells);
        free(out_b.cells);
    }
    assert(kind == FX_STORM ? wet : grains);
    fx_free(a);
    fx_free(b);
}


void fx_test_fill(struct fx *, float);

static void drain_under_prompt_rules(void) {
    struct backmux_cell cells[W * H];
    struct backmux_snapshot in = {.rows = H, .cols = W, .cells = cells}, out;
    for (int i = 0; i < W * H; i++)
        cells[i] = (struct backmux_cell){.ch = ' ', .width = 1};
    struct fx *f = start(FX_STORM);
    fx_set_level(f, 0);
    for (int t = 0; t < 30; t++) {
        assert(!fx_draw(f, &in, NULL, &out, t * FX_STEP_MS));
        if (t == 1) fx_test_fill(f, 56);
        if (t == 8)
            for (int x = 0; x < W; x++) cells[15 * W + x].ch = cells[17 * W + x].ch = 0x2500;
        free(out.cells);
    }
    struct bm_outlet state;
    assert(fx_drain(f, 28, true, &state));
    bool turning = false, funnel = false;
    for (int t = 30; t < 200; t++) {
        assert(!fx_draw(f, &in, NULL, &out, t * FX_STEP_MS));
        fx_drain(f, 28, false, &state);
        turning |= state.head > 22 && state.flow > 0;
        const float *depth = fx_storm_depth(f, H, W);
        if (depth && state.head > 22)
            for (int x = 14; x < 2 * W - 14; x++) {
                int i = 12 * 2 * W + x;
                funnel |= depth[i] < 0.05f && depth[i - 14] > 3.9f && depth[i + 14] > 3.9f;
            }
        assert(out.cells[15 * W + 15].ch == 0x2500);
        free(out.cells);
    }
    assert(turning && funnel);
    fx_free(f);
}

void test_effect_layers(void) {
    drain_under_prompt_rules();
    independent_layers(FX_SAND);
    independent_layers(FX_STORM);
}
