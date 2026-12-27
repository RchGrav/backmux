/* The terminal keeps receiving output while the user reads history.
 * Only the rows below the history boundary follow the live primary grid. */
#include "mux_scroll_internal.h"
#include "mux_fx.h"

static bool mixed(const struct mux_scroll *s) {
    return s && s->ready && s->spatial_up + s->pushed < (uint64_t)s->rows &&
           (s->terminal_owned || th_play_scrollback_terminal(s->moves.play));
}

/* The top row can change and scroll out in one read. Preserve its final
 * cells in the visible frame before advancing the boundary. On navigation
 * the archive supplies the displaced rows and refresh reconciles the count. */
static void displaced(void *ctx, int cols, const struct backmux_cell *cells) {
    struct mux_scroll *s = ctx;
    uint64_t row = s->spatial_up + s->pushed++;
    if (s->drawn && !s->sp_sel && row < s->frame.rows && cols == s->frame.cols)
        memcpy(s->frame.cells + row * cols, cells, (size_t)cols * sizeof(*cells));
}

struct feed {
    struct mux *m;
    struct pane *p;
    struct mux_scroll *view;
    struct fx *snow;
    unsigned lines;
    int left, right, top, bottom;
};

static void clear_history(void *ctx);
static void push_row(void *ctx, int cols, const struct backmux_cell *cells);
static void clear_view(void *ctx) {
    struct feed *f = ctx;
    /* Scope the wheel to the new application. Only ED3 discards history
     * in the terminal recording. Leave an active selection intact. */
    if (!f->view && f->p->live_cols) clear_history(ctx);
}
/* Observe upward terminal moves, including wraps. A byte count would
 * mistake line feeds above the scroll margin for moving rows. Coalesce
 * before crossing into the effect, and preserve normal damage delivery. */
static bool lifted(void *ctx, const struct backmux_screen_move *move) {
    struct feed *f = ctx;
    int delta = move->src_top - move->dest_top;
    if (!f->snow || f->view || delta <= 0) return false;
    if (!f->lines || move->left < f->left) f->left = move->left;
    if (!f->lines || move->dest_top < f->top) f->top = move->dest_top;
    if (move->right > f->right) f->right = move->right;
    if (move->src_top + move->count > f->bottom) f->bottom = move->src_top + move->count;
    if (f->lines < 64) f->lines += (unsigned)delta;
    return false;
}

static const struct backmux_screen_hooks watch = {.clear_history = clear_history, .clear_view = clear_view};
static const struct backmux_screen_hooks collect = {.clear_view = clear_view, .clear_history = clear_history, .pushline = push_row};
static const struct backmux_screen_hooks snow_watch = {.clear_history = clear_history, .clear_view = clear_view, .moverows = lifted};
static const struct backmux_screen_hooks snow_collect = {
    .clear_view = clear_view, .clear_history = clear_history, .pushline = push_row, .moverows = lifted};

static void clear_history(void *ctx) {
    struct feed *f = ctx;
    if (f->view) mux_scroll_leave(f->m);
    f->view = NULL;
    bm_live_rows_free(f->p->live_rows);
    f->p->live_rows = bm_live_rows_new();
    f->p->live_cols = 0;
    /* The first new rows can be in the same read as ED3. */
    backmux_screen_set_hooks(f->p->scr, f->snow ? &snow_collect : &collect, f);
}

static void push_row(void *ctx, int cols, const struct backmux_cell *cells) {
    struct feed *f = ctx;
    if (!f->p->live_cols) {
        f->p->live_cols = cols;
        if (!f->p->live_rows) f->p->live_rows = bm_live_rows_new();
    }
    if (f->p->live_rows && !bm_live_rows_push(f->p->live_rows, cols, cells)) {
        if (f->view && f->view->terminal_owned) {
            mux_scroll_leave(f->m);
            f->view = NULL;
        }
        bm_live_rows_free(f->p->live_rows);
        f->p->live_rows = NULL;
        f->p->live_cols = -1;
    }
    if (mixed(f->view)) displaced(f->view, cols, cells);
}

