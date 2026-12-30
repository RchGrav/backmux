/* ---- the difference, as bytes -------------------------------------------- */

struct obuf {
    char *p;
    size_t len, cap;
    bool bad;
};

static void ob_add(struct obuf *o, const char *s, size_t n) {
    if (o->bad) return;
    if (o->len + n + 1 > o->cap) {
        size_t cap = o->cap ? o->cap : 4096;
        while (cap < o->len + n + 1) cap *= 2;
        char *p = realloc(o->p, cap);
        if (!p) {
            o->bad = true;
            return;
        }
        o->p = p;
        o->cap = cap;
    }
    memcpy(o->p + o->len, s, n);
    o->len += n;
}

static void ob_str(struct obuf *o, const char *s) {
    ob_add(o, s, strlen(s));
}

static void ob_fmt(struct obuf *o, const char *fmt, ...) {
    char tmp[96];
    va_list ap;
    va_start(ap, fmt);
    int n = vsnprintf(tmp, sizeof(tmp), fmt, ap);
    va_end(ap);
    if (n > 0) ob_add(o, tmp, (size_t)n < sizeof(tmp) ? (size_t)n : sizeof(tmp) - 1);
}

static bool pen_eq(const struct backmux_cell *a, const struct backmux_cell *b) {
    const uint8_t mask = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT | BACKMUX_CELL_FG_INDEXED | BACKMUX_CELL_BG_INDEXED;
    if (a->attrs != b->attrs || (a->flags & mask) != (b->flags & mask)) return false;
    if (!(a->flags & BACKMUX_CELL_FG_DEFAULT)) {
        if (a->flags & BACKMUX_CELL_FG_INDEXED) {
            if (a->fg_idx != b->fg_idx) return false;
        } else if (memcmp(a->fg, b->fg, 3)) return false;
    }
    if (!(a->flags & BACKMUX_CELL_BG_DEFAULT)) {
        if (a->flags & BACKMUX_CELL_BG_INDEXED) {
            if (a->bg_idx != b->bg_idx) return false;
        } else if (memcmp(a->bg, b->bg, 3)) return false;
    }
    return true;
}

static bool cell_eq(const struct backmux_cell *a, const struct backmux_cell *b) {
    /* One id names one sequence of marks (backmux_marks_of). */
    return a->width == b->width && a->ch == b->ch && a->marks == b->marks && pen_eq(a, b);
}

/* One SGR that sets the whole pen. A palette color is sent as its index, so
 * the person's terminal draws it in its own colors. */
static void emit_pen(struct obuf *o, const struct backmux_cell *c) {
    static const struct {
        uint8_t attr;
        char code;
    } attrs[] = {
        {BACKMUX_ATTR_BOLD, '1'}, {BACKMUX_ATTR_DIM, '2'}, {BACKMUX_ATTR_ITALIC, '3'}, {BACKMUX_ATTR_UNDERLINE, '4'},
        {BACKMUX_ATTR_BLINK, '5'}, {BACKMUX_ATTR_REVERSE, '7'}, {BACKMUX_ATTR_CONCEAL, '8'}, {BACKMUX_ATTR_STRIKE, '9'},
    };
    ob_str(o, "\033[0");
    for (size_t i = 0; i < sizeof(attrs) / sizeof(attrs[0]); i++)
        if (c->attrs & attrs[i].attr) ob_fmt(o, ";%c", attrs[i].code);
    if (c->flags & BACKMUX_CELL_FG_INDEXED) {
        if (c->fg_idx < 8) ob_fmt(o, ";3%u", c->fg_idx);
        else if (c->fg_idx < 16) ob_fmt(o, ";9%u", c->fg_idx - 8);
        else ob_fmt(o, ";38;5;%u", c->fg_idx);
    } else if (!(c->flags & BACKMUX_CELL_FG_DEFAULT)) {
        ob_fmt(o, ";38;2;%u;%u;%u", c->fg[0], c->fg[1], c->fg[2]);
    }
    if (c->flags & BACKMUX_CELL_BG_INDEXED) {
        if (c->bg_idx < 8) ob_fmt(o, ";4%u", c->bg_idx);
        else if (c->bg_idx < 16) ob_fmt(o, ";10%u", c->bg_idx - 8);
        else ob_fmt(o, ";48;5;%u", c->bg_idx);
    } else if (!(c->flags & BACKMUX_CELL_BG_DEFAULT)) {
        ob_fmt(o, ";48;2;%u;%u;%u", c->bg[0], c->bg[1], c->bg[2]);
    }
    ob_str(o, "m");
}

