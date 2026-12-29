#include "backmux/config.h"
#include "mux_utf8.h"
#include "backmux/core.h"
#include "backmux/screen.h"
#include "overlay.h"

/* Host-side scratch for widgets, capture and inline endpoints. The
 * full-screen output graph and terminal diff live in the Rust adapter. */
#include "compose_internal.h"
static const struct backmux_cell blank_cell = {
    .ch = ' ',
    .width = 1,
    .flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT,
};

struct compositor *comp_new(void) {
    return calloc(1, sizeof(struct compositor));
}

void comp_free(struct compositor *c) {
    if (!c) return;
    free(c->exposed);
    free(c->paint.indices);
    free(c->paint.tags);
    free(c->frame);
    free(c->shown);
    free(c->chrome);
    free(c->roles);
    free(c);
}

void comp_invalidate(struct compositor *c) {
    c->shown_valid = false;
    c->term_known = false;
}

/* The terminal already shows base (an inline session: the program's own
 * output is on it, from where the launch began, and above that the
 * person's lines): take that as what is shown, so the next frame paints
 * only what differs - a chat window's cells, not the whole screen. The
 * terminal's modes are still sent. */
void comp_assume(struct compositor *c, const struct backmux_snapshot *base) {
    if (!c->frame) return;
    comp_begin(c, base);
    memcpy(c->shown, c->frame, (size_t)c->rows * (size_t)c->cols * sizeof(*c->shown));
    c->shown_valid = true;
    c->term_known = false;
}

void comp_forget(struct compositor *c, int row, int col, int n) {
    if (!c->shown || row < 0 || row >= c->rows) return;
    if (col < 0) n += col, col = 0;
    if (col + n > c->cols) n = c->cols - col;
    /* width 255 matches no real cell, so the next frame writes them */
    for (int i = 0; i < n; i++) c->shown[(size_t)row * (size_t)c->cols + (size_t)(col + i)].width = 255;
}

int comp_set_size(struct compositor *c, int rows, int cols) {
    if (rows < 1) rows = 1;
    if (cols < 1) cols = 1;
    if (rows > BACKMUX_TERM_MAX_DIM) rows = BACKMUX_TERM_MAX_DIM;
    if (cols > BACKMUX_TERM_MAX_DIM) cols = BACKMUX_TERM_MAX_DIM;
    if (rows == c->rows && cols == c->cols && c->frame) return 0;
    size_t n = (size_t)rows * (size_t)cols;
    struct backmux_cell *frame = calloc(n, sizeof(*frame)), *shown = calloc(n, sizeof(*shown));
    bool *chrome = calloc(n, sizeof(*chrome));
    uint8_t *roles = calloc(n, 1);
    struct bm_paint paint = {calloc(n, sizeof(uint32_t)), calloc(n, sizeof(uint16_t)), 0, n};
    if (!frame || !shown || !chrome || !roles || !paint.indices || !paint.tags) {
        free(paint.indices);
        free(paint.tags);
        free(roles);
        free(chrome);
        free(frame);
        free(shown);
        return -1;
    }
    free(c->exposed);
    free(c->paint.indices);
    free(c->paint.tags);
    free(c->frame);
    free(c->shown);
    free(c->chrome);
    free(c->roles);
    c->exposed = calloc(rows, sizeof(*c->exposed));
    c->paint = paint;
    c->frame = frame;
    c->shown = shown;
    c->chrome = chrome;
    c->roles = roles;
    c->rows = rows;
    c->cols = cols;
    /* A resized terminal has rearranged what it showed: repaint it all. Its
     * modes are untouched. */
    c->shown_valid = false;
    return 0;
}

void comp_set_sync_output(struct compositor *c, bool on) {
    if (c) c->sync_output = on;
}

bool comp_sync_output(const struct compositor *c) {
    return c && c->sync_output;
}

/* The frame composed so far, copied out (cells only): what the slide
 * moves between. -1 when there is none or no memory. */
int comp_take_frame(const struct compositor *c, struct backmux_snapshot *out) {
    memset(out, 0, sizeof(*out));
    if (!c->frame) return -1;
    size_t n = (size_t)c->rows * (size_t)c->cols;
    out->cells = malloc(n * sizeof(*out->cells));
    if (!out->cells) return -1;
    memcpy(out->cells, c->frame, n * sizeof(*out->cells));
    out->rows = (uint16_t)c->rows;
    out->cols = (uint16_t)c->cols;
    return 0;
}

struct backmux_cell *comp_frame_cells(struct compositor *c) {
    return c ? c->frame : NULL;
}

int comp_shown(const struct compositor *c, struct backmux_snapshot *out) {
    if (!c->shown_valid || !c->term_known) return -1;
    struct compositor shown = *c;
    shown.frame = c->shown;
    if (comp_take_frame(&shown, out) != 0) return -1;
    out->cursor_row = (uint16_t)c->term.cursor_row;
    out->cursor_col = (uint16_t)c->term.cursor_col;
    out->modes.cursor_visible = c->term.cursor_visible;
    out->meta.running = true;
    return 0;
}

