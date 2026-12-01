/* console/mux_layout.c - the screen over the map of places.
 *
 * The screen is a view of 2 by 2 places that moves over the map one place
 * at a time, which is half a window: on one window, between two side by
 * side or one above the other, or where four meet. Why half steps: the
 * neighbor across a window's edge is then never more than half a screen
 * away, and moving keeps what was beside you in view.
 *
 * The screen is four cells, each owned by the pane whose rectangle covers
 * that place (mux_shape.c), or by nobody. Cells nobody owns are spare, and
 * go to the panes beside them: first to a pane that can grow taller, then
 * to one that can grow wider (docs/map-spec.md, section 4). A pane is drawn
 * whole over the cells it has, so one that reaches in from the next window
 * is fitted to the part in view. */
#include "mux.h"

static int pct_or_half(int pct) {
    return pct ? pct : 50;
}

/* The window (0-8, in its zone) and the zone (0-8) the view's top-left
 * place is in. */
int mux_view_window(const struct mux *m) {
    return ((m->vy % MUX_ZONE) / 2) * 3 + (m->vx % MUX_ZONE) / 2;
}

int mux_view_zone(const struct mux *m) {
    return (m->vy / MUX_ZONE) * 3 + m->vx / MUX_ZONE;
}

bool mux_view_aligned(const struct mux *m) {
    return !(m->vx & 1) && !(m->vy & 1);
}

int mux_window_key(int w) {
    return w + 1;
}

/* The pane holding the place (qx, qy), as the view shows the map. */
static struct pane *quad_owner(const struct mux *m, int qx, int qy) {
    return mux_place_owner(m->shown, qx, qy);
}

/* Spare cells go to the panes beside them: a pane one cell high takes the
 * cells above or below it when all of them are spare (taller), then a pane
 * one cell wide takes the cells beside it the same way (wider). No two
 * panes want the same cell in one pass: in a 2 by 2 view a cell has one
 * neighbor above or below and one beside. */
static void share_spare(struct pane *cell[4]) {
    for (int k = 0, pass = g_wide; k < 2; k++, pass = !pass) { /* 0 taller, 1 wider: the preferred way first */
        struct pane *seen[4];
        int ns = 0;
        for (int c = 0; c < 4; c++) {
            struct pane *p = cell[c];
            bool dup = !p;
            for (int k = 0; k < ns; k++) dup = dup || seen[k] == p;
            if (dup) continue;
            seen[ns++] = p;
            bool row[2] = {cell[0] == p || cell[1] == p, cell[2] == p || cell[3] == p};
            bool col[2] = {cell[0] == p || cell[2] == p, cell[1] == p || cell[3] == p};
            if (pass == 0 && row[0] != row[1]) {
                int other = row[0] ? 1 : 0;
                bool ok = true;
                for (int x = 0; x < 2; x++) ok = ok && !(col[x] && cell[other * 2 + x]);
                for (int x = 0; x < 2 && ok; x++)
                    if (col[x]) cell[other * 2 + x] = p;
            } else if (pass == 1 && col[0] != col[1]) {
                int other = col[0] ? 1 : 0;
                bool ok = true;
                for (int y = 0; y < 2; y++) ok = ok && !(row[y] && cell[y * 2 + other]);
                for (int y = 0; y < 2 && ok; y++)
                    if (row[y]) cell[y * 2 + other] = p;
            }
        }
    }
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
    return m->resident || mux_pane_total(m) > 1;
}

bool mux_bar_on(const struct mux *m) {
    return g_bar && mux_decorated(m) && m->trows > 3;
}

bool mux_info_on(const struct mux *m) {
    return g_info && mux_decorated(m);
}

/* Where the screen's two lines are: the column between left and right and
 * the row between top and bottom, in the middle unless resize mode moved
 * them. One row for both columns: a pane across the top or the bottom
 * needs its edge straight. */
static void view_lines(const struct mux *m, int rows, int cols, int *x, int *yl, int *yr) {
    int cp = pct_or_half(m->colpct), rp = pct_or_half(m->rowpct);
    *x = (cols - 1) * cp / 100;
    *yl = (rows - 1) * rp / 100;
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
    if (m->assumed && mux_pane_total(m) > 1) mux_go_alt(m);
    mux_view_compute(m);
    m->arows = m->trows - (mux_bar_on(m) ? 1 : 0);
    if (m->chat) chat_terminal_resized(m->chat, m->arows, m->tcols); /* chat stays clear of the bar */
    int rows = m->arows, cols = m->tcols;
    for (int i = 0; i < MUX_SLOTS; i++)
        if (m->base[i]) m->base[i]->visible = false;
    for (int c = 0; c < 4; c++) m->cell[c] = m->arr == ARR_PACK ? m->shown[(m->vy + c / 2) * MUX_MAP + m->vx + c % 2]
                                                               : quad_owner(m, m->vx + c % 2, m->vy + c / 2);
    if (m->arr != ARR_PACK) share_spare(m->cell);
    if (m->full && mux_base_slot(m, m->full) >= 0 && m->full == m->active)
        for (int c = 0; c < 4; c++) m->cell[c] = m->full;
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
        if (p->rows != r1 - r0 || p->cols != c1 - c0) {
            p->rows = r1 - r0, p->cols = c1 - c0;
            mux_pane_resize(p, p->rows, p->cols);
        }
    }
    m->dirty = true;
    m->advertise = true;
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