static bool blank_bce_cell(const struct backmux_cell *c) {
    return c->ch == ' ' && c->width == 1 && c->marks == 0 && c->attrs == 0;
}

/* Every cell that differs from what the terminal shows. Each run starts with
 * an absolute cursor move, and so does whatever follows a character that is
 * not plain ASCII: terminals disagree about the width of some of those, and
 * a wrong guess must not shift the rest of the row. Uses BCE EL/ECH for blank
 * runs and reports whether the entire diff is one contiguous plain-ASCII run
 * ending at the cursor so callers can keep the cursor hidden on all other
 * paints (critical on terminals like MobaXterm/PuTTY without DEC mode 2026). */
static void paint(struct compositor *c, struct obuf *o, int crow, int ccol, bool *out_local_echo) {
    const struct backmux_cell *pen = NULL;
    bool local_echo = c->term_known && c->term.cursor_visible && c->term.cursor_row == crow;
    bool saw_run = false;
    for (int r = 0; r < c->rows; r++) {
        const struct backmux_cell *row = c->frame + (size_t)r * c->cols;
        const struct backmux_cell *old = c->shown + (size_t)r * c->cols;
        int at = -1, drawn = -1, run_start = -1, run_row = -1;
        for (int col = 0; col < c->cols;) {
            if (cell_eq(&row[col], &old[col])) {
                col++;
                continue;
            }
            if (row[col].width == 0) {
                /* a right half is drawn by its left half */
                if (col > 0 && row[col - 1].width == 2 && drawn != col - 1) col--;
                else {
                    col++;
                    continue;
                }
            }
            const struct backmux_cell *cell = &row[col];
            if (blank_bce_cell(cell)) {
                int rem = c->cols - col;
                int run = 1;
                while (run < rem && cell_eq(&row[col + run], cell)) run++;
                if (run == rem && rem >= 4) {
                    if (at != col) ob_fmt(o, "\033[%d;%dH", r + 1, col + 1);
                    if (!pen || !pen_eq(pen, cell)) {
                        emit_pen(o, cell);
                        pen = cell;
                    }
                    ob_str(o, "\033[K");
                    local_echo = false;
                    at = -1;
                    break;
                }
                if (run >= 8) {
                    if (at != col) ob_fmt(o, "\033[%d;%dH", r + 1, col + 1);
                    if (!pen || !pen_eq(pen, cell)) {
                        emit_pen(o, cell);
                        pen = cell;
                    }
                    ob_fmt(o, "\033[%dX", run);
                    local_echo = false;
                    drawn = col + run - 1;
                    col += run;
                    at = -1;
                    continue;
                }
            }
            if (at != col) {
                ob_fmt(o, "\033[%d;%dH", r + 1, col + 1);
                if (saw_run) local_echo = false;
                saw_run = true;
                run_row = r;
                run_start = col;
                if (run_row != crow || run_start != c->term.cursor_col) local_echo = false;
            }
            if (!pen || !pen_eq(pen, cell)) {
                emit_pen(o, cell);
                pen = cell;
            }
            char u[BACKMUX_CELL_UTF8];
            size_t n = backmux_cell_utf8(cell, u);
            if (n == 0) ob_add(o, " ", 1);
            ob_add(o, u, n);
            bool plain = cell->ch < 0x80 && cell->marks == 0;
            if (!plain || r != crow) local_echo = false;
            drawn = col;
            col += cell->width == 2 ? 2 : 1;
            at = plain ? col : -1;
        }
        if (local_echo && run_row == crow && at != ccol) local_echo = false;
    }
    if (pen) ob_str(o, "\033[0m");
    *out_local_echo = local_echo && saw_run;
}