void comp_size(const struct compositor *c, int *rows, int *cols) {
    *rows = c->rows;
    *cols = c->cols;
}

void comp_begin(struct compositor *c, const struct backmux_snapshot *base) {
    if (!c->frame) return;
    c->overlay = c->reuse = false;
    c->view_count = c->edge_count = 0;
    c->layer = BM_LABEL;
    while (c->paint.count) c->paint.tags[c->paint.indices[--c->paint.count]] = 0;
    c->transient = base != NULL;
    memset(c->roles, 0, (size_t)c->rows * c->cols);
    memset(c->chrome, 0, (size_t)c->rows * c->cols * sizeof(*c->chrome));
    for (int r = 0; r < c->rows; r++) {
        struct backmux_cell *row = c->frame + (size_t)r * c->cols;
        for (int col = 0; col < c->cols; col++) {
            if (!base || r >= base->rows || col >= base->cols) {
                row[col] = blank_cell;
                continue;
            }
            row[col] = base->cells[(size_t)r * base->cols + col];
            if (row[col].width > 2) row[col].width = 1;
            if (row[col].ch == 0 && row[col].width != 0) row[col].ch = ' ';
        }
        /* A wide character the terminal's edge cuts in half, or a right half
         * with nothing to its left, cannot be drawn. */
        if (row[c->cols - 1].width == 2) {
            row[c->cols - 1].ch = ' ';
            row[c->cols - 1].marks = 0;
            row[c->cols - 1].width = 1;
        }
        for (int col = 0; col < c->cols; col++) {
            if (row[col].width == 0 && (col == 0 || row[col - 1].width != 2)) {
                row[col].ch = ' ';
                row[col].width = 1;
            }
        }
    }
}

/* Clip the pane's top-left rectangle. Blank wide glyphs split by a clip edge. */
void comp_blit(struct compositor *c, const struct backmux_snapshot *snap, int row, int col, int rows, int cols) {
    if (!c->frame || !snap) return;
    for (int r = 0; r < rows && r < snap->rows; r++) {
        int fr = row + r;
        if (fr < 0 || fr >= c->rows) continue;
        struct backmux_cell *dst = c->frame + (size_t)fr * c->cols;
        for (int k = 0; k < cols && k < snap->cols; k++) {
            int fc = col + k;
            if (fc < 0 || fc >= c->cols) continue;
            struct backmux_cell cell = snap->cells[(size_t)r * snap->cols + k];
            if (cell.width > 2) cell.width = 1;
            if (cell.ch == 0 && cell.width != 0) cell.ch = ' ';
            bool cut = (cell.width == 2 && (k == cols - 1 || fc == c->cols - 1)) || (cell.width == 0 && (k == 0 || fc == 0));
            if (cut) {
                cell.ch = ' ';
                cell.marks = 0;
                cell.width = 1;
            }
            dst[fc] = cell;
            if (c->overlay) comp_mark(c, (size_t)fr * c->cols + fc);
            c->roles[(size_t)fr * c->cols + fc] = 0;
            c->chrome[(size_t)fr * c->cols + fc] = c->overlay;
        }
    }
}

static void style_cell(struct backmux_cell *cell, const struct comp_style *st) {
    cell->attrs = st->attrs;
    cell->flags = 0;
    memset(cell->fg, 0, 3);
    memset(cell->bg, 0, 3);
    cell->fg_idx = cell->bg_idx = 0;
    if (st->fg < 0) cell->flags |= BACKMUX_CELL_FG_DEFAULT;
    else {
        cell->flags |= BACKMUX_CELL_FG_INDEXED;
        cell->fg_idx = (uint8_t)st->fg;
    }
    if (st->bg < 0) cell->flags |= BACKMUX_CELL_BG_DEFAULT;
    else {
        cell->flags |= BACKMUX_CELL_BG_INDEXED;
        cell->bg_idx = (uint8_t)st->bg;
    }
}

/* Make (row, col) a blank of its own: whatever half of a wide character sat
 * there takes its other half with it. */
static void unpair(struct compositor *c, struct backmux_cell *row, int col) {
    if (row[col].width == 0 && col > 0 && row[col - 1].width == 2) {
        row[col - 1].ch = ' ';
        row[col - 1].marks = 0;
        row[col - 1].width = 1;
    }
    if (row[col].width == 2 && col + 1 < c->cols && row[col + 1].width == 0) {
        row[col + 1].ch = ' ';
        row[col + 1].marks = 0;
        row[col + 1].width = 1;
    }
}

