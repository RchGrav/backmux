/* Keep simulation inputs independent of painted cells in stacked effects. */
#include "fx_rain.h"
#include <assert.h>
#include <stdlib.h>
#include <math.h>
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


uint64_t fx_test_emitted(struct fx *);
double fx_test_volume(struct fx *);
double fx_test_balance(struct fx *);

static uint64_t rainfall(int source, int option, float level, int rows) {
    struct backmux_cell cells[W * 2 * H];
    for (int i = 0; i < W * rows; i++) cells[i] = (struct backmux_cell){.ch = ' ', .width = 1};
    struct backmux_snapshot in = {.rows = rows, .cols = W, .cells = cells}, out;
    struct fx *f = start(FX_STORM);
    fx_world(f, NULL, true);
    fx_set_sky(f, (struct bm_sky){.source = source, .rain = level, .daylight = 1}, NULL, 0);
    fx_set_rain(f, option);
    for (int t = 0; t <= 330; t += 3) {
        assert(!fx_draw(f, &in, NULL, &out, t * FX_STEP_MS));
        free(out.cells);
    }
    assert(fabs(fx_test_balance(f)) < 0.001);
    uint64_t count = fx_test_emitted(f);
    fx_free(f);
    return count;
}

static void reported_rainfall(void) {
    uint64_t last = 0;
    for (int i = 2; i < bm_rain_count(); i++) {
        struct bm_rain opt = bm_rain_option(i);
        assert(bm_rain_index(opt.name) == i);
        uint64_t count = rainfall(3, BM_RAIN_REPORT, opt.level, H);
        assert(count > last);
        assert(count == rainfall(4, BM_RAIN_REPORT, opt.level, 2 * H));
        assert(count == rainfall(0, i, 0, H));
        last = count;
    }
    for (int source = 0; source <= 5; source++) {
        if (source != 3 && source != 4) assert(!rainfall(source, BM_RAIN_REPORT, 1, H));
    }
}

static void rainfall_on_dry_ground(void) {
    enum { ROWS = 8, COLS = 24 };
    struct backmux_cell cells[ROWS * COLS];
    struct backmux_snapshot in = {.rows = ROWS, .cols = COLS, .cells = cells}, out;
    for (int i = 0; i < ROWS * COLS; i++)
        cells[i] = (struct backmux_cell){.ch = ' ', .width = 1, .bg = {26,27,28}};
    const char *settings[] = {"drizzle", "light", "moderate", "heavy", "torrent"};
    double previous = 0;
    for (int k = 0; k < 5; k++) {
        struct fx *f = start(FX_STORM);
        fx_set_rain(f, bm_rain_index(settings[k]));
        int spots = 0;
        for (int t = 0; t <= 1800; t += 3) {
            assert(!fx_draw(f, &in, NULL, &out, t * FX_STEP_MS));
            if (t == 900) {
                // Compare accumulation before the smallest pane fills.
                double water = fx_test_volume(f);
                if (k >= 2) assert(water > previous + COLS * 4);
                assert(fabs(fx_test_balance(f)) < 0.001);
                previous = water;
            }
            if (k < 2 && t > 300) {
                for (int i = (ROWS-1)*COLS; i < ROWS*COLS; i++) {
                    assert(!memcmp(cells[i].bg, out.cells[i].bg, 3));
                    spots += out.cells[i].ch > 0x2800;
                }
            }
            free(out.cells);
        }
        double amount = fx_test_volume(f);
        if (k < 2) assert(spots > 500 && amount < COLS);
        if (k == 4) assert(amount > 0.98 * ROWS * COLS * 8);
        if (k < 4) assert(fabs(fx_test_balance(f)) < 0.001);
        fx_free(f);
    }
}

