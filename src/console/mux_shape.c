/* console/mux_shape.c - the map: where panes live, and the views of it.
 *
 * The map is 3 by 3 zones; a zone is 3 by 3 windows, numbered 1-9 in
 * reading order; a window is 2 by 2 quads, A B over C D (docs/map-spec.md).
 * A quad is a place, m->base[y * MUX_MAP + x]. A pane has one home quad.
 *
 * A window with panes in it is covered whole. A free quad goes to a pane
 * of the same window: to the pane beside it (same row) or the pane above
 * or below it (same column) when only one of those is a home; when both
 * are, the window's setting decides (H: beside, V: above or below); when
 * neither is, to the pane diagonal from it. Every pane then holds a
 * rectangle. Here a pane never reaches into another window: the view gives
 * an empty window's quads to the panes beside it (mux_layout.c), and never
 * across a zone. Why homes and not stored shapes: a split, a pane leaving
 * and a move are then one rule, and a layout is a list of panes and places.
 *
 * Every change to placement goes through here. The views - sort, spread,
 * pack - are computed from the base into m->shown, zone by zone, and never
 * written back. Why: untoggling a view is always the base again, exactly
 * as it was. */
#include "mux.h"

static bool on_map(int x, int y) {
    return x >= 0 && y >= 0 && x < MUX_MAP && y < MUX_MAP;
}

/* The pane whose home is (x, y), NULL when free or off the map. */
static struct pane *home_at(struct pane *const *g, int x, int y) {
    return on_map(x, y) ? g[y * MUX_MAP + x] : NULL;
}

/* ---- addresses ---------------------------------------------------------- */

/* A place's rank in reading order: zone, window, quad. rank / 4 is the
 * window's number on the map (zone * 9 + window). */
int mux_slot_rank(int s) {
    int x = s % MUX_MAP, y = s / MUX_MAP;
    int zone = (y / MUX_ZONE) * 3 + x / MUX_ZONE;
    int win = ((y % MUX_ZONE) / 2) * 3 + (x % MUX_ZONE) / 2;
    return zone * 36 + win * 4 + (y % 2) * 2 + x % 2;
}

int mux_rank_slot(int r) {
    int zone = r / 36, win = (r % 36) / 4, let = r % 4;
    int x = (zone % 3) * MUX_ZONE + (win % 3) * 2 + let % 2;
    int y = (zone / 3) * MUX_ZONE + (win / 3) * 2 + let / 2;
    return y * MUX_MAP + x;
}

int mux_slot_window(int s) {
    return mux_slot_rank(s) / 4;
}

int mux_window_residents(struct pane *const *g, int w) {
    int n = 0;
    for (int q = 0; q < 4 && w >= 0 && w < MUX_WINDOWS; q++) n += g[mux_rank_slot(w * 4 + q)] != NULL;
    return n;
}

/* The pane that holds the place (x, y) of grid g, NULL when its window has
 * no panes (the rule is at the top of this file). */
struct pane *mux_place_owner(const struct mux *m, struct pane *const *g, int x, int y) {
    if (!on_map(x, y)) return NULL;
    struct pane *p = home_at(g, x, y);
    if (p) return p;
    struct pane *beside = home_at(g, x ^ 1, y), *stacked = home_at(g, x, y ^ 1);
    if (beside && stacked) return m->wide[mux_slot_window(y * MUX_MAP + x)] ? beside : stacked;
    if (beside) return beside;
    if (stacked) return stacked;
    return home_at(g, x ^ 1, y ^ 1);
}

/* "32C": zone, window, quad. Only files read by programs use it: layout
 * files and chat/mux.<pid>. People see a quad's label (mux_quad_label). */
void mux_place_address(int s, char out[4]) {
    if (s < 0 || s >= MUX_SLOTS) {
        snprintf(out, 4, "?");
        return;
    }
    int r = mux_slot_rank(s);
    out[0] = (char)('1' + r / 36), out[1] = (char)('1' + (r % 36) / 4), out[2] = "ABCD"[r % 4], out[3] = '\0';
}

