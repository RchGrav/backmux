/* The terminal keeps receiving output while the user reads history.
 * Only the rows below the history boundary follow the live primary grid. */
#include "mux_scroll_internal.h"
#include "backmux/app_fluitty.h"

/* Reads what the broker has written since, and where the end is now. */
bool mux_scroll_refresh(struct mux_scroll *s) {
    /* Keep the same history and live boundary for the whole drag. */
    if (s->sp_sel) return true;
    uint64_t count = 0;
    uint64_t added = 0;
    struct mux_scroll_cache *c = s->cache;
    if (s->terminal_owned) {
        uint64_t live_count = bm_live_rows_count(s->pane->live_rows, s->cols);
        uint64_t evicted = bm_live_rows_evicted(s->pane->live_rows);
        uint64_t delta_evicted = evicted - s->live_evicted;
        s->live_evicted = evicted;
        uint64_t live_total = live_count + delta_evicted;
        uint64_t live_added = live_total > s->spatial_max ? live_total - s->spatial_max : 0;
        if (c && c->moves.play && !c->src.link && s->view) {
            mux_scroll_cache_refresh(c);
            uint64_t archive_count = 0;
            if (th_play_scrollback_size(c->moves.play, s->rows, s->cols, &archive_count) == TH_OK &&
                archive_count >= live_count && archive_count >= s->spatial_up && archive_count > 0) {
                s->terminal_owned = false;
                count = archive_count;
                added = live_added;
                s->drawn = false;
                goto reconcile;
            }
        }
        count = live_count;
        added = live_added;
        if (delta_evicted > 0) s->drawn = false;
    } else {
        if (!c || !c->moves.play) return false;
        mux_scroll_cache_refresh(c);
        if (th_play_scrollback_size(c->moves.play, s->rows, s->cols, &count) != TH_OK) return false;
        if (count > s->spatial_max) added = count - s->spatial_max;
    }
reconcile:
    if (s->spatial_up > 0 && added > 0) {
        s->spatial_up += added;
        s->pushed = added < s->pushed ? s->pushed - added : 0;
    }
    if (count < s->spatial_max || s->cols != s->end_cols || s->rows != s->end_rows)
        s->pushed = 0;
    if (added > 0 || count != s->spatial_max || s->cols != s->end_cols || s->rows != s->end_rows) s->drawn = false;
    s->spatial_max = count;
    if (s->spatial_up > s->spatial_max) s->spatial_up = s->spatial_max;
    s->end_cols = s->cols;
    s->end_rows = s->rows;
    return true;
}

static bool mixed(const struct mux_scroll *s) {
    return s && s->ready && s->spatial_up + s->pushed < (uint64_t)s->rows &&
           (s->terminal_owned || (s->cache && s->cache->moves.play && th_play_scrollback_terminal(s->cache->moves.play)));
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
    int left, right, lines;
};

static void clear_history(void *ctx);
static void push_row(void *ctx, int cols, const struct backmux_cell *cells);
static void clear_view(void *ctx) {
    struct feed *f = ctx;
    /* Scope the wheel to the new application. Only ED3 discards history
     * in the terminal recording. Leave an active selection intact. */
    if (!f->view && f->p->live_cols) clear_history(ctx);
}
static const struct backmux_screen_hooks watch = {.clear_history = clear_history, .clear_view = clear_view};
static const struct backmux_screen_hooks collect = {.clear_view = clear_view, .clear_history = clear_history, .pushline = push_row};

static void clear_history(void *ctx) {
    struct feed *f = ctx;
    if (f->view) mux_scroll_leave(f->m);
    f->view = NULL;
    bm_live_rows_free(f->p->live_rows);
    f->p->live_rows = bm_live_rows_new();
    f->p->live_cols = 0;
    /* The first new rows can be in the same read as ED3. */
    backmux_screen_set_hooks(f->p->scr, &collect, f);
}

