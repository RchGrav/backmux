#include "backmux/screen.h"

static size_t row_text(const struct backmux_snapshot *snap, int row, char *out, size_t n, bool wraps) {
    size_t len = 0, keep = 0;
    if (n == 0) return 0;
    for (int c = 0; c < snap->cols && row >= 0 && row < snap->rows; c++) {
        const struct backmux_cell *cell = &snap->cells[(size_t)row * snap->cols + c];
        if (cell->width == 0) continue;
        if (cell->ch == 0) {
            if (len + 1 >= n) break;
            out[len++] = ' ';
            continue;
        }
        char u[BACKMUX_CELL_UTF8];
        size_t w = backmux_cell_utf8(cell, u);
        if (len + w >= n) break;
        memcpy(out + len, u, w);
        len += w;
        if (wraps || cell->ch != ' ') keep = len;
    }
    out[keep] = '\0';
    return keep;
}

void backmux_snapshot_row_text(const struct backmux_snapshot *snap, int row, char *out, size_t n) {
    row_text(snap, row, out, n, false);
}

/* A space at the right edge can separate two words on a wrapped line.
 * Preserve explicit spaces there. Keep the display rows intact for screenshot. */
char *backmux_snapshot_search_text(const struct backmux_snapshot *snap) {
    if (!snap->cols || !snap->rows) return NULL;
    size_t cap = (size_t)snap->cols * BACKMUX_CELL_UTF8 + 1;
    char *line = malloc(cap);
    if (!line) return NULL;
    char *text = NULL;
    size_t size = 0;
    FILE *out = open_memstream(&text, &size);
    if (out) {
        for (int r = 0; r < snap->rows; r++) {
            bool wraps = r + 1 < snap->rows &&
                         (snap->cells[(size_t)(r + 1) * snap->cols].flags & BACKMUX_CELL_WRAPPED);
            size_t len = row_text(snap, r, line, cap, wraps);
            if (fwrite(line, 1, len, out) != len || (!wraps && fputc('\n', out) == EOF)) break;
        }
        bool failed = ferror(out);
        if (fclose(out) || failed) {
            free(text);
            text = NULL;
        }
    }
    free(line);
    return text;
}

int backmux_snapshot_write_text(const struct backmux_snapshot *snap, FILE *f, bool ruler) {
    size_t cap = (size_t)snap->cols * BACKMUX_CELL_UTF8 + 1;
    char *line = malloc(cap);
    if (!line) return -1;
    int digits = snap->rows > 100 ? 3 : 2;
    if (ruler) {
        fprintf(f, "%*s ", digits, "");
        for (int c = 0; c < snap->cols; c++) fputc(c % 10 == 0 ? '0' + (c / 10) % 10 : ' ', f);
        fprintf(f, "\n%*s ", digits, "");
        for (int c = 0; c < snap->cols; c++) fputc('0' + c % 10, f);
        fputc('\n', f);
    }
    for (int r = 0; r < snap->rows; r++) {
        backmux_snapshot_row_text(snap, r, line, cap);
        if (ruler) fprintf(f, "%*d|", digits, r);
        fputs(line, f);
        fputc('\n', f);
    }
    free(line);
    return ferror(f) ? -1 : 0;
}

int backmux_snapshot_write_grid(const struct backmux_snapshot *snap, FILE *f, bool positions) {
    for (int r = 0; r < snap->rows; r++) {
        for (int c = 0; c < snap->cols; c++) {
            const struct backmux_cell *cell = &snap->cells[(size_t)r * snap->cols + c];
            if (!cell->width) continue;
            if (!cell->ch) fputc(' ', f);
            else {
                char u[BACKMUX_CELL_UTF8];
                size_t n = backmux_cell_utf8(cell, u);
                fwrite(u, 1, n, f);
            }
        }
        fputc('\n', f);
    }
    if (positions) {
        fprintf(f, "CURSOR: col %u, row %u   SIZE: %ux%u", snap->cursor_col, snap->cursor_row, snap->cols, snap->rows);
        if (snap->meta.has_mouse)
            fprintf(f, "   MOUSE: col %u, row %u", snap->meta.mouse_col, snap->meta.mouse_row);
        fputc('\n', f);
    }
    return ferror(f) ? -1 : 0;
}

/* ---- UTF-8 & ANSI repaint ------------------------------------------------ */

size_t backmux_utf8_encode(uint32_t cp, char *out, size_t n) {
    if (cp > 0x10ffff || (cp >= 0xd800 && cp <= 0xdfff)) cp = 0xfffd;
    if (cp < 0x80) {
        if (n < 1) return 0;
        out[0] = (char)cp;
        return 1;
    }
    if (cp < 0x800) {
        if (n < 2) return 0;
        out[0] = (char)(0xc0 | cp >> 6);
        out[1] = (char)(0x80 | (cp & 0x3f));
        return 2;
    }
    if (cp < 0x10000) {
        if (n < 3) return 0;
        out[0] = (char)(0xe0 | cp >> 12);
        out[1] = (char)(0x80 | (cp >> 6 & 0x3f));
        out[2] = (char)(0x80 | (cp & 0x3f));
        return 3;
    }
    if (n < 4) return 0;
    out[0] = (char)(0xf0 | cp >> 18);
    out[1] = (char)(0x80 | (cp >> 12 & 0x3f));
    out[2] = (char)(0x80 | (cp >> 6 & 0x3f));
    out[3] = (char)(0x80 | (cp & 0x3f));
    return 4;
}

