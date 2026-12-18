/* Private state shared by the pane history view and the live screen adapter. */
#pragma once
#include "mux_th.h"
#include "th_rec.h"

struct mux_scroll {
    struct pane *pane;
    struct mux_th_src src;
    th_reader *r;
    struct backmux_moves moves;
    bool spatial;                 /* true: PTY screen-mode spatial scrollback (scoped to active app) */
    uint64_t spatial_max;         /* evicted rows available within active app launch boundary */
    uint64_t spatial_up;          /* current upward scroll offset in spatial mode (0 = live) */
    uint64_t drawn_spatial_up;
    uint64_t pushed; /* primary rows displaced since the last archive refresh */
    bool live_dirty;
    th_state *view;
    struct backmux_snapshot frame;
    uint64_t first, last;         /* the lines the recording holds */
    uint64_t top_line, top_glyph; /* the line, and its glyph, the top row starts with */
    uint64_t end_line, end_glyph; /* the same when the newest line ends at the bottom */
    int cols, rows;               /* the size they are for */
    struct mux_copy_point anchor, cursor;
    int select_row, select_col, sp_col;
    uint64_t sp_anchor, frozen_top;
    struct backmux_snapshot frozen;
    bool dragging, dragging_thumb, ready, sp_sel;
    int64_t shown_ms;             /* when the bar was last shown */
    /* What frame was laid out for. The reader sees new text only in
     * refresh(), so until then the same place gives the same frame, and
     * the pane's output arriving meanwhile costs no layout. */
    struct mux_copy_point drawn_top, drawn_anchor, drawn_cursor;
    bool drawn;
    uint64_t end_at; /* the recording's committed end, and the size, end_line was found for */
    int end_cols, end_rows;
    struct mux_history_pending pending;
    int initial_step;
    bool initial_home; /* Home came before the recording was read */
};

void mux_scroll_update_live(struct mux_scroll *s);

bool mux_scroll_frame(struct mux_scroll *s, uint64_t top, struct backmux_snapshot *out);
void mux_copy_spatial(struct mux *m, struct mux_scroll *s);
void mux_scroll_highlight(struct mux_scroll *s);
void mux_scroll_begin_drag(struct mux_scroll *s, struct backmux_snapshot *frame, int row, int col);
