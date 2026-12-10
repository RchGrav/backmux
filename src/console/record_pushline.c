/* console/record_pushline.c - record evicted primary-screen scrollback rows
 * while a terminal is in a primary-screen spatial span (such as an inline TUI
 * like `backmux interface` or an agent harness).
 *
 * Alternate-screen programs never trigger pushline (libvterm only evicts
 * primary-screen rows, and we guard with `!r->text.alternate`). Queued rows
 * are flushed into the archive's logical lines on commit, close, mode switch,
 * or batch threshold so pane scrollback (mux_scroll.c) shows the full
 * transcript in order. */
#include "record_internal.h"

struct pushed_cell {
    uint32_t off;
    uint16_t len;
    uint8_t width;
    th_style style;
};

struct pushed_row {
    char *text;
    struct pushed_cell *cells;
    size_t count;
};

static bool cell_is_blank(const struct backmux_cell *c) {
    const uint8_t visible = BACKMUX_ATTR_REVERSE | BACKMUX_ATTR_UNDERLINE | BACKMUX_ATTR_STRIKE;
    if (c->ch == 0 || c->width == 0) return true;
    return c->ch == ' ' && !c->marks && (c->flags & BACKMUX_CELL_BG_DEFAULT) && !(c->attrs & visible);
}

void record_pushline(void *context, int cols, const struct backmux_cell *cells) {
    struct backmux_recorder *r = context;
    if (!r || !r->w || r->text.active || r->text.alternate || r->text.failed || cols <= 0 || !cells) return;
    int used = cols;
    while (used > 0 && cell_is_blank(&cells[used - 1])) used--;

    size_t text_cap = 0, glyph_count = 0;
    for (int i = 0; i < used; i++) {
        if (cells[i].width == 0) continue;
        glyph_count++;
        text_cap += cells[i].ch ? BACKMUX_CELL_UTF8 : 1;
    }

    if (r->pushed_len == r->pushed_cap) {
        size_t cap = r->pushed_cap ? r->pushed_cap * 2 : 64;
        struct pushed_row *grown = realloc(r->pushed, cap * sizeof(*grown));
        if (!grown) return;
        r->pushed = grown;
        r->pushed_cap = cap;
    }

    struct pushed_row row = {0};
    if (glyph_count > 0) {
        row.text = malloc(text_cap ? text_cap : 1);
        row.cells = malloc(glyph_count * sizeof(*row.cells));
        if (!row.text || !row.cells) {
            free(row.text);
            free(row.cells);
            return;
        }
        size_t off = 0, out_i = 0;
        for (int i = 0; i < used; i++) {
            const struct backmux_cell *c = &cells[i];
            if (c->width == 0) continue;
            size_t n = c->ch ? backmux_cell_utf8(c, row.text + off) : 0;
            if (n == 0) {
                row.text[off] = ' ';
                n = 1;
            }
            row.cells[out_i++] = (struct pushed_cell){
                .off = (uint32_t)off,
                .len = (uint16_t)n,
                .width = c->width == 2 ? 2 : 1,
                .style = record_style_of(c),
            };
            off += n;
        }
        row.count = out_i;
    }

    r->pushed[r->pushed_len++] = row;
}

static void clear_rows(struct backmux_recorder *r) {
    for (size_t i = 0; i < r->pushed_len; i++) {
        free(r->pushed[i].text);
        free(r->pushed[i].cells);
    }
    r->pushed_len = 0;
}

void record_pushline_free(struct backmux_recorder *r) {
    if (!r) return;
    clear_rows(r);
    free(r->pushed);
    r->pushed = NULL;
    r->pushed_cap = 0;
}

int record_pushline_flush(struct backmux_recorder *r, uint64_t now, bool reopen_spatial) {
    if (!r || r->pushed_len == 0) return 0;
    if (th_end_span(r->w, now) != TH_OK) return -1;
    if (th_begin_logical_span(r->w, now, NULL) != TH_OK) return -1;
    th_glyph *edit = NULL;
    size_t edit_cap = 0;
    int rc = 0;
    for (size_t i = 0; i < r->pushed_len; i++) {
        const struct pushed_row *row = &r->pushed[i];
        uint64_t line = 0;
        if (th_begin_line(r->w, now, TH_SOURCE_PTY, &line) != TH_OK) {
            rc = -1;
            break;
        }
        if (row->count > 0) {
            if (row->count > edit_cap) {
                th_glyph *g = realloc(edit, row->count * sizeof(*g));
                if (!g) {
                    rc = -1;
                    break;
                }
                edit = g;
                edit_cap = row->count;
            }
            for (size_t k = 0; k < row->count; k++) {
                const struct pushed_cell *c = &row->cells[k];
                edit[k] = (th_glyph){
                    .utf8 = row->text + c->off,
                    .utf8_len = c->len,
                    .display_width = c->width,
                    .style = c->style,
                };
            }
            th_text_edit te = {
                .start_glyph = 0,
                .removed_glyphs = 0,
                .inserted_glyphs = edit,
                .inserted_count = row->count,
                .theme_id = r->text.theme,
                .cursor_glyph = TH_NO_CURSOR,
            };
            if (th_edit_line(r->w, now, line, &te) != TH_OK) {
                rc = -1;
                break;
            }
        }
        if (th_end_line(r->w, now, line, TH_ENDING_HARD_LF) != TH_OK) {
            rc = -1;
            break;
        }
    }
    free(edit);
    clear_rows(r);
    if (rc != 0) return -1;
    if (th_end_span(r->w, now) != TH_OK) return -1;
    if (reopen_spatial && th_begin_spatial_span(r->w, now, r->state, NULL) != TH_OK) return -1;
    return 0;
}
