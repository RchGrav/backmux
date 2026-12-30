/* The terminal keeps receiving output while the user reads history.
 * Only the rows below the history boundary follow the live primary grid. */
#include "mux_scroll_internal.h"
#include "backmux/app_fluitty.h"

static struct bm_live_rows *history(const struct mux_scroll *s) {
    return s->sp_sel || s->selected_rows ? s->selected_rows : s->pane->live_rows;
}

struct archive_probe {
    struct mux_scroll *scroll;
    struct backmux_snapshot page;
};

static const struct backmux_cell *archive_page(void *ctx, uint64_t up) {
    struct archive_probe *probe = ctx;
    struct mux_scroll *s = probe->scroll;
    backmux_snapshot_free(&probe->page);
    if (th_play_scrollback_view(s->cache->moves.play, up, s->rows, s->cols, s->view) != TH_OK ||
        !backmux_recording_snapshot(s->view, &probe->page) ||
        probe->page.cols != s->cols || probe->page.rows != s->rows) return NULL;
    return probe->page.cells;
}

static uint64_t archive_prefix(struct mux_scroll *s, uint64_t count, uint64_t live) {
    if (!count || !live) return count;
    struct archive_probe probe = {.scroll = s};
    uint64_t overlap = bm_live_rows_overlap(history(s), count, s->rows, s->cols, &probe, archive_page);
    backmux_snapshot_free(&probe.page);
    return count - overlap;
}

bool mux_scroll_refresh(struct mux_scroll *s) {
    bool resized = s->cols != s->end_cols || s->rows != s->end_rows;
    if (s->sp_sel && !s->archive_changed) return true;
    struct mux_scroll_cache *c = s->cache;
    struct bm_live_rows *ring = s->archive_only ? NULL : history(s);
    uint64_t live = ring ? bm_live_rows_count(ring, s->cols) : 0;
    uint64_t evicted = bm_live_rows_evicted(ring);
    uint64_t lost = evicted - s->live_evicted;
    uint64_t previous = s->spatial_max - s->prefix;
    uint64_t added = live + lost > previous ? live + lost - previous : 0;
    uint64_t prefix = s->prefix + lost;
    bool archive = c && c->moves.play && s->view;
    if (!archive && !live) return false;
    /* Once aligned, the archive boundary advances only on ring eviction.
     * Avoid filesystem work and re-indexing on every blit and wheel step. */
    if (archive && (resized || s->archive_changed || !s->ready ||
                    (!s->archive_only && (!live || prefix + s->archive_start > s->archive_count)))) {
        if (!s->archive_only && !backmux_screen_sync_active(s->pane->scr)) mux_scroll_cache_refresh(c);
        uint64_t count;
        if (th_play_scrollback_size(c->moves.play, s->rows, s->cols, &count) == TH_OK) {
            if (!live && !s->archive_only && count > s->archive_count) added = count - s->archive_count;
            s->archive_count = count;
            uint64_t end = archive_prefix(s, count, live);
            if (!s->archive_only)
                s->archive_start = s->pane->history_cleared && end > evicted ? end - evicted : 0;
            prefix = end > s->archive_start ? end - s->archive_start : 0;
        } else if (!live) return false;
    }
    if (prefix + s->archive_start > s->archive_count)
        prefix = s->archive_count > s->archive_start ? s->archive_count - s->archive_start : 0;
    if (s->sp_sel && prefix > s->prefix) {
        /* A cold load prepends history while a drag is already in progress. */
        s->sp_anchor += prefix - s->prefix;
        s->frozen_top += prefix - s->prefix;
    }
    if (s->spatial_up && s->ready) s->spatial_up += added;
    if (added || lost || prefix != s->prefix || resized || s->archive_changed) s->drawn = false;
    s->archive_changed = false;
    s->prefix = prefix;
    s->live_evicted = evicted;
    s->terminal_owned = live != 0;
    s->spatial_max = prefix + live;
    if (s->spatial_up > s->spatial_max) s->spatial_up = s->spatial_max;
    s->end_cols = s->cols;
    s->end_rows = s->rows;
    return true;
}

static bool mixed(const struct mux_scroll *s) {
    return s && s->ready && !s->archive_only && s->spatial_up < (uint64_t)s->rows &&
           (s->terminal_owned || (s->cache && s->cache->moves.play && th_play_scrollback_terminal(s->cache->moves.play)));
}

struct feed {
    struct mux *m;
    struct pane *p;
    struct mux_scroll *view;
    int left, right, lines;
};

/* Retain the loaded beat and absolute top row. A drag finishes against its
 * pinned ring first, including any rows the recorder has not caught yet. */
