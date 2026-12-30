/* A history row and the live rows immediately below it must come from
 * the same publication, even on the first scroll during a repaint. */
#define BEGIN_SYNC "\033[?2026h"
#define END_SYNC "\033[?2026l"
#define CLEAR_HOME "\033[2J\033[3J\033[H"
#define OLD_ROWS "A\r\nB\r\nC\r\nD\r\nE"
#define NEW_ROWS "U\r\nV\r\nW\r\nX\r\nY"

static struct mux *sync_fixture(struct pane *p) {
    static const struct backmux_store store = {.log_dir = "."};
    struct mux *m = calloc(1, sizeof(*m));
    assert(m);
    m->store = &store;
    m->base[0] = m->active = p;
    m->comp = comp_new();
    assert(m->comp && comp_set_size(m->comp, p->rows, p->cols) == 0);
    p->scr = backmux_screen_new(p->rows, p->cols);
    assert(p->scr);
    p->visible = true;
    return m;
}

static void sync_fixture_free(struct mux *m) {
    struct pane *p = m->active;
    mux_scroll_leave(m);
    mux_scroll_cache_free(p->scroll_cache);
    assert(!p->staged_live_rows);
    bm_live_rows_free(p->live_rows);
    backmux_screen_free(p->scr);
    comp_free(m->comp);
    free(m);
}

static void expect_letters(const struct backmux_snapshot *frame, const char *letters) {
    assert(frame && frame->cells && frame->rows == 3);
    for (int r = 0; r < 3; r++) {
        const struct backmux_cell *row = frame->cells + (size_t)r * frame->cols;
        uint32_t want = letters[r] == ' ' ? 0 : (unsigned char)letters[r];
        if (row[0].ch != want)
            fprintf(stderr, "expected [%s], got U+%04x on row %d\n", letters, row[0].ch, r);
        assert(row[0].ch == want);
        for (int c = 1; c < frame->cols; c++) assert(!row[c].ch);
    }
}

static void expect_grid(struct pane *p, const char *letters) {
    uint64_t id;
    expect_letters(backmux_screen_view(p->scr, &id), letters);
    struct backmux_snapshot snap;
    assert(backmux_screen_snapshot(p->scr, &snap) == 0);
    expect_letters(&snap, letters);
    backmux_snapshot_free(&snap);
}

/* Re-enter each time so a previously cached frame cannot hide a mixed
 * history and viewport. Also draw a page directly as the copy path does. */
static void expect_publication(struct mux *m, bool replaced, uint64_t count, bool copy) {
    struct pane *p = m->active;
    const char *visible = replaced ? "WXY" : "CDE";
    const char *up = replaced ? "VWX" : "BCD";
    expect_grid(p, visible);
    mux_scroll_enter(m, 1);
    assert(m->scroll && m->scroll->ready && m->scroll->spatial_up == 1);
    assert(m->scroll->spatial_max == count && mux_scroll_blit(m, p));
    expect_letters(&m->scroll->frame, up);
    struct backmux_snapshot snap = {0};
    assert(mux_scroll_frame(m->scroll, count - 2, &snap));
    expect_letters(&snap, replaced ? "UVW" : "ABC");
    if (count == 32768) {
        assert(mux_scroll_frame(m->scroll, 0, &snap));
        expect_letters(&snap, replaced ? "QQQ" : "PPP");
    }
    backmux_snapshot_free(&snap);
    if (copy) {
        assert(mux_scroll_mouse(m, 0, 2, 0, false));
        assert(mux_scroll_mouse(m, 32, 0, 0, false));
        /* B\nC\nD or V\nW\nX, spanning history and live output. */
        release_and_check_copy(m, 0, 0, replaced ? "\033]52;c;VgpXClg=\a" : "\033]52;c;QgpDCkQ=\a");
    }
    mux_scroll_leave(m);
}

static struct mux *initial_rows(struct pane *p) {
    struct mux *m = sync_fixture(p);
    feed(m, p, "\033[?1002h\033[?1006h" OLD_ROWS);
    expect_publication(m, false, 2, false);
    return m;
}

static void hold_order(bool clear_first) {
    struct pane p = {.rows = 3, .cols = 12};
    struct mux *m = initial_rows(&p);
    if (clear_first) {
        feed(m, &p, CLEAR_HOME);
        expect_publication(m, false, 2, true);
        feed(m, &p, BEGIN_SYNC NEW_ROWS END_SYNC);
    } else {
        feed(m, &p, BEGIN_SYNC CLEAR_HOME NEW_ROWS);
        expect_publication(m, false, 2, true);
        feed(m, &p, END_SYNC);
    }
    expect_publication(m, true, 2, true);
    sync_fixture_free(m);
}

/* A single PTY read can finish one generation and start another. A drag
 * must keep the pressed generation even if publication precedes the wheel. */