void mux_scroll_feed(struct mux *m, struct pane *p, const char *bytes, size_t len) {
    struct feed f = {.m = m, .p = p, .view = m && m->scroll && m->scroll->pane == p ? m->scroll : NULL,
                     .snow = m && p->visible ? mux_fx_snow(m) : NULL};
    bool rows = p->live_cols >= 0 || mixed(f.view);
    const struct backmux_screen_hooks *hooks = f.snow ? (rows ? &snow_collect : &snow_watch) : (rows ? &collect : &watch);
    backmux_screen_set_hooks(p->scr, hooks, &f);
    backmux_screen_feed(p->scr, bytes, len);
    backmux_screen_set_hooks(p->scr, NULL, NULL);
    if (f.lines) fx_snow_scroll(f.snow, p->col + f.left, p->row + f.top, f.right - f.left + 1,
                                f.bottom - f.top, f.lines);
    if (mixed(f.view)) f.view->live_dirty = true;
}

void mux_scroll_update_live(struct mux_scroll *s) {
    s->live_dirty = false;
    if (!mixed(s)) return;
    struct backmux_snapshot live;
    if (backmux_screen_snapshot(s->pane->scr, &live) != 0) return;
    if (!live.modes.alt_screen && live.modes.mouse == BACKMUX_MOUSE_NONE &&
        live.rows == s->frame.rows && live.cols == s->frame.cols) {
        size_t top = s->spatial_up + s->pushed;
        size_t cells = (live.rows - top) * live.cols;
        memcpy(s->frame.cells + top * live.cols, live.cells, cells * sizeof(*live.cells));
    }
    backmux_snapshot_free(&live);
}

/* Rows in spatial scrollback count from the oldest evicted row. The
 * pressed page can include live rows newer than the recording. Keep those
 * exact cells for both the highlight and the clipboard. */
void mux_scroll_begin_drag(struct mux_scroll *s, struct backmux_snapshot *frame, int row, int col) {
    s->dragging = s->sp_sel = true;
    s->sp_col = col;
    s->frozen_top = s->spatial_max - s->spatial_up;
    s->sp_anchor = s->frozen_top + row;
    if (frame->cells && frame->rows == s->rows && frame->cols == s->cols &&
        (frame != &s->frame || (s->drawn && s->drawn_spatial_up == s->spatial_up))) {
        s->frozen = *frame;
        *frame = (struct backmux_snapshot){0};
    }
}

bool mux_scroll_frame(struct mux_scroll *s, uint64_t top, struct backmux_snapshot *out) {
    if (s->frozen.cells && top == s->frozen_top) {
        size_t n = (size_t)s->cols * s->rows * sizeof(*out->cells);
        struct backmux_cell *cells = malloc(n);
        if (!cells) return false;
        memcpy(cells, s->frozen.cells, n);
        free(out->cells);
        *out = s->frozen;
        out->cells = cells;
        return true;
    }
    if (s->terminal_owned) {
        struct backmux_snapshot live;
        if (backmux_screen_snapshot(s->pane->scr, &live) != 0) return false;
        if (live.rows != s->rows || live.cols != s->cols) {
            backmux_snapshot_free(&live);
            return false;
        }
        uint64_t count = bm_live_rows_count(s->pane->live_rows, s->cols);
        size_t n = top < count ? count - top : 0;
        if (n > live.rows) n = live.rows;
        if (n && backmux_screen_row_continues(s->pane->scr, 0)) live.cells[0].flags |= BACKMUX_CELL_WRAPPED;
        memmove(live.cells + n * live.cols, live.cells, (live.rows - n) * live.cols * sizeof(*live.cells));
        bm_live_rows_draw(s->pane->live_rows, top, (int)n, live.cols, live.cells);
        free(out->cells);
        *out = live;
    } else if (top > s->spatial_max ||
        th_play_scrollback_view(s->moves.play, s->spatial_max - top, s->rows, s->cols, s->view) != TH_OK ||
        !backmux_recording_snapshot(s->view, out)) return false;
    if (!s->frozen.cells) return true;
    uint64_t from = top > s->frozen_top ? top : s->frozen_top;
    uint64_t end = (top < s->frozen_top ? top : s->frozen_top) + s->rows;
    if (from < end) {
        memcpy(out->cells + (from - top) * s->cols, s->frozen.cells + (from - s->frozen_top) * s->cols,
               (end - from) * s->cols * sizeof(*out->cells));
    }
    return true;
}