static void rain_on_soil(void) {
    struct backmux_cell cells[W * H];
    struct backmux_snapshot in = {.rows = H, .cols = W, .cells = cells}, out;
    for (int i = 0; i < W * H; i++)
        cells[i] = (struct backmux_cell){.ch = ' ', .width = 1};
    struct fx *f = start(FX_STORM);
    fx_set_water_prefs(f, BM_FLOW_ZONE, BM_DRAIN_SOIL, true);
    fx_set_sky(f, (struct bm_sky){.source = 3, .daylight = 0.2f}, NULL, 0);
    fx_set_rain(f, BM_RAIN_REPORT);
    for (int t = 0; t <= 1500; t += 3) {
        if (t == 6) fx_set_rain(f, bm_rain_index("light"));
        if (t == 750) fx_set_rain(f, bm_rain_index("torrent"));
        assert(!fx_draw(f, &in, NULL, &out, t * FX_STEP_MS));
        if (t == 3) {
            int grass = 0;
            for (int x = 0; x < W; x++) grass += out.cells[(H-1)*W + x].ch > 0x2800;
            assert(grass > 10 && !fx_test_emitted(f));
        }
        if (t == 747 || t == 1500) {
            const float *depth = fx_storm_depth(f, H, W);
            double volume = 0;
            for (int i = 0; depth && i < 2*W*H; i++) volume += depth[i];
            assert(t == 747 ? volume < W : volume > 8*W);
            assert(fabs(fx_test_balance(f)) < 0.001);
        }
        free(out.cells);
    }
    fx_free(f);
}

/* A foreground prompt must neither dam Ocean nor knock wildlife out of
 * alignment. Compare every half-column during the cast and first tug. */
static void ocean_behind_prompt(void) {
    struct backmux_cell clear[W*H], busy[W*H];
    struct backmux_snapshot blank = {.rows = H, .cols = W, .cells = clear}, text = blank;
    text.cells = busy;
    struct fx *a = start(FX_OCEAN), *b = start(FX_OCEAN);
    for (int i = 0; i < W * H; i++)
        clear[i] = busy[i] = (struct backmux_cell){.ch = ' ', .width = 1, .fg = {220,220,220}};
    fx_set_water_prefs(a, BM_FLOW_ZONE, BM_DRAIN_SOIL, true);
    fx_set_water_prefs(b, BM_FLOW_ZONE, BM_DRAIN_OPEN, true);
    bool purple = false;
    for (int t=0; t<=340; t+=2) {
        int row = (t/4)%H;
        for (int i=0; i<W*H; i++) busy[i].ch = i/W == row ? 'x' : ' ';
        struct backmux_snapshot out_a, out_b;
        assert(!fx_draw(a, &blank, NULL, &out_a, t*FX_STEP_MS));
        assert(!fx_draw(b, &text, NULL, &out_b, t*FX_STEP_MS));
        if (t) {
            const float *da = fx_storm_depth(a,H,W), *db = fx_storm_depth(b,H,W);
            assert(da && db && !memcmp(da, db, W*H*2*sizeof(float)));
        }
        for (int i=0; i<W*H; i++) {
            struct backmux_cell c = out_a.cells[i];
            if (i/W == row) assert(out_b.cells[i].ch == 'x');
            else assert(c.ch == out_b.cells[i].ch);
            purple |= c.ch > 0x2800 && c.fg[2] > c.fg[0] && c.fg[0] > c.fg[1]+30;
        }
        free(out_a.cells);
        free(out_b.cells);
    }
    assert(purple && fx_cursor_shown(a) && !fx_test_emitted(a));
    const float *sea = fx_storm_depth(a, H, W);
    double initial = 0;
    for (int i = 0; i < H * W * 2; i++) initial += sea[i];
    assert(fabs(initial - H*W*8./3.) < 0.02);
    // Inhabitants drive a squall only after the fishing and beach routine.
    fx_set_water_prefs(b, BM_FLOW_ZONE, BM_DRAIN_MANUAL, false);
    for (int t = 344; t <= 3660; t += 4) {
        struct backmux_snapshot out_a, out_b;
        assert(!fx_draw(a, &blank, NULL, &out_a, t*FX_STEP_MS));
        assert(!fx_draw(b, &text, NULL, &out_b, t*FX_STEP_MS));
        free(out_a.cells);
        free(out_b.cells);
    }
    assert(fx_test_emitted(a) > 100 && !fx_test_emitted(b));
    // Include the droplets still in flight, then check the settled sea.
    assert(fabs(fx_test_volume(a) - initial) < 0.04);
    fx_set_water_prefs(a, BM_FLOW_ZONE, BM_DRAIN_MANUAL, false);
    for (int t = 3664; t <= 4020; t += 4) {
        struct backmux_snapshot out;
        assert(!fx_draw(a, &blank, NULL, &out, t*FX_STEP_MS));
        free(out.cells);
    }
    sea = fx_storm_depth(a, H, W);
    double after = 0;
    for (int i = 0; i < H * W * 2; i++) after += sea[i];
    assert(fabs(after - initial) < 0.04);
    fx_free(a);
    fx_free(b);
}