void comp_put(struct compositor *c, int row, int col, uint32_t cp, const struct comp_style *st) {
    if (!c->frame || row < 0 || row >= c->rows || col < 0 || col >= c->cols) return;
    struct backmux_cell *cells = c->frame + (size_t)row * c->cols;
    int w = cp < 0x80 ? 1 : backmux_char_width(cp);
    if (cp < 0x20 || cp == 0x7f || w == 0) {
        cp = ' ';
        w = 1;
    }
    if (w == 2 && col + 1 >= c->cols) {
        cp = ' ';
        w = 1;
    }
    for (int i = 0; i < w; i++) comp_mark(c, (size_t)row * c->cols + col + i);
    unpair(c, cells, col);
    if (w == 2) unpair(c, cells, col + 1);
    memset(c->roles + (size_t)row * c->cols + col, 0, w);
    c->chrome[(size_t)row * c->cols + col] = true;
    if (w == 2) c->chrome[(size_t)row * c->cols + col + 1] = true;
    cells[col].ch = cp;
    cells[col].marks = 0;
    cells[col].width = (uint8_t)w;
    style_cell(&cells[col], st);
    if (w == 2) {
        cells[col + 1] = cells[col];
        cells[col + 1].ch = 0;
        cells[col + 1].width = 0;
    }
}

/* Preserve the glyphs and their widths when changing the selection. */
void comp_restyle(struct compositor *c, int row, int col, int width, const struct comp_style *st, bool selected) {
    if (!c->frame || row < 0 || row >= c->rows) return;
    for (int x = col; x < col + width && x < c->cols; x++) {
        if (x < 0) continue;
        struct backmux_cell *cell = &c->frame[(size_t)row * c->cols + x];
        comp_mark(c, (size_t)row * c->cols + x);
        c->chrome[(size_t)row * c->cols + x] = true;
        c->roles[(size_t)row * c->cols + x] = selected ? BM_SELECTION : 0;
        bool concealed = cell->attrs & BACKMUX_ATTR_CONCEAL;
        style_cell(cell, st);
        if (concealed) cell->attrs |= BACKMUX_ATTR_CONCEAL;
    }
}

/* Keep the glyph at the edge of a full row, including both cells of a
 * wide character. Only an unused cell can hold the scrollbar glyph. */
void comp_scroll_thumb(struct compositor *c, int row, int col) {
    if (!c->frame || row < 0 || row >= c->rows || col < 0 || col >= c->cols) return;
    struct backmux_cell *cell = c->frame + (size_t)row * c->cols + col;
    if (cell->width == 1 && (!cell->ch || cell->ch == ' ') && !cell->marks) {
        comp_put(c, row, col, 0x2590, &(struct comp_style){0, 243, 236});
    } else {
        if (!cell->width && col > 0 && cell[-1].width == 2) cell[-1].attrs ^= BACKMUX_ATTR_REVERSE;
        cell->attrs ^= BACKMUX_ATTR_REVERSE;
    }
}

void comp_fill(struct compositor *c, int row, int col, int n, const struct comp_style *st) {
    for (int i = 0; i < n; i++) comp_put(c, row, col + i, ' ', st);
}

/* One codepoint of UTF-8; malformed bytes read as U+FFFD, one at a time. */
size_t comp_utf8_next(const char *s, size_t len, uint32_t *cp) {
    const unsigned char *u = (const unsigned char *)s;
    size_t need = mux_utf8_span(u, len);
    if (!need || (need == 1 && u[0] >= 0x80)) {
        *cp = 0xfffd;
        return 1;
    }
    uint32_t v = need == 1 ? u[0] : u[0] & (0x7fu >> need);
    for (size_t i = 1; i < need; i++) v = (v << 6) | (u[i] & 0x3fu);
    *cp = v;
    return need;
}

int comp_text(struct compositor *c, int row, int col, int max_cols, const char *text, size_t len,
              const struct comp_style *st) {
    int used = 0;
    struct backmux_cell *last = NULL;
    for (size_t i = 0; i < len;) {
        uint32_t cp;
        i += comp_utf8_next(text + i, len - i, &cp);
        if (cp == '\t' || cp == '\n' || cp == '\r') cp = ' ';
        if (cp < 0x20 || cp == 0x7f || (cp >= 0x80 && cp <= 0x9f)) cp = 0xfffd;
        int w = cp < 0x80 ? 1 : backmux_char_width(cp);
        if (w == 0) {
            /* a combining mark rides on the character before it */
            if (last && cp >= 0x80) last->marks = backmux_marks_add(last->marks, cp);
            continue;
        }
        if (used + w > max_cols) break;
        comp_put(c, row, col + used, cp, st);
        last = (c->frame && row >= 0 && row < c->rows && col + used >= 0 && col + used < c->cols)
                   ? &c->frame[(size_t)row * c->cols + col + used]
                   : NULL;
        used += w;
    }
    return used;
}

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

void comp_sanitize_title(const char *in, char *out, size_t n) {
    size_t k = 0;
    for (; in && *in && k + 1 < n; in++) out[k++] = ((unsigned char)*in < 0x20 || *in == 0x7f) ? ' ' : *in;
    out[k] = '\0';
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