int comp_flush(struct compositor *c, const struct comp_want *want, char **buf, size_t *len, size_t *cap) {
    if (!c->frame) return 0;
    size_t ncells = (size_t)c->rows * (size_t)c->cols;
    bool cleared = !c->shown_valid;
    if (cleared)
        for (size_t i = 0; i < ncells; i++) c->shown[i] = blank_cell;
    struct obuf cells = {0}, o = {.p = *buf, .len = *len, .cap = *cap};
    int crow = want->cursor_row < 0 ? 0 : want->cursor_row >= c->rows ? c->rows - 1 : want->cursor_row;
    int ccol = want->cursor_col < 0 ? 0 : want->cursor_col >= c->cols ? c->cols - 1 : want->cursor_col;
    bool local_echo = false;
    paint(c, &cells, crow, ccol, &local_echo);
    bool painting = cleared || cells.len > 0;
    bool known = c->term_known;
    struct term_state *t = &c->term;
    bool hide_during_paint = cleared || !want->cursor_visible || (cells.len > 0 && !local_echo);
    bool steady_sync_cursor = c->sync_output && !cleared && known && t->cursor_visible && want->cursor_visible;
    bool cursor_hidden = false;

    if (painting) ob_str(&o, "\033[?2026h");
    /* Hide the cursor during clears and non-echo paints (effects, splits,
     * overlays) unless the terminal confirmed DEC mode 2026 support and the
     * cursor stays visible (avoiding blink-phase resets on background updates). */
    if (!steady_sync_cursor && (!known || t->cursor_visible || cleared) && hide_during_paint) {
        ob_str(&o, "\033[?25l");
        cursor_hidden = true;
    }
    if (cleared) ob_str(&o, "\033[0m\033[H\033[2J");
    if (cells.len) ob_add(&o, cells.p, cells.len);
    if (!known || t->app_cursor_keys != want->app_cursor_keys)
        ob_str(&o, want->app_cursor_keys ? "\033[?1h" : "\033[?1l");
    if (!known || t->app_keypad != want->app_keypad) ob_str(&o, want->app_keypad ? "\033=" : "\033>");
    if (!known || t->bracketed_paste != want->bracketed_paste)
        ob_str(&o, want->bracketed_paste ? "\033[?2004h" : "\033[?2004l");
    if (!known || t->focus_report != want->focus_report) ob_str(&o, want->focus_report ? "\033[?1004h" : "\033[?1004l");
    if (!known || t->mouse != want->mouse) {
        ob_str(&o, "\033[?1000l\033[?1002l\033[?1003l");
        if (want->mouse == BACKMUX_MOUSE_NONE) ob_str(&o, "\033[?1006l");
        else
            ob_fmt(&o, "\033[?%dh\033[?1006h",
                   want->mouse == BACKMUX_MOUSE_MOVE ? 1003 : want->mouse == BACKMUX_MOUSE_DRAG ? 1002 : 1000);
    }
    if (known ? t->cursor_style != want->cursor_style : want->cursor_style != 0)
        ob_fmt(&o, "\033[%d q", want->cursor_style);
    char title[sizeof(t->title)];
    comp_sanitize_title(want->title, title, sizeof(title));
    if (title[0] && (!known || strcmp(title, t->title) != 0)) {
        ob_str(&o, "\033]2;");
        ob_str(&o, title);
        ob_str(&o, "\033\\");
        memcpy(t->title, title, sizeof(t->title));
    }
    if (want->bell) ob_str(&o, "\a");
    if (painting || !known || t->cursor_row != crow || t->cursor_col != ccol) ob_fmt(&o, "\033[%d;%dH", crow + 1, ccol + 1);
    if (want->cursor_visible && (!known || !t->cursor_visible || cleared || cursor_hidden)) ob_str(&o, "\033[?25h");
    if (painting) ob_str(&o, "\033[?2026l");

    free(cells.p);
    *buf = o.p;
    *len = o.len;
    *cap = o.cap;
    if (cells.bad || o.bad) {
        comp_invalidate(c); /* the terminal may hold half a frame: start over next time */
        return -1;
    }
    t->app_cursor_keys = want->app_cursor_keys;
    t->app_keypad = want->app_keypad;
    t->bracketed_paste = want->bracketed_paste;
    t->focus_report = want->focus_report;
    t->mouse = want->mouse;
    t->cursor_style = want->cursor_style;
    t->cursor_row = crow;
    t->cursor_col = ccol;
    t->cursor_visible = want->cursor_visible;
    memcpy(c->shown, c->frame, ncells * sizeof(*c->shown));
    c->shown_valid = true;
    c->term_known = true;
    return 0;
}
