#include "mux.h"
#include "compose_internal.h"
#include "backmux/app.h"

static int terminal_output(void *ctx, const void *bytes, size_t len) {
    (void)ctx;
    return backmux_write_all(STDOUT_FILENO, bytes, len);
}

static int present(struct compositor *c, void **session, const struct comp_want *w,
                   bool assumed, bool bar, void *context, comp_writer emit) {
    if (!c->frame || c->rows <= 0 || c->cols <= 0 || c->rows > UINT16_MAX || c->cols > UINT16_MAX) return -1;
    const struct backmux_cell *previous = c->shown_valid && (assumed || c->term_known) ? c->shown : NULL;
    int y = w->cursor_row < 0 ? 0 : w->cursor_row >= c->rows ? c->rows - 1 : w->cursor_row;
    int x = w->cursor_col < 0 ? 0 : w->cursor_col >= c->cols ? c->cols - 1 : w->cursor_col;
    uint16_t dims[] = {c->rows, c->cols, y, x};
    uint8_t modes[] = {w->cursor_visible, w->cursor_style, w->app_cursor_keys, w->app_keypad,
                       w->bracketed_paste, w->focus_report, w->mouse, c->sync_output, w->bell, bar};
    char title[256];
    comp_sanitize_title(w->title, title, sizeof(title));
    struct bm_display display = {c->sources, c->view_count, c->edges, c->edge_count, &c->paint, c->transient, c->shown};
    if (bm_present_frame(session, c->frame, previous, c->chrome, c->roles, dims, modes, title, strlen(title),
                         backmux_marks, emit, context, assumed && previous && !c->term_known, &display)) {
        comp_invalidate(c);
        return -1;
    }
    /* Keep the inspection snapshot in sync only after the write succeeded. */
    c->shown_valid = c->term_known = true;
    c->term.cursor_visible = w->cursor_visible;
    c->term.cursor_row = y;
    c->term.cursor_col = x;
    return 0;
}

int mux_present(struct mux *m, const struct comp_want *w) {
    int rc = present(m->comp, &m->presenter, w, m->assumed, mux_bar_on(m), NULL, terminal_output);
    if (rc == 0) mux_scene_presented(m);
    return rc;
}

int mux_present_plain(struct mux *m, const struct comp_want *w) {
    return present(m->comp, &m->presenter, w, m->assumed, false, NULL, terminal_output);
}

int comp_present_to(struct compositor *c, void **session, const struct comp_want *w,
                    void *context, comp_writer emit) {
    return present(c, session, w, false, false, context, emit);
}

/* Match the top-left alignment of standalone chat and inline restoration.
 * The screen owns cells and row deltas until the synchronous submission. */
void comp_bind_screen(struct compositor *c, struct backmux_screen *screen,
                      uint64_t id, const struct backmux_snapshot *snap) {
    if (snap->rows != c->rows || snap->cols != c->cols) {
        c->transient = true;
        return;
    }
    c->transient = false;
    c->view_count = 1;
    struct bm_source *v = c->sources;
    *v = (struct bm_source){.id = id, .generation = backmux_screen_pub_gen(screen),
        .rows = c->rows, .cols = c->cols, .height = snap->rows, .width = snap->cols,
        .cells = snap->cells};
    v->damage = backmux_screen_delta(screen, &v->base);
}
