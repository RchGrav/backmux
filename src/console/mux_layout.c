/* console/mux_layout.c - the screen over the map.
 *
 * The screen is a view of vw by vh quads (mux_view.c; 2 by 2, one window's
 * worth, unless chosen larger) that moves one quad at a time, which is half
 * a window: on one window, between two side by side or one above the
 * other, or where four meet. It never leaves its zone. Why half steps: the
 * neighbor across a window's edge is then never more than half a screen
 * away, and moving keeps what was beside you in view. Why one zone: a zone
 * is a set of windows of its own; a view across two would mix them.
 *
 * Each quad in view is a cell, owned by the pane that holds that quad
 * (mux_shape.c), or by nobody: a quad of an empty window (mux_base_cells).
 * A pane is drawn over the cells it has, so one that reaches past the view
 * is fitted to the part in view. */
#include "mux.h"
#include "mux_share.h"
#include "mux_scroll_internal.h"

/* The window (0-8, in its zone) and the zone (0-8) the view is in: the
 * window of its top-left quad. */
int mux_view_window(const struct mux *m) {
    return ((m->vy % MUX_ZONE) / 2) * 3 + (m->vx % MUX_ZONE) / 2;
}

int mux_view_zone(const struct mux *m) {
    return (m->vy / MUX_ZONE) * 3 + m->vx / MUX_ZONE;
}

int mux_window_key(int w) {
    return w + 1;
}

/* The pane holding the place (qx, qy), as the view shows the map. */
struct pane *mux_view_place(const struct mux *m, int qx, int qy) {
    if (qx < 0 || qy < 0 || qx >= MUX_MAP || qy >= MUX_MAP) return NULL;
    return mux_place_owner(m->wide, m->base, qx, qy);
}

/* Inline, leaving the person's screen for the alternate one: first one
 * plain frame on theirs - the pane alone, the cursor where the program has
 * it - which erases anything this compositor drew there; the alternate
 * screen then keeps their screen as it is. */
void mux_go_alt(struct mux *m) {
    struct pane *f = NULL;
    for (int i = 0; i < MUX_SLOTS && !f; i++) f = m->base[i];
    if (f) {
        struct comp_want want = {0};
        uint64_t id;
        const struct backmux_snapshot *snap = backmux_screen_view(f->scr, &id);
        comp_begin(m->comp, NULL);
        if (snap) {
            comp_blit(m->comp, snap, 0, 0, snap->rows, snap->cols);
            comp_bind_screen(m->comp, f->scr, id, snap);
            want.cursor_row = snap->cursor_row;
            want.cursor_col = snap->cursor_col;
            want.cursor_visible = snap->modes.cursor_visible;
        }
        if (mux_present_plain(m, &want) != 0) m->output_failed = true;
    }
    backmux_console_leave_inline();
    comp_invalidate(m->comp);
    m->assumed = false;
    m->dirty = true;
}

/* Whether the screen is the compositor's for good: backmux shell, or more
 * than one pane. Only then do the bar and the name bars show. Why: with one
 * program and chat up for a moment, a row taken and given back would make
 * the program redraw twice for nothing. */
bool mux_decorated(const struct mux *m) {
    return m->resident || mux_pane_here(m) > 1;
}

bool mux_bar_on(const struct mux *m) {
    return g_bar && mux_decorated(m) && m->trows > 3;
}

bool mux_info_on(const struct mux *m) {
    return g_info && mux_decorated(m);
}

