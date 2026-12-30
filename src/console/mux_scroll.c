/* Reflow terminal history at the pane width.
 * Enter: prefix then PgUp, Shift-PgUp, or wheel (Shift if mouse captured).
 * Navigate: PgUp/PgDn, arrows, wheel, Home; End/Esc/q or scroll past end
 * returns to live pane (any other key returns and forwards to program).
 * Bar: partial-row thumb on right column, hidden SCROLL_BAR_MS after scroll. */
#include "mux_scroll_internal.h"
#include "mux_play_async.h"
#include "compose_internal.h"

#define SCROLL_BAR_MS 1500 /* the bar hides this long after the last scroll */

static const struct comp_style ST_THUMB = {0, 249, -1};
/* A thumb that ends partway down a row: a lower block in reverse, so the
 * block is the background and the space above it the thumb. */
static const struct comp_style ST_THUMB_END = {BACKMUX_ATTR_REVERSE, 249, -1};

/* Moves by n rows, up when n < 0. Past the end going down is the live pane. */
static void scroll_by(struct mux *m, int n) {
    struct mux_scroll *s = m->scroll;
    if (!s->ready) {
        s->initial_step += n;
        return;
    }
    /* The bounded live ring shifts on eviction, even when its count stays
     * fixed. Reconcile before applying the step. Archive reflow stays lazy. */
    if (s->terminal_owned || (n > 0 && (uint64_t)n >= s->spatial_up)) (void)mux_scroll_refresh(s);
    if (s->copy) return;
    if (n < 0) {
        uint64_t step = (uint64_t)(-n);
        uint64_t target = (s->wanted_up ? s->wanted_up : s->spatial_up) + step;
        s->spatial_up = target > s->spatial_max ? s->spatial_max : target;
        if (!s->archive_ready && target + (uint64_t)s->rows * 2 >= s->spatial_max) {
            if (!s->archive_requested) (void)mux_scroll_cache_start(m, s);
            if (s->cache && s->cache->loading && target > s->spatial_max) s->wanted_up = target;
        }
    } else if (n > 0) {
        s->initial_home = false;
        s->wanted_up = 0;
        if ((uint64_t)n >= s->spatial_up) {
            if (!s->sp_sel) {
                mux_scroll_leave(m);
                return;
            }
            s->spatial_up = 0;
        } else s->spatial_up -= (uint64_t)n;
    }
    s->shown_ms = mux_mono_ms();
    m->dirty = true;
}

void mux_scroll_leave(struct mux *m) {
    struct mux_scroll *s = m->scroll;
    if (!s) return;
    mux_th_wait_close(&s->wait, NULL);
    mux_scroll_cache_park(m, s);
    free(s->frame.cells);
    s->replaced_during_drag = false;
    mux_scroll_end_drag(s);
    free(s);
    m->scroll = NULL;
    m->dirty = true;
}

static void start_scrolling(struct mux *m) {
    struct mux_scroll *s = m->scroll;
    if (!mux_scroll_refresh(s) || !s->spatial_max) {
        if (!s->pane->ended && s->cache && !s->cache->link && !s->wait.waited_beat && m->store) {
            /* A first PTY beat may not yet have been committed. Register
             * the watch before the retry, never scan directories on blit. */
            s->wait.watching = backmux_event_watch_add_dir_updates(&s->wait.watch, s->cache->pinot_path);
            if (!s->wait.watching)
                s->wait.watching = backmux_event_watch_add_dir_create(&s->wait.watch, m->store->log_dir);
            if (mux_th_wait_begin(&s->wait, &s->pending, false, false, false)) return;
        }
        mux_scroll_leave(m);
        return;
    }
    mux_th_wait_close(&s->wait, &s->pending);
    s->ready = true;
    s->spatial_up = 0;
    /* Transfer the drag whenever the pane enters spatial history. The
     * terminal flag only controls merging live primary-screen output. */
    if (m->copying.pane == s->pane) {
        mux_scroll_begin_drag(s, &m->copying.snap, m->copying.row, m->copying.col);
        s->select_row = m->copying.end_row;
        s->select_col = m->copying.end_col;
        mux_copy_cancel(m);
    }
    if (s->initial_home) {
        s->spatial_up = s->spatial_max;
        s->initial_home = false;
        s->shown_ms = mux_mono_ms();
        m->dirty = true;
    } else scroll_by(m, s->initial_step);
}

