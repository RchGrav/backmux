/* Record Manager attachments use free homes. An existing pane keeps its
 * home when selected in the current window. */
#include "mux.h"

static bool in_window(const struct mux *m, int slot) {
    int x = slot % MUX_MAP - m->vx, y = slot / MUX_MAP - m->vy;
    return x >= 0 && x < mux_view_w(m) && y >= 0 && y < mux_view_h(m);
}

/* Only home positions count as occupied. A process that expanded
 * into an adjacent free subquad yields it when the pull arrives. */
int mux_pull_slot(struct mux *m) {
    uint64_t free_cells = 0, visible = 0;
    int first = mux_view_zone(m) * 36;
    for (int i = 0; i < 36; i++) {
        int slot = mux_rank_slot(first + i);
        if (m->base[slot]) continue;
        free_cells |= UINT64_C(1) << i;
        if (in_window(m, slot)) visible |= UINT64_C(1) << i;
    }
    int rank = bm_pull_home(free_cells, visible);
    if (rank < 0) mux_notice(m, "Zone %d is full. All 36 subquads are occupied.", mux_view_zone(m) + 1);
    return rank < 0 ? -1 : mux_rank_slot(first + rank);
}

/* An offscreen pull must leave the window and keyboard focus in place. */
int mux_pull_place(struct mux *m, struct pane *p, int slot) {
    if (slot < 0 || slot >= MUX_SLOTS || m->base[slot]) return -1;
    bool visible = in_window(m, slot);
    if (mux_base_slot(m, p) >= 0) {
        if (mux_base_send(m, p, slot)) return -1;
    } else if (visible) {
        return mux_add_pane_at(m, p, slot);
    } else {
        mux_base_put(m, p, slot);
    }
    mux_relayout(m);
    if (visible) mux_set_focus(m, p);
    else {
        char label[BACKMUX_LABEL_MAX];
        mux_position_label(m, p, label);
        mux_notice(m, "Placed at %s", label);
    }
    return 0;
}

/* With no pane on screen, the first of the view's places that is no pane's
 * home; -1 when a pane is on screen or every place is a home. */
static int place_on_screen(const struct mux *m) {
    struct pane *cell[MUX_VIEW_CELLS];
    int w = mux_view_w(m), cells = w * mux_view_h(m);
    mux_base_cells(m, cell);
    for (int c = 0; c < cells; c++)
        if (cell[c]) return -1;
    for (int c = 0; c < cells; c++) {
        int slot = (m->vy + c / w) * MUX_MAP + m->vx + c % w;
        if (slot >= 0 && slot < MUX_SLOTS && !m->base[slot]) return slot;
    }
    return -1;
}

/* Attach here keeps the destination. A mapped session brings its existing
 * connection with it and leaves its previous slot free. */
int mux_replace_pane(struct mux *m, struct pane *old, struct pane *next) {
    int slot = mux_base_slot(m, old);
    if (slot < 0 || old != m->active || !old->visible || next->ended) {
        mux_notice(m, "The pane changed. Select it again.");
        return -1;
    }
    if (old == next) return 0;
    mux_base_remove(m, next);
    mux_pane_let_go(m, old);
    return mux_add_pane_at(m, next, slot);
}

int mux_take_place(struct mux *m, struct pane *np, struct pane *known) {
    if (known) {
        if (!known->visible) return mux_pull_place(m, known, mux_pull_slot(m));
        mux_set_focus(m, known);
        return 0;
    }
    /* An explicitly opened empty window can still have an offscreen
     * active process. Only the window itself matters, never a panel cursor. */
    int shown = place_on_screen(m);
    if (shown >= 0) return mux_add_pane_at(m, np, shown);
    if (mux_add_pane(m, np) == 0) return 0;
    mux_notice(m, MUX_ZONES_FULL);
    return -1;
}