static void drag_across_publication(bool press_live) {
    struct pane p = {.rows = 3, .cols = 12};
    struct mux *m = initial_rows(&p);
    feed(m, &p, BEGIN_SYNC CLEAR_HOME NEW_ROWS END_SYNC BEGIN_SYNC CLEAR_HOME OLD_ROWS);
    expect_publication(m, true, 2, false);
    if (press_live) {
        assert(mux_copy_mouse(m, &p, 0, 1, 0, false));
        feed(m, &p, END_SYNC);
        mux_scroll_enter(m, 1);
    } else {
        mux_scroll_enter(m, 1);
        assert(mux_scroll_blit(m, &p));
        assert(mux_scroll_mouse(m, 0, 2, 0, false));
        feed(m, &p, END_SYNC);
    }
    expect_grid(&p, "CDE");
    assert(mux_scroll_blit(m, &p));
    expect_letters(&m->scroll->frame, "VWX");
    struct backmux_snapshot bottom = {0};
    assert(mux_scroll_frame(m->scroll, 2, &bottom));
    expect_letters(&bottom, "WXY");
    backmux_snapshot_free(&bottom);
    release_and_check_copy(m, 0, 0, "\033]52;c;VgpXClg=\a");
    assert(mux_scroll_blit(m, &p));
    expect_letters(&m->scroll->frame, "BCD");
    sync_fixture_free(m);
}

static void ordinary_append(void) {
    struct pane p = {.rows = 3, .cols = 12};
    struct mux *m = initial_rows(&p);
    feed(m, &p, BEGIN_SYNC "\r\nF\r\nG");
    expect_publication(m, false, 2, true);
    mux_scroll_enter(m, 1);
    feed(m, &p, END_SYNC);
    assert(mux_scroll_blit(m, &p) && m->scroll->spatial_up == 3);
    expect_letters(&m->scroll->frame, "BCD");
    expect_grid(&p, "EFG");
    mux_scroll_leave(m);
    mux_scroll_enter(m, 1);
    assert(mux_scroll_blit(m, &p));
    expect_letters(&m->scroll->frame, "DEF");
    sync_fixture_free(m);
}

static void fragmented_redraw(bool clear_first, bool single_byte) {
    struct pane p = {.rows = 3, .cols = 12};
    struct mux *m = initial_rows(&p);
    const char *bytes = clear_first ? CLEAR_HOME BEGIN_SYNC NEW_ROWS END_SYNC :
                                      BEGIN_SYNC CLEAR_HOME NEW_ROWS END_SYNC;
    size_t len = strlen(bytes);
    static const size_t sizes[] = {3, 2, 7, 1, 6, 4, 5};
    for (size_t at = 0, i = 0; at < len; ++i) {
        size_t n = single_byte ? 1 : sizes[i % (sizeof(sizes) / sizeof(*sizes))];
        if (n > len - at) n = len - at;
        mux_scroll_feed(m, &p, bytes + at, n);
        at += n;
        expect_publication(m, at == len, 2, false);
    }
    sync_fixture_free(m);
}

static void missing_reset(void) {
    struct pane p = {.rows = 3, .cols = 12};
    struct mux *m = initial_rows(&p);
    feed(m, &p, BEGIN_SYNC CLEAR_HOME NEW_ROWS);
    /* Query at monotonic epoch zero to get the exact absolute deadline,
     * independent of test runtime and the speed of the sanitizer build. */
    int64_t deadline = mux_scroll_sync_due(m, &p, 0);
    assert(deadline >= 200);
    assert(mux_scroll_sync_due(m, &p, deadline - 1) == 1);
    expect_publication(m, false, 2, false);
    assert(mux_scroll_sync_due(m, &p, deadline) == 0);
    expect_publication(m, true, 2, false);
    assert(mux_scroll_sync_due(m, &p, deadline) < 0);
    sync_fixture_free(m);
}

static void bare_clear(bool erase_history) {
    struct pane p = {.rows = 3, .cols = 12};
    struct mux *m = initial_rows(&p);
    feed(m, &p, erase_history ? "\033[3J" : "\033[2J");
    expect_publication(m, false, 2, false);
    assert(mux_scroll_sync_due(m, &p, INT64_MAX) == 0);
    assert(mux_scroll_sync_due(m, &p, INT64_MAX) < 0);
    expect_grid(&p, erase_history ? "CDE" : "   ");
    mux_scroll_enter(m, 1);
    if (erase_history) {
        assert(!m->scroll && !bm_live_rows_count(p.live_rows, p.cols));
    } else {
        assert(m->scroll && m->scroll->spatial_max == 2 && mux_scroll_blit(m, &p));
        expect_letters(&m->scroll->frame, "B  ");
    }
    sync_fixture_free(m);
}