/* Provisional DEC 2026 rows must not enter the visible document. A
 * pinned selection can still request pages from its published generation. */
static bool defer_loader(const struct mux_scroll *s) {
    return s->cache->loading && backmux_screen_sync_active(s->pane->scr);
}

int mux_scroll_loader_fd(const struct mux *m) {
    const struct mux_scroll *s = m ? m->scroll : NULL;
    if (!s || !s->cache || !s->cache->worker || !s->archive_requested || defer_loader(s)) return -1;
    return th_scroll_fd(s->cache->worker);
}

static void poll_loader(struct mux *m) {
    if (mux_scroll_loader_fd(m) < 0) return;
    struct mux_scroll *s = m->scroll;
    struct mux_scroll_cache *c = s->cache;
    bool layout = c->loading;
    th_scroll_info before = c->info;
    int result = th_scroll_take(c->worker, &c->info);
    if (!result) return;
    c->loading = false;
    if (result < 0) {
        c->failed = true;
        if (s->initial_home && s->ready) s->spatial_up = s->spatial_max;
        s->wanted_up = 0;
        s->initial_home = false;
        if (!s->ready) start_scrolling(m);
        else if (s->copy) mux_scroll_end_drag(s);
        m->dirty = true;
        return;
    }
    if (!layout && c->info.count > before.count) {
        /* Unseen lines have provisional height one. A newly measured
         * continuation moves only coordinates below the known head. */
        uint64_t extra = c->info.count - before.count;
        uint64_t split = before.head_rows;
        if (c->info.head_rows > split + extra) split = c->info.head_rows - extra;
        if (s->spatial_max - s->spatial_up < split) s->spatial_up += extra;
        if (s->drawn && s->spatial_max - s->drawn_spatial_up < split) s->drawn_spatial_up += extra;
        s->archive_count += extra;
        s->prefix += extra;
        s->spatial_max += extra;
        if (s->sp_sel) {
            if (s->sp_anchor >= split) s->sp_anchor += extra;
            if (s->frozen_top >= split) s->frozen_top += extra;
            if (s->copy) mux_copy_spatial_rebase(s, split, extra);
        }
    }
    if (layout) {
        s->archive_changed = s->archive_ready = true;
        if (!s->ready) {
            start_scrolling(m);
            m->dirty = true;
            return;
        }
        (void)mux_scroll_refresh(s);
        if (s->initial_home) s->spatial_up = s->spatial_max;
        else if (s->wanted_up) s->spatial_up = s->wanted_up < s->spatial_max ? s->wanted_up : s->spatial_max;
        s->wanted_up = 0;
        s->initial_home = false;
        s->live_dirty = true;
    }
    if (s->copy) {
        mux_copy_spatial(m, s);
        if (!s->copy && !s->spatial_up) mux_scroll_leave(m);
    }
    m->dirty = true;
}