int mux_parse_address(const char *w) {
    if (!w || strlen(w) != 3) return -1;
    int zone = w[0] - '1', win = w[1] - '1', let = toupper((unsigned char)w[2]) - 'A';
    if (zone < 0 || zone > 8 || win < 0 || win > 8 || let < 0 || let > 3) return -1;
    return mux_rank_slot(zone * 36 + win * 4 + let);
}

/* "w1B": window 1, quad B, in its zone. */
void mux_quad_label(int s, char out[BACKMUX_LABEL_MAX]) {
    if (s < 0 || s >= MUX_SLOTS) {
        snprintf(out, BACKMUX_LABEL_MAX, "?");
        return;
    }
    int r = mux_slot_rank(s);
    backmux_format_label(out, BACKMUX_LABEL_MAX, 0, 1 + (r % 36) / 4, "ABCD"[r % 4]);
}

int mux_base_slot(const struct mux *m, const struct pane *p) {
    for (int i = 0; p && i < MUX_SLOTS; i++)
        if (m->base[i] == p) return i;
    return -1;
}

int mux_shown_slot(const struct mux *m, const struct pane *p) {
    for (int i = 0; p && i < MUX_SLOTS; i++)
        if (m->shown[i] == p) return i;
    return -1;
}

/* A pane's label, from its home in the base (the same in every view): its
 * window when it is the window's only pane ("w1"), else the window and its
 * quad ("w1A"); with the zone after it ("w1Az3") when zone_too is set and
 * the pane is in another zone than the one in view. */
static void label_of(const struct mux *m, const struct pane *p, bool zone_too, char *out, size_t n) {
    int s = mux_base_slot(m, p);
    if (s < 0) {
        snprintf(out, n, "?");
        return;
    }
    int r = mux_slot_rank(s), zone = r / 36;
    bool alone = mux_window_residents(m->base, mux_slot_window(s)) == 1;
    backmux_format_label(out, n, zone_too && zone != mux_view_zone(m) ? zone + 1 : 0, 1 + (r % 36) / 4,
                         alone ? 0 : "ABCD"[r % 4]);
}

void mux_position_label(const struct mux *m, const struct pane *p, char out[BACKMUX_LABEL_MAX]) {
    label_of(m, p, false, out, BACKMUX_LABEL_MAX);
}

/* The label, with its zone when the pane is not in the zone in view: for
 * the lists that show every pane. */
void mux_pane_where(const struct mux *m, const struct pane *p, char *out, size_t n) {
    label_of(m, p, true, out, n);
}

/* A label as a place (backmux_parse_label): "w2C" is window 2, quad C, of
 * the zone in view, "w2Cz3" of zone 3; "w2" is the home of window 2's only
 * pane, or quad A when the window is empty. -1 when the word is not one,
 * or "w2" names a window with more than one pane. */
int mux_parse_position(const struct mux *m, const char *w) {
    int zone, win;
    char quad;
    if (!backmux_parse_label(w, &zone, &win, &quad)) return -1;
    int first = (zone ? zone - 1 : mux_view_zone(m)) * 36 + (win - 1) * 4;
    if (quad) return mux_rank_slot(first + (quad - 'A'));
    int at = mux_rank_slot(first), count = 0;
    for (int q = 0; q < 4; q++)
        if (m->base[mux_rank_slot(first + q)]) at = mux_rank_slot(first + q), count++;
    return count <= 1 ? at : -1;
}

/* ---- the base ----------------------------------------------------------- */

/* Where a new terminal goes in zone z (0-8): quad A of the lowest-numbered
 * empty window; else quad D of the lowest window whose only pane is at A;
 * else the first free quad, lowest window first. -1 when the zone is full.
 * Why whole windows first: a new terminal gets the whole screen, and a
 * window with a pane anywhere in it is not empty. */
