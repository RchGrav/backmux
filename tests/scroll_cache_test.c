/* Real loader completion, live eviction and terminal history (#47, #217). */
#include "mux_scroll_internal.h"
#include "mux_play_async.h"
#include <assert.h>
#include <poll.h>
#include <dirent.h>
#include <inttypes.h>
#ifdef __APPLE__
#include <libproc.h>
#include <mach/mach.h>
#endif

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
    s->rows = 3;
    s->cols = 12;
    snprintf(s->cache->pinot_path, sizeof(s->cache->pinot_path), "%s", path);
    assert(mux_scroll_cache_start(m, s));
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
    enum { capacity = 32768 };
    while (next < capacity) push(&p, next++);
    s->spatial_max = capacity;
    s->spatial_up = capacity - 2004; /* C; three rows earlier is Z at 2001. */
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
        uint64_t oldest = next - capacity;
        expected = expected >= oldest + 3 ? expected - 3 : oldest;
        assert(top(m) == expected);
    }
    assert(expected == next - capacity);
    /* Continued output at the oldest bound clamps only the evicted anchor. */
    for (int i = 0; i < 8; i++) {
        push(&p, next++);
        assert(top(m) == next - capacity);
        assert(mux_scroll_wheel(m, &p, true));
        assert(top(m) == next - capacity);
    }
    expected = next - capacity;
    /* One incoming row between three-row downward steps still moves by 3. */
    while (m->scroll) {
        push(&p, next++);
        uint64_t oldest = next - capacity;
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
    puts("PASS: full 32768-row ring, C -> Z, redraw anchor and continuous output past both bounds");
}

static void feed(struct mux *m, struct pane *p, const char *text) {
    mux_scroll_feed(m, p, text, strlen(text));
}

static void release_and_check_copy(struct mux *m, int row, int col, const char *expected) {
    int fds[2], saved = dup(STDOUT_FILENO);
    assert(saved >= 0 && pipe(fds) == 0 && dup2(fds[1], STDOUT_FILENO) >= 0);
    close(fds[1]);
    assert(mux_scroll_mouse(m, 0, row, col, true));
    assert(dup2(saved, STDOUT_FILENO) >= 0);
    close(saved);
    char got[128] = {0};
    assert(read(fds[0], got, sizeof(got) - 1) > 0);
    close(fds[0]);
    assert(!strcmp(got, expected));
}

#include "scroll_sync_test.h"

static void terminal_history(void) {
    struct pane p = {.rows = 4, .cols = 12};
    struct mux *m = sync_fixture(&p);
    feed(m, &p, "FIRST\r\nSECOND\r\n3\r\n4\r\n5\r\n6");
    uint64_t surface;
    assert(backmux_screen_view(p.scr, &surface) && surface);
    assert(p.live_rows && bm_live_rows_count(p.live_rows, 12) == 2);
    const char *ops[] = {"\033[?5h", "\033[?5l", "\033[2J", "\033[H\033[Jrepaint",
                         "\033[?1049halternate\033[3J", "\033[?1049l", NULL};
    for (size_t i = 0; i < sizeof(ops) / sizeof(*ops); ++i) {
        if (ops[i]) feed(m, &p, ops[i]);
        else backmux_screen_resize(p.scr, 5, 14);
        (void)mux_scroll_sync_due(m, &p, INT64_MAX);
        assert(backmux_screen_view(p.scr, &surface));
        struct backmux_cell cells[24];
        assert(p.live_rows && bm_live_rows_count(p.live_rows, 12) == 2);
        assert(bm_live_rows_draw(p.live_rows, 0, 2, 12, cells) == 2);
        assert(cells[0].ch == 'F' && cells[12].ch == 'S');
    }
    feed(m, &p, "\033[3J");
    (void)mux_scroll_sync_due(m, &p, INT64_MAX);
    assert(p.live_rows && !bm_live_rows_count(p.live_rows, 12));
    feed(m, &p, "\033[Hfoo\r\n2\r\n3\r\n4\r\n5\r\n6");
    assert(bm_live_rows_count(p.live_rows, 14) == 1);
    sync_fixture_free(m);
    puts("PASS: damage, ED2, ED0, alternate round-trip, resize and primary ED3");
}

static int discard_packet(void *ctx, const void *data, size_t n) {
    (void)ctx;
    (void)data;
    (void)n;
    return 0;
}

static void expect_rows(struct mux *m, int first) {
    assert(mux_scroll_blit(m, m->active));
    const struct backmux_snapshot *snap = &m->scroll->frame;
    assert(snap->rows == 4 && snap->cols == 12);
    for (int i = 0; i < 4; i++) {
        const struct backmux_cell *row = snap->cells + i * 12;
        assert(row[0].ch == 'R' && row[1].ch == (uint32_t)('0' + (first + i) / 10) &&
               row[2].ch == (uint32_t)('0' + (first + i) % 10));
    }
}