/* rows_up < 0 is a page. */
void mux_scroll_enter(struct mux *m, int rows_up) {
    struct pane *p = m->active;
    if (!p || mux_scroll_on(m, p)) return;
    if (mux_play_on(m, p)) {
        int page = p->rows > 2 ? p->rows - 2 : 1;
        mux_play_scroll(m, rows_up < 0 ? page : rows_up);
        return;
    }
    if (p->interface) {
        mux_pane_send(p, "\033[5~", 4);
        return;
    }
    struct backmux_screen_modes modes;
    backmux_screen_modes(p->scr, &modes);
    if (modes.alt_screen) return;
    struct bm_live_rows *rows = m->copying.pane == p ? m->copying.rows : p->live_rows;
    uint64_t live_count = rows ? bm_live_rows_count(rows, p->cols) : 0;
    if (p->history_cleared && !live_count) return;
    /* Transfer the history view only when another pane requests it. */
    if (m->scroll) mux_scroll_leave(m);
    m->pn.keys = PANEL_NONE;
    struct mux_scroll *s = calloc(1, sizeof(*s));
    if (!s) return;
    s->pane = p;
    if (m->copying.pane == p) {
        s->selected_rows = m->copying.rows;
        m->copying.rows = NULL;
        s->replaced_during_drag = m->copying.replaced;
        s->selected_wrap = m->copying.wraps && m->copying.wraps[0];
    }
    s->cols = p->cols;
    s->rows = p->rows;
    backmux_event_watch_init(&s->wait.watch);
    m->scroll = s;
    s->initial_step = -(rows_up < 0 ? (s->rows > 1 ? s->rows - 1 : 1) : rows_up);

    struct mux_scroll_cache *c = mux_scroll_cache_take(p);
    if (!c) {
        mux_scroll_leave(m);
        return;
    }
    s->cache = c;
    mux_scroll_cache_adopt(s, live_count);
    if (live_count || s->archive_ready) {
        s->terminal_owned = live_count != 0;
        start_scrolling(m);
    } else {
        /* Freeze the committed grid before any delayed read or new output. */
        (void)backmux_screen_snapshot(p->scr, &s->frame);
        if (!s->archive_requested && !mux_scroll_cache_start(m, s)) mux_scroll_leave(m);
    }
    m->dirty = true;
}

bool mux_scroll_on(const struct mux *m, const struct pane *p) { return m->scroll && m->scroll->pane == p; }
bool mux_scroll_dragging(const struct mux *m) {
    return m && m->scroll && (m->scroll->dragging || m->scroll->dragging_thumb);
}

static bool seq_is(const unsigned char *k, size_t n, const char *a) { return n == strlen(a) && memcmp(k, a, n) == 0; }

bool mux_scroll_mouse(struct mux *m, int b, int row, int col, bool release) {
    struct mux_scroll *s = m->scroll;
    if (!s || s->pane != m->active || (b & 64)) return false;
    const struct pane *p = s->pane;
    bool inside = p->visible && row >= p->row && row < p->row + p->rows &&
                  col >= p->col && col < p->col + p->cols;
    if (!s->ready) return inside;
    if (s->terminal_owned) (void)mux_scroll_refresh(s);
    if (!s->dragging && inside && !release && (b & 35) == 0 && col == p->col + p->cols - 1 &&
        m->now - s->shown_ms < SCROLL_BAR_MS) s->dragging_thumb = true;
    if (s->dragging_thumb) {
        int height = p->rows - 1, y = row - p->row;
        if (y < 0) y = 0;
        if (y > height) y = height;
        uint64_t span = s->spatial_max;
        uint64_t offset = height ? span / (uint64_t)height * (uint64_t)y +
                                  span % (uint64_t)height * (uint64_t)y / (uint64_t)height : 0;
        s->spatial_up = s->spatial_max - offset;
        s->shown_ms = m->now;
        s->dragging_thumb = !release;
        m->dirty = true;
        if (release && s->spatial_up == 0) mux_scroll_leave(m);
        return true;
    }
    if (!s->dragging && (!inside || (b & 35) != 0 || release)) return inside;
    int r = row - p->row, c = col - p->col;
    r = r < 0 ? 0 : r >= p->rows ? p->rows - 1 : r;
    c = c < 0 ? 0 : c >= p->cols ? p->cols - 1 : c;
    if (!s->dragging) mux_scroll_begin_drag(s, &s->frame, r, c);
    s->select_row = r;
    s->select_col = c;
    if (release) {
        mux_copy_spatial(m, s);
        if (!s->copy && !s->spatial_up) {
            mux_scroll_leave(m);
            return true;
        }
    }
    s->drawn = false;
    m->dirty = true;
    return true;
}

