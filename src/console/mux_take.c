/* Record Manager placement. Pulling an offscreen process uses a free
 * home. An ordinary local attach can replace an idle shell, detach a
 * running process, or swap with another visible process. */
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

bool mux_take_adds(const struct mux *m) {
    return !m->active || m->add_new || mux_base_slot(m, m->active) < 0 || place_on_screen(m) >= 0;
}

int mux_take_place(struct mux *m, struct pane *np, struct pane *known) {
    struct pane *here = m->active;
    int slot = mux_base_slot(m, here), shown = m->add_new ? -1 : place_on_screen(m);
    if (known) {
        if (!known->visible) return mux_pull_place(m, known, mux_pull_slot(m));
        if (known != here && shown >= 0) {
            (void)mux_base_send(m, known, shown);
        } else if (known != here && slot >= 0 && !m->add_new) {
            if (mux_pane_idle_shell(m, here)) mux_end_pane(m, here);
            (void)mux_base_send(m, known, slot); /* a trade, or into the place the shell left */
        }
        mux_relayout(m);
        mux_set_focus(m, known);
        return 0;
    }
    if (shown >= 0) return mux_add_pane_at(m, np, shown);
    if (slot < 0 || m->add_new) { /* no place to take: where a new pane goes */
        if (mux_add_pane(m, np) == 0) return 0;
        mux_notice(m, MUX_ZONES_FULL);
        return -1;
    }
    if (mux_pane_idle_shell(m, here)) mux_end_pane(m, here);
    else mux_pane_let_go(m, here);
    return mux_add_pane_at(m, np, slot);
}
