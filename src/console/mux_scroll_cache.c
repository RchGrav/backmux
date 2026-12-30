/* The decoder receives a frozen history snapshot. No callback touches a
 * pane, its live parser or the compositor. */
#include "mux_scroll_internal.h"
#include "link_files.h"

struct mux_scroll_cache *mux_scroll_cache_new(void) {
    return calloc(1, sizeof(struct mux_scroll_cache));
}

struct mux_scroll_cache *mux_scroll_cache_take(struct pane *p) {
    struct mux_scroll_cache *c = p->scroll_cache;
    p->scroll_cache = NULL;
    return c ? c : mux_scroll_cache_new();
}

void mux_scroll_cache_free(struct mux_scroll_cache *c) {
    if (!c) return;
    if (c->worker) th_scroll_free(c->worker);
    else link_files_close(c->link);
    free(c);
}

void mux_scroll_cache_park(struct mux *m, struct mux_scroll *s) {
    struct mux_scroll_cache *c = s->cache;
    if (!c) return;
    s->cache = NULL;
    struct pane *p = s->pane;
    for (int i = 0; p && i < MUX_SLOTS; i++) {
        if (m->base[i] == p && c->worker && !c->failed) {
            /* An interrupted response leaves a linked stream out of sync.
             * Reuse only idle links. Local workers can cancel and resume. */
            if (c->link && th_scroll_fd(c->worker) >= 0) break;
            mux_scroll_cache_free(p->scroll_cache);
            if (!c->link) th_scroll_cancel(c->worker);
            c->loading = false;
            p->scroll_cache = c;
            return;
        }
    }
    mux_scroll_cache_free(c);
}

static bool local_path(const struct mux *m, const struct pane *p, struct mux_scroll_cache *c) {
    return m && m->store && m->store->log_dir[0] && p->id[0] &&
           backmux_checked_snprintf(c->pinot_path, sizeof(c->pinot_path), "%s/%s.pinot",
                                    m->store->log_dir, p->id) == 0;
}

/* Attach requests only the tail. A ring large enough to cover the first
 * wheel step needs no snapshot or overlap scan until the user reaches it. */
void mux_scroll_cache_prewarm(const struct mux *m, struct pane *p) {
    if (!m || !p || p->rows <= 0 || p->cols <= 0 || p->machine[0] || p->interface ||
        p->ended || p->history_cleared || p->scroll_cache || mux_scroll_on(m, p)) return;
    struct mux_scroll_cache *c = mux_scroll_cache_new();
    if (!c) return;
    c->warm_rows = p->rows;
    c->warm_cols = p->cols;
    c->warm_live = p->live_rows ? bm_live_rows_count(p->live_rows, p->cols) : 0;
    c->warm_generation = backmux_screen_pub_gen(p->scr);
    struct mux_scroll warm = {.pane = p, .cache = c, .rows = p->rows, .cols = p->cols,
                              .prewarming = true, .archive_only = c->warm_live >= SCROLL_WHEEL_ROWS};
    if (local_path(m, p, c) && backmux_path_exists(c->pinot_path) && mux_scroll_cache_start(m, &warm))
        p->scroll_cache = c;
    else mux_scroll_cache_free(c);
}

/* A parked worker has loading cleared. Only an outstanding attach layout
 * can be consumed here. A miss keeps the same request and wake descriptor. */
void mux_scroll_cache_adopt(struct mux_scroll *s, uint64_t live) {
    struct mux_scroll_cache *c = s->cache;
    if (!c->loading || live >= SCROLL_WHEEL_ROWS || live != c->warm_live ||
        s->rows != c->warm_rows || s->cols != c->warm_cols || s->pane->history_cleared ||
        (live && (s->selected_rows || c->warm_generation != backmux_screen_pub_gen(s->pane->scr)))) return;
    int result = backmux_screen_sync_active(s->pane->scr) ? 0 : th_scroll_take(c->worker, &c->info);
    if (result) {
        c->loading = false;
        /* The recording may have been empty at attach. Refresh on demand. */
        if (result < 0 || !c->info.count) return;
        s->archive_changed = s->archive_ready = true;
    }
    s->archive_requested = true;
}