/* Put the view's top-left place at (nx, ny), sliding there. */
static void view_to(struct mux *m, int nx, int ny) {
    if (nx < 0) nx = 0;
    if (ny < 0) ny = 0;
    if (nx > MUX_VIEW_MAX) nx = MUX_VIEW_MAX;
    if (ny > MUX_VIEW_MAX) ny = MUX_VIEW_MAX;
    if (nx != m->vx || ny != m->vy) mux_slide_begin(m, nx, ny);
    m->vx = nx, m->vy = ny;
    mux_relayout(m);
}

/* Make p the active pane; the view follows when it is off screen, to the
 * window its home is in. */
void mux_set_focus(struct mux *m, struct pane *p) {
    if (!p || mux_base_slot(m, p) < 0) return;
    if (m->active != p) focus_told(m, p);
    m->active = p;
    m->roam = false;
    if (!p->visible) {
        int s = mux_shown_slot(m, p);
        if (s >= 0) view_to(m, (s % MUX_MAP) & ~1, (s / MUX_MAP) & ~1);
    }
    m->dirty = true;
    m->advertise = true;
}

/* Bring a place into view, moving the view the fewest places. Why not to
 * its window: after a split or a move the pane you came from should stay
 * in sight. */
void mux_view_show(struct mux *m, int slot) {
    if (slot < 0) return;
    int x = slot % MUX_MAP, y = slot / MUX_MAP, nx = m->vx, ny = m->vy;
    if (x < nx) nx = x;
    if (x > nx + 1) nx = x - 1;
    if (y < ny) ny = y;
    if (y > ny + 1) ny = y - 1;
    view_to(m, nx, ny);
}

/* The view onto window w (0-8) of the zone it is in. */
void mux_align(struct mux *m, int w) {
    int zone = mux_view_zone(m);
    view_to(m, (zone % 3) * MUX_ZONE + (w % 3) * 2, (zone / 3) * MUX_ZONE + (w / 3) * 2);
}

/* After panes left or the view changed: lay out again, and keep a pane in
 * focus - the active one, wherever it is now, or the first in view. */
void mux_settle(struct mux *m) {
    mux_relayout(m);
    if (m->active && mux_base_slot(m, m->active) < 0) m->active = NULL;
    if (!m->active)
        for (int c = 0; c < 4 && !m->active; c++) m->active = m->cell[c];
    /* nothing in view: the first pane anywhere, and the view goes to it -
     * unless a zone step put the view on empty ground on purpose */
    for (int r = 0; r < MUX_SLOTS && !m->active && !m->roam; r++) m->active = m->shown[mux_rank_slot(r)];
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
    if (m->active && m->active->visible) return;
    for (int c = 0; c < 4; c++)
        if (m->cell[c]) {
            focus_told(m, m->cell[c]);
            m->active = m->cell[c];
            m->roam = false; /* a pane is selected: the view is no longer on empty ground on purpose */
            m->dirty = true;
            return;
        }
}

