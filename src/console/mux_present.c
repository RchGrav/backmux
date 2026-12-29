#include "mux.h"
#include "compose_internal.h"
#include "backmux/app.h"

/* Inline attach starts with pixels already on the user's terminal. FluiTTY
 * cannot seed that external shadow yet. Only a full-screen console owns the
 * endpoint and can issue a cold repaint. */
int mux_present(struct mux *m, const struct comp_want *w) {
    struct compositor *c = m->comp;
    if (m->assumed) {
        char *buf = NULL;
        size_t len = 0, cap = 0;
        int rc = comp_flush(c, w, &buf, &len, &cap);
        if (!rc && len) rc = backmux_write_all(STDOUT_FILENO, buf, len);
        free(buf);
        return rc;
    }
    if (!c->frame || c->rows <= 0 || c->cols <= 0 || c->rows > UINT16_MAX || c->cols > UINT16_MAX) return -1;
    const struct backmux_cell *previous = c->shown_valid && c->term_known ? c->shown : NULL;
    int y = w->cursor_row < 0 ? 0 : w->cursor_row >= c->rows ? c->rows - 1 : w->cursor_row;
    int x = w->cursor_col < 0 ? 0 : w->cursor_col >= c->cols ? c->cols - 1 : w->cursor_col;
    uint16_t dims[] = {c->rows, c->cols, y, x};
    uint8_t modes[] = {w->cursor_visible, w->cursor_style, w->app_cursor_keys, w->app_keypad,
                       w->bracketed_paste, w->focus_report, w->mouse, c->sync_output, w->bell, mux_bar_on(m)};
    char title[256];
    comp_sanitize_title(w->title, title, sizeof(title));
    struct bm_display display = {c->sources, c->view_count, c->edges, c->edge_count, &c->paint, c->transient};
    if (bm_present_frame(&m->presenter, c->frame, previous, c->chrome, c->roles, dims, modes, title, strlen(title),
                         backmux_marks, backmux_write_all, &display)) {
        comp_invalidate(c);
        return -1;
    }
    /* Keep the inspection snapshot in sync only after the write succeeded. */
    memcpy(c->shown, c->frame, (size_t)c->rows * c->cols * sizeof(*c->shown));
    c->shown_valid = c->term_known = true;
    c->term.cursor_visible = w->cursor_visible;
    c->term.cursor_row = y;
    c->term.cursor_col = x;
    return 0;
}
