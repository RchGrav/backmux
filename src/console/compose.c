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
    comp_protection_reset(c);
    free(c->exposed);
    free(c->paint.indices);
    free(c->paint.tags);
    free(c->paint.values);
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
    struct bm_paint paint = {calloc(n, sizeof(uint32_t)), calloc(n, sizeof(uint16_t)), 0, n, calloc(n, sizeof(*frame))};
    if (!frame || !shown || !chrome || !roles || !paint.indices || !paint.tags || !paint.values) {
        free(paint.indices);
        free(paint.tags);
        free(paint.values);
        free(roles);
        free(chrome);
        free(frame);
        free(shown);
        return -1;
    }
    comp_protection_reset(c);
    free(c->exposed);
    free(c->paint.indices);
    free(c->paint.tags);
    free(c->paint.values);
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
    while (c->paint.count) {
        size_t i = c->paint.indices[--c->paint.count];
        c->paint.tags[i] = 0;
        if (c->protection_slots) {
            c->chrome[i] = false;
            c->roles[i] = 0;
            comp_protection_change(c, i);
        }
    }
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
            size_t i = (size_t)fr * c->cols + fc;
            bool replaced = c->protection_slots && (c->chrome[i] || c->roles[i]);
            c->roles[i] = 0;
            c->chrome[i] = c->overlay;
            if (c->overlay) comp_mark(c, i);
            else if (replaced) comp_protection_change(c, i);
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
        c->paint.values[row + col - 1 - c->frame] = row[col - 1];
    }
    if (row[col].width == 2 && col + 1 < c->cols && row[col + 1].width == 0) {
        row[col + 1].ch = ' ';
        row[col + 1].marks = 0;
        row[col + 1].width = 1;
        c->paint.values[row + col + 1 - c->frame] = row[col + 1];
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
    for (int i = 0; i < w; i++) comp_mark(c, (size_t)row * c->cols + col + i);
}

/* Preserve the glyphs and their widths when changing the selection. */
void comp_restyle(struct compositor *c, int row, int col, int width, const struct comp_style *st, bool selected) {
    if (!c->frame || row < 0 || row >= c->rows) return;
    for (int x = col; x < col + width && x < c->cols; x++) {
        if (x < 0) continue;
        struct backmux_cell *cell = &c->frame[(size_t)row * c->cols + x];
        c->chrome[(size_t)row * c->cols + x] = true;
        c->roles[(size_t)row * c->cols + x] = selected ? BM_SELECTION : 0;
        bool concealed = cell->attrs & BACKMUX_ATTR_CONCEAL;
        style_cell(cell, st);
        if (concealed) cell->attrs |= BACKMUX_ATTR_CONCEAL;
        comp_mark(c, (size_t)row * c->cols + x);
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
        c->paint.values[cell - c->frame] = *cell;
        if (!cell->width && col > 0) c->paint.values[cell - c->frame - 1] = cell[-1];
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
            if (last && cp >= 0x80) {
                last->marks = backmux_marks_add(last->marks, cp);
                c->paint.values[last - c->frame] = *last;
            }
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

void comp_sanitize_title(const char *in, char *out, size_t n) {
    size_t k = 0;
    for (; in && *in && k + 1 < n; in++) out[k++] = ((unsigned char)*in < 0x20 || *in == 0x7f) ? ' ' : *in;
    out[k] = '\0';
}

#ifdef BACKMUX_TESTING
#include "../../tests/legacy_compose_reference.h"
#endif

// Track net changes while the compositor already clears and draws each
// journal entry. Repainting the original role cancels its pending removal.
// Low bits hold a one-based index into the dense set, high bits the last
// published chrome bit and role. At most one entry per display cell.
enum { SLOT_BITS = 21, SLOT_MASK = (1u << SLOT_BITS) - 1 };
_Static_assert(BACKMUX_TERM_MAX_DIM * BACKMUX_TERM_MAX_DIM <= SLOT_MASK, "protection slot overflow");

static uint32_t protection_value(const struct compositor *c, size_t i) {
    return ((uint32_t)c->roles[i] * 2 + c->chrome[i]) << SLOT_BITS;
}

void comp_protection_change(struct compositor *c, size_t i) {
    uint32_t *slots = c->protection_slots, *changes = c->protection_changes;
    uint32_t previous = slots[i] & ~SLOT_MASK;
    uint32_t pos = slots[i] & SLOT_MASK;
    if (previous != protection_value(c, i)) {
        if (!pos) {
            if (c->protection_count == c->protection_capacity) {
                size_t cap = c->protection_capacity ? 2 * c->protection_capacity : 64;
                if (cap > c->paint.capacity) cap = c->paint.capacity;
                changes = realloc(changes, cap * sizeof(*changes));
                if (!changes) {
                    comp_protection_reset(c);
                    return;
                }
                c->protection_changes = changes;
                c->protection_capacity = cap;
            }
            changes[c->protection_count++] = (uint32_t)i;
            slots[i] = previous | (uint32_t)c->protection_count;
        }
    } else if (pos) {
        uint32_t last = changes[--c->protection_count];
        changes[pos - 1] = last;
        slots[last] = (slots[last] & ~SLOT_MASK) | pos;
        slots[i] = previous;
    }
}

void comp_protection_reset(struct compositor *c) {
    free(c->protection_slots);
    free(c->protection_changes);
    c->protection_slots = c->protection_changes = NULL;
    c->protection_count = c->protection_capacity = 0;
}

bool comp_protection_publish(struct compositor *c, struct bm_protection_delta *out) {
    uint64_t base = c->protection_generation;
    if (!c->protection_slots) {
        size_t n = (size_t)c->rows * c->cols;
        c->protection_slots = calloc(n, sizeof(uint32_t));
        if (!c->protection_slots) return false;
        base = 0;
        for (size_t k = 0; k < c->paint.count; k++) {
            size_t i = c->paint.indices[k];
            c->protection_slots[i] = protection_value(c, i);
        }
    }
    for (size_t k = 0; k < c->protection_count; k++) {
        size_t i = c->protection_changes[k];
        c->protection_slots[i] = protection_value(c, i);
    }
    if (!base || c->protection_count) c->protection_generation++;
    *out = (struct bm_protection_delta){base, c->protection_generation, c->protection_changes, c->protection_count};
    c->protection_count = 0;
    return true;
}
