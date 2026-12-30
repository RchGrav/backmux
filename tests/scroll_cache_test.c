/* Deterministic regressions for #47: real loader completion and live eviction. */
#include "mux_scroll_internal.h"
#include "mux_play_async.h"
#include <assert.h>
#include <poll.h>

static void failed_loader(const char *path, int caller) {
    struct mux *m = calloc(1, sizeof(*m));
    struct pane p = {0};
    struct mux_scroll *s = calloc(1, sizeof(*s));
    assert(m && s);
    m->scroll = s;
    m->active = m->base[0] = &p;
    s->pane = &p;
    backmux_event_watch_init(&s->wait.watch);
    s->cache = mux_scroll_cache_new();
    assert(s->cache);
    s->cache->loader = th_play_loader_new();
    assert(s->cache->loader);
    s->cache->loading = true;
    s->cache->load_gen = th_play_loader_open(s->cache->loader, path, 0);
    assert(s->cache->load_gen);
    struct pollfd fd = {.fd = mux_scroll_loader_fd(m), .events = POLLIN};
    assert(fd.fd >= 0 && poll(&fd, 1, 5000) == 1 && (fd.revents & POLLIN));
    if (caller == 0) mux_scroll_growth(m);
    else if (caller == 1) (void)mux_scroll_due(m);
    else assert(!mux_scroll_blit(m, &p));
    assert(!m->scroll);
    assert(!p.scroll_cache);
    free(m);
}

static void loader_failures(void) {
    FILE *f = fopen("corrupt.pinot", "wb");
    assert(f && fputs("not a Pinot archive", f) >= 0 && fclose(f) == 0);
    for (int caller = 0; caller < 3; caller++) {
        failed_loader("absent.pinot", caller);
        failed_loader("corrupt.pinot", caller);
    }
    puts("PASS: absent/corrupt async initial load through growth, due and blit");
}

static void push(struct pane *p, uint64_t row) {
    struct backmux_cell cells[8] = {{0}};
    for (int i = 0; i < 8; i++) cells[i].width = 1, cells[i].flags = 3;
    cells[0].ch = 'A' + row % 26;
    /* Retain an unambiguous logical row ID as well as the alphabet probe. */
    for (int i = 7; i > 0; i--) cells[i].ch = '0' + row % 10, row /= 10;
    assert(bm_live_rows_push(p->live_rows, 8, cells));
}

static uint64_t top(struct mux *m) {
    assert(mux_scroll_blit(m, m->active));
    const struct backmux_cell *cells = m->scroll->frame.cells;
    uint64_t id = 0;
    for (int i = 1; i < 8; i++) {
        assert(cells[i].ch >= '0' && cells[i].ch <= '9');
        id = id * 10 + cells[i].ch - '0';
    }
    assert(cells[0].ch == 'A' + id % 26);
    return id;
}

static void ring_navigation(void) {
    struct mux *m = calloc(1, sizeof(*m));
    struct pane p = {.rows = 4, .cols = 8, .visible = true};
    struct mux_scroll *s = calloc(1, sizeof(*s));
    assert(m && s);
    p.scr = backmux_screen_new(p.rows, p.cols);
    p.live_rows = bm_live_rows_new();
    assert(p.scr && p.live_rows);
    m->active = m->base[0] = &p;
    m->scroll = s;
    m->comp = comp_new();
    assert(m->comp && comp_set_size(m->comp, p.rows, p.cols) == 0);
    s->pane = &p;
    s->rows = s->end_rows = p.rows;
    s->cols = s->end_cols = p.cols;
    s->ready = s->terminal_owned = true;
    backmux_event_watch_init(&s->wait.watch);
    uint64_t next = 0;
    while (next < 4096) push(&p, next++);
    s->spatial_max = 4096;
    s->spatial_up = 4096 - 2004; /* C; three rows earlier is Z at 2001. */
    assert(top(m) == 2004 && s->frame.cells[0].ch == 'C');
    push(&p, next++);
    assert(mux_scroll_wheel(m, &p, true));
    assert(top(m) == 2001 && s->frame.cells[0].ch == 'Z');
    push(&p, next++);
    assert(top(m) == 2001); /* Redraw alone must reconcile before indexing. */

    uint64_t expected = 2001;
    for (int i = 0; i < 600; i++) {
        push(&p, next++);
        assert(mux_scroll_wheel(m, &p, true));
        uint64_t oldest = next - 4096;
        expected = expected >= oldest + 3 ? expected - 3 : oldest;
        assert(top(m) == expected);
    }
    assert(expected == next - 4096);
    /* Continued output at the oldest bound clamps only the evicted anchor. */
    for (int i = 0; i < 8; i++) {
        push(&p, next++);
        assert(top(m) == next - 4096);
        assert(mux_scroll_wheel(m, &p, true));
        assert(top(m) == next - 4096);
    }
    expected = next - 4096;
    /* One incoming row between three-row downward steps still moves by 3. */
    while (m->scroll) {
        push(&p, next++);
        uint64_t oldest = next - 4096;
        if (expected < oldest) expected = oldest;
        expected += 3;
        assert(mux_scroll_wheel(m, &p, false));
        if (expected >= next) assert(!m->scroll);
        else assert(top(m) == expected);
    }
    for (int i = 0; i < 8; i++) {
        push(&p, next++);
        assert(mux_scroll_wheel(m, &p, false) && !m->scroll);
    }
    comp_free(m->comp);
    backmux_screen_free(p.scr);
    bm_live_rows_free(p.live_rows);
    free(m);
    puts("PASS: full 4096-row ring, C -> Z, redraw anchor and continuous output past both bounds");
}

int backmux_cli_main(int argc, char **argv) {
    if (argc == 1 || !strcmp(argv[1], "loader")) loader_failures();
    if (argc == 1 || !strcmp(argv[1], "ring")) ring_navigation();
    return 0;
}