/* PgUp or PgDn with any modifier: ESC [ 5 ~, ESC [ 5 ; m ~. */
static int page_key(const unsigned char *k, size_t n) {
    if (n < 4 || k[0] != 0x1b || k[1] != '[' || (k[2] != '5' && k[2] != '6') || k[n - 1] != '~') return 0;
    if (n != 4 && !(n == 6 && k[3] == ';')) return 0;
    return k[2] == '5' ? -1 : 1;
}

bool mux_scroll_key(struct mux *m, const unsigned char *k, size_t n) {
    struct mux_scroll *s = m->scroll;
    if (!s) return false;
    /* Focus reports belong to the application. They are not typing and
     * must not return the viewport to live output or cancel a drag. */
    if (seq_is(k, n, "\033[I") || seq_is(k, n, "\033[O")) return false;
    int page = s->rows > 1 ? s->rows - 1 : 1, dir = page_key(k, n);
    int mod;
    char arrow = mux_arrow_of(k, n, &mod, false);
    if (n == 1 && k[0] == '?') {
        mux_help_open(m);
        m->dirty = true;
    } else if (n == 1 && k[0] == 'v') {
        if (!s->ready) return true;
        if (s->sp_sel) {
            mux_scroll_end_drag(s);
        } else {
            mux_scroll_begin_drag(s, &s->frame, 0, 0);
            s->dragging = false;
            s->select_row = s->select_col = 0;
        }
        s->drawn = false;
        m->dirty = true;
    } else if (n == 1 && (k[0] == 'y' || k[0] == '\r' || k[0] == 0x03) && s->sp_sel) {
        mux_copy_spatial(m, s);
        s->drawn = false;
        m->dirty = true;
    } else if (s->sp_sel && arrow) {
        int row = s->select_row + (arrow == 'B') - (arrow == 'A');
        int col = s->select_col + (arrow == 'C') - (arrow == 'D');
        if (row < 0 || row >= s->rows) {
            scroll_by(m, row < 0 ? -1 : 1);
            s = m->scroll;
            if (!s) return true;
        } else s->select_row = row;
        if (col >= 0 && col < s->cols) s->select_col = col;
        s->drawn = false;
        m->dirty = true;
    } else if (dir) {
        scroll_by(m, dir * page);
    } else if (seq_is(k, n, "\x1b[A") || seq_is(k, n, "\x1bOA")) {
        scroll_by(m, -1);
    } else if (seq_is(k, n, "\x1b[B") || seq_is(k, n, "\x1bOB")) {
        scroll_by(m, 1);
    } else if (!s->ready && (seq_is(k, n, "\x1b[H") || seq_is(k, n, "\x1bOH") || seq_is(k, n, "\x1b[1~"))) {
        s->initial_home = true;
    } else if (seq_is(k, n, "\x1b[H") || seq_is(k, n, "\x1bOH") || seq_is(k, n, "\x1b[1~")) {
        if (s->terminal_owned) (void)mux_scroll_refresh(s);
        if (!s->archive_ready) {
            s->initial_home = true;
            if (!s->archive_requested) (void)mux_scroll_cache_start(m, s);
            if (!s->cache || !s->cache->loading) s->initial_home = false;
        }
        if (!s->initial_home) s->spatial_up = s->spatial_max;
        s->shown_ms = mux_mono_ms();
        m->dirty = true;
    } else if ((n == 1 && (k[0] == 0x1b || k[0] == 'q' || k[0] == 0x03)) || seq_is(k, n, "\x1b[F") || seq_is(k, n, "\x1bOF") || seq_is(k, n, "\x1b[4~")) {
        mux_scroll_leave(m);
    } else {
        mux_scroll_leave(m);
        return false; /* back to the live pane, and the key is the program's */
    }
    if (m->scroll && m->scroll->ready && !m->scroll->spatial_max) mux_scroll_leave(m);
    return true;
}