static void steady_drain_button(void) {
    struct backmux_cell cells[W * H] = {0}, bar[BM_DRAIN_WIDTH];
    struct backmux_snapshot in = {.rows = H, .cols = W, .cells = cells}, out;
    struct fx *f = start(FX_STORM);
    fx_set_rain(f, bm_rain_index("drizzle"));
    for (int t=0;t<=330;t+=3) {
        assert(!fx_draw(f, &in, NULL, &out, t*FX_STEP_MS));
        assert(fx_drain(f, 12, t == 3, NULL));
        fx_drain_cells(f, bar);
        assert(bar[2].ch == (t ? 'O' : 'R'));
        free(out.cells);
    }
    fx_free(f);
}

static void pan_behind_text(void) {
    struct backmux_cell cells[W*H];
    struct backmux_snapshot in = {.rows=H, .cols=W, .cells=cells}, out;
    struct fx *f = start(FX_OCEAN);
    for (int i=0;i<W*H;i++)
        cells[i]=(struct backmux_cell){.width=1,.ch=i%13 ? ' ' : 'M'};
    int first=-1;
    for (int t=0;t<80;t++) {
        if (t==4) fx_pan(f,1,1);
        assert(!fx_ocean_view(f,&in,&out,t*FX_STEP_MS));
        assert(out.rows==H && out.cols==W);
        for (int i=0;i<W*H;i+=13) assert(out.cells[i].ch=='M');
        free(out.cells);
        const float *d=fx_view_depth(f,H,W);
        if (!t) continue;
        assert(d);
        int r=0;
        while (r<H && d[2*r*W]<0.1f) r++;
        if (t==2) first=r;
        if (t==79) assert(r<first);
    }
    // Compress the same volume into a narrower view. The original
    // solver still generates a moving wave, with sky above the island.
    in.cols=W/2;
    in.rows=14;
    for(int i=0;i<W*H;i++) cells[i].ch=' ';
    float min=1000, max=0;
    bool palm=false;
    for(int t=80;t<230;t++) {
        assert(!fx_ocean_view(f,&in,&out,t*FX_STEP_MS));
        const float *d=fx_view_depth(f,in.rows,in.cols);
        assert(d);
        float height=0;
        for(int r=0;r<in.rows;r++) height+=d[2*r*in.cols+6];
        if(height<min) min=height;
        if(height>max) max=height;
        for(int i=0;i<in.rows*in.cols;i++) {
            struct backmux_cell c=out.cells[i];
            if(t>180 && c.ch>0x2800 && c.fg[1]>c.fg[0]+50 && c.fg[1]>c.fg[2]+40) palm=true;
        }
        free(out.cells);
    }
    assert(palm && max-min>0.15f);
    fx_free(f);
}

void fx_test_fill_row(struct fx *, int, float);

