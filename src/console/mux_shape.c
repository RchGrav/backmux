/* console/mux_shape.c - the map: where panes live, and the views of it.
 *
 * The map is MUX_MAP by MUX_MAP places (docs/map-spec.md). A window is 2 by
 * 2 places (A B over C D), a zone is 3 by 3 windows, the map 3 by 3 zones;
 * an address says all three: "32C". Zones and windows are only parts of an
 * address - nothing is contained in them.
 *
 * A pane has one home, a place. Its own block is its home and the places
 * to the right, below and diagonal, and it holds a rectangle of them:
 *
 *   - below, when that place is free (taller always wins);
 *   - right, when that place is free and no pane lives directly above it
 *     (that pane grows taller into it);
 *   - the diagonal, when it holds both and the place is free.
 *
 * A pane that cannot have the diagonal keeps one direction, taller first,
 * because a pane stays a rectangle. Why homes and not stored shapes: the
 * shape of a window, a pane seen from the next window over, and a pane
 * reaching across a border are then one rule, and a layout is only a list
 * of panes and places.
 *
 * Every change to placement goes through here. The views - sort, spread,
 * pack - are computed from the base into m->shown and never written back.
 * Why: untoggling a view is always the base again, exactly as it was. */
#include "mux.h"

static bool on_map(int x, int y) {
    return x >= 0 && y >= 0 && x < MUX_MAP && y < MUX_MAP;
}

/* The pane whose home is (x, y), NULL when free or off the map. */
static struct pane *home_at(struct pane *const *g, int x, int y) {
    return on_map(x, y) ? g[y * MUX_MAP + x] : NULL;
}

static bool is_free(struct pane *const *g, int x, int y) {
    return on_map(x, y) && !g[y * MUX_MAP + x];
}

/* The rectangle the pane at home (x, y) holds: w and h are 1 or 2. With V
 * (the default) taller wins: a pane always gets the free place below it,
 * and the place to its right only when no pane lives directly above that
 * place. With H (g_wide) it is the mirror: wider wins. */
void mux_pane_rect(struct pane *const *g, int x, int y, int *w, int *h) {
    bool below = is_free(g, x, y + 1) && !(g_wide && home_at(g, x - 1, y + 1));
    bool right = is_free(g, x + 1, y) && !(!g_wide && home_at(g, x + 1, y - 1));
    bool diag = below && right && is_free(g, x + 1, y + 1);
    *w = 1, *h = 1;
    if (diag) *w = 2, *h = 2;
    else if (g_wide ? right : below) *w += g_wide, *h += !g_wide; /* its preferred way: it cannot be both and stay a rectangle */
    else if (right) *w = 2;
    else if (below) *h = 2;
}

/* The pane whose rectangle covers the place (x, y), NULL when nobody's. */
struct pane *mux_place_owner(struct pane *const *g, int x, int y) {
    if (!on_map(x, y)) return NULL;
    struct pane *p = home_at(g, x, y);
    if (p) return p;
    int w, h;
    if ((p = home_at(g, x, y - 1)) != NULL) { /* the pane above: taller */
        mux_pane_rect(g, x, y - 1, &w, &h);
        if (h == 2) return p;
    }
    if ((p = home_at(g, x - 1, y)) != NULL) { /* the pane on the left: wider */
        mux_pane_rect(g, x - 1, y, &w, &h);
        if (w == 2) return p;
    }
    if ((p = home_at(g, x - 1, y - 1)) != NULL) { /* above left: its diagonal */
        mux_pane_rect(g, x - 1, y - 1, &w, &h);
        if (w == 2 && h == 2) return p;
    }
    return NULL;
}

/* ---- addresses ---------------------------------------------------------- */

/* A place's rank in the reading order of addresses: zone, window, letter. */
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

