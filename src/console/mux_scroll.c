/* Reflow recorded lines at pane width, or reconstruct spatial history.
 * Enter: prefix then PgUp, Shift-PgUp, or wheel (Shift if mouse captured).
 * Navigate: PgUp/PgDn, arrows, wheel, Home; End/Esc/q or scroll past end
 * returns to live pane (any other key returns and forwards to program).
 * Bar: partial-row thumb on right column, hidden SCROLL_BAR_MS after scroll. */
#include "mux_th.h"
#include "backmux/recording.h"
#include "th_rec.h"

#define SCROLL_BAR_MS 1500 /* the bar hides this long after the last scroll */
#define SCROLL_WHEEL_ROWS 3

struct mux_scroll {
    struct pane *pane;
    struct mux_th_src src;
    th_reader *r;
    struct backmux_moves moves;
    bool spatial;                 /* true: PTY screen-mode spatial scrollback (scoped to active app) */
    uint64_t spatial_max;         /* evicted rows available within active app launch boundary */
    uint64_t spatial_up;          /* current upward scroll offset in spatial mode (0 = live) */
    uint64_t drawn_spatial_up;
    th_state *view;
    struct backmux_snapshot frame;
    uint64_t first, last;         /* the lines the recording holds */
    uint64_t top_line, top_glyph; /* the line, and its glyph, the top row starts with */
    uint64_t end_line, end_glyph; /* the same when the newest line ends at the bottom */
    int cols, rows;               /* the size they are for */
    struct mux_copy_point anchor, cursor;
    int select_row, select_col, sp_row, sp_col;
    bool dragging, dragging_thumb, ready, sp_sel;
    int64_t shown_ms;             /* when the bar was last shown */
    /* What frame was laid out for. The reader sees new text only in
     * refresh(), so until then the same place gives the same frame, and
     * the pane's output arriving meanwhile costs no layout. */
    struct mux_copy_point drawn_top, drawn_anchor, drawn_cursor;
    bool drawn;
    uint64_t end_at; /* the recording's committed end, and the size, end_line was found for */
    int end_cols, end_rows;
    struct mux_history_pending pending;
    int initial_step;
    bool initial_home; /* Home came before the recording was read */
};

static const struct comp_style ST_THUMB = {0, 249, -1};
/* A thumb that ends partway down a row: a lower block in reverse, so the
 * block is the background and the space above it the thumb. */
static const struct comp_style ST_THUMB_END = {BACKMUX_ATTR_REVERSE, 249, -1};

/* Where each row of a line starts at the laid-out width. */
static size_t line_starts(struct mux_scroll *s, uint64_t line, uint64_t **out) {
    size_t count = 0;
    *out = NULL;
    if (th_line_rows(s->r, line, TH_NO_TIME, (uint32_t)s->cols, NULL, 0, &count) != TH_OK || count == 0) return 0;
    *out = calloc(count, sizeof(**out));
    if (!*out || th_line_rows(s->r, line, TH_NO_TIME, (uint32_t)s->cols, *out, count, &count) != TH_OK) {
        free(*out);
        *out = NULL;
        return 0;
    }
    return count;
}

/* The start of the row holding glyph g: a place stays put across a change
 * of width as the row its glyph is on. */
static uint64_t row_of(struct mux_scroll *s, uint64_t line, uint64_t g) {
    uint64_t *st;
    size_t n = line_starts(s, line, &st), i = 0;
    while (i + 1 < n && st[i + 1] <= g) i++;
    uint64_t at = n ? st[i] : 0;
    free(st);
    return at;
}