static int buf_append(char **buf, size_t *len, size_t *cap, const char *s, size_t n) {
    if (*len + n + 1 > *cap) {
        size_t nc = *cap ? *cap : 4096;
        while (nc < *len + n + 1) nc *= 2;
        char *p = realloc(*buf, nc);
        if (!p) return -1;
        *buf = p;
        *cap = nc;
    }
    memcpy(*buf + *len, s, n);
    *len += n;
    (*buf)[*len] = '\0';
    return 0;
}

static int buf_printf(char **buf, size_t *len, size_t *cap, const char *fmt, ...) {
    char tmp[128];
    va_list ap;
    va_start(ap, fmt);
    int n = vsnprintf(tmp, sizeof(tmp), fmt, ap);
    va_end(ap);
    if (n < 0) return -1;
    return buf_append(buf, len, cap, tmp, (size_t)n < sizeof(tmp) ? (size_t)n : sizeof(tmp) - 1);
}

static bool same_pen(const struct backmux_cell *a, const struct backmux_cell *b) {
    const uint8_t kind = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT | BACKMUX_CELL_FG_INDEXED | BACKMUX_CELL_BG_INDEXED;
    return a->attrs == b->attrs && (a->flags & kind) == (b->flags & kind) && !memcmp(a->fg, b->fg, 3) &&
           !memcmp(a->bg, b->bg, 3) && a->fg_idx == b->fg_idx && a->bg_idx == b->bg_idx;
}

static int emit_pen(const struct backmux_cell *c, char **buf, size_t *len, size_t *cap) {
    char sgr[96];
    int n = snprintf(sgr, sizeof(sgr), "\033[0");
    if (c->attrs & BACKMUX_ATTR_BOLD) n += snprintf(sgr + n, sizeof(sgr) - n, ";1");
    if (c->attrs & BACKMUX_ATTR_DIM) n += snprintf(sgr + n, sizeof(sgr) - n, ";2");
    if (c->attrs & BACKMUX_ATTR_ITALIC) n += snprintf(sgr + n, sizeof(sgr) - n, ";3");
    if (c->attrs & BACKMUX_ATTR_UNDERLINE) n += snprintf(sgr + n, sizeof(sgr) - n, ";4");
    if (c->attrs & BACKMUX_ATTR_BLINK) n += snprintf(sgr + n, sizeof(sgr) - n, ";5");
    if (c->attrs & BACKMUX_ATTR_REVERSE) n += snprintf(sgr + n, sizeof(sgr) - n, ";7");
    if (c->attrs & BACKMUX_ATTR_CONCEAL) n += snprintf(sgr + n, sizeof(sgr) - n, ";8");
    if (c->attrs & BACKMUX_ATTR_STRIKE) n += snprintf(sgr + n, sizeof(sgr) - n, ";9");
    if (c->flags & BACKMUX_CELL_FG_INDEXED) {
        if (c->fg_idx < 8) n += snprintf(sgr + n, sizeof(sgr) - n, ";3%u", c->fg_idx);
        else if (c->fg_idx < 16) n += snprintf(sgr + n, sizeof(sgr) - n, ";9%u", (unsigned)(c->fg_idx - 8));
        else n += snprintf(sgr + n, sizeof(sgr) - n, ";38;5;%u", c->fg_idx);
    } else if (!(c->flags & BACKMUX_CELL_FG_DEFAULT)) {
        n += snprintf(sgr + n, sizeof(sgr) - n, ";38;2;%u;%u;%u", c->fg[0], c->fg[1], c->fg[2]);
    }
    if (c->flags & BACKMUX_CELL_BG_INDEXED) {
        if (c->bg_idx < 8) n += snprintf(sgr + n, sizeof(sgr) - n, ";4%u", c->bg_idx);
        else if (c->bg_idx < 16) n += snprintf(sgr + n, sizeof(sgr) - n, ";10%u", (unsigned)(c->bg_idx - 8));
        else n += snprintf(sgr + n, sizeof(sgr) - n, ";48;5;%u", c->bg_idx);
    } else if (!(c->flags & BACKMUX_CELL_BG_DEFAULT)) {
        n += snprintf(sgr + n, sizeof(sgr) - n, ";48;2;%u;%u;%u", c->bg[0], c->bg[1], c->bg[2]);
    }
    n += snprintf(sgr + n, sizeof(sgr) - n, "m");
    return buf_append(buf, len, cap, sgr, (size_t)n < sizeof(sgr) ? (size_t)n : sizeof(sgr) - 1);
}