void mux_relayout(struct mux *m) {
    /* An inline terminal still shows the person's lines above the launch,
     * which no pane holds: once a second pane splits the screen it is all
     * ours - on the alternate screen, so leaving gives theirs back. */
    if (m->assumed && mux_pane_here(m) > 1 && !m->dry) mux_go_alt(m);
    mux_base_refresh(m);
    m->arows = m->trows - (mux_bar_on(m) ? 1 : 0);
    if (m->chat && !m->dry) chat_terminal_resized(m->chat, m->arows, m->tcols); /* chat stays clear of the bar */
    if (!m->dry) mux_view_size_fit(m);
    int rows = m->arows, cols = m->tcols, cells = mux_view_w(m) * mux_view_h(m);
    for (int i = 0; i < MUX_SLOTS; i++)
        if (m->base[i]) m->base[i]->visible = false;
    mux_base_cells(m, m->cell);
    /* Non-destructive zoom/peek: target pane is resolved from m->base[] (in or
     * off viewport) without altering (m->vx, m->vy, m->vw_want, m->vh_want). */
    if (!m->dry && mux_is_zoomed(m)) {
        const char *zid = bm_zoom_pane_id(m->zoom_peek);
        struct pane *zp = NULL;
        for (int i = 0; i < MUX_SLOTS && !zp; i++)
            if (m->base[i] && zid[0] && !strcmp(m->base[i]->id, zid)) zp = m->base[i];
        if (!zp || mux_pane_total(m) <= 1) {
            bm_zoom_exit(m->zoom_peek, NULL, 0);
        } else {
            m->active = zp;
            for (int c = 0; c < cells; c++) m->cell[c] = zp;
        }
    }
    if (cols < 3 || rows < 3) /* too small to split: the active pane alone */
        for (int c = 0; c < cells; c++) m->cell[c] = m->active ? m->active : m->cell[0];
    mux_band_lay_out(m, rows, cols);
    mux_place_parts(m);
    m->dirty = true;
    if (!m->dry) m->advertise = true;
}

void mux_place_parts(struct mux *m) {
    int rows = m->arows, cols = m->tcols;
    /* A name bar sits on the line above its pane: the split line, or - at
     * the top of the screen - the pane's own first row, which Info takes. */
    bool info = mux_info_on(m);
    for (int i = 0; i < m->nparts; i++) {
        struct pane *p = m->part[i].pane;
        if (!p) continue;
        bool seen = false;
        for (int j = 0; j < i; j++) if (m->part[j].pane == p) seen = true;
        if (seen) continue;
        int r0 = m->part[i].r0, r1 = m->part[i].r1, c0 = m->part[i].c0, c1 = m->part[i].c1;
        if (cols < 3 || rows < 3) r0 = 0, r1 = rows, c0 = 0, c1 = cols;
        p->brow = r0 > 0 ? r0 - 1 : 0;
        if (info && r0 == 0 && r1 - r0 > 1) r0++;
        bool first_size = p->rows <= 0 || p->cols <= 0;
        p->visible = true;
        p->row = r0, p->col = c0;
        p->rows = r1 - r0, p->cols = c1 - c0; /* its program is told when the screen is next drawn (mux_panes_fit) */
        if (first_size && !m->dry) mux_scroll_cache_prewarm(m, p);
    }
}

/* Tells each pane in view the size it has now, if that is not the size its
 * program has. Hidden panes keep their size until they return. */
void mux_panes_fit(struct mux *m) {
    const char *zmp = bm_zoom_motion_pane_id(m->zoom_motion);
    if (zmp[0] && !bm_zoom_motion_active(m->zoom_motion)) {
        for (int i = 0; i < MUX_SLOTS; i++) {
            struct pane *zp = m->base[i];
            if (!zp || strcmp(zp->id, zmp)) continue;
            uint16_t fc = 0, fr = 0;
            uint16_t cc = zp->committed_cols, cr = zp->committed_rows;
            if (!cc || !cr) {
                int sr = 0, sc = 0;
                backmux_screen_size(zp->scr, &sr, &sc);
                cr = (uint16_t)sr;
                cc = (uint16_t)sc;
            }
            if (bm_zoom_motion_take_settled_fit(m->zoom_motion, cc, cr, &fc, &fr) && zp->visible)
                mux_pane_fit_in(m, zp, zp->rows, zp->cols);
            break;
        }
    }
    for (int i = 0; i < MUX_SLOTS; i++) {
        struct pane *p = m->base[i];
        if (p && p->visible) mux_pane_fit_in(m, p, p->rows, p->cols);
    }
}

/* On a zone handoff, the destination already knows each visible pane's
 * rectangle. Opening at terminal size first would cause two resizes. */
void mux_open_size(const struct mux *m, const char *id, int *rows, int *cols) {
    *rows = m->arows;
    *cols = m->tcols;
    for (int i = 0; i < MUX_SLOTS; i++) {
        const struct pane *p = m->base[i];
        if (!p || strcmp(p->id, id)) continue;
        if (p->rows > 0 && p->cols > 0) {
            *rows = p->rows;
            *cols = p->cols;
        }
        break;
    }
}

