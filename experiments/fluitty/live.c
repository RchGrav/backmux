// Linux experiment. Build in place of compose.o so the test presenter can
// maintain the comp_shown snapshot without exporting private fields.
#include "../../src/console/compose.c"

extern int demo_frame(void **, const struct backmux_cell *, const struct backmux_cell *,
                      const uint16_t *, const uint8_t *,
                      const char *, size_t, const uint32_t *(*)(uint32_t),
                      int (*)(int, const void *, size_t));
extern void demo_drop(void *);

static void *sink;
static void release_sink(void) {
    demo_drop(sink);
    sink = NULL;
}

// Only mux_draw.o calls this function. It owns stdout in this full-screen
// test session. Manager, chat and inline handoff use their existing sinks.
int demo_flush(struct compositor *c, const struct comp_want *w, char **buf, size_t *len, size_t *cap) {
    static bool registered;
    if (!registered) {
        if (atexit(release_sink)) return -1;
        registered = true;
    }
    if (!c->frame || *buf || *len || *cap || c->rows <= 0 || c->cols <= 0 ||
        c->rows > UINT16_MAX || c->cols > UINT16_MAX) return -1;
    const struct backmux_cell *previous = sink && c->shown_valid && c->term_known ? c->shown : NULL;
    int y = w->cursor_row < 0 ? 0 : w->cursor_row >= c->rows ? c->rows - 1 : w->cursor_row;
    int x = w->cursor_col < 0 ? 0 : w->cursor_col >= c->cols ? c->cols - 1 : w->cursor_col;
    uint16_t dims[] = {c->rows, c->cols, y, x};
    uint8_t modes[] = {w->cursor_visible, w->cursor_style, w->app_cursor_keys, w->app_keypad,
                       w->bracketed_paste, w->focus_report, w->mouse, c->sync_output, w->bell};
    char title[256];
    sanitize_title(w->title, title, sizeof(title));
    if (demo_frame(&sink, c->frame, previous, dims, modes, title, strlen(title), backmux_marks, backmux_write_all)) {
        comp_invalidate(c);
        release_sink();
        fprintf(stderr, "FluiTTY test frame rejected\n");
        return -1;
    }
    memcpy(c->shown, c->frame, (size_t)c->rows * c->cols * sizeof(*c->shown));
    c->shown_valid = c->term_known = true;
    c->term.cursor_visible = w->cursor_visible;
    c->term.cursor_row = y;
    c->term.cursor_col = x;
    return 0;
}
