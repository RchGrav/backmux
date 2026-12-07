/* console/mux_layout.c - the screen over the map.
 *
 * The screen is a view of 2 by 2 quads that moves one quad at a time,
 * which is half a window: on one window, between two side by side or one
 * above the other, or where four meet. It never leaves its zone. Why half
 * steps: the neighbor across a window's edge is then never more than half
 * a screen away, and moving keeps what was beside you in view. Why one
 * zone: a zone is a set of windows of its own; a view across two would mix
 * them.
 *
 * The screen is four cells, each owned by the pane that holds that quad
 * (mux_shape.c), or by nobody: a quad of an empty window. A cell nobody
 * owns stays empty and says so (mux_draw.c). Why not give it to the pane
 * beside it: the screen would look the same one quad on, and moving over
 * an empty part of a zone would seem to do nothing. A pane is drawn over
 * the cells it has, so one that reaches past the view is fitted to the
 * part in view. */
#include "mux.h"
#include "mux_share.h"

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
    return m->arr == ARR_PACK ? m->shown[qy * MUX_MAP + qx] : mux_place_owner(m, m->shown, qx, qy);
}


/* The pane drawn on each quarter of the screen (top-left, top-right,
 * bottom-left, bottom-right). With the screen half way into an empty
 * window, a quarter over it goes to the pane beside it on screen, as a
 * free quad goes to its neighbour within a window: across the line into
 * the empty window first (above or below it when the screen is half a
 * window down or up, beside it when half a window across), then the other
 * way, then diagonally. Not with Quadrants, where each quad is its own.
 * Returns how many quarters went to a pane beside them. */
int mux_base_cells(const struct mux *m, struct pane *cell[4]) {
    struct pane *own[4];
    int given = 0;
    for (int c = 0; c < 4; c++) own[c] = cell[c] = mux_view_place(m, m->vx + c % 2, m->vy + c / 2);
    if (m->arr == ARR_PACK) return 0;
    bool across = (m->vx & 1) && !(m->vy & 1); /* the line into the empty window is upright */
    for (int c = 0; c < 4; c++) {
        if (own[c]) continue;
        struct pane *above_below = own[c ^ 2], *beside = own[c ^ 1];
        cell[c] = across ? (beside ? beside : above_below) : (above_below ? above_below : beside);
        if (!cell[c]) cell[c] = own[c ^ 3];
        given += cell[c] != NULL;
    }
    return given;
}

/* Whether a click on window w's H or V (zone * 9 + window) changes the
 * screen. It does when the setting decides how the window is divided: a
 * free quad of the window has a pane beside it and a pane above or below
 * it, which is two panes on a diagonal, or three. Never with Quadrants,
 * where each quad is its own. Why ask: the [|] or [-] shows only where a
 * click on it does something. */