static void pin_archive(struct mux_scroll *s) {
    uint64_t top = s->spatial_max - s->spatial_up;
    s->terminal_owned = false;
    s->live_evicted = 0;
    s->prefix = s->spatial_max = s->archive_count - s->archive_start;
    s->spatial_up = top < s->spatial_max ? s->spatial_max - top : 1;
    s->drawn = false;
}

/* A replacement can shrink the ring or restart its eviction count. */
static void replace_view(struct mux_scroll *s, uint64_t mapped, bool matched) {
    struct pane *p = s->pane;
    uint64_t live = bm_live_rows_count(p->live_rows, s->cols);
    uint64_t top = s->spatial_max - s->spatial_up;
    if (s->archive_count > s->archive_start && (!live || (!matched && top < s->prefix))) {
        s->archive_only = true;
        pin_archive(s);
        return;
    }
    if (!matched) {
        s->archive_start = s->archive_count;
        s->prefix = 0;
    }
    s->live_evicted = bm_live_rows_evicted(p->live_rows);
    s->terminal_owned = live > 0;
    s->spatial_max = s->prefix + live;
    if (mapped < live) s->spatial_up = live - mapped;
    else if (top < s->prefix) s->spatial_up = s->spatial_max - top;
    else if (s->spatial_up > s->spatial_max) s->spatial_up = s->spatial_max;
    s->drawn = false;
}

/* The screen releases its latch synchronously on the compositor thread.
 * Finish this generation before the parser can start another sync block
 * in the same PTY read. */
static void publish(void *ctx) {
    struct feed *f = ctx;
    struct pane *p = f->p;
    struct mux_scroll *s = f->view;
    struct bm_live_rows *next = p->staged_live_rows;
    if (mixed(s)) s->live_dirty = true;
    if (!next) return;
    p->staged_live_rows = NULL;
    if (!p->staged_clear) {
        if (p->live_rows) {
            bm_live_rows_append(p->live_rows, next);
            bm_live_rows_free(next);
        } else p->live_rows = next;
        if (s && !s->archive_only && !s->sp_sel) s->terminal_owned = true;
        return;
    }
    p->staged_clear = false;
    uint64_t anchor = UINT64_MAX, mapped = UINT64_MAX;
    bool matched = false;
    if (s && s->ready && !s->sp_sel && !s->archive_only && s->spatial_up &&
        s->spatial_up <= s->spatial_max - s->prefix)
        anchor = s->spatial_max - s->prefix - s->spatial_up;
    if (p->live_rows && bm_live_rows_count(next, 1))
        mapped = bm_live_rows_reconcile(p->live_rows, next, anchor, &matched);
    bm_live_rows_free(p->live_rows);
    p->live_rows = next;
    if (!matched) p->history_cleared = true;
    if (f->m && f->m->copying.pane == p) f->m->copying.replaced = true;
    if (!s || s->archive_only) return;
    if (s->sp_sel) {
        s->replaced_during_drag = true;
        return;
    }
    replace_view(s, mapped, matched);
    if (!s->spatial_max) {
        mux_scroll_leave(f->m);
        f->view = NULL;
    }
}

static void clear_history(void *ctx) {
    struct feed *f = ctx;
    bm_live_rows_free(f->p->staged_live_rows);
    f->p->staged_live_rows = bm_live_rows_new();
    f->p->staged_clear = true;
    if (!backmux_screen_sync_active(f->p->scr)) publish(f);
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
    struct pane *p = f->p;
    bool held = backmux_screen_sync_active(p->scr);
    struct bm_live_rows **rows = held ? &p->staged_live_rows : &p->live_rows;
    if (!*rows) *rows = bm_live_rows_new();
    if (!bm_live_rows_push(*rows, cols, cells)) return;
    if (!held && f->view && !f->view->archive_only && !f->view->sp_sel)
        f->view->terminal_owned = true;
}

static struct feed feed_for(struct mux *m, struct pane *p) {
    return (struct feed){.m = m, .p = p, .view = m && mux_scroll_on(m, p) ? m->scroll : NULL};
}

int64_t mux_scroll_sync_due(struct mux *m, struct pane *p, int64_t now_ms) {
    int64_t due = backmux_screen_sync_due(p->scr, now_ms);
    if (!due) {
        struct feed f = feed_for(m, p);
        publish(&f);
    }
    return due;
}