/* Reads what the broker has written since, and where the end is now. */
static bool refresh(struct mux_scroll *s) {
    uint64_t at = 0;
    if (s->moves.play) (void)mux_th_refresh(&s->src, s->r, &s->moves);
    else if (!s->r || !mux_th_refresh(&s->src, s->r, NULL)) return false;
    if (s->r) (void)th_reader_committed_end(s->r, &at);

    /* Interactive PTY screen-mode apps (e.g. Gemini, Claude, Codex, TUIs) keep
     * scrollback strictly scoped to the active application's spatial history
     * and never transition into the parent shell's .thst text lines. */
    {
        uint64_t first, last;
        th_seek_result where;
        struct backmux_screen_modes modes = {0};
        if (s->pane && s->pane->scr) backmux_screen_modes(s->pane->scr, &modes);
        if (modes.alt_screen || !s->r ||
            (th_reader_time_range(s->r, &first, &last) == TH_OK &&
             th_seek_time(s->r, last, &where) == TH_OK && where.representation == TH_REPR_SPATIAL)) {
            if (!s->moves.play) return false;
            uint64_t count = 0;
            if (th_play_scrollback_count(s->moves.play, &count) == TH_OK) {
                if (s->spatial && s->spatial_up > 0 && count > s->spatial_max) s->spatial_up += count - s->spatial_max;
                if (!s->spatial || count != s->spatial_max || s->cols != s->end_cols || s->rows != s->end_rows) s->drawn = false;
                s->spatial = true;
                s->spatial_max = count;
                if (s->spatial_up > s->spatial_max) s->spatial_up = s->spatial_max;
                s->end_cols = s->cols;
                s->end_rows = s->rows;
                return true;
            }
            return false;
        }
    }
    if (!s->r) return false;
    s->spatial = false;
    /* Nothing new and the same size: the end is where it was. Finding it
     * lays out a screen, the larger part of a wheel step's cost. */
    if (at && at == s->end_at && s->cols == s->end_cols && s->rows == s->end_rows) return true;
    s->drawn = false;
    if (th_reader_line_range(s->r, &s->first, &s->last) != TH_OK || s->first == 0 || s->last < s->first) return false;
    th_state *end = NULL;
    if (th_state_create(&end, (uint32_t)s->cols, (uint32_t)s->rows) != TH_OK) return false;
    if (th_layout_viewport(s->r, 0, 0, (uint32_t)s->cols, (uint32_t)s->rows, TH_NO_TIME, end) != TH_OK) {
        th_state_destroy(end);
        return false;
    }
    th_row_meta meta;
    if (th_state_get_row_meta(end, 0, 0, &meta) != TH_OK || meta.logical_line_id == 0) {
        s->end_line = s->first; /* fewer rows than the pane: they start at the top */
        s->end_glyph = 0;
    } else {
        s->end_line = meta.logical_line_id;
        s->end_glyph = meta.start_glyph;
    }
    th_state_destroy(end);
    s->end_at = at;
    s->end_cols = s->cols;
    s->end_rows = s->rows;
    return true;
}

static bool at_end(const struct mux_scroll *s) {
    return s->top_line > s->end_line || (s->top_line == s->end_line && s->top_glyph >= s->end_glyph);
}

static bool row_up(struct mux_scroll *s) {
    uint64_t *st;
    size_t n = line_starts(s, s->top_line, &st), i = 0;
    while (i + 1 < n && st[i + 1] <= s->top_glyph) i++;
    bool moved = false;
    if (n && i > 0) {
        s->top_glyph = st[i - 1];
        moved = true;
    } else if (s->top_line > s->first) {
        free(st);
        n = line_starts(s, s->top_line - 1, &st);
        s->top_line--;
        s->top_glyph = n ? st[n - 1] : 0;
        moved = true;
    }
    free(st);
    return moved;
}

static bool row_down(struct mux_scroll *s) {
    if (at_end(s)) return false;
    uint64_t *st;
    size_t n = line_starts(s, s->top_line, &st), i = 0;
    while (i + 1 < n && st[i + 1] <= s->top_glyph) i++;
    if (i + 1 < n) {
        s->top_glyph = st[i + 1];
    } else {
        s->top_line++;
        s->top_glyph = 0;
    }
    free(st);
    return true;
}

/* Moves by n rows, up when n < 0. Past the end going down is the live pane. */
static void scroll_by(struct mux *m, int n) {
    struct mux_scroll *s = m->scroll;
    if (!s->ready) {
        s->initial_step += n;
        return;
    }
    (void)refresh(s);
    if (s->spatial) {
        if (n < 0) {
            uint64_t step = (uint64_t)(-n);
            s->spatial_up = s->spatial_up + step > s->spatial_max ? s->spatial_max : s->spatial_up + step;
        } else if (n > 0) {
            if ((uint64_t)n >= s->spatial_up) {
                mux_scroll_leave(m);
                return;
            }
            s->spatial_up -= (uint64_t)n;
        }
        s->shown_ms = mux_mono_ms();
        m->dirty = true;
        return;
    }
    for (int i = 0; i < -n && row_up(s); i++) {}
    for (int i = 0; i < n; i++)
        if (!row_down(s)) {
            mux_scroll_leave(m);
            return;
        }
    s->shown_ms = mux_mono_ms();
    m->dirty = true;
}