static void repeated_archive_tail(void) {
    /* The final archive page contains only A. The client missed UNIQUE
     * before attachment and saw two more A rows after the last beat. */
    assert(mkdir("repeated", 0700) == 0 && chdir("repeated") == 0);
    th_capture *rec = th_capture_new(3, 12, 456, NULL, discard_packet);
    assert(rec);
    const char data[] = "\033[?1002h\033[?1006h\033[?2026hUNIQUE\r\nA\r\nA\r\nA\r\nA\r\nA\r\nA\r\nA\033[?2026l";
    th_capture_output(rec, data, sizeof(data) - 1, 3, 12);
    assert(th_capture_finish(rec) && chdir("..") == 0);

    struct pane p = {.rows = 3, .cols = 12};
    struct mux *m = sync_fixture(&p);
    feed(m, &p, "\033[?1002h\033[?1006h\033[?2026hA\r\nA\r\nA\r\nA\r\nA\r\nA\r\nA\r\nA\r\nA\033[?2026l");
    assert(p.live_rows && bm_live_rows_count(p.live_rows, p.cols) == 6);
    p.scroll_cache = mux_scroll_cache_new();
    assert(p.scroll_cache);
    strcpy(p.scroll_cache->pinot_path, "repeated.pinot");
    mux_scroll_enter(m, 1);
    struct pollfd fd = {.fd = mux_scroll_loader_fd(m), .events = POLLIN};
    assert(fd.fd >= 0 && poll(&fd, 1, 5000) == 1 && (fd.revents & POLLIN));
    mux_scroll_growth(m);
    assert(m->scroll && m->scroll->archive_count == 5);
    assert(m->scroll->prefix == 1 && m->scroll->spatial_max == 7);
    assert(mux_scroll_key(m, (const unsigned char *)"\033[H", 3));
    assert(m->scroll->spatial_up == 7 && mux_scroll_blit(m, &p));
    const struct backmux_cell *cells = m->scroll->frame.cells;
    for (size_t i = 0; i < 6; i++) assert(cells[i].ch == (uint32_t)"UNIQUE"[i]);
    assert(cells[12].ch == 'A' && cells[24].ch == 'A');
    assert(mux_scroll_key(m, (const unsigned char *)"\033[B", 3));
    assert(mux_scroll_blit(m, &p));
    expect_letters(&m->scroll->frame, "AAA");
    sync_fixture_free(m);
    puts("PASS: repeating A rows preserve UNIQUE above the archive overlap on Home");
}