struct archive_probe {
    th_play *play;
    th_state *view;
    struct backmux_snapshot page;
    uint32_t rows, cols;
    bool failed;
};

static const struct backmux_cell *archive_page(void *ctx, uint64_t up) {
    struct archive_probe *p = ctx;
    if (th_play_scrollback_view(p->play, up, p->rows, p->cols, p->view) != TH_OK ||
        !backmux_recording_cells(p->view, false, p->rows, p->cols, p->page.cells)) {
        p->failed = true;
        return NULL;
    }
    return p->page.cells;
}

static uint64_t overlap(void *ctx, th_play *play, uint64_t count, uint32_t rows, uint32_t cols) {
    struct archive_probe p = {.play = play, .rows = rows, .cols = cols};
    if (th_state_create(&p.view, cols, rows) != TH_OK) return UINT64_MAX;
    p.page.cells = calloc((size_t)rows * cols, sizeof(*p.page.cells));
    uint64_t n = p.page.cells ? bm_live_rows_overlap(ctx, count, rows, cols, &p, archive_page) : UINT64_MAX;
    backmux_snapshot_free(&p.page);
    th_state_destroy(p.view);
    return p.failed ? UINT64_MAX : n;
}

static void release(void *ctx) { bm_live_rows_free(ctx); }

void mux_scroll_cache_layout(struct mux_scroll *s, bool refresh) {
    struct mux_scroll_cache *c = s->cache;
    struct bm_live_rows *ring = s->sp_sel || s->selected_rows ? s->selected_rows : s->pane->live_rows;
    if (s->archive_only) ring = NULL;
    uint64_t live = ring ? bm_live_rows_count(ring, s->cols) : 0;
    uint64_t up = s->ready ? s->spatial_up : (uint64_t)-s->initial_step;
    if (s->initial_home) up = UINT64_MAX;
    else if (live) up = up > live ? up - live + c->info.overlap : c->info.overlap;
    c->evicted = bm_live_rows_evicted(ring);
    c->loading = s->archive_requested = true;
    c->failed = false;
    void *snapshot = live ? bm_live_rows_snapshot(ring) : NULL;
    if (s->prewarming)
        th_scroll_prewarm(c->worker, s->rows, s->cols, SCROLL_WHEEL_ROWS, live, snapshot, overlap, release);
    else th_scroll_layout(c->worker, s->rows, s->cols, up, live, snapshot, overlap, release, refresh);
}

static void cancel_link(void *ctx) { link_files_cancel(ctx); }
static void release_link(void *ctx) { link_files_close(ctx); }

bool mux_scroll_cache_start(const struct mux *m, struct mux_scroll *s) {
    struct mux_scroll_cache *c = s->cache;
    struct pane *p = s->pane;
    if (!c || s->archive_requested || (p->history_cleared && !s->live_evicted)) return false;
    if (!c->worker) {
        th_play_io io = {0};
        if (p->machine[0]) {
            if (!c->link && (!m->store || !(c->link = link_files_open(m->store, p->machine, p->id)))) return false;
            struct backmux_recording_io src;
            link_files_io(c->link, &src);
            io = (th_play_io){src.ctx, src.size, src.read_at};
        } else if (!c->pinot_path[0] && !local_path(m, p, c)) return false;
        uint32_t delay = 0;
#ifdef BACKMUX_TESTING
        const char *ms = getenv("BACKMUX_TEST_ARCHIVE_DELAY_MS");
        if (ms) delay = (uint32_t)strtoul(ms, NULL, 10);
#endif
        size_t bytes = sizeof(struct backmux_cell);
        if (c->link)
            c->worker = th_scroll_new_owned(&io, cancel_link, release_link, bytes, backmux_recording_cells, delay);
        else
            c->worker = th_scroll_new(c->pinot_path, NULL, bytes, backmux_recording_cells, delay);
        if (!c->worker) return false;
    }
    mux_scroll_cache_layout(s, true);
    return true;
}
