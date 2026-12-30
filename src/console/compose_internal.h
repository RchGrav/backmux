#pragma once
#include "overlay.h"
#include "backmux/app_fluitty.h"

struct term_state {
    bool app_cursor_keys, app_keypad, bracketed_paste, focus_report;
    uint8_t mouse;
    bool cursor_visible;
    int cursor_row, cursor_col;
    int cursor_style;
    char title[256];
};

struct compositor {
    int rows, cols;
    struct backmux_cell *frame; /* the frame being composed */
    struct backmux_cell *shown; /* what the terminal shows */
    bool *chrome; /* UI ownership, independent of the visible glyph */
    uint8_t *roles;
    /* Two complete 6x6 zones can be visible during travel. */
    struct bm_surface_view views[72];
    struct bm_source sources[72];
    struct bm_perimeter edges[72];
    size_t edge_count;
    struct bm_paint paint;
    /* Optional pre-overlay protection journal for an active retained scene. */
    uint32_t *protection_slots, *protection_changes;
    size_t protection_count, protection_capacity;
    uint64_t protection_generation;
    uint16_t layer;
    size_t view_count;
    size_t previous_view_count;
    struct bm_scroll_motion scroll;
    bool scroll_conflict;
    uint64_t wheel_return_id;
    int wheel_return_rows;
    bool transient, reuse;
    struct backmux_row_damage *exposed;
    bool overlay;
    bool shown_valid;
    bool term_known; /* term below is what the terminal is set to */
    bool sync_output; /* host terminal confirmed DEC mode 2026 via DECRPM */
    struct term_state term;
};

void comp_protection_change(struct compositor *c, size_t i);
void comp_protection_reset(struct compositor *c);
bool comp_protection_publish(struct compositor *c, struct bm_protection_delta *out);

static inline void comp_mark(struct compositor *c, size_t i) {
    if (!c->overlay && c->protection_slots) comp_protection_change(c, i);
    if (!c->paint.tags[i]) c->paint.indices[c->paint.count++] = (uint32_t)i;
    c->paint.values[i] = c->frame[i];
    c->paint.tags[i] = c->layer ? c->layer : BM_LABEL;
}

struct mux;
struct mux_part;
struct pane;
/* A NULL pane starts a full-screen raster. Otherwise bind just this
 * recorded region and retain every other live surface. */
void mux_snapshot_view(struct compositor *c, const struct pane *p, int64_t now);
void mux_live_motion(struct mux *m, const struct pane *p, uint64_t base);
void mux_history_motion(struct mux *m, const struct pane *p, uint64_t from, uint64_t to);
static inline void comp_begin_views(struct compositor *c) {
    c->previous_view_count = c->transient || !c->shown_valid ? 0 : c->view_count;
    c->view_count = c->edge_count = 0;
    c->scroll.id = 0;
    c->scroll_conflict = false;
}
void mux_begin_views(struct mux *m, struct pane **visible, int count);
void mux_draw_splits(struct mux *m, const struct mux_part *parts, int count);
void comp_sanitize_title(const char *in, char *out, size_t n);