static void archive_seam(void) {
    /* The attached client saw R06 onward. The recorder has committed R00..R11,
     * but R12 and R13 have already displaced two more rows in the terminal. */
    assert(mkdir("capture", 0700) == 0 && chdir("capture") == 0);
    th_capture *rec = th_capture_new(4, 12, 123, NULL, discard_packet);
    assert(rec);
    const char data[] = "\033[?1002h\033[?1006h\033[?2026hR00\r\nR01\r\nR02\r\nR03\r\nR04\r\nR05\r\n"
                        "R06\r\nR07\r\nR08\r\nR09\r\nR10\r\nR11\033[?2026l";
    th_capture_output(rec, data, sizeof(data) - 1, 4, 12);
    assert(th_capture_finish(rec) && chdir("..") == 0);

    struct mux *m = calloc(1, sizeof(*m));
    struct pane p = {.rows = 4, .cols = 12, .visible = true};
    struct mux_scroll *s = calloc(1, sizeof(*s));
    assert(m && s);
    m->comp = comp_new();
    assert(m->comp && comp_set_size(m->comp, p.rows, p.cols) == 0);
    m->base[0] = m->active = &p;
    p.scr = backmux_screen_new(p.rows, p.cols);
    assert(p.scr);
    feed(m, &p, "\033[?1002h\033[?1006h\033[?2026hR06\r\nR07\r\nR08\r\nR09\r\nR10\r\nR11\r\nR12\r\nR13\033[?2026l");
    m->scroll = s;
    s->pane = &p;
    s->rows = p.rows;
    s->cols = p.cols;
    s->cache = mux_scroll_cache_new();
    assert(s->cache);
    backmux_event_watch_init(&s->wait.watch);
    assert(mux_scroll_refresh(s) && s->spatial_max == 4);
    s->ready = true;
    s->spatial_up = 1;
    expect_rows(m, 9);
    assert(mux_scroll_mouse(m, 0, 3, 2, false));
    assert(s->sp_anchor == 6);
    /* Publish a real cold loader result while the pointer is down. */
    strcpy(s->cache->pinot_path, "capture.pinot");
    assert(mux_scroll_cache_start(m, s));
    struct pollfd fd = {.fd = mux_scroll_loader_fd(m), .events = POLLIN};
    assert(fd.fd >= 0 && poll(&fd, 1, 5000) == 1 && (fd.revents & POLLIN));
    feed(m, &p, "\033[?2026h");
    assert(mux_scroll_loader_fd(m) == -1 && mux_scroll_watch_fd(m) == -1);
    mux_scroll_growth(m);
    assert(s->archive_count == 0 && s->spatial_max == 4);
    expect_rows(m, 9);
    feed(m, &p, "\033[?2026l");
    assert(mux_scroll_loader_fd(m) == fd.fd);
    mux_scroll_growth(m);
    assert(s->archive_count == 8 && s->prefix == 6 && s->spatial_max == 10);
    assert(s->sp_anchor == 12 && s->spatial_up == 1 && s->frozen_top == 9);
    expect_rows(m, 9);
    assert(mux_scroll_mouse(m, 32, 0, 0, false));
    for (int i = 8; i >= 4; i--) {
        assert(mux_scroll_key(m, (const unsigned char *)"\033[A", 3));
        expect_rows(m, i);
    }
    feed(m, &p, "\033[?2026h\033[H\033[Jnew frame\033[?2026l");
    feed(m, &p, "\033[3J");
    (void)mux_scroll_sync_due(m, &p, INT64_MAX);
    assert(!bm_live_rows_count(p.live_rows, p.cols));
    /* Capture the actual OSC 52 clipboard, from R04 through R12 inclusive. */
    release_and_check_copy(m, 0, 0, "\033]52;c;UjA0ClIwNQpSMDYKUjA3ClIwOApSMDkKUjEwClIxMQpSMTI=\a");
    expect_rows(m, 4);
    feed(m, &p, "\033[3J");
    (void)mux_scroll_sync_due(m, &p, INT64_MAX);
    assert(m->scroll == s && !bm_live_rows_count(p.live_rows, p.cols));
    expect_rows(m, 4);
    mux_scroll_leave(m);
    mux_scroll_enter(m, 1);
    assert(!m->scroll);
    /* A fresh attachment has the archive and a mouse-enabled primary grid
     * but no local displacements yet. In-place repaints must still reach it. */
    struct pane fresh = {.rows = 4, .cols = 12, .visible = true, .ended = true};
    fresh.scr = backmux_screen_new(fresh.rows, fresh.cols);
    assert(fresh.scr);
    m->active = m->base[0] = &fresh;
    fresh.scroll_cache = p.scroll_cache;
    p.scroll_cache = NULL;
    feed(m, &fresh, "\033[?1002h\033[?1006hR08\r\nR09\r\nR10\r\nR11");
    mux_scroll_enter(m, 1);
    fd = (struct pollfd){.fd = mux_scroll_loader_fd(m), .events = POLLIN};
    assert(fd.fd >= 0 && poll(&fd, 1, 5000) == 1 && (fd.revents & POLLIN));
    mux_scroll_growth(m);
    assert(m->scroll && !m->scroll->terminal_owned);
    expect_rows(m, 7);
    for (int i = 0; i < 32; i++) {
        char repaint[64];
        snprintf(repaint, sizeof(repaint), "\033[?2026h\033[H\033[JFRAME%02d\033[?2026l", i);
        feed(m, &fresh, repaint);
        assert(mux_scroll_blit(m, &fresh));
        struct backmux_cell *row = m->scroll->frame.cells + fresh.cols;
        assert(row[0].ch == 'F' && row[6].ch == (uint32_t)('0' + i % 10));
    }
    mux_scroll_leave(m);
    mux_scroll_cache_free(fresh.scroll_cache);
    bm_live_rows_free(fresh.live_rows);
    backmux_screen_free(fresh.scr);
    comp_free(m->comp);
    backmux_screen_free(p.scr);
    bm_live_rows_free(p.live_rows);
    free(m);
    puts("PASS: mouse primary, async archive handoff, uncommitted rows, OSC 52 copy and anchored ED3");
}

#include "scroll_async_test.h"
#include "scroll_prewarm_test.h"
#include "scroll_cancel_io_test.h"
#include "scroll_copy_async_test.h"
#include "scroll_motion_test.h"

int backmux_cli_main(int argc, char **argv) {
    if (argc == 1 || !strcmp(argv[1], "cancel")) cancel_io();
    if (argc == 1 || !strcmp(argv[1], "async")) async_history();
    if (argc == 1 || !strcmp(argv[1], "prewarm")) prewarm_history();
    if (argc == 1 || !strcmp(argv[1], "copy")) async_copy_history(false);
    if (argc == 1 || !strcmp(argv[1], "chunks")) async_copy_history(true);
    if (argc == 1 || !strcmp(argv[1], "sync")) synchronized_history();
    if (argc == 1 || !strcmp(argv[1], "seam")) archive_seam();
    if (argc == 1 || !strcmp(argv[1], "repeat")) repeated_archive_tail();
    if (argc == 1 || !strcmp(argv[1], "history")) terminal_history();
    if (argc == 1 || !strcmp(argv[1], "loader")) loader_failures();
    if (argc == 1 || !strcmp(argv[1], "ring")) ring_navigation();
    if (argc == 1 || !strcmp(argv[1], "motion")) scroll_motion();
    th_scroll_drain();
    return 0;
}