/* "32C": zone, window, letter. */
void mux_place_address(int s, char out[4]) {
    if (s < 0 || s >= MUX_SLOTS) {
        snprintf(out, 4, "?");
        return;
    }
    int r = mux_slot_rank(s);
    out[0] = (char)('1' + r / 36), out[1] = (char)('1' + (r % 36) / 4), out[2] = "ABCD"[r % 4], out[3] = '\0';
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

/* A pane's address in the base: the same in every view. */
void mux_position_label(const struct mux *m, const struct pane *p, char out[4]) {
    mux_place_address(mux_base_slot(m, p), out);
}

/* "32C" (either case) as a place; "2C" is that window of the zone the view
 * is in. -1 if the word is not one. Why the short form: inside one zone a
 * person says the window and the letter, as the name bars' last two
 * characters read. */
int mux_parse_position(const struct mux *m, const char *w) {
    size_t n = w ? strlen(w) : 0;
    if (n != 2 && n != 3) return -1;
    int zone = n == 3 ? w[0] - '1' : mux_view_zone(m);
    int win = w[n - 2] - '1', let = toupper((unsigned char)w[n - 1]) - 'A';
    if (zone < 0 || zone > 8 || win < 0 || win > 8 || let < 0 || let > 3) return -1;
    return mux_rank_slot(zone * 36 + win * 4 + let);
}

/* ---- the base ----------------------------------------------------------- */

/* Whether a pane's home is directly left, right, above or below (x, y). */
static bool beside_a_home(struct pane *const *g, int x, int y) {
    return home_at(g, x - 1, y) || home_at(g, x + 1, y) || home_at(g, x, y - 1) || home_at(g, x, y + 1);
}

/* Prefer a free place with no pane home directly above, below, left or
 * right. If none qualifies, look for a free place outside the panes' saved
 * homes, then use any free place. In each pass, measure from the active
 * pane's home or the view's upper-left place and break ties by address. */
bool mux_base_add(struct mux *m, struct pane *p) {
    int to = -1, a = mux_base_slot(m, m->active);
    int ax = a >= 0 ? a % MUX_MAP : m->vx, ay = a >= 0 ? a / MUX_MAP : m->vy;
    for (int pass = 0; pass < 3 && to < 0; pass++) {
        long best = LONG_MAX;
        for (int s = 0; s < MUX_SLOTS; s++) {
            int x = s % MUX_MAP, y = s / MUX_MAP;
            bool saved = false;
            for (int i = 0; i < MUX_SLOTS && pass == 1 && !saved; i++) saved = m->base[i] && m->base[i]->saved == s;
            if (m->base[s] || saved || (pass == 0 && beside_a_home(m->base, x, y))) continue;
            long key = (long)((x - ax) * (x - ax) + (y - ay) * (y - ay)) * MUX_SLOTS + mux_slot_rank(s);
            if (key < best) best = key, to = s;
        }
    }
    if (to < 0) return false;
    m->base[to] = p;
    p->saved = -1; /* not in the saved layout: nowhere to go back to */
    m->layout_dirty = true;
    return true;
}

void mux_base_remove(struct mux *m, struct pane *p) {
    int s = mux_base_slot(m, p);
    if (s < 0) return;
    m->base[s] = NULL;
    if (m->copying.pane == p) m->copying.pane = NULL;
    m->layout_dirty = true;
}

/* Swap, by places: two panes trade homes, or a pane goes to a free place.
 * Returns NULL, or why not. */
const char *mux_base_send(struct mux *m, struct pane *p, int to) {
    int from = mux_base_slot(m, p);
    if (from < 0 || to < 0 || to >= MUX_SLOTS) return "no such place";
    if (from == to) return NULL;
    m->base[from] = m->base[to];
    m->base[to] = p;
    m->layout_dirty = true;
    return NULL;
}

/* Move a pane (dx, dy) places. A pane in the way trades homes with it.
 * With a saved layout, a pane that was only passed over goes back: when
 * the moving pane leaves the saved home of the pane it has just pushed off
 * it, that pane returns there, and the pane now in the way goes where it
 * came from. Why: saving is what says where things belong, so a pane can be
 * carried across a layout without scrambling it. Only the pane this move
 * pushed counts, and it returns once the pane that pushed it moves on:
 * a pane the person moved away on purpose stays where they put it - an
 * earlier form returned any pane whose saved home was left, and pulled
 * those back too. Returns NULL, or why not. */
const char *mux_base_step(struct mux *m, struct pane *p, int dx, int dy) {
    int a = mux_base_slot(m, p);
    if (a < 0) return "no such pane";
    int bx = a % MUX_MAP + dx, by = a / MUX_MAP + dy;
    if (!on_map(bx, by)) return "the map ends there";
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
    m->layout_dirty = true;
    return NULL;
}

/* Move mode's number: the pane goes to window w (0-8) of the zone in view,
 * to its first free place. NULL, or why not. */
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
    m->layout_dirty = true;
    return NULL;
}

/* A split of the active pane: the new pane lives in the place to its right
 * ('r') or below it ('d'). Free means no pane's home: the active pane gives
 * up that part of its own block. */
static int split_place(const struct mux *m, char dir) {
    int s = mux_base_slot(m, m->active);
    if (s < 0) return -1;
    int x = s % MUX_MAP + (dir == 'r'), y = s / MUX_MAP + (dir == 'd');
    return is_free(m->base, x, y) ? y * MUX_MAP + x : -1;
}

bool mux_can_split(const struct mux *m, char dir) {
    return split_place(m, dir) >= 0;
}

bool mux_base_split(struct mux *m, struct pane *np, char dir) {
    int to = split_place(m, dir);
    if (to < 0) return false;
    m->base[to] = np;
    np->saved = -1;
    m->layout_dirty = true;
    return true;
}

/* ---- the views ---------------------------------------------------------- */

static int by_name(const void *a, const void *b) {
    const struct pane *x = *(struct pane *const *)a, *y = *(struct pane *const *)b;
    int c = strcasecmp(x->name, y->name);
    return c ? c : (x->order > y->order) - (x->order < y->order); /* stable: base order */
}

/* Panes in window w (0-8) of the zone in view, as the view shows them. */
int mux_window_count(const struct mux *m, int w) {
    int n = 0, first = mux_view_zone(m) * 36 + w * 4;
    for (int let = 0; let < 4; let++) n += m->shown[mux_rank_slot(first + let)] != NULL;
    return n;
}

/* The base through the view: in the reading order of addresses or by name,
 * then where the base has them, four to a window from the first (pack), or
 * one to a window (spread). */
void mux_view_compute(struct mux *m) {
    struct pane *list[MUX_SLOTS];
    int ranks[MUX_SLOTS], n = 0;
    for (int r = 0; r < MUX_SLOTS; r++) {
        struct pane *p = m->base[mux_rank_slot(r)];
        if (!p) continue;
        p->order = n;
        ranks[n] = r;
        list[n++] = p;
    }
    if (m->sort) qsort(list, (size_t)n, sizeof(list[0]), by_name);
    memset(m->shown, 0, sizeof(m->shown));
    for (int k = 0; k < n; k++) {
        int r = m->arr == ARR_BASE ? ranks[k] : m->arr == ARR_PACK ? k : k * 4;
        if (r < MUX_SLOTS) m->shown[mux_rank_slot(r)] = list[k];
    }
}

int mux_pane_total(const struct mux *m) {
    int n = 0;
    for (int i = 0; i < MUX_SLOTS; i++) n += m->base[i] != NULL;
    return n;
}
