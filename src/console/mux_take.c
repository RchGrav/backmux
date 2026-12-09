/* console/mux_take.c - a pane attached or launched in the workspace takes
 * the active pane's place (docs/map-spec.md, section 8). With no pane on
 * screen (an empty window shown from a map panel, or the view moved onto
 * one) it goes into the window on screen instead: the active pane is out
 * of sight there, and the person is looking at the empty window.
 *
 * What happens to the pane that was there depends on what it runs:
 *
 *   - a shell waiting at its prompt is ended (its launch record stays);
 *   - anything else stays running: it trades places with the incoming pane
 *     when that pane was on this workspace's map already, and otherwise it
 *     is detached from the workspace.
 *
 * Why: a shell with nothing running is the cheapest thing to replace, and
 * it is what prefix Enter leaves behind, so a new terminal and then an
 * attach puts the process into the new terminal's quad. Work that is
 * running is never lost.
 *
 * Several tagged rows opened at once: only the first takes the place
 * (m->add_new); the rest go where a new terminal goes, so one does not
 * detach the one before it. */
#include "mux.h"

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
        if (known != here && shown >= 0) {
            (void)mux_base_send(m, known, shown); /* into the window on screen */
        } else if (known != here && slot >= 0 && !m->add_new) {
            if (mux_pane_idle_shell(m, here)) mux_end_pane(m, here);
            (void)mux_base_send(m, known, slot); /* a trade, or into the place the shell left */
        }
        mux_relayout(m);
        mux_set_focus(m, known);
        return 0;
    }
    if (shown >= 0) return mux_add_pane_at(m, np, shown);
    if (slot < 0 || m->add_new) { /* no place to take: where a new terminal goes */
        if (mux_add_pane(m, np) == 0) return 0;
        mux_notice(m, MUX_ZONES_FULL);
        return -1;
    }
    if (mux_pane_idle_shell(m, here)) mux_end_pane(m, here);
    else mux_pane_let_go(m, here);
    return mux_add_pane_at(m, np, slot);
}