static int emit_text(const struct backmux_cell *c, char **buf, size_t *len, size_t *cap) {
    char u[BACKMUX_CELL_UTF8];
    size_t n = backmux_cell_utf8(c, u);
    return n ? buf_append(buf, len, cap, u, n) : buf_append(buf, len, cap, " ", 1);
}

int backmux_snapshot_row_ansi(const struct backmux_snapshot *snap, int row, char **buf, size_t *len, size_t *cap) {
    if (row < 0 || row >= snap->rows) return 0;
    const struct backmux_cell *cells = snap->cells + (size_t)row * snap->cols;
    int end = snap->cols;
    while (end > 0) {
        const struct backmux_cell *c = &cells[end - 1];
        bool blank = (c->ch == 0 || c->ch == ' ') && c->width != 0 && (c->flags & BACKMUX_CELL_BG_DEFAULT) &&
                     !(c->attrs & (BACKMUX_ATTR_REVERSE | BACKMUX_ATTR_UNDERLINE | BACKMUX_ATTR_STRIKE));
        if (!blank) break;
        end--;
    }
    const struct backmux_cell *pen = NULL;
    for (int col = 0; col < end; col++) {
        const struct backmux_cell *c = &cells[col];
        if (c->width == 0) continue;
        if (!pen || !same_pen(pen, c)) {
            if (emit_pen(c, buf, len, cap) != 0) return -1;
            pen = c;
        }
        if (emit_text(c, buf, len, cap) != 0) return -1;
    }
    return buf_append(buf, len, cap, "\033[0m", 4);
}

static int row_last_used(const struct backmux_snapshot *snap, int r) {
    int last = snap->cols - 1;
    while (last >= 0) {
        const struct backmux_cell *c = &snap->cells[(size_t)r * snap->cols + last];
        if (c->ch != 0 || c->width == 0 || c->attrs || (c->flags & BACKMUX_CELL_BG_DEFAULT) == 0) break;
        last--;
    }
    return last;
}

static bool row_can_soft_wrap(const struct backmux_snapshot *snap, int r) {
    if (r + 1 >= snap->rows || !(snap->cells[(size_t)(r + 1) * snap->cols].flags & BACKMUX_CELL_WRAPPED)) return false;
    if (row_last_used(snap, r + 1) < 0) return false;
    for (int c = 0; c < snap->cols; c++) {
        const struct backmux_cell *cell = &snap->cells[(size_t)r * snap->cols + c];
        if (cell->width != 1 || cell->ch >= 0x80 || cell->marks != 0) return false;
    }
    return true;
}

int backmux_snapshot_repaint(const struct backmux_snapshot *snap, char **buf, size_t *len, size_t *cap) {
    static const char clear[] = "\033[0m\033[H\033[2J";
    if (buf_append(buf, len, cap, clear, sizeof(clear) - 1) != 0) return -1;
    bool soft_wrapped = false;
    for (int r = 0; r < snap->rows; r++) {
        const struct backmux_cell *pen = NULL;
        bool wraps_next = row_can_soft_wrap(snap, r);
        int last = wraps_next ? snap->cols - 1 : row_last_used(snap, r);
        if (last < 0) {
            soft_wrapped = false;
            continue;
        }
        if (!soft_wrapped && buf_printf(buf, len, cap, "\033[%d;1H", r + 1) != 0) return -1;
        soft_wrapped = wraps_next;
        for (int col = 0; col <= last; col++) {
            const struct backmux_cell *c = &snap->cells[(size_t)r * snap->cols + col];
            if (c->width == 0) continue;
            if (!pen || !same_pen(pen, c)) {
                if (emit_pen(c, buf, len, cap) != 0) return -1;
                pen = c;
            }
            if (emit_text(c, buf, len, cap) != 0) return -1;
        }
        if (pen && buf_append(buf, len, cap, "\033[0m", 4) != 0) return -1;
    }
    const struct backmux_screen_modes *m = &snap->modes;
    if (buf_printf(buf, len, cap, "\033[?1%c\033%c\033[?2004%c\033[?1004%c",
                   m->app_cursor_keys ? 'h' : 'l', m->app_keypad ? '=' : '>',
                   m->bracketed_paste ? 'h' : 'l', m->focus_report ? 'h' : 'l') != 0)
        return -1;
    if (buf_printf(buf, len, cap, "\033[?1000l\033[?1002l\033[?1003l\033[?1006l") != 0) return -1;
    if (m->mouse != BACKMUX_MOUSE_NONE &&
        buf_printf(buf, len, cap, "\033[?%dh%s",
                   m->mouse == BACKMUX_MOUSE_MOVE ? 1003 : m->mouse == BACKMUX_MOUSE_DRAG ? 1002 : 1000,
                   m->mouse_sgr ? "\033[?1006h" : "") != 0)
        return -1;
    return buf_printf(buf, len, cap, "\033[%d;%dH\033[?25%c", snap->cursor_row + 1, snap->cursor_col + 1,
                      m->cursor_visible ? 'h' : 'l');
}