void mux_scroll_leave(struct mux *m) {
    struct mux_scroll *s = m->scroll;
    if (!s) return;
    backmux_moves_close(&s->moves);
    if (s->r) th_reader_close(s->r);
    mux_th_close(&s->src);
    th_state_destroy(s->view);
    free(s->frame.cells);
    free(s);
    m->scroll = NULL;
    m->dirty = true;
}

static void start_scrolling(struct mux *m) {
    struct mux_scroll *s = m->scroll;
    if (!refresh(s)) {
        if (s->pending.deadline) return;
        mux_scroll_leave(m);
        mux_notice(m, "No recorded text. Try prefix , for playback.");
        return;
    }
    if (s->spatial) {
        if (s->spatial_max == 0) {
            /* No scrollback history yet in this application: leave display unchanged. */
            mux_scroll_leave(m);
            return;
        }
        s->ready = true;
        s->spatial_up = 0;
        if (s->initial_home) {
            s->spatial_up = s->spatial_max;
            s->shown_ms = mux_mono_ms();
            m->dirty = true;
        } else scroll_by(m, s->initial_step);
        return;
    }
    s->top_line = s->initial_home ? s->first : s->end_line;
    s->top_glyph = s->initial_home ? 0 : s->end_glyph;
    s->ready = true;
    if (s->initial_home) {
        s->shown_ms = mux_mono_ms();
        m->dirty = true;
    } else scroll_by(m, s->initial_step);
}

/* The reader, or the stream to the pane's machine connecting. */
static void opened(struct mux *m) {
    struct mux_scroll *s = m->scroll;
    if (!s->r && !s->moves.play && s->pending.deadline) return;
    if (!s->r && !s->moves.play) {
        mux_scroll_leave(m);
        mux_notice(m, "Cannot open recording. Check Records.");
        return;
    }
    start_scrolling(m);
}

/* rows_up < 0 is a page. */
void mux_scroll_enter(struct mux *m, int rows_up) {
    struct pane *p = m->active;
    if (!p || m->scroll || mux_play_on(m, p)) return;
    if (p->interface) {
        mux_pane_send(p, "\033[5~", 4);
        return;
    }
    struct mux_scroll *s = calloc(1, sizeof(*s));
    if (!s) return;
    s->pane = p;
    s->cols = p->cols;
    s->rows = p->rows;
    s->src.fd = -1;
    m->scroll = s;
    s->initial_step = -(rows_up < 0 ? (s->rows > 1 ? s->rows - 1 : 1) : rows_up);
    if (th_state_create(&s->view, (uint32_t)s->cols, (uint32_t)s->rows) != TH_OK) s->view = NULL;
    s->r = s->view ? mux_th_open(m, p, &s->src, &s->pending) : NULL;
    if (s->view && !s->pending.connecting) mux_th_moves(m, p, &s->src, &s->moves);
    opened(m);
    m->dirty = true;
}

bool mux_scroll_on(const struct mux *m, const struct pane *p) { return m->scroll && m->scroll->pane == p; }
bool mux_scroll_dragging(const struct mux *m) {
    return m && m->scroll && (m->scroll->dragging || m->scroll->dragging_thumb);
}

static bool seq_is(const unsigned char *k, size_t n, const char *a) { return n == strlen(a) && memcmp(k, a, n) == 0; }

/* Map both cells of a wide glyph to the same logical position. */
static bool row_points(struct mux_scroll *s, int row, struct mux_copy_point *points) {
    th_row_meta meta;
    if (th_state_get_row_meta(s->view, 0, (uint32_t)row, &meta) != TH_OK || !meta.logical_line_id)
        return false;
    struct mux_copy_point point = {meta.logical_line_id, meta.start_glyph};
    int used = (int)meta.used_columns, x = 0;
    while (x < used) {
        th_line_info line;
        th_glyph glyphs[64];
        size_t n = 0;
        if (th_get_line_version(s->r, point.line, TH_NO_TIME, &line) != TH_OK ||
            th_read_line_glyphs(s->r, point.line, line.version, point.glyph, 64, glyphs, &n) != TH_OK || !n)
            return false;
        for (size_t i = 0; i < n && x < used; i++, point.glyph++)
            for (unsigned w = 0; w < glyphs[i].display_width && x < used; w++)
                points[x++] = point;
    }
    if (x > 0) point = points[x - 1];
    while (x < s->cols) points[x++] = point;
    return true;
}