/* An attach: into the base where the view says, made the active pane. */
int mux_add_pane(struct mux *m, struct pane *p) {
    if (!mux_base_add(m, p)) return -1;
    mux_relayout(m);
    mux_view_show(m, mux_base_slot(m, p)); /* the fewest places: what it landed beside stays in sight */
    focus_told(m, p);
    m->active = NULL;
    mux_set_focus(m, p);
    mux_relayout(m);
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

/* ---- moving between panes and windows --------------------------------------- */

/* The pane on screen next to the active one that way ('A' up, 'B' down, 'C'
 * right, 'D' left), NULL if none. */
struct pane *mux_neighbor(const struct mux *m, char dir) {
    const struct pane *f = m->active;
    if (!f || !f->visible || (m->full && m->full == f)) return NULL;
    struct pane *best = NULL;
    int bestd = INT_MAX;
    for (int c = 0; c < 4; c++) {
        struct pane *p = m->cell[c];
        if (!p || p == f) continue;
        bool rows = p->row < f->row + f->rows && f->row < p->row + p->rows;
        bool cols = p->col < f->col + f->cols && f->col < p->col + p->cols;
        int d = INT_MAX;
        if (dir == 'D' && rows && p->col + p->cols <= f->col) d = f->col - (p->col + p->cols);
        if (dir == 'C' && rows && p->col >= f->col + f->cols) d = p->col - (f->col + f->cols);
        if (dir == 'A' && cols && p->row + p->rows <= f->row) d = f->row - (p->row + p->rows);
        if (dir == 'B' && cols && p->row >= f->row + f->rows) d = p->row - (f->row + f->rows);
        if (d < bestd) bestd = d, best = p;
    }
    return best;
}

/* A pane that would come into view there: not one on screen already. Why:
 * a pane in view reaches into the next window, and counting it slid the
 * view off a plain split when nothing new lay that way. */
static bool incoming(const struct mux *m, int qx, int qy) {
    const struct pane *p = quad_owner(m, qx, qy);
    return p && !p->visible;
}

static bool column_has(const struct mux *m, int qx) {
    return incoming(m, qx, m->vy) || incoming(m, qx, m->vy + 1);
}

static bool row_has(const struct mux *m, int qy) {
    return incoming(m, m->vx, qy) || incoming(m, m->vx + 1, qy);
}

/* Past the edge of the screen: the view moves half a window that way (past
 * quadrants with nothing in them), and the pane that comes into view next
 * to where you were becomes the active one. false at the grid's edge. */
bool mux_shift(struct mux *m, char dir) {
    int nx = m->vx, ny = m->vy;
    bool found = false;
    if (dir == 'C')
        for (nx = m->vx + 1; nx <= MUX_VIEW_MAX && !found; nx++) found = column_has(m, nx + 1);
    else if (dir == 'D')
        for (nx = m->vx - 1; nx >= 0 && !found; nx--) found = column_has(m, nx);
    else if (dir == 'B')
        for (ny = m->vy + 1; ny <= MUX_VIEW_MAX && !found; ny++) found = row_has(m, ny + 1);
    else if (dir == 'A')
        for (ny = m->vy - 1; ny >= 0 && !found; ny--) found = row_has(m, ny);
    if (!found) return false;
    if (dir == 'C') nx--;
    if (dir == 'D') nx++;
    if (dir == 'B') ny--;
    if (dir == 'A') ny++;
    if (dir == 'C' || dir == 'D') ny = m->vy;
    else nx = m->vx;
    int old_mid = m->active ? m->active->row + m->active->rows / 2 : 0;
    int old_cmid = m->active ? m->active->col + m->active->cols / 2 : 0;
    mux_slide_begin(m, nx, ny);
    m->vx = nx, m->vy = ny;
    mux_relayout(m);
    /* the pane on the side that came in, nearest where you were */
    struct pane *best = NULL;
    int bestd = INT_MAX;
    for (int c = 0; c < 4; c++) {
        bool incoming = (dir == 'C' && c % 2 == 1) || (dir == 'D' && c % 2 == 0) || (dir == 'B' && c / 2 == 1) ||
                        (dir == 'A' && c / 2 == 0);
        struct pane *p = m->cell[c];
        if (!incoming || !p) continue;
        int d = dir == 'C' || dir == 'D' ? abs(p->row + p->rows / 2 - old_mid) : abs(p->col + p->cols / 2 - old_cmid);
        if (d < bestd) bestd = d, best = p;
    }
    if (best) mux_set_focus(m, best);
    return true;
}

/* A zone step: the view moves a whole zone that way and lands on the same
 * spot there, whether or not anything is there - arriving on empty ground
 * and opening a terminal is how a new zone is started. The pane in the
 * same spot on the screen becomes the active one; on empty ground none is.
 * false at the map's edge. */
bool mux_zone_step(struct mux *m, char dir) {
    int nx = m->vx + (dir == 'C' ? MUX_ZONE : dir == 'D' ? -MUX_ZONE : 0);
    int ny = m->vy + (dir == 'B' ? MUX_ZONE : dir == 'A' ? -MUX_ZONE : 0);
    if (nx < 0 || ny < 0 || nx > MUX_VIEW_MAX || ny > MUX_VIEW_MAX) return false;
    int was = -1;
    m->full = NULL; /* zoom shows one pane; a zone step goes somewhere else */
    for (int c = 0; c < 4 && was < 0; c++)
        if (m->active && m->cell[c] == m->active) was = c;
    struct pane *prev = m->active ? m->active : m->prev;
    mux_slide_begin(m, nx, ny);
    m->vx = nx, m->vy = ny;
    mux_relayout(m);
    struct pane *to = was >= 0 ? m->cell[was] : NULL;
    /* back from empty ground: the pane you left, when it is in view again */
    if (!to && prev && mux_base_slot(m, prev) >= 0 && prev->visible) to = prev;
    for (int c = 0; c < 4 && !to; c++) to = m->cell[c];
    if (to) mux_set_focus(m, to);
    else {
        m->prev = prev;
        m->active = NULL;
        m->roam = true;
    }
    m->dirty = true;
    return true;
}

/* Move the active pane one place that way, or a whole zone. A pane in the
 * way trades homes with it (mux_base_step). The view follows: by the same
 * zone on a zone move, else the fewest places that keep the pane in view.
 * The move is shown, never jumped: the screen slides when the view moves,
 * and the pane glides when the view stays. false when it cannot move. */
bool mux_move_pane(struct mux *m, char dir, bool zone) {
    struct pane *f = m->active;
    int s = mux_base_slot(m, f);
    if (s < 0) return mux_notice(m, "no pane here to move"), false;
    if (m->sort || m->arr != ARR_BASE) {
        mux_notice(m, "panes move in the base: turn off %s first", m->sort ? "Sort" : m->arr == ARR_SPREAD ? "Spread" : "Pack");
        return false;
    }
    int n = zone ? MUX_ZONE : 1;
    int dx = dir == 'C' ? n : dir == 'D' ? -n : 0, dy = dir == 'B' ? n : dir == 'A' ? -n : 0;
    int bx = s % MUX_MAP + dx, by = s / MUX_MAP + dy;
    if (bx < 0 || by < 0 || bx >= MUX_MAP || by >= MUX_MAP) {
        mux_notice(m, "the map ends there");
        return false;
    }
    int nx = m->vx + (zone ? dx : 0), ny = m->vy + (zone ? dy : 0);
    if (bx < nx) nx = bx;
    if (bx > nx + 1) nx = bx - 1;
    if (by < ny) ny = by;
    if (by > ny + 1) ny = by - 1;
    if (nx < 0) nx = 0;
    if (ny < 0) ny = 0;
    if (nx > MUX_VIEW_MAX) nx = MUX_VIEW_MAX;
    if (ny > MUX_VIEW_MAX) ny = MUX_VIEW_MAX;
    if (m->full == f) m->full = NULL; /* a zoomed pane has no place to be seen moving from */
    if (nx != m->vx || ny != m->vy) mux_slide_begin(m, nx, ny);
    else mux_glide_begin(m, f);
    (void)mux_base_step(m, f, dx, dy);
    m->vx = nx, m->vy = ny;
    mux_relayout(m);
    mux_set_focus(m, f);
    return true;
}

/* The next (step 1) or previous (-1) window that has panes, from w, in the
 * zone the view is in. */
int mux_window_step(const struct mux *m, int w, int step) {
    for (int i = 1; i <= MUX_MAX_WINDOWS; i++) {
        int c = ((w + step * i) % MUX_MAX_WINDOWS + MUX_MAX_WINDOWS) % MUX_MAX_WINDOWS;
        if (mux_window_count(m, c) > 0) return c;
    }
    return w;
}

/* The next pane (step 1) or the one before (-1), in the reading order of
 * addresses across the whole map, round again. */
void mux_cycle(struct mux *m, int step) {
    int s0 = mux_shown_slot(m, m->active);
    int at = s0 >= 0 ? mux_slot_rank(s0) : -1;
    for (int i = 1; i <= MUX_SLOTS; i++) {
        int s = mux_rank_slot(((at + step * i) % MUX_SLOTS + MUX_SLOTS) % MUX_SLOTS);
        if (m->shown[s]) {
            mux_set_focus(m, m->shown[s]);
            mux_relayout(m);
            return;
        }
    }
}

static int clamp_pct(int v) {
    return v < MUX_PCT_MIN ? MUX_PCT_MIN : v > MUX_PCT_MAX ? MUX_PCT_MAX : v;
}

/* Resize: the active pane grows toward a side, or shrinks from it, by
 * moving the screen's line on that side. Returns false when there is no
 * line that way. */
bool mux_resize_toward(struct mux *m, char dir, bool grow) {
    struct pane *f = m->active;
    if (!f || !f->visible || (m->full && m->full == f)) return false;
    int step = grow ? MUX_RESIZE_STEP : -MUX_RESIZE_STEP;
    bool left = f->col == 0, top = f->row == 0 || f->brow == 0, right = f->col + f->cols >= m->tcols,
         bottom = f->row + f->rows >= m->arows;
    if ((dir == 'C' && right) || (dir == 'D' && left) || (dir == 'A' && top) || (dir == 'B' && bottom)) return false;
    /* growing right moves the line on its right rightward; growing left
     * moves the line on its left leftward (shrinking: the other way) */
    if (dir == 'C') m->colpct = clamp_pct(pct_or_half(m->colpct) + step);
    else if (dir == 'D') m->colpct = clamp_pct(pct_or_half(m->colpct) - step);
    else m->rowpct = clamp_pct(pct_or_half(m->rowpct) + (dir == 'B' ? step : -step));
    m->layout_dirty = true;
    mux_relayout(m);
    return true;
}