bool mux_window_hv_matters(const struct mux *m, int w) {
    if (m->arr == ARR_PACK || w < 0 || w >= MUX_WINDOWS) return false;
    for (int q = 0; q < 4; q++) {
        int s = mux_rank_slot(w * 4 + q), x = s % MUX_MAP, y = s / MUX_MAP;
        if (!m->shown[s] && m->shown[y * MUX_MAP + (x ^ 1)] && m->shown[(y ^ 1) * MUX_MAP + x]) return true;
    }
    return false;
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
        struct backmux_snapshot snap;
        comp_begin(m->comp, NULL);
        if (backmux_screen_snapshot(f->scr, &snap) == 0) {
            comp_blit(m->comp, &snap, 0, 0, snap.rows, snap.cols);
            want.cursor_row = snap.cursor_row;
            want.cursor_col = snap.cursor_col;
            want.cursor_visible = snap.modes.cursor_visible;
            backmux_snapshot_free(&snap);
        }
        char *buf = NULL;
        size_t len = 0, cap = 0;
        if (comp_flush(m->comp, &want, &buf, &len, &cap) == 0 && len) (void)backmux_write_all(STDOUT_FILENO, buf, len);
        free(buf);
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

/* Where the screen's two lines are: the column between left and right and
 * the row between top and bottom, each in the middle unless dragged
 * (mux_adjust.c). One row for both columns: a pane across the top or the
 * bottom needs its edge straight. */
static void view_lines(const struct mux *m, int rows, int cols, int *x, int *yl, int *yr) {
    *x = (cols - 1) / 2;
    *yl = (rows - 1) / 2;
    mux_adjust_lines(m, rows, cols, x, yl);
    *yr = *yl;
    if (*x < 1) *x = 1;
    if (*x > cols - 2) *x = cols - 2;
    if (*yl < 1) *yl = 1;
    if (*yl > rows - 2) *yl = rows - 2;
    if (*yr < 1) *yr = 1;
    if (*yr > rows - 2) *yr = rows - 2;
}

void mux_relayout(struct mux *m) {
    /* An inline terminal still shows the person's lines above the launch,
     * which no pane holds: once a second pane splits the screen it is all
     * ours - on the alternate screen, so leaving gives theirs back. */
    if (m->assumed && mux_pane_here(m) > 1 && !m->dry) mux_go_alt(m);
    mux_view_compute(m);
    m->arows = m->trows - (mux_bar_on(m) ? 1 : 0);
    if (m->chat && !m->dry) chat_terminal_resized(m->chat, m->arows, m->tcols); /* chat stays clear of the bar */
    int rows = m->arows, cols = m->tcols;
    for (int i = 0; i < MUX_SLOTS; i++)
        if (m->base[i]) m->base[i]->visible = false;
    mux_base_cells(m, m->cell);
    if (!m->dry) mux_adjust_keep(m);
    /* Zoom: the active pane has the whole screen, or, when it is not in
     * view, the first pane that is. Only Ctrl-Space z and the bar's Zoom
     * turn zoom off, so it follows the selection from pane to pane; with
     * one pane left there is nothing to zoom from. A temporary zoom ends
     * sooner: on moving (mux_zoom_end_temporary). */
    if (m->zoom && mux_pane_total(m) <= 1) m->zoom = m->zoom_temp = false;
    if (m->zoom) {
        struct pane *zp = NULL;
        for (int c = 0; c < 4 && !zp; c++)
            if (m->active && m->cell[c] == m->active) zp = m->active;
        for (int c = 0; c < 4 && !zp; c++) zp = m->cell[c];
        for (int c = 0; c < 4 && zp; c++) m->cell[c] = zp;
    }
    if (cols < 3 || rows < 3) /* too small to split: the active pane alone */
        for (int c = 0; c < 4; c++) m->cell[c] = m->active ? m->active : m->cell[0];
    int x, yl, yr;
    view_lines(m, rows, cols, &x, &yl, &yr);
    m->gx = x, m->gyl = yl, m->gyr = yr;
    /* A name bar sits on the line above its pane: the split line, or - at
     * the top of the screen - the pane's own first row, which Info takes. */
    bool info = mux_info_on(m);
    for (int c = 0; c < 4; c++) {
        struct pane *p = m->cell[c];
        if (!p || p->visible) continue;
        bool tl = m->cell[0] == p, tr = m->cell[1] == p, bl = m->cell[2] == p, br = m->cell[3] == p;
        bool left = tl || bl, right = tr || br, top = tl || tr, bottom = bl || br;
        int split = left ? yl : yr;
        int r0 = top ? 0 : split + 1, r1 = bottom ? rows : split;
        int c0 = left ? 0 : x + 1, c1 = right ? cols : x;
        if (cols < 3 || rows < 3) r0 = 0, r1 = rows, c0 = 0, c1 = cols;
        p->brow = r0 > 0 ? r0 - 1 : 0;
        if (info && r0 == 0 && r1 - r0 > 1) r0++;
        p->visible = true;
        p->row = r0, p->col = c0;
        p->rows = r1 - r0, p->cols = c1 - c0; /* its program is told when the screen is next drawn (mux_panes_fit) */
    }
    m->dirty = true;
    if (!m->dry) m->advertise = true;
}

/* Tells each pane in view the size it has now, if that is not the size its
 * program has. Called when the screen is drawn at rest, not from
 * mux_relayout. Why: one key can lay the screen out more than once, and
 * the view passes other layouts on its way; a pane that ends at the size
 * it began with was never resized, so its program does not redraw and its
 * recording holds no shrink and regrow. */
void mux_panes_fit(struct mux *m) {
    for (int i = 0; i < MUX_SLOTS; i++) {
        struct pane *p = m->base[i];
        int rows, cols;
        if (!p || !p->visible) continue;
        backmux_screen_size(p->scr, &rows, &cols);
        if (rows != p->rows || cols != p->cols) mux_pane_resize(p, p->rows, p->cols);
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

/* A view's top-left quad, kept on the map and inside the zone that quad
 * is in: one quad short of the zone's right and bottom edges. */
void mux_view_clamp(int *vx, int *vy) {
    int *v[2] = {vx, vy};
    for (int k = 0; k < 2; k++) {
        if (*v[k] < 0) *v[k] = 0;
        if (*v[k] > MUX_MAP - 1) *v[k] = MUX_MAP - 1;
        int edge = *v[k] / MUX_ZONE * MUX_ZONE;
        if (*v[k] > edge + MUX_VIEW_MAX) *v[k] = edge + MUX_VIEW_MAX;
    }
}

/* A temporary zoom ends: the active pane changed, or the view moved. */
void mux_zoom_end_temporary(struct mux *m) {
    if (!m->zoom_temp) return;
    m->zoom = m->zoom_temp = false;
    m->dirty = true;
}

/* Put the view's top-left quad at (nx, ny), sliding there. */
static void view_to(struct mux *m, int nx, int ny) {
    mux_view_clamp(&nx, &ny);
    if (nx != m->vx || ny != m->vy) {
        mux_zoom_end_temporary(m);
        mux_slide_begin(m, nx, ny);
    }
    m->vx = nx, m->vy = ny;
    mux_relayout(m);
}

/* Make p the active pane; the view follows when it is off screen, to the
 * window its home is in. */
void mux_set_focus(struct mux *m, struct pane *p) {
    if (!p || mux_base_slot(m, p) < 0) return;
    if (m->active != p) {
        focus_told(m, p);
        if (m->active) mux_zoom_end_temporary(m);
    }
    m->active = p;
    mux_view_compute(m);
    struct pane *base[4];
    mux_base_cells(m, base);
    bool in_view = base[0] == p || base[1] == p || base[2] == p || base[3] == p;
    if (!in_view) {
        int s = mux_shown_slot(m, p);
        if (s >= 0) view_to(m, (s % MUX_MAP) & ~1, (s / MUX_MAP) & ~1);
    } else {
        mux_relayout(m);
    }
    m->dirty = true;
    m->advertise = true;
}

/* Bring a place into view, moving the view the fewest quads. Why not to
 * its window: after a pane is added or moved, the pane you came from should
 * stay in sight. A place in another zone: the view goes to its window. */
void mux_view_show(struct mux *m, int slot) {
    if (slot < 0) return;
    int x = slot % MUX_MAP, y = slot / MUX_MAP, nx = m->vx, ny = m->vy;
    if (mux_slot_rank(slot) / 36 != mux_view_zone(m)) {
        view_to(m, x & ~1, y & ~1);
        return;
    }
    if (x < nx) nx = x;
    if (x > nx + 1) nx = x - 1;
    if (y < ny) ny = y;
    if (y > ny + 1) ny = y - 1;
    view_to(m, nx, ny);
}

/* The view onto window w (0-8) of the zone it is in, or onto window w
 * (zone * 9 + window) of any zone. */
void mux_align(struct mux *m, int w) {
    mux_align_window(m, mux_view_zone(m) * 9 + w);
}

void mux_align_window(struct mux *m, int w) {
    int zone = w / 9;
    w %= 9;
    view_to(m, (zone % 3) * MUX_ZONE + (w % 3) * 2, (zone / 3) * MUX_ZONE + (w / 3) * 2);
}

/* Zone z (0-8): the view goes to its lowest-numbered window with a pane,
 * and that window's first pane becomes the active one. An empty zone gets a
 * new terminal in window 1. Why: the screen always shows a pane, and a
 * person who picks an empty zone means to work there. */
void mux_go_zone(struct mux *m, int zone) {
    if (zone < 0 || zone >= MUX_ZONES) return;
    for (int r = zone * 36; r < zone * 36 + 36; r++) {
        int s = mux_rank_slot(r);
        if (!m->base[s]) continue;
        view_to(m, s % MUX_MAP & ~1, s / MUX_MAP & ~1);
        mux_focus_in_view(m);
        return;
    }
    int vx = m->vx, vy = m->vy, s = mux_rank_slot(zone * 36);
    mux_zoom_end_temporary(m);
    m->vx = s % MUX_MAP, m->vy = s / MUX_MAP; /* where the new terminal goes */
    mux_new_terminal(m, -1);
    for (int r = zone * 36; r < zone * 36 + 36; r++)
        if (m->base[mux_rank_slot(r)]) return;
    m->vx = vx, m->vy = vy; /* it did not start: back where it was */
    mux_relayout(m);
}

/* After panes left or the view changed: lay out again, and keep a pane in
 * focus - the active one, wherever it is now, or the first in view. */
void mux_settle(struct mux *m) {
    mux_relayout(m);
    if (m->active && mux_base_slot(m, m->active) < 0) m->active = NULL;
    if (!m->active)
        for (int c = 0; c < 4 && !m->active; c++) m->active = m->cell[c];
    /* nothing in view: the first pane anywhere, and the view goes to it -
     * never into a zone that another workspace shows (mux_share.h) */
    for (int r = 0; r < MUX_SLOTS && !m->active; r++)
        if (!mux_share_zone_taken(m, r / 36)) m->active = m->shown[mux_rank_slot(r)];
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
    struct pane *base[4];
    mux_base_cells(m, base);
    if (m->active && (base[0] == m->active || base[1] == m->active || base[2] == m->active || base[3] == m->active)) return;
    for (int c = 0; c < 4; c++)
        if (base[c]) {
            focus_told(m, base[c]);
            m->active = base[c];
            mux_relayout(m);
            return;
        }
}

/* A pane at the free place slot, made the active pane. */
int mux_add_pane_at(struct mux *m, struct pane *p, int slot) {
    if (slot < 0 || slot >= MUX_SLOTS || m->base[slot]) return -1;
    mux_base_put(m, p, slot);
    mux_relayout(m);
    mux_view_show(m, slot); /* the fewest quads: what it landed beside stays in sight */
    focus_told(m, p);
    mux_zoom_end_temporary(m);
    m->active = NULL;
    mux_set_focus(m, p);
    mux_relayout(m);
    return 0;
}

/* A new pane where a new terminal goes in the zone in view (mux_new_place),
 * made the active pane, with the view on its window. Landing in a quad of a
 * window with other panes, it is zoomed until the person moves on (a
 * temporary zoom). Why: a new terminal is always seen full screen first. */
int mux_add_pane(struct mux *m, struct pane *p) {
    int to = mux_new_place(m, mux_view_zone(m));
    if (mux_add_pane_at(m, p, to) != 0) return -1;
    view_to(m, to % MUX_MAP & ~1, to / MUX_MAP & ~1);
    if (!m->zoom && mux_window_residents(m->base, mux_slot_window(to)) > 1) {
        m->zoom = m->zoom_temp = true;
        mux_relayout(m);
    }
    return 0;
}

/* The pane drawn at a screen cell (its name bar too, while Info is on). */
struct pane *mux_pane_at(const struct mux *m, int row, int col) {
    for (int c = 0; c < 4; c++) {
        struct pane *p = m->cell[c];
        if (!p) continue;
        int top = mux_info_on(m) ? p->brow : p->row;
        if (row >= top && row < p->row + p->rows && col >= p->col && col < p->col + p->cols) return p;
    }
    return NULL;
}