static bool position_selection(struct mux_scroll *s, int row, int col) {
    if (!s->ready) return false;
    if (!s->frame.cells && th_layout_viewport(s->r, s->top_line, s->top_glyph, (uint32_t)s->cols,
                                              (uint32_t)s->rows, TH_NO_TIME, s->view) != TH_OK) return false;
    if (row < 0) row = 0;
    if (row >= s->rows) row = s->rows - 1;
    if (col < 0) col = 0;
    if (col >= s->cols) col = s->cols - 1;
    struct mux_copy_point *points = calloc((size_t)s->cols, sizeof(*points));
    if (!points) return false;
    bool valid = row_points(s, row, points);
    struct mux_copy_point point = points[col];
    free(points);
    if (!valid) return false;
    s->select_row = row;
    s->select_col = col;
    s->cursor = point;
    return true;
}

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
        uint64_t span = s->spatial ? s->spatial_max : s->end_line - s->first;
        uint64_t offset = height ? span / (uint64_t)height * (uint64_t)y +
                                  span % (uint64_t)height * (uint64_t)y / (uint64_t)height : 0;
        if (s->spatial) s->spatial_up = s->spatial_max - offset;
        else { s->top_line = s->first + offset; s->top_glyph = y == height ? s->end_glyph : 0; }
        s->shown_ms = m->now;
        s->dragging_thumb = !release;
        m->dirty = true;
        if (release && (s->spatial ? s->spatial_up == 0 : at_end(s))) mux_scroll_leave(m);
        return true;
    }
    if (s->spatial) {
        if (!s->dragging && (!inside || (b & 35) != 0 || release)) return inside;
        int r = row - p->row, c = col - p->col;
        r = r < 0 ? 0 : r >= p->rows ? p->rows - 1 : r;
        c = c < 0 ? 0 : c >= p->cols ? p->cols - 1 : c;
        if (!s->dragging) s->sp_row = r, s->sp_col = c, s->dragging = true, s->sp_sel = true;
        s->select_row = r;
        s->select_col = c;
        if (release) {
            s->dragging = false;
            if (s->sp_sel && (s->sp_row != s->select_row || s->sp_col != s->select_col) && s->frame.cells)
                (void)mux_copy_snapshot(m, &s->frame, s->sp_row, s->sp_col, s->select_row, s->select_col);
            s->sp_sel = false;
        }
        s->drawn = false;
        m->dirty = true;
        return true;
    }
    if (!s->dragging && (!inside || (b & 35) != 0 || release)) return inside;
    if (position_selection(s, row - p->row, col - p->col) && !s->dragging) {
        s->anchor = s->cursor;
        s->dragging = true;
    }
    if (release) {
        s->dragging = false;
        if (s->anchor.line && (s->anchor.line != s->cursor.line || s->anchor.glyph != s->cursor.glyph))
            (void)mux_copy_selection(m, s->r, s->anchor, s->cursor);
        else s->anchor.line = 0;
    }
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
    int page = s->rows > 1 ? s->rows - 1 : 1, dir = page_key(k, n);
    int mod;
    char arrow = mux_arrow_of(k, n, &mod, false);
    if (n == 1 && k[0] == '?') {
        m->help = true;
        m->dirty = true;
    } else if (n == 1 && k[0] == 'v') {
        if (s->anchor.line) s->anchor.line = 0;
        else if (position_selection(s, 0, 0)) s->anchor = s->cursor;
        m->dirty = true;
    } else if (n == 1 && (k[0] == 'y' || k[0] == '\r' || k[0] == 0x03) && (s->anchor.line || s->sp_sel)) {
        if (s->anchor.line && mux_copy_selection(m, s->r, s->anchor, s->cursor)) s->anchor.line = 0;
        else if (s->sp_sel && s->frame.cells && mux_copy_snapshot(m, &s->frame, s->sp_row, s->sp_col, s->select_row, s->select_col)) s->sp_sel = false;
        s->drawn = false;
        m->dirty = true;
    } else if (s->anchor.line && arrow) {
        int row = s->select_row + (arrow == 'B') - (arrow == 'A');
        int col = s->select_col + (arrow == 'C') - (arrow == 'D');
        (void)position_selection(s, row, col);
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
        (void)refresh(s);
        if (s->spatial) {
            s->spatial_up = s->spatial_max;
        } else {
            s->top_line = s->first;
            s->top_glyph = 0;
        }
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
    if (!m->scroll) {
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

/* Also lets go of the scrollback of a pane that was closed. */
int64_t mux_scroll_due(struct mux *m) {
    bool there = false;
    for (int i = 0; m->scroll && i < MUX_SLOTS; i++) there = there || m->base[i] == m->scroll->pane;
    if (m->scroll && !there) mux_scroll_leave(m);
    if (m->scroll && m->scroll->pending.deadline) {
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
    uint64_t total = s->spatial ? s->spatial_max + (uint64_t)h : s->last - s->first + 1;
    uint64_t span8 = (uint64_t)h * 8;
    if (total < (uint64_t)h) total = (uint64_t)h;
    uint64_t len8 = span8 * (uint64_t)h / total;
    if (len8 < 8) len8 = 8;
    if (len8 > span8) len8 = span8;
    uint64_t above = s->spatial ? s->spatial_max - s->spatial_up : s->top_line - s->first;
    uint64_t end = s->spatial ? s->spatial_max : s->end_line - s->first;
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

static void highlight(struct mux_scroll *s) {
    if (!s->anchor.line) return;
    struct mux_copy_point a = s->anchor, b = s->cursor;
    if (mux_copy_before(b, a)) {
        struct mux_copy_point tmp = a;
        a = b;
        b = tmp;
    }
    struct mux_copy_point *points = calloc((size_t)s->cols, sizeof(*points));
    if (!points) return;
    for (int row = 0; row < s->rows; row++) {
        th_row_meta meta;
        if (th_state_get_row_meta(s->view, 0, (uint32_t)row, &meta) != TH_OK ||
            meta.logical_line_id < a.line || meta.logical_line_id > b.line)
            continue;
        int width = (int)meta.used_columns;
        if (width == 0) width = 1;
        bool full = meta.logical_line_id > a.line && meta.logical_line_id < b.line;
        if (!full && !row_points(s, row, points)) continue;
        for (int col = 0; col < width; col++) {
            if (full || (!mux_copy_before(points[col], a) && !mux_copy_before(b, points[col])))
                s->frame.cells[(size_t)row * s->cols + col].attrs ^= BACKMUX_ATTR_REVERSE;
        }
    }
    free(points);
}

bool mux_scroll_blit(struct mux *m, const struct pane *p) {
    struct mux_scroll *s = m->scroll;
    if (!s || s->pane != p || !s->ready) return false;
    if (p->cols != s->cols || p->rows != s->rows) {
        s->cols = p->cols;
        s->rows = p->rows;
        if (!s->spatial) s->top_glyph = row_of(s, s->top_line, s->top_glyph);
        (void)refresh(s);
    }
    if (s->spatial) {
        if (!s->drawn || !s->frame.cells || s->drawn_spatial_up != s->spatial_up) {
            s->drawn = false;
            if (th_play_scrollback_view(s->moves.play, s->spatial_up, (uint32_t)s->rows, (uint32_t)s->cols, s->view) != TH_OK ||
                !backmux_recording_snapshot(s->view, &s->frame))
                return false;
            if (s->sp_sel) mux_copy_highlight_range(&s->frame, s->sp_row, s->sp_col, s->select_row, s->select_col);
            s->drawn_spatial_up = s->spatial_up;
            s->drawn = true;
        }
        comp_blit(m->comp, &s->frame, p->row, p->col, p->rows, p->cols);
        if (m->now - s->shown_ms < SCROLL_BAR_MS) draw_bar(m, s, p);
        return true;
    }
    struct mux_copy_point top = {s->top_line, s->top_glyph};
    if (!s->drawn || !s->frame.cells || memcmp(&top, &s->drawn_top, sizeof(top)) ||
        memcmp(&s->anchor, &s->drawn_anchor, sizeof(top)) || memcmp(&s->cursor, &s->drawn_cursor, sizeof(top))) {
        s->drawn = false;
        if (th_layout_viewport(s->r, s->top_line, s->top_glyph, (uint32_t)s->cols, (uint32_t)s->rows, TH_NO_TIME, s->view) != TH_OK ||
            !backmux_recording_snapshot(s->view, &s->frame))
            return false;
        highlight(s);
        s->drawn_top = top;
        s->drawn_anchor = s->anchor;
        s->drawn_cursor = s->cursor;
        s->drawn = true;
    }
    comp_blit(m->comp, &s->frame, p->row, p->col, p->rows, p->cols);
    if (m->now - s->shown_ms < SCROLL_BAR_MS) draw_bar(m, s, p);
    return true;
}