/* ---- focus ---------------------------------------------------------------- */

/* Chat talks to the agent you are in; any other pane is an app - the one
 * Assist asks about. */
static void focus_told(struct mux *m, struct pane *to) {
    if (!m->chat || !to) return;
    if (to->agent[0]) chat_show_call(m->chat, to->id, to->name);
    else {
        m->app = to;
        chat_set_screen(m->chat, to->scr, to->name);
    }
}

/* Put the view's top-left quad at (nx, ny), sliding there. */
/* The view's top-left place to (nx, ny), or as close as the zone allows. */
void mux_view_to(struct mux *m, int nx, int ny) {
    mux_view_clamp(m, &nx, &ny);
    if (nx != m->vx || ny != m->vy) mux_slide_begin(m, nx, ny);
    m->vx = nx, m->vy = ny;
    mux_motion_load(m);
    mux_relayout(m);
}

/* Make p the active pane; the view follows when it is off screen, to the
 * window its home is in. */
void mux_set_focus(struct mux *m, struct pane *p) {
    if (!p || mux_base_slot(m, p) < 0) return;
    if (mux_is_zoomed(m) && p->id[0] && strcmp(bm_zoom_pane_id(m->zoom_peek), p->id) != 0)
        bm_zoom_follow(m->zoom_peek, p->id);
    bool moved = m->active != p;
    if (moved) mux_image_done(m, true);
    if (moved) focus_told(m, p);
    m->active = p;
    mux_base_refresh(m);
    struct pane *base[MUX_VIEW_CELLS];
    mux_base_cells(m, base);
    if (!mux_cells_have(m, base, p)) {
        int s = mux_base_slot(m, p);
        if (s >= 0) {
            int x = s % MUX_MAP, y = s / MUX_MAP;
            mux_view_to(m, mux_view_w(m) == 1 ? x : x & ~1, mux_view_h(m) == 1 ? y : y & ~1);
        }
    } else {
        mux_relayout(m);
        if (moved) {
            mux_chat_avoid(m, p, false); /* the pane in focus is the one being used: chat out of its way */
            mux_floats_on_pane_focus(m, p);
        }
    }
    m->dirty = true;
    m->advertise = true;
}

/* Bring a place into view, moving the view the fewest quads. Why not to
 * its window: after a pane is added or moved, the pane you came from should
 * stay in sight. A place in another zone: the view goes to its window. */
void mux_view_show(struct mux *m, int slot) {
    if (slot < 0) return;
    int x = slot % MUX_MAP, y = slot / MUX_MAP, nx = m->vx, ny = m->vy, farx = mux_view_w(m) - 1, fary = mux_view_h(m) - 1;
    if (mux_slot_rank(slot) / 36 != mux_view_zone(m)) {
        mux_view_to(m, x & ~1, y & ~1);
        return;
    }
    if (x < nx) nx = x;
    if (x > nx + farx) nx = x - farx;
    if (y < ny) ny = y;
    if (y > ny + fary) ny = y - fary;
    mux_view_to(m, nx, ny);
}

/* The view onto window w (0-8) of the zone it is in, or onto window w
 * (zone * 9 + window) of any zone. */
void mux_align(struct mux *m, int w) {
    mux_align_window(m, mux_view_zone(m) * 9 + w);
}

void mux_align_window(struct mux *m, int w) {
    int zone = w / 9;
    w %= 9;
    mux_view_to(m, (zone % 3) * MUX_ZONE + (w % 3) * 2, (zone / 3) * MUX_ZONE + (w / 3) * 2);
}

/* Restore the zone's last window. A first visit inherits the current
 * window, including its offset. Fit once before laying out processes. */