static void thin_water_on_letters(void) {
    struct backmux_cell cells[W * H];
    for (int i=0; i<W*H; i++)
        cells[i] = (struct backmux_cell){.ch = i/W == 12 ? 'x' : ' ', .width = 1, .bg = {26,27,28}};
    struct backmux_snapshot in = {.rows=H, .cols=W, .cells=cells}, out;
    struct fx *f = start(FX_STORM);
    fx_set_level(f, 0);
    assert(!fx_draw(f, &in, NULL, &out, 0));
    free(out.cells);
    assert(!fx_draw(f, &in, NULL, &out, FX_STEP_MS));
    free(out.cells);
    const float additions[] = {0.5f, 0.5f, 1.f, 1.f, 1.f};
    unsigned blue = 28;
    for (int j=0; j<5; j++) {
        fx_test_fill_row(f, 12, additions[j]);
        assert(!fx_draw(f, &in, NULL, &out, FX_STEP_MS));
        int i = 12 * W + W / 2;
        struct backmux_cell c = out.cells[i];
        assert(c.ch == 'x');
        struct backmux_cell bead = out.cells[i-W];
        assert(!memcmp(bead.bg, cells[i-W].bg, 3));
        if (!j) assert(bead.ch == 0x2840 || bead.ch == 0x2880);
        if (j == 1) assert(bead.ch == 0x28c0);
        if (j < 2) assert(!memcmp(c.bg, cells[i].bg, 3));
        else assert(c.bg[2] > blue);
        blue = c.bg[2];
        free(out.cells);
    }
    fx_free(f);
}

static void drop_accelerates_and_responds_to_wind(void) {
    struct fx_drop d = {.vy = 1, .terminal = 2.55f};
    for (int i=0; i<120; i++) {
        float before = d.y, vy = d.vy;
        fx_fall(&d, i < 60 ? 1 : -1);
        assert(d.y > before && d.y - before < 1);
        assert(d.vy >= vy && d.vy <= d.terminal);
        if (i == 60) assert(d.vx > 0);
    }
    assert(d.vy > 2.5f && d.vx < 0);
}

static void rain_on_tree_branches(void) {
    struct backmux_cell cells[W * H];
    struct backmux_snapshot in = {.rows=H, .cols=W, .cells=cells}, out;
    for (int i=0; i<W*H; i++) cells[i]=(struct backmux_cell){.width=1,.ch=' '};
    for (int r=4; r<=12; r+=4) {
        for (int x=6; x<16; x++) cells[r*W+x].ch=0x2500;
        for (int x=17; x<29; x++) cells[r*W+x].ch='x';
    }
    struct fx *f = start(FX_STORM);
    fx_set_rain(f, bm_rain_index("heavy"));
    int branch=0, word=0, lower=0;
    for (int t=0; t<=540; t+=2) {
        assert(!fx_draw(f, &in, NULL, &out, t*FX_STEP_MS));
        assert(out.cells[4*W+6].ch == 0x2500 && out.cells[4*W+17].ch == 'x');
        free(out.cells);
        const float *water=fx_storm_depth(f,H,W);
        if (!water) continue;
        float caught=0, held=0, below=0;
        for (int x=12; x<32; x++) caught += water[8*W+x];
        for (int x=34; x<58; x++) held += water[8*W+x];
        for (int x=12; x<58; x++) below += water[16*W+x];
        branch += caught >= 2;
        word += held >= 2;
        lower += below >= 2;
    }
    assert(branch > 30 && word > 30 && lower > 10);
    assert(fabs(fx_test_balance(f)) < 0.001);
    fx_free(f);
}