void mux_scroll_feed(struct mux *m, struct pane *p, const char *bytes, size_t len) {
    static const struct backmux_screen_hooks collect = {
        .clear_history = clear_history, .pushline = push_row, .publish = publish,
    };
    struct feed f = feed_for(m, p);
    uint64_t before = backmux_screen_pub_gen(p->scr);
    backmux_screen_set_hooks(p->scr, &collect, &f);
    backmux_screen_feed(p->scr, bytes, len);
    backmux_screen_set_hooks(p->scr, NULL, NULL);
    if (m && f.lines)
        bm_scene_scroll(m->presenter, p->col + f.left, p->col + f.right, p->row, p->row + p->rows, f.lines);
    if (mixed(f.view) && before != backmux_screen_pub_gen(p->scr)) f.view->live_dirty = true;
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
    if (!live.modes.alt_screen && s->frame.cells && s->spatial_up < s->frame.rows) {
        int top = (int)s->spatial_up;
        copy_live_rows(s->frame.cells, s->frame.rows, s->frame.cols, top, &live);
        if (top && backmux_screen_row_continues(s->pane->scr, 0))
            s->frame.cells[(size_t)top * s->frame.cols].flags |= BACKMUX_CELL_WRAPPED;
    }
    backmux_snapshot_free(&live);
}

/* Rows in spatial scrollback count from the oldest evicted row. The
 * pressed page can include live rows newer than the recording. Keep those
 * exact cells for both the highlight and the clipboard. */
void mux_scroll_begin_drag(struct mux_scroll *s, struct backmux_snapshot *frame, int row, int col) {
    if (s->sp_sel) mux_scroll_end_drag(s);
    if (!s->archive_only && frame == &s->frame) {
        if (s->pane->live_rows) s->selected_rows = bm_live_rows_snapshot(s->pane->live_rows);
        (void)backmux_screen_snapshot(s->pane->scr, &s->selected_grid);
        s->selected_wrap = backmux_screen_row_continues(s->pane->scr, 0);
    }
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

void mux_scroll_end_drag(struct mux_scroll *s) {
    if (s->replaced_during_drag) replace_view(s, UINT64_MAX, false);
    s->replaced_during_drag = false;
    backmux_snapshot_free(&s->frozen);
    backmux_snapshot_free(&s->selected_grid);
    bm_live_rows_free(s->selected_rows);
    s->selected_rows = NULL;
    s->dragging = s->sp_sel = s->drawn = false;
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
    if (s->rows < 1 || s->cols < 1 || top > s->spatial_max) return false;
    int n = 0;
    bool pinned = s->archive_only && !s->selected_rows;
    if (top < s->prefix || pinned) {
        uint64_t up = s->archive_count - s->archive_start - top;
        if (!s->cache || !s->cache->moves.play ||
            th_play_scrollback_view(s->cache->moves.play, up, s->rows, s->cols, s->view) != TH_OK ||
            !backmux_recording_snapshot(s->view, out)) return false;
        if (out->rows != s->rows || out->cols != s->cols) {
            struct backmux_snapshot src = *out;
            out->cells = malloc((size_t)s->rows * s->cols * sizeof(*out->cells));
            if (out->cells) copy_live_rows(out->cells, s->rows, s->cols, 0, &src);
            backmux_snapshot_free(&src);
            if (!out->cells) return false;
            out->rows = s->rows;
            out->cols = s->cols;
        }
        n = s->prefix - top < (uint64_t)s->rows ? (int)(s->prefix - top) : s->rows;
    } else {
        backmux_snapshot_free(out);
        *out = (struct backmux_snapshot){.rows = s->rows, .cols = s->cols,
            .cells = calloc((size_t)s->rows * s->cols, sizeof(*out->cells))};
        if (!out->cells) return false;
    }
    if (!pinned && n < s->rows) {
        if (history(s) && top + n < s->spatial_max)
            n += bm_live_rows_draw(history(s), top + n - s->prefix, s->rows - n, s->cols,
                                   out->cells + (size_t)n * s->cols);
        if (n < s->rows) {
            struct backmux_snapshot current = {0};
            const struct backmux_snapshot *live = &current;
            if (s->sp_sel) live = s->selected_grid.cells ? &s->selected_grid : &s->frozen;
            else if (backmux_screen_snapshot(s->pane->scr, &current) != 0) return false;
            if (live->cells && !live->modes.alt_screen && (s->terminal_owned ||
                (s->cache && s->cache->moves.play && th_play_scrollback_terminal(s->cache->moves.play)))) {
                copy_live_rows(out->cells, s->rows, s->cols, n, live);
                if (n && (s->sp_sel ? s->selected_wrap : backmux_screen_row_continues(s->pane->scr, 0)))
                    out->cells[(size_t)n * s->cols].flags |= BACKMUX_CELL_WRAPPED;
            }
            backmux_snapshot_free(&current);
        }
    }
    if (!s->frozen.cells) return true;
    uint64_t from = top > s->frozen_top ? top : s->frozen_top;
    uint64_t end = (top < s->frozen_top ? top : s->frozen_top) + s->rows;
    if (from < end) {
        memcpy(out->cells + (from - top) * s->cols, s->frozen.cells + (from - s->frozen_top) * s->cols,
               (end - from) * s->cols * sizeof(*out->cells));
    }
    return true;
}
