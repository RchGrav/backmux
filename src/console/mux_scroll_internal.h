/* Private state shared by the pane history view and the live screen adapter. */
#pragma once
#include "mux_th.h"
#include "backmux/app_live_rows.h"
#include "th_rec.h"

#define SCROLL_WHEEL_ROWS 3

/* Local workers and idle links park between views. A linked worker owns
 * its stream from successful creation until asynchronous release. */
struct mux_scroll_cache {
    struct link_files *link;
    th_scroll_worker *worker;
    th_scroll_info info;
    char pinot_path[BACKMUX_PATH_MAX];
    uint64_t evicted;
    int warm_rows, warm_cols;
    uint64_t warm_live, warm_generation;
    bool loading, failed;
};

struct mux_scroll {
    struct pane *pane;
    struct mux_scroll_cache *cache;
    uint64_t spatial_max;         /* evicted rows available within active app launch boundary */
    uint64_t spatial_up;          /* current upward scroll offset in spatial mode (0 = live) */
    uint64_t drawn_spatial_up;
    /* Display order: archive[start..start+prefix], ring, primary screen. */
    uint64_t archive_count, archive_start, prefix;
    bool archive_changed, archive_only, resizing, prewarming;
    struct bm_live_rows *selected_rows;
    struct backmux_snapshot selected_grid;
    bool selected_wrap, replaced_during_drag;
    uint64_t live_evicted; /* bm_live_rows_evicted seen at last refresh */
    struct mux_scroll_copy *copy;
    bool page_pending;
    bool live_dirty;
    uint64_t wanted_up; /* scroll beyond a live-only bound before alignment */
    bool archive_requested, archive_ready;
    struct backmux_snapshot frame;
    int cols, rows;               /* the size they are for */
    int select_row, select_col, sp_col;
    uint64_t sp_anchor, frozen_top;
    struct backmux_snapshot frozen;
    bool terminal_owned;
    bool dragging, dragging_thumb, ready, sp_sel;
    int64_t shown_ms;             /* when the bar was last shown */
    /* What frame was laid out for. The reader sees new text only in
     * refresh(), so until then the same place gives the same frame, and
     * the pane's output arriving meanwhile costs no layout. */
    bool drawn;
    int end_cols, end_rows;
    struct mux_history_pending pending;
    struct mux_th_wait wait;
    int initial_step;
    bool initial_home; /* Home came before the recording was read */
};

struct mux_scroll_cache *mux_scroll_cache_new(void);
struct mux_scroll_cache *mux_scroll_cache_take(struct pane *p);
void mux_scroll_cache_park(struct mux *m, struct mux_scroll *s);
void mux_scroll_cache_free(struct mux_scroll_cache *c);
void mux_scroll_cache_prewarm(const struct mux *m, struct pane *p);
void mux_scroll_cache_adopt(struct mux_scroll *s, uint64_t live);
bool mux_scroll_cache_start(const struct mux *m, struct mux_scroll *s);
void mux_scroll_cache_layout(struct mux_scroll *s, bool refresh);

/* Reconcile the view before indexing a live ring that may have evicted rows. */
bool mux_scroll_refresh(struct mux_scroll *s);
void mux_scroll_update_live(struct mux_scroll *s);

bool mux_scroll_frame(struct mux_scroll *s, uint64_t top, struct backmux_snapshot *out);
void mux_copy_spatial_rebase(struct mux_scroll *s, uint64_t split, uint64_t added);
void mux_copy_spatial_cancel(struct mux_scroll *s);
void mux_copy_spatial(struct mux *m, struct mux_scroll *s);
void mux_scroll_end_drag(struct mux_scroll *s);
void mux_scroll_begin_drag(struct mux_scroll *s, struct backmux_snapshot *frame, int row, int col);
