/* Reflow terminal history at the pane width.
 * Enter: prefix then PgUp, Shift-PgUp, or wheel (Shift if mouse captured).
 * Navigate: PgUp/PgDn, arrows, wheel, Home; End/Esc/q or scroll past end
 * returns to live pane (any other key returns and forwards to program).
 * Bar: partial-row thumb on right column, hidden SCROLL_BAR_MS after scroll. */
#include "mux_scroll_internal.h"
#include "mux_play_async.h"

#define SCROLL_BAR_MS 1500 /* the bar hides this long after the last scroll */
#define SCROLL_WHEEL_ROWS 3

static const struct comp_style ST_THUMB = {0, 249, -1};
/* A thumb that ends partway down a row: a lower block in reverse, so the
 * block is the background and the space above it the thumb. */
static const struct comp_style ST_THUMB_END = {BACKMUX_ATTR_REVERSE, 249, -1};

/* Reads what the broker has written since, and where the end is now. */
static bool refresh(struct mux_scroll *s) {
    /* Keep the same history and live boundary for the whole drag. */
    if (s->sp_sel) return true;
    uint64_t count = 0;
    if (s->terminal_owned) {
        count = bm_live_rows_count(s->pane->live_rows, s->cols);
    } else {
        if (!s->moves.play) return false;
        if (s->loader && !s->src.link) {
            bool needs_reload = false;
            if (th_play_refresh_incremental(s->moves.play, &needs_reload) != TH_OK || needs_reload) {
                if (!s->reloading) {
                    uint64_t gen = th_play_loader_open(s->loader, s->pinot_path, 0);
                    if (gen != 0) {
                        s->reloading = true;
                        s->load_gen = gen;
                    }
                }
            }
            (void)th_reader_refresh(s->r);
        } else {
            (void)mux_th_refresh(&s->src, s->r, &s->moves);
        }
        if (th_play_scrollback_size(s->moves.play, s->rows, s->cols, &count) != TH_OK) return false;
    }
    if (s->spatial_up > 0 && count > s->spatial_max) {
        uint64_t added = count - s->spatial_max;
        s->spatial_up += added;
        s->pushed = added < s->pushed ? s->pushed - added : 0;
    }
    if (count < s->spatial_max || s->cols != s->end_cols || s->rows != s->end_rows)
        s->pushed = 0;
    if (count != s->spatial_max || s->cols != s->end_cols || s->rows != s->end_rows) s->drawn = false;
    s->spatial_max = count;
    if (s->spatial_up > s->spatial_max) s->spatial_up = s->spatial_max;
    s->end_cols = s->cols;
    s->end_rows = s->rows;
    return true;
}