void mux_go_zone(struct mux *m, int zone) {
    if (zone < 0 || zone >= MUX_ZONES) return;
    if (zone != mux_view_zone(m)) mux_remember_window(m);
    struct bm_zone_window w = bm_zone_window(m->windows, zone);
    int x = m->vx % MUX_ZONE, y = m->vy % MUX_ZONE;
    if (w.width) {
        x = w.x, y = w.y;
        m->vw_want = w.width, m->vh_want = w.height;
        m->grid = w.grid;
        mux_view_size_fit(m);
    }
    mux_view_to(m, zone % 3 * MUX_ZONE + x, zone / 3 * MUX_ZONE + y);
    mux_focus_in_view(m);
}

/* After panes left or the view changed: lay out again, and keep a pane in
 * focus - the active one, wherever it is now, or the first in view. */
void mux_settle(struct mux *m) {
    mux_relayout(m);
    if (m->active && mux_base_slot(m, m->active) < 0) m->active = NULL;
    if (!m->active)
        for (int c = 0; c < mux_view_w(m) * mux_view_h(m) && !m->active; c++) m->active = m->cell[c];
    /* nothing in view: the first pane anywhere, and the view goes to it -
     * never into a zone that another terminal shows (mux_share.h) */
    for (int r = 0; r < MUX_SLOTS && !m->active; r++)
        if (!mux_share_zone_taken(m, r / 36)) m->active = m->base[mux_rank_slot(r)];
    bool app_here = m->app && mux_base_slot(m, m->app) >= 0;
    if (!app_here) m->app = m->active && !m->active->agent[0] ? m->active : NULL;
    if (m->active) mux_set_focus(m, m->active);
    if (m->chat) {
        struct pane *a = m->app ? m->app : m->active;
        chat_set_screen(m->chat, a ? a->scr : NULL, a ? a->name : NULL);
    }
    m->dirty = true;
}

/* After a pane was sent away (swap, move): the view stays where it is - sending
 * a pane away is not going after it - so focus stays in view: on the active
 * pane if it is still here, else the first pane in view. */
void mux_focus_in_view(struct mux *m) {
    struct pane *base[MUX_VIEW_CELLS];
    mux_base_cells(m, base);
    if (mux_cells_have(m, base, m->active)) return;
    for (int c = 0; c < mux_view_w(m) * mux_view_h(m); c++) {
        if (base[c]) {
            focus_told(m, base[c]);
            m->active = base[c];
            if (mux_is_zoomed(m) && base[c]->id[0]) {
                bm_zoom_follow(m->zoom_peek, base[c]->id);
            }
            mux_relayout(m);
            return;
        }
    }
}

/* A pane at the free place slot, made the active pane. */
int mux_add_pane_at(struct mux *m, struct pane *p, int slot) {
    if (slot < 0 || slot >= MUX_SLOTS || m->base[slot]) return -1;
    mux_base_put(m, p, slot);
    mux_relayout(m);
    mux_view_show(m, slot); /* the fewest quads: what it landed beside stays in sight */
    focus_told(m, p);
    m->active = NULL;
    mux_set_focus(m, p);
    mux_relayout(m);
    return 0;
}

/* A new pane where a new pane goes (mux_new_place), made the active
 * pane, with the view on its window. With the zone in view full, the next
 * zone by number that no other terminal holds and that has a free quad:
 * the view goes there. Why: opening is better than refusing, and the
 * person asked for a terminal, so they go to it (the person's design,
 * 2026-12-09). */
int mux_add_pane(struct mux *m, struct pane *p) {
    int zone = mux_view_zone(m), to = mux_new_place(m, zone);
    for (int k = 1; to < 0 && k < MUX_ZONES; k++)
        if (!mux_share_zone_taken(m, (zone + k) % MUX_ZONES)) to = mux_new_place(m, (zone + k) % MUX_ZONES);
    if (mux_add_pane_at(m, p, to) != 0) return -1;
    mux_view_to(m, to % MUX_MAP & ~1, to / MUX_MAP & ~1);
    return 0;
}

/* The pane drawn at a screen cell (its name bar too, while Info is on). */
struct pane *mux_pane_at(const struct mux *m, int row, int col) {
    for (int c = 0; c < mux_view_w(m) * mux_view_h(m); c++) {
        struct pane *p = m->cell[c];
        if (!p) continue;
        int top = mux_info_on(m) ? p->brow : p->row;
        if (row >= top && row < p->row + p->rows && col >= p->col && col < p->col + p->cols) return p;
    }
    return NULL;
}
