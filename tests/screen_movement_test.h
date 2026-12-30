/* Replay the retained compositor's damage ranges into a separate grid. */
#include "../src/screen/screen_impl.h"

enum { MOVE_ROWS = 12, MOVE_COLS = 26 };
struct display_probe {
    struct backmux_cell cells[MOVE_ROWS * MOVE_COLS];
    uint64_t gen;
};

static void compare_display(struct backmux_screen *s, struct display_probe *probe, int batch) {
    struct backmux_snapshot full;
    uint64_t id, base;
    const struct backmux_snapshot *v = backmux_screen_view(s, &id);
    if (!v || backmux_screen_capture_live(s, &full)) {
        CHECK(0, "screen capture failed at batch %d", batch);
        return;
    }
    const struct backmux_row_damage *delta = backmux_screen_delta(s, &base);
    if (delta && base == probe->gen) {
        for (int r = 0; r < MOVE_ROWS; r++) {
            size_t start = r * MOVE_COLS + delta[r].first;
            size_t len = delta[r].end - delta[r].first;
            memcpy(probe->cells + start, v->cells + start, len * sizeof(*v->cells));
        }
    } else memcpy(probe->cells, v->cells, sizeof(probe->cells));
    CHECK(!memcmp(v->cells, full.cells, sizeof(probe->cells)), "cached cells differ at batch %d", batch);
    CHECK(!memcmp(probe->cells, full.cells, sizeof(probe->cells)), "delta mismatch at batch %d", batch);
    CHECK(v->rows == full.rows && v->cols == full.cols &&
          v->cursor_row == full.cursor_row && v->cursor_col == full.cursor_col &&
          !memcmp(v->title, full.title, sizeof(v->title)) &&
          !memcmp(&v->modes, &full.modes, sizeof(v->modes)), "header mismatch at batch %d", batch);
    probe->gen = backmux_screen_pub_gen(s);
    backmux_snapshot_free(&full);
}

static void test_region_scrolls(void) {
    struct backmux_screen *s = backmux_screen_new(MOVE_ROWS, MOVE_COLS);
    struct display_probe probe = {0};
    char seq[96];
    for (int r = 1; r <= MOVE_ROWS; r++) {
        snprintf(seq, sizeof(seq), "\033[%d;1H\033[3%dm%02d wide 界 e\314\201 : payload", r, r % 8, r);
        feed(s, seq);
    }
    compare_display(s, &probe, -1);
    const struct { const char *input; bool incremental; } moves[] = {
        {"\033[2;10r\033[2S\033[10;4Hfoo\033[S", true},  /* same band, same direction */
        {"\033[3;6r\033[3T\033[3;4Hbar\033[2T\033[T", true}, /* no original rows remain */
        {"\033[2;9r\033[S\033[2T", false},                   /* opposite directions */
        {"\033[3;8r\033[T\033[1;9r\033[T", false},            /* overlapping bands */
        {"\033[r\033[S\033[?69h\033[3;20s\033[T\033[s\033[?69l", false}, /* partial width */
        {"\033[S\033[4;5H\033[3P", false},                   /* horizontal move */
        {"\033[4;9r\033[2T", true},                         /* content down */
        {"\033[5;4Hfresh", true},                            /* no movement */
    };
    int batch = 0;
    for (size_t i = 0; i < sizeof(moves) / sizeof(*moves); i++) {
        feed(s, moves[i].input);
        compare_display(s, &probe, batch++);
        uint64_t base;
        CHECK(!!backmux_screen_delta(s, &base) == moves[i].incremental, "wrong move fallback at batch %zu", i);
        struct backmux_row_shift shift = backmux_screen_row_shift(s);
        if (i == 0) {
            CHECK(shift.top == 1 && shift.end == 10 && shift.offset == -3, "same-band moves accumulate");
        } else if (i == 6) {
            CHECK(shift.top == 3 && shift.end == 9 && shift.offset == 2, "reverse row translation");
        } else CHECK(!shift.offset, "unexpected row translation at batch %zu", i);
    }
    uint32_t seed = 217;
    for (int i = 0; i < 512; i++) {
        feed(s, "\033[?20");
        feed(s, "26h");
        if (!(i % 9)) feed(s, "\033[H\033[Jagent");
        for (int j = 0; j <= i % 5; j++) {
            seed = seed * 1664525u + 1013904223u;
            int top = 1 + (seed >> 8) % (MOVE_ROWS - 2);
            int bottom = top + 1 + (seed >> 16) % (MOVE_ROWS - top);
            if (seed & 32) feed(s, "\033[?69h\033[3;21s");
            snprintf(seq, sizeof(seq), "\033[%d;%dr\033[%d;4H\033[3%um%08x\033[%u%c",
                     top, bottom, top + 1, seed % 8, seed, 1 + seed % 3, seed & 64 ? 'S' : 'T');
            feed(s, seq);
            if (seed & 32) feed(s, "\033[s\033[?69l");
        }
        CHECK(backmux_screen_pub_gen(s) == probe.gen, "sync leaked at batch %d", i);
        feed(s, "\033[?2026l");
        compare_display(s, &probe, batch++);
    }
    feed(s, "\033[?202");
    CHECK(backmux_screen_sync_due(s, 0) == -1, "incomplete set has no deadline");
    feed(s, "6h\033[H\033[Jstalled");
    int64_t start = s->sync_since_ms;
    CHECK(backmux_screen_sync_due(s, start) == 200, "sync starts with 200 ms");
    feed(s, "\033[?2026h\033[2;2Hmore");
    CHECK(backmux_screen_sync_due(s, start + 199) == 1 &&
          backmux_screen_pub_gen(s) == probe.gen, "repeated set cannot extend or publish a held frame");
    CHECK(backmux_screen_sync_due(s, start + 200) == 0 && !backmux_screen_sync_active(s) &&
          backmux_screen_pub_gen(s) == probe.gen + 1, "deadline publishes held frame");
    compare_display(s, &probe, batch++);
    CHECK(backmux_screen_sync_due(s, start + 201) == -1 &&
          backmux_screen_pub_gen(s) == probe.gen, "deadline consumed once");
    feed(s, "\033[?2026l\033[Hready");
    compare_display(s, &probe, batch);
    uint64_t base;
    CHECK(backmux_screen_delta(s, &base) != NULL, "expected final incremental frame");
    s->delta[0] = (struct backmux_row_damage){0, MOVE_COLS + 1};
    CHECK(!backmux_screen_delta(s, &base), "oversized span must force a full viewport copy");
    s->delta[0] = (struct backmux_row_damage){4, 3};
    CHECK(!backmux_screen_delta(s, &base), "reversed span must force a full viewport copy");
    backmux_screen_free(s);
}