/* The caller has decided the wheel is the scrollback's: the program has not
 * asked for the mouse, or Shift is held, or the pane is scrolled back. */
bool mux_scroll_wheel(struct mux *m, struct pane *p, bool up) {
    if (p != m->active) return false;
    if (!mux_scroll_on(m, p)) {
        /* The interface keeps its own transcript. Forward wheel events
         * without enabling mouse capture, so dragging still selects text. */
        if (p->interface) {
            const char *key = up ? "\033[<64;1;1M" : "\033[<65;1;1M";
            mux_pane_send(p, key, strlen(key));
        } else if (up) mux_scroll_enter(m, SCROLL_WHEEL_ROWS);
        return true; /* down at the live end: nothing below */
    }
    /* A downward wheel can close history before the next draw. Carry only
     * the distance from the last page actually shown to the live grid. */
    uint64_t shown = m->scroll->drawn_spatial_up;
    scroll_by(m, up ? -SCROLL_WHEEL_ROWS : SCROLL_WHEEL_ROWS);
    if (!up && !m->scroll && m->scene.smooth_scroll && shown && shown < (uint64_t)p->rows) {
        m->comp->wheel_return_id = backmux_screen_surface_id(p->scr);
        m->comp->wheel_return_rows = (int)shown;
    }
    return true;
}

int mux_scroll_watch_fd(const struct mux *m) {
    const struct mux_scroll *s = m ? m->scroll : NULL;
    if (!s) return -1;
    if (s->pending.deadline && s->wait.watching) return s->wait.watch.watch_fd;
    return mux_scroll_loader_fd(m);
}

static void scroll_retry_local(struct mux *m, struct mux_scroll *s) {
    mux_th_wait_close(&s->wait, &s->pending);
    mux_scroll_cache_layout(s, true);
    m->dirty = true;
}

void mux_scroll_growth(struct mux *m) {
    struct mux_scroll *s = m ? m->scroll : NULL;
    if (!s) return;
    if (s->pending.deadline) scroll_retry_local(m, s);
    else poll_loader(m);
}

/* Also lets go of the scrollback of a pane that was closed. */
int64_t mux_scroll_due(struct mux *m) {
    bool there = false;
    for (int i = 0; m->scroll && i < MUX_SLOTS; i++) there = there || m->base[i] == m->scroll->pane;
    if (m->scroll && !there) mux_scroll_leave(m);
    if (m->scroll) poll_loader(m);
    int64_t vp_due = mux_viewport_due(m);
    if (vp_due == 0) {
        for (int i = 0; i < MUX_SLOTS; i++)
            if (m->base[i] && m->base[i]->pan_bar_until > 0 && m->base[i]->pan_bar_until <= m->now)
                m->base[i]->pan_bar_until = 0, m->dirty = true;
        vp_due = mux_viewport_due(m);
    }
    if (!m->scroll) return vp_due;
    if (m->scroll->pending.deadline) {
        if (m->now < m->scroll->pending.deadline && !m->scroll->pane->ended)
            return m->scroll->pending.deadline - m->now;
        scroll_retry_local(m, m->scroll);
        return 0;
    }
    if (!m->scroll || !m->scroll->shown_ms) return -1;
    int64_t left = m->scroll->shown_ms + SCROLL_BAR_MS - m->now;
    return left > 0 ? left : -1;
}

/* The thumb, in eighths of a row: the screen's share of the scrollback,
 * placed by how far up the top row is. Lower blocks draw the partial rows
 * at its ends: as they are at its bottom end, and swapped at its top. */