int mux_new_place(const struct mux *m, int zone) {
    if (zone < 0 || zone >= MUX_ZONES) return -1;
    for (int w = zone * 9; w < zone * 9 + 9; w++)
        if (!mux_window_residents(m->base, w)) return mux_rank_slot(w * 4);
    for (int w = zone * 9; w < zone * 9 + 9; w++)
        if (mux_window_residents(m->base, w) == 1 && m->base[mux_rank_slot(w * 4)]) return mux_rank_slot(w * 4 + 3);
    for (int r = zone * 36; r < zone * 36 + 36; r++)
        if (!m->base[mux_rank_slot(r)]) return mux_rank_slot(r);
    return -1;
}

/* The pane at the free place slot. It is new to the layout: it has no
 * saved home to go back to. */
void mux_base_put(struct mux *m, struct pane *p, int slot) {
    if (slot < 0 || slot >= MUX_SLOTS || m->base[slot]) return;
    m->base[slot] = p;
    p->saved = -1;
    m->layout_changed = true;
}

/* A new pane, in the zone in view, where a new terminal goes. */
bool mux_base_add(struct mux *m, struct pane *p) {
    int to = mux_new_place(m, mux_view_zone(m));
    if (to < 0) return false;
    mux_base_put(m, p, to);
    return true;
}

void mux_base_remove(struct mux *m, struct pane *p) {
    int s = mux_base_slot(m, p);
    if (s < 0) return;
    m->base[s] = NULL;
    if (m->copying.pane == p) m->copying.pane = NULL;
    if (m->pn.mag.pane == p) mux_magnifier_cancel(m);
    if (m->pn.drag.pane == p) m->pn.drag.on = false, m->pn.drag.pane = NULL;
    m->layout_changed = true;
}

/* Swap, by places: two panes trade homes, or a pane goes to a free place.
 * Returns NULL, or why not. */
const char *mux_base_send(struct mux *m, struct pane *p, int to) {
    int from = mux_base_slot(m, p);
    if (from < 0 || to < 0 || to >= MUX_SLOTS) return "no such quad";
    if (from == to) return NULL;
    m->base[from] = m->base[to];
    m->base[to] = p;
    m->layout_changed = true;
    return NULL;
}

/* Move a pane (dx, dy) places, inside its zone. A pane in the way trades
 * homes with it. With a saved layout, a pane that was only passed over goes
 * back: when the moving pane leaves the saved home of the pane it has just
 * pushed off it, that pane returns there, and the pane now in the way goes
 * where it came from. Why: saving is what says where things belong, so a
 * pane can be carried across a layout without scrambling it. Only the pane
 * this move pushed counts, and it returns once the pane that pushed it
 * moves on: a pane the person moved away on purpose stays where they put
 * it. Returns NULL, or why not. */
const char *mux_base_step(struct mux *m, struct pane *p, int dx, int dy) {
    int a = mux_base_slot(m, p);
    if (a < 0) return "no such pane";
    int ax = a % MUX_MAP, ay = a / MUX_MAP, bx = ax + dx, by = ay + dy;
    if (!on_map(bx, by)) return "the map ends there"; /* a zone's border is crossed like any other */
    int b = by * MUX_MAP + bx, hole = a;
    struct pane *z = m->base[b], *back = NULL;
    if (m->mover == p && m->displaced && mux_base_slot(m, m->displaced) >= 0 && m->displaced->saved == a) back = m->displaced;
    m->mover = p;
    m->displaced = z && z->saved == b ? z : NULL; /* pushed off its saved home by this step */
    m->base[a] = NULL;
    if (back && back != z) {
        hole = mux_base_slot(m, back);
        m->base[hole] = NULL;
        m->base[a] = back;
    }
    if (z) m->base[hole] = z;
    m->base[b] = p;
    m->layout_changed = true;
    return NULL;
}

/* Move mode's number: the pane goes to window w (0-8) of the zone in view,
 * to its first free quad. NULL, or why not. */
const char *mux_base_to_window(struct mux *m, struct pane *p, int w) {
    int from = mux_base_slot(m, p);
    if (from < 0 || w < 0 || w >= MUX_MAX_WINDOWS) return "no such window";
    int first = mux_view_zone(m) * 36 + w * 4, to = -1;
    for (int let = 0; let < 4; let++) {
        int s = mux_rank_slot(first + let);
        if (m->base[s] == p) return NULL; /* already there */
        if (!m->base[s] && to < 0) to = s;
    }
    if (to < 0) return "that window is full";
    m->base[from] = NULL;
    m->base[to] = p;
    m->layout_changed = true;
    return NULL;
}