static void shared_storm_and_ocean(void) {
    struct backmux_cell cells[W*H];
    for (int i=0; i<W*H; i++) cells[i]=(struct backmux_cell){.width=1, .ch=' '};
    struct backmux_snapshot in = {.rows=H, .cols=W, .cells=cells}, out;
    struct fx *sea = start(FX_OCEAN), *sky = start(FX_STORM);
    struct fx_rain_area right = {0, W/2, H, W/2, NULL};
    fx_rain_areas(sea, &right, 1, false);
    fx_set_rain(sea, bm_rain_index("heavy"));
    for (int t=0; t<=360; t+=2) {
        assert(!fx_ocean_view(sea, &in, &out, t*FX_STEP_MS));
        free(out.cells);
    }
    // The emitter covers a half-pane, independent of camera padding.
    assert(fx_test_emitted(sea) > 300 && fx_test_emitted(sea) < 370);
    double volume = fx_test_volume(sea);
    fx_rain_areas(sea, NULL, 0, true);
    struct fx_rain_area all = {0, 0, H, W, sea};
    fx_rain_areas(sky, &all, 1, false);
    fx_set_rain(sky, bm_rain_index("heavy"));
    uint64_t before = fx_test_emitted(sea);
    for (int t=362; t<=720; t+=2) {
        assert(!fx_draw(sky, &in, NULL, &out, t*FX_STEP_MS));
        free(out.cells);
        assert(!fx_ocean_view(sea, &in, &out, t*FX_STEP_MS));
        free(out.cells);
    }
    assert(fx_test_emitted(sea) > before + 500);
    assert(!fx_storm_depth(sky,H,W));
    assert(fabs(fx_test_balance(sky)) < 0.001);
    assert(fabs(fx_test_volume(sea)-volume) < 0.02);
    fx_free(sky);
    fx_free(sea);
}

/* A mouse-aware program can keep a selection after button release.
 * Weather must preserve it even while the mux has no drag of its own. */
static void submerged_selection(void) {
    struct backmux_cell cells[W * H];
    for (int i = 0; i < W * H; i++)
        cells[i] = (struct backmux_cell){.ch = ' ', .width = 1, .flags = BACKMUX_CELL_BG_DEFAULT | BACKMUX_CELL_FG_DEFAULT};
    int left = (H - 4) * W + 3, right = left + W / 2;
    for (int x = 0; x < 8; x++) {
        cells[left + x].ch = "old text"[x];
        cells[left + x].attrs = BACKMUX_ATTR_REVERSE;
        cells[right + x].ch = "new text"[x];
    }
    struct backmux_snapshot in = {.rows = H, .cols = W, .cells = cells}, out;
    struct fx *f = start(FX_STORM);
    fx_set_level(f, 0);
    assert(!fx_draw(f, &in, NULL, &out, 0));
    free(out.cells);
    for (int tick = 1; tick <= 45; tick++) {
        assert(!fx_draw(f, &in, NULL, &out, tick * FX_STEP_MS));
        free(out.cells);
    }
    fx_test_fill(f, 56);
    for (int t = 1; t <= 3; t++) {
        for (int x = 0; x < 8; x++) cells[right + x].attrs = t == 2 ? BACKMUX_ATTR_REVERSE : 0;
        assert(!fx_draw(f, &in, NULL, &out, (45 + t) * FX_STEP_MS));
        fx_restore_pane(&in, &out, NULL, -1, -1);
        assert(!(out.cells[left - 1].flags & BACKMUX_CELL_BG_DEFAULT));
        assert(!memcmp(cells + left, out.cells + left, 8 * sizeof(*cells)));
        if (t == 2) assert(!memcmp(cells + right, out.cells + right, 8 * sizeof(*cells)));
        free(out.cells);
    }
    fx_free(f);
}

void test_effect_layers(void) {
    submerged_selection();
    shared_storm_and_ocean();
    rain_on_tree_branches();
    thin_water_on_letters();
    drop_accelerates_and_responds_to_wind();
    pan_behind_text();
    steady_drain_button();
    ocean_behind_prompt();
    rainfall_on_dry_ground();
    rain_on_soil();
    reported_rainfall();
    drain_under_prompt_rules();
    independent_layers(FX_SAND);
    independent_layers(FX_STORM);
}