/* Moves by n rows, up when n < 0. Past the end going down is the live pane. */
static void scroll_by(struct mux *m, int n) {
    struct mux_scroll *s = m->scroll;
    if (!s->ready) {
        s->initial_step += n;
        return;
    }
    /* Keep the same archive while reading older rows. A changing tail
     * invalidates the entire reflow index. Reconcile displaced rows only
     * when this step would otherwise leave history for the live screen. */
    if (n > 0 && (uint64_t)n >= s->spatial_up) (void)refresh(s);
    if (n < 0) {
        uint64_t step = (uint64_t)(-n);
        s->spatial_up = s->spatial_up + step > s->spatial_max ? s->spatial_max : s->spatial_up + step;
    } else if (n > 0) {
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
    if (s->loader) th_play_loader_free(s->loader);
    backmux_moves_close(&s->moves);
    if (s->r) th_reader_close(s->r);
    mux_th_close(&s->src);
    th_state_destroy(s->view);
    free(s->frame.cells);
    free(s->frozen.cells);
    free(s);
    m->scroll = NULL;
    m->dirty = true;
}

static bool wait_initial_beat(struct mux_scroll *s) {
    return mux_th_wait_begin(&s->wait, &s->pending, s->pane->ended, s->src.link != NULL, s->moves.unsupported);
}

static void start_scrolling(struct mux *m) {
    struct mux_scroll *s = m->scroll;
    if (!refresh(s)) {
        if (s->pending.deadline || wait_initial_beat(s)) return;
        mux_scroll_leave(m);
        mux_notice(m, "No recorded text. Try prefix , for playback.");
        return;
    }
    if (s->spatial_max == 0) {
        if (!s->terminal_owned && (s->pending.deadline || wait_initial_beat(s))) return;
        /* No scrollback history yet in this application: leave display unchanged. */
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
        s->shown_ms = mux_mono_ms();
        m->dirty = true;
    } else scroll_by(m, s->initial_step);
}

/* The reader, or the stream to the pane's machine connecting. */
static void opened(struct mux *m) {
    struct mux_scroll *s = m->scroll;
    if (!s->r && !s->moves.play && (s->pending.deadline || wait_initial_beat(s))) return;
    if (!s->r && !s->moves.play) {
        mux_scroll_leave(m);
        mux_notice(m, "Cannot open recording. Check Records.");
        return;
    }
    start_scrolling(m);
}

int mux_scroll_loader_fd(const struct mux *m) {
    if (!m || !m->scroll || !m->scroll->loader) return -1;
    if (!m->scroll->loading && !m->scroll->reloading) return -1;
    return th_play_loader_fd(m->scroll->loader);
}

static void poll_loader(struct mux *m) {
    struct mux_scroll *s = m->scroll;
    if (!s || !s->loader || (!s->loading && !s->reloading)) return;
    th_play *play = NULL;
    th_status status = TH_OK;
    uint64_t gen = 0;
    if (th_play_loader_take(s->loader, &play, &status, &gen) != 1) return;
    if (gen != s->load_gen) {
        if (play) th_play_close(play);
        return;
    }
    bool was_initial = s->loading;
    s->loading = s->reloading = false;
    if (status == TH_OK && play) {
        if (s->moves.play) th_play_close(s->moves.play);
        s->moves.play = play;
        if (was_initial) {
            opened(m);
            return;
        }
        s->drawn = false;
        (void)refresh(s);
        m->dirty = true;
    } else {
        if (play) th_play_close(play);
        if (was_initial) {
            mux_scroll_leave(m);
            mux_notice(m, "No recorded text. Try prefix , for playback.");
        }
    }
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
    /* Transfer the history view only when another pane requests it. */
    if (m->scroll) mux_scroll_leave(m);
    m->pn.keys = PANEL_NONE;
    struct mux_scroll *s = calloc(1, sizeof(*s));
    if (!s) return;
    s->pane = p;
    s->cols = p->cols;
    s->rows = p->rows;
    s->src.fd = -1;
    backmux_event_watch_init(&s->wait.watch);
    m->scroll = s;
    s->initial_step = -(rows_up < 0 ? (s->rows > 1 ? s->rows - 1 : 1) : rows_up);
    if (p->live_rows && modes.mouse == BACKMUX_MOUSE_NONE) {
        s->terminal_owned = true;
        start_scrolling(m);
        return;
    }
    mux_th_wait_arm(&s->wait, m, p);
    if (th_state_create(&s->view, (uint32_t)s->cols, (uint32_t)s->rows) != TH_OK) s->view = NULL;
    s->r = s->view ? mux_th_open(m, p, &s->src, &s->pending) : NULL;
    if (s->view && !s->pending.connecting) {
        if (!s->src.link && s->r) {
            if (backmux_checked_snprintf(s->pinot_path, sizeof(s->pinot_path), "%s/%s.pinot",
                                         m->store->log_dir, p->id) == 0 &&
                backmux_path_exists(s->pinot_path) && (s->loader = th_play_loader_new())) {
                uint64_t gen = th_play_loader_open(s->loader, s->pinot_path, 0);
                if (gen != 0) {
                    s->loading = true;
                    s->load_gen = gen;
                    m->dirty = true;
                    return;
                }
            }
        } else {
            mux_th_moves(m, p, &s->src, &s->moves);
        }
    }
    opened(m);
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
        if (!s->spatial_up) {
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
        if (!s->ready || s->loading) return true;
        if (s->sp_sel) {
            s->sp_sel = false;
            free(s->frozen.cells);
            s->frozen = (struct backmux_snapshot){0};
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
        if (row < 0 || row >= s->rows) scroll_by(m, row < 0 ? -1 : 1);
        else s->select_row = row;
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
        s->spatial_up = s->spatial_max;
        s->shown_ms = mux_mono_ms();
        m->dirty = true;
    } else if ((n == 1 && (k[0] == 0x1b || k[0] == 'q' || k[0] == 0x03)) || seq_is(k, n, "\x1b[F") || seq_is(k, n, "\x1bOF") || seq_is(k, n, "\x1b[4~")) {
        mux_scroll_leave(m);
    } else {
        mux_scroll_leave(m);
        return false; /* back to the live pane, and the key is the program's */
    }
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
    scroll_by(m, up ? -SCROLL_WHEEL_ROWS : SCROLL_WHEEL_ROWS);
    return true;
}

int mux_scroll_watch_fd(const struct mux *m) {
    const struct mux_scroll *s = m ? m->scroll : NULL;
    if (!s) return -1;
    if ((s->loading || s->reloading) && s->loader) return th_play_loader_fd(s->loader);
    return s->pending.deadline && !s->pending.connecting && s->wait.watching ? s->wait.watch.watch_fd : -1;
}

static void scroll_retry_local(struct mux *m, struct mux_scroll *s) {
    if (!s->r && s->view) {
        struct mux_history_pending tmp = {0};
        s->r = mux_th_open(m, s->pane, &s->src, &tmp);
    }
    if (!s->moves.play && s->view) mux_th_moves(m, s->pane, &s->src, &s->moves);
    if (refresh(s) && s->spatial_max > 0) start_scrolling(m);
}

void mux_scroll_growth(struct mux *m) {
    struct mux_scroll *s = m ? m->scroll : NULL;
    if (!s) return;
    if (s->loading || s->reloading) {
        poll_loader(m);
        return;
    }
    if (!s->pending.deadline || s->pending.connecting) return;
    mux_th_wait_rearm(&s->wait);
    scroll_retry_local(m, s);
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
    if (m->scroll->loading) return vp_due;
    if (m->scroll->pending.deadline && !m->scroll->pending.connecting) {
        struct mux_scroll *s = m->scroll;
        scroll_retry_local(m, s);
        if (!m->scroll || !m->scroll->pending.deadline) return 0;
        if (m->now < s->pending.deadline && !s->pane->ended)
            return mux_th_local_due(&s->pending, &s->wait.watch, m->now);
        mux_th_wait_close(&s->wait, &s->pending);
        opened(m);
        return 0;
    }
    if (m->scroll->pending.deadline) {
        if (mux_th_waiting(&m->scroll->pending, &m->scroll->src, m->scroll->r, m->now)) return 10;
        if (!m->scroll->r) { /* the stream is up, or failed */
            m->scroll->r = mux_th_open(m, m->scroll->pane, &m->scroll->src, &m->scroll->pending);
            if (!m->scroll->moves.play && !m->scroll->pending.connecting)
                mux_th_moves(m, m->scroll->pane, &m->scroll->src, &m->scroll->moves);
            opened(m);
            return m->scroll && m->scroll->pending.deadline ? 10 : 0;
        }
        if (m->scroll->ready) (void)refresh(m->scroll);
        else start_scrolling(m);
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

bool mux_scroll_blit(struct mux *m, const struct pane *p) {
    struct mux_scroll *s = m->scroll;
    if (!s || s->pane != p) return false;
    poll_loader(m);
    s = m->scroll;
    if (!s || s->pane != p) return false;
    if (s->loading) {
        mux_play_draw_loading(m->comp, p->row, p->col, p->rows, p->cols, "Loading scrollback...");
        return true;
    }
    if (!s->ready) return false;
    /* Each intermediate width would reflow the entire recording. */
    if (m->adj_drag > 0 && s->drawn && s->frame.cells) {
        comp_blit(m->comp, &s->frame, p->row, p->col, p->rows, p->cols);
        return true;
    }
    if (p->cols != s->cols || p->rows != s->rows) {
        if (s->sp_sel) {
            s->sp_sel = s->dragging = false;
            backmux_snapshot_free(&s->frozen);
        }
        bool home = s->spatial_max == s->spatial_up;
        s->cols = p->cols;
        s->rows = p->rows;
        (void)refresh(s);
        if (home) s->spatial_up = s->spatial_max;
    }
    if (!s->drawn || !s->frame.cells || s->drawn_spatial_up != s->spatial_up) {
        s->drawn = false;
        if (!mux_scroll_frame(s, s->spatial_max - s->spatial_up, &s->frame)) return false;
        s->live_dirty = true;
        s->drawn_spatial_up = s->spatial_up;
        s->drawn = true;
    }
    if (s->live_dirty && !s->sp_sel) mux_scroll_update_live(s);
    comp_blit(m->comp, &s->frame, p->row, p->col, p->rows, p->cols);
    if (m->now - s->shown_ms < SCROLL_BAR_MS) draw_bar(m, s, p);
    return true;
}