static void draw_bar(struct mux *m, const struct mux_scroll *s, const struct pane *p) {
    static const char *const eighth[9] = {"", "\xe2\x96\x81", "\xe2\x96\x82", "\xe2\x96\x83", "\xe2\x96\x84",
                                          "\xe2\x96\x85", "\xe2\x96\x86", "\xe2\x96\x87", "\xe2\x96\x88"};
    int h = p->rows, col = p->col + p->cols - 1;
    uint64_t total = s->spatial_max + (uint64_t)h;
    uint64_t span8 = (uint64_t)h * 8;
    if (total < (uint64_t)h) total = (uint64_t)h;
    uint64_t len8 = span8 * (uint64_t)h / total;
    if (len8 < 8) len8 = 8;
    if (len8 > span8) len8 = span8;
    uint64_t above = s->spatial_max - s->spatial_up;
    uint64_t end = s->spatial_max;
    uint64_t top8 = end ? (span8 - len8) * (above < end ? above : end) / end : 0;
    for (int i = 0; i < h; i++) {
        uint64_t a = (uint64_t)i * 8, b = a + 8;
        uint64_t lo = top8 > a ? top8 : a, hi = top8 + len8 < b ? top8 + len8 : b;
        int filled = hi > lo ? (int)(hi - lo) : 0;
        if (filled == 0) continue; /* the text shows */
        if (filled == 8) mux_put(m, p->row + i, col, 1, eighth[8], &ST_THUMB);
        else if (lo > a) mux_put(m, p->row + i, col, 1, eighth[filled], &ST_THUMB); /* the thumb starts partway down */
        else mux_put(m, p->row + i, col, 1, eighth[8 - filled], &ST_THUMB_END);    /* it ends partway down */
    }
}

static bool retain(struct mux *m, const struct mux_scroll *s, const struct pane *p) {
    const struct backmux_snapshot *last = s->frame.cells ? &s->frame : &s->frozen;
    if (!last->cells) return false;
    comp_blit(m->comp, last, p->row, p->col, p->rows, p->cols);
    return true;
}

bool mux_scroll_blit(struct mux *m, const struct pane *p) {
    struct mux_scroll *s = m->scroll;
    if (!s || s->pane != p) return false;
    /* A held refill can supply the first rows before a cold load finishes. */
    if (!s->ready && s->terminal_owned) start_scrolling(m);
    poll_loader(m);
    s = m->scroll;
    if (!s || s->pane != p) return false;
    if (!s->ready || s->copy) return retain(m, s, p);
    /* Submit only the final drag geometry. */
    if (m->adj_drag > 0 && s->drawn && s->frame.cells) {
        comp_blit(m->comp, &s->frame, p->row, p->col, p->rows, p->cols);
        return true;
    }
    if (p->cols != s->cols || p->rows != s->rows) {
        if (s->sp_sel) {
            mux_scroll_end_drag(s);
        }
        bool home = s->spatial_max == s->spatial_up;
        s->cols = p->cols;
        s->rows = p->rows;
        (void)mux_scroll_refresh(s);
        if (home) s->spatial_up = s->spatial_max;
        if (s->archive_requested) {
            s->initial_home = home;
            s->resizing = true;
            mux_scroll_cache_layout(s, false);
        }
    }
    if (s->terminal_owned || s->archive_changed) (void)mux_scroll_refresh(s);
    if (!s->drawn || !s->frame.cells || s->drawn_spatial_up != s->spatial_up) {
        bool translate = m->scene.smooth_scroll && !s->sp_sel && !s->resizing &&
                         (s->drawn || s->page_pending || !s->drawn_spatial_up);
        s->drawn = false;
        if (!mux_scroll_frame(s, s->spatial_max - s->spatial_up, &s->frame)) return retain(m, s, p);
        if (translate) mux_history_motion(m, p, s->drawn_spatial_up, s->spatial_up);
        s->live_dirty = false;
        s->drawn_spatial_up = s->spatial_up;
        s->drawn = true;
    }
    if (s->live_dirty && !s->sp_sel) mux_scroll_update_live(s);
    comp_blit(m->comp, &s->frame, p->row, p->col, p->rows, p->cols);
    if (m->now - s->shown_ms < SCROLL_BAR_MS) draw_bar(m, s, p);
    return true;
}