static void push_row(void *ctx, int cols, const struct backmux_cell *cells) {
    struct feed *f = ctx;
    /* One updraft per feed, scoped to the nonblank displaced text. */
    if (f->m && f->m->scene.mode && f->p->visible && !f->view && !mux_play_on(f->m, f->p)) {
        int l = 0, r = cols;
        while (l < r && (!cells[l].ch || cells[l].ch == ' ')) l++;
        while (r > l && (!cells[r - 1].ch || cells[r - 1].ch == ' ')) r--;
        if (l < r) {
            if (!f->lines || l < f->left) f->left = l;
            if (r > f->right) f->right = r;
            if (f->lines < UINT16_MAX) f->lines++;
        }
    }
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
    struct feed f = {.m = m, .p = p, .view = m && m->scroll && m->scroll->pane == p ? m->scroll : NULL};
    backmux_screen_set_hooks(p->scr, p->live_cols >= 0 || mixed(f.view) ? &collect : &watch, &f);
    backmux_screen_feed(p->scr, bytes, len);
    backmux_screen_set_hooks(p->scr, NULL, NULL);
    if (f.lines)
        bm_scene_scroll(m->presenter, p->col + f.left, p->col + f.right, p->row, p->row + p->rows, f.lines);
    if (mixed(f.view)) f.view->live_dirty = true;
}

static void copy_live_rows(struct backmux_cell *dst, int dst_rows, int dst_cols, int dst_off,
                           const struct backmux_snapshot *live) {
    static const struct backmux_cell blank = {
        .width = 1,
        .flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT,
    };
    int avail_rows = dst_rows - dst_off;
    int copy_rows = (int)live->rows < avail_rows ? (int)live->rows : avail_rows;
    int copy_cols = (int)live->cols < dst_cols ? (int)live->cols : dst_cols;
    for (int r = 0; r < avail_rows; r++) {
        struct backmux_cell *row = dst + (size_t)(dst_off + r) * (size_t)dst_cols;
        for (int c = 0; c < dst_cols; c++) row[c] = blank;
        if (r < copy_rows && copy_cols > 0) {
            memcpy(row, live->cells + (size_t)r * live->cols, (size_t)copy_cols * sizeof(*row));
            if (copy_cols == dst_cols && row[copy_cols - 1].width == 2) row[copy_cols - 1] = blank;
        }
    }
}

void mux_scroll_update_live(struct mux_scroll *s) {
    s->live_dirty = false;
    if (!mixed(s)) return;
    struct backmux_snapshot live;
    if (backmux_screen_snapshot(s->pane->scr, &live) != 0) return;
    if (!live.modes.alt_screen && (s->terminal_owned || live.modes.mouse == BACKMUX_MOUSE_NONE) &&
        s->frame.cells && s->frame.rows > 0 && s->frame.cols > 0) {
        size_t top = s->spatial_up + s->pushed;
        if (top < s->frame.rows)
            copy_live_rows(s->frame.cells, s->frame.rows, s->frame.cols, (int)top, &live);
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
        if (s->rows < 1 || s->cols < 1) return false;
        struct backmux_snapshot live;
        if (backmux_screen_snapshot(s->pane->scr, &live) != 0) return false;
        size_t total = (size_t)s->rows * (size_t)s->cols;
        struct backmux_cell *cells = malloc(total * sizeof(*cells));
        if (!cells) {
            backmux_snapshot_free(&live);
            return false;
        }
        uint64_t count = bm_live_rows_count(s->pane->live_rows, s->cols);
        size_t n = top < count ? count - top : 0;
        if (n > (size_t)s->rows) n = (size_t)s->rows;
        bm_live_rows_draw(s->pane->live_rows, top, (int)n, s->cols, cells);
        copy_live_rows(cells, s->rows, s->cols, (int)n, &live);
        if (n > 0 && n < (size_t)s->rows && backmux_screen_row_continues(s->pane->scr, 0))
            cells[n * (size_t)s->cols].flags |= BACKMUX_CELL_WRAPPED;
        backmux_snapshot_free(&live);
        free(out->cells);
        *out = live;
        out->rows = (uint16_t)s->rows;
        out->cols = (uint16_t)s->cols;
        out->cells = cells;
    } else if (top > s->spatial_max || !s->cache || !s->cache->moves.play ||
        th_play_scrollback_view(s->cache->moves.play, s->spatial_max - top, s->rows, s->cols, s->view) != TH_OK ||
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