/* Two windows (zone * 9 + window) trade everything: panes, quads and H or
 * V. One may be empty: then the other moves there. */
void mux_windows_swap(struct mux *m, int a, int b) {
    if (a == b || a < 0 || b < 0 || a >= MUX_WINDOWS || b >= MUX_WINDOWS) return;
    for (int q = 0; q < 4; q++) {
        int sa = mux_rank_slot(a * 4 + q), sb = mux_rank_slot(b * 4 + q);
        struct pane *t = m->base[sa];
        m->base[sa] = m->base[sb];
        m->base[sb] = t;
    }
    bool w = m->wide[a];
    m->wide[a] = m->wide[b];
    m->wide[b] = w;
    m->layout_changed = true;
}

/* ---- the views ---------------------------------------------------------- */

static int by_name(const void *a, const void *b) {
    const struct pane *x = *(struct pane *const *)a, *y = *(struct pane *const *)b;
    int c = strcasecmp(x->name, y->name);
    return c ? c : (x->order > y->order) - (x->order < y->order); /* stable: base order */
}

/* Panes in window w (0-8) of the zone in view, as the view shows them. */
int mux_window_count(const struct mux *m, int w) {
    return mux_window_residents(m->shown, mux_view_zone(m) * 9 + w);
}

/* The base through the view, one zone at a time: each zone's panes in
 * reading order or by name, then where the base has them, four to a window
 * from the first (pack), or spread over the zone's windows - one to a
 * window, and with more than nine, round again at quad B, C, then D. A
 * window left with no panes goes back to V. Why a zone at a time: zones
 * are separate (docs/map-spec.md), so a view never shows a pane in
 * another zone than its home's. */
void mux_view_compute(struct mux *m) {
    for (int w = 0; w < MUX_WINDOWS; w++)
        if (!mux_window_residents(m->base, w)) m->wide[w] = false;
    memset(m->shown, 0, sizeof(m->shown));
    for (int z = 0, order = 0; z < MUX_ZONES; z++) {
        struct pane *list[36];
        int ranks[36], n = 0;
        for (int r = z * 36; r < z * 36 + 36; r++) {
            struct pane *p = m->base[mux_rank_slot(r)];
            if (!p) continue;
            p->order = order++;
            ranks[n] = r;
            list[n++] = p;
        }
        if (m->sort) qsort(list, (size_t)n, sizeof(list[0]), by_name);
        for (int k = 0; k < n; k++) {
            int r = m->arr == ARR_BASE ? ranks[k] : m->arr == ARR_PACK ? z * 36 + k : z * 36 + (k % 9) * 4 + k / 9;
            m->shown[mux_rank_slot(r)] = list[k];
        }
    }
}

/* The panes the view shows in window w (zone * 9 + window) go to window
 * to, which has no panes: each to the same quad there, and w's H or V goes
 * with them. With no view on the view shows the base, so this moves the
 * window whole. NULL, or why not. */
const char *mux_window_send(struct mux *m, int w, int to) {
    if (w < 0 || w >= MUX_WINDOWS || to < 0 || to >= MUX_WINDOWS) return "no such window";
    if (w == to || !mux_window_residents(m->shown, w)) return NULL;
    if (mux_window_residents(m->base, to)) return "that window is not empty";
    for (int q = 0; q < 4; q++) {
        struct pane *p = m->shown[mux_rank_slot(w * 4 + q)];
        int from = mux_base_slot(m, p);
        if (from < 0) continue;
        m->base[from] = NULL;
        m->base[mux_rank_slot(to * 4 + q)] = p;
    }
    m->wide[to] = m->wide[w];
    m->layout_changed = true;
    return NULL;
}

int mux_pane_total(const struct mux *m) {
    int n = 0;
    for (int i = 0; i < MUX_SLOTS; i++) n += m->base[i] != NULL;
    return n;
}
