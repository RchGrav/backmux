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