static void repeat_rows(struct mux *m, size_t count, char label) {
    char *buf = malloc(count * 3);
    assert(buf);
    for (size_t i = 0; i < count; ++i) {
        buf[3 * i] = label;
        buf[3 * i + 1] = '\r';
        buf[3 * i + 2] = '\n';
    }
    mux_scroll_feed(m, m->active, buf, count * 3);
    free(buf);
}

static void evict_during_hold(void) {
    struct pane p = {.rows = 3, .cols = 12};
    struct mux *m = sync_fixture(&p);
    repeat_rows(m, 32768, 'P');
    feed(m, &p, OLD_ROWS);
    assert(bm_live_rows_evicted(p.live_rows) == 2);
    expect_publication(m, false, 32768, false);
    feed(m, &p, BEGIN_SYNC CLEAR_HOME);
    repeat_rows(m, 32768, 'Q');
    feed(m, &p, NEW_ROWS);
    expect_publication(m, false, 32768, true);
    feed(m, &p, END_SYNC);
    expect_publication(m, true, 32768, true);
    assert(bm_live_rows_evicted(p.live_rows) == 2);
    sync_fixture_free(m);
}

static void short_redraws(bool repeat_clear) {
    struct pane p = {.rows = 3, .cols = 12};
    struct mux *m = initial_rows(&p);
    feed(m, &p, CLEAR_HOME BEGIN_SYNC "one\r\ntwo\r\nthree" END_SYNC);
    expect_publication(m, false, 2, false);
    feed(m, &p, repeat_clear ? CLEAR_HOME : "\033[H");
    feed(m, &p, BEGIN_SYNC "status" END_SYNC);
    expect_publication(m, false, 2, false);
    feed(m, &p, BEGIN_SYNC "\r\033[K");
    repeat_rows(m, 478, 'T');
    feed(m, &p, NEW_ROWS);
    expect_publication(m, false, 2, true);
    feed(m, &p, END_SYNC);
    expect_publication(m, true, 480, false);
    sync_fixture_free(m);
}

/* Match the 24-row AGY resize sequence with a resident history view.
 * Both the preliminary tail and status update close their own DEC sync. */
static void transcript(struct mux *m) {
    char line[64];
    for (int i = 0; i < 480; i++) {
        snprintf(line, sizeof(line), "transcript row %03d unchanged across resize\r\n", i);
        feed(m, m->active, line);
    }
    feed(m, m->active, "rule\r\ninput\r\nstatus\033[2A\r");
}

static void expect_transcript_anchor(struct mux *m) {
    assert(m->scroll && mux_scroll_blit(m, m->active));
    const struct backmux_snapshot *page = &m->scroll->frame;
    assert(m->scroll->spatial_max == 459 && m->scroll->spatial_up == 57);
    assert(page->rows == 24 && page->cols == m->active->cols);
    for (int i = 0; i < 24; i++) {
        char line[64];
        snprintf(line, sizeof(line), "transcript row %03d unchanged across resize", i + 402);
        for (size_t c = 0; line[c]; c++)
            assert(page->cells[(size_t)i * page->cols + c].ch == (unsigned char)line[c]);
    }
}

static void agy_resize(void) {
    struct pane p = {.rows = 24, .cols = 120};
    struct mux *m = sync_fixture(&p);
    transcript(m);
    mux_scroll_enter(m, 57);
    expect_transcript_anchor(m);
    p.cols = 80;
    backmux_screen_resize(p.scr, p.rows, p.cols);
    assert(comp_set_size(m->comp, p.rows, p.cols) == 0);
    feed(m, &p, CLEAR_HOME BEGIN_SYNC "transcript row 477\r\ntranscript row 478\r\ntranscript row 479\r\n" END_SYNC);
    expect_transcript_anchor(m);
    feed(m, &p, CLEAR_HOME BEGIN_SYNC "? for shortcuts auto" END_SYNC);
    expect_transcript_anchor(m);
    feed(m, &p, BEGIN_SYNC "\r");
    transcript(m);
    expect_transcript_anchor(m);
    feed(m, &p, END_SYNC);
    expect_transcript_anchor(m);
    sync_fixture_free(m);
}

static void synchronized_history(void) {
    for (int order = 0; order < 2; ++order) {
        hold_order(order);
        drag_across_publication(order);
        fragmented_redraw(order, true);
        fragmented_redraw(order, false);
        bare_clear(order);
        short_redraws(order);
    }
    ordinary_append();
    missing_reset();
    agy_resize();
    evict_during_hold();
    puts("PASS: atomic viewport + history, both clear orders, fragmented reads, OSC 52, bare deadlines, AGY and full ring");
}

#undef BEGIN_SYNC
#undef END_SYNC
#undef CLEAR_HOME
#undef OLD_ROWS
#undef NEW_ROWS
