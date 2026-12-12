/* console/mux_split.c - the divider ratios kept for each view
 * (docs/view-redesign.md, section 8).
 *
 * A view records its position, size and visible window orientations. A
 * view that a drag has adjusted keeps a ratio for each of its quad columns
 * and rows, in thousandths that sum to 1000 on each axis; a view without
 * them has even ratios. Each zone keeps the list of the views adjusted in
 * it. Why per view: a divider dragged in one view leaves every other view
 * as it was. A layout saves the zone's list (mux_layouts.c) and the bus
 * keeps it the same in every terminal (mux_share_zone.c). */
#include "mux.h"

#define PER_MILLE 1000

static int view_x(const struct mux *m) {
    return m->vx % MUX_ZONE;
}

static int view_y(const struct mux *m) {
    return m->vy % MUX_ZONE;
}

/* A window outside the view cannot change the placement of its dividers. */
static unsigned orientation(const struct mux_split *key, const bool *wide) {
    unsigned mask = 0;
    for (int y = key->y; y < key->y + key->h; y++)
        for (int x = key->x; x < key->x + key->w; x++) {
            int win = y / 2 * 3 + x / 2;
            if (!wide || wide[win]) mask |= 1u << win;
        }
    return mask;
}

static struct mux_split current(const struct mux *m) {
    struct mux_split key = {.x = view_x(m), .y = view_y(m), .w = mux_view_w(m), .h = mux_view_h(m)};
    key.wide = orientation(&key, m->wide + mux_view_zone(m) * MUX_MAX_WINDOWS);
    return key;
}

static bool same_view(const struct mux_split *a, const struct mux_split *b) {
    return a->x == b->x && a->y == b->y && a->w == b->w && a->h == b->h && a->wide == b->wide;
}

const struct mux_split *mux_split_find(const struct mux_splits *s, const struct mux_split *key) {
    for (int i = 0; i < s->n; i++)
        if (same_view(&s->v[i], key)) return &s->v[i];
    return NULL;
}

/* The ratios of the view in sight, columns then rows: even where it keeps
 * none. */
void mux_split_ratios(const struct mux *m, int *cw, int *rw) {
    int w = mux_view_w(m), h = mux_view_h(m);
    struct mux_split key = current(m);
    const struct mux_split *s = mux_split_find(&m->splits[mux_view_zone(m)], &key);
    for (int k = 0; k < w; k++) cw[k] = s ? s->col[k] : PER_MILLE;
    for (int k = 0; k < h; k++) rw[k] = s ? s->row[k] : PER_MILLE;
}

/* N values into thousandths that sum to 1000, each at least 1. */
static void per_mille(const long *v, int n, short *out) {
    long sum = 0, given = 0;
    for (int k = 0; k < n; k++) sum += v[k] > 0 ? v[k] : 1;
    for (int k = 0; k < n; k++) {
        long left = PER_MILLE - given - (n - 1 - k); /* each one after keeps 1 */
        long share = k == n - 1 ? PER_MILLE - given : ((v[k] > 0 ? v[k] : 1) * PER_MILLE + sum / 2) / sum;
        share = share < 1 ? 1 : share > left ? left : share;
        out[k] = (short)share, given += share;
    }
}

static bool is_even(const short *r, int n) {
    long one[MUX_ZONE] = {0};
    short even[MUX_ZONE] = {0};
    for (int k = 0; k < n; k++) one[k] = 1;
    per_mille(one, n, even);
    return !memcmp(r, even, sizeof(r[0]) * (size_t)n);
}

static void drop(struct mux_splits *s, const struct mux_split *at) {
    int i = (int)(at - s->v);
    memmove(&s->v[i], &s->v[i + 1], sizeof(s->v[0]) * (size_t)(s->n - i - 1));
    s->n--;
}

/* A view's ratios into the list, in place of any it had; a view whose
 * ratios are even leaves the list. False when there is no memory. */
bool mux_split_put(struct mux_splits *s, const struct mux_split *in) {
    const struct mux_split *old = mux_split_find(s, in);
    bool even = is_even(in->col, in->w) && is_even(in->row, in->h);
    if (old && even) drop(s, old);
    if (even) return true;
    if (!old && s->n == s->cap) {
        int cap = s->cap ? 2 * s->cap : 8;
        struct mux_split *v = realloc(s->v, sizeof(*v) * (size_t)cap);
        if (!v) return false;
        s->v = v, s->cap = cap;
    }
    s->v[old ? (int)(old - s->v) : s->n++] = *in;
    return true;
}

/* The view in sight: its columns' (or rows') ratios as the values v,
 * scaled to thousandths; the other axis keeps its ratios. */
void mux_split_set(struct mux *m, bool cols, const long *v) {
    int w = mux_view_w(m), h = mux_view_h(m), cw[MUX_ZONE], rw[MUX_ZONE];
    long other[MUX_ZONE] = {0};
    struct mux_split s = current(m);
    mux_split_ratios(m, cw, rw);
    for (int k = 0; k < (cols ? h : w); k++) other[k] = cols ? rw[k] : cw[k];
    per_mille(cols ? v : other, w, s.col);
    per_mille(cols ? other : v, h, s.row);
    if (!mux_split_put(&m->splits[mux_view_zone(m)], &s)) mux_notice(m, "no memory for the divider positions");
}

/* Window w's (zone * 9 + window) two columns, two rows, or both, at even
 * ratios in the view in sight, their sum the same: no divider outside the
 * window moves. */
void mux_split_even_window(struct mux *m, int w, bool cols, bool rows) {
    if (w < 0 || w >= MUX_WINDOWS || w / MUX_MAX_WINDOWS != mux_view_zone(m)) return;
    int vw = mux_view_w(m), vh = mux_view_h(m), cw[MUX_ZONE], rw[MUX_ZONE];
    int x = w % MUX_MAX_WINDOWS % 3 * 2 - view_x(m), y = w % MUX_MAX_WINDOWS / 3 * 2 - view_y(m);
    long v[MUX_ZONE];
    mux_split_ratios(m, cw, rw);
    for (int axis = 0; axis < 2; axis++) {
        int n = axis ? vh : vw, at = axis ? y : x, *r = axis ? rw : cw;
        if (!(axis ? rows : cols) || at < 0 || at + 1 >= n) continue;
        for (int k = 0; k < n; k++) v[k] = r[k];
        v[at] = v[at + 1] = (r[at] + r[at + 1]) / 2;
        mux_split_set(m, !axis, v);
    }
}

void mux_split_clear(struct mux_splits *s) {
    free(s->v);
    *s = (struct mux_splits){0};
}

bool mux_split_copy(struct mux_splits *to, const struct mux_splits *from) {
    struct mux_splits c = {0};
    for (int i = 0; i < from->n; i++)
        if (!mux_split_put(&c, &from->v[i])) {
            mux_split_clear(&c);
            return false;
        }
    mux_split_clear(to);
    *to = c;
    return true;
}

bool mux_split_same(const struct mux_split *a, const struct mux_split *b) {
    return same_view(a, b) &&
           !memcmp(a->col, b->col, sizeof(a->col)) && !memcmp(a->row, b->row, sizeof(a->row));
}

/* "X Y W H cols C.. rows R..", as a layout line holds it after "split ",
 * and the bus after "at=". */
int mux_split_format(const struct mux_split *s, char *out, size_t size) {
    int k = snprintf(out, size, "%d %d %d %d cols", s->x, s->y, s->w, s->h);
    for (int i = 0; i < s->w && k > 0 && (size_t)k < size; i++) k += snprintf(out + k, size - (size_t)k, " %d", s->col[i]);
    if (k > 0 && (size_t)k < size) k += snprintf(out + k, size - (size_t)k, " rows");
    for (int i = 0; i < s->h && k > 0 && (size_t)k < size; i++) k += snprintf(out + k, size - (size_t)k, " %d", s->row[i]);
    if (k > 0 && (size_t)k < size) k += snprintf(out + k, size - (size_t)k, " wide %u", s->wide);
    return k;
}

static bool numbers(const char **at, const char *word, int n, short *out) {
    size_t len = strlen(word);
    while (**at == ' ') ++*at;
    if (strncmp(*at, word, len)) return false;
    *at += len;
    long v[MUX_ZONE] = {0};
    for (int k = 0; k < n; k++) {
        char *end;
        v[k] = strtol(*at, &end, 10);
        if (end == *at || v[k] < 1 || v[k] > PER_MILLE) return false;
        *at = end;
    }
    per_mille(v, n, out);
    return true;
}

/* The text mux_split_format writes into s; false when it is not that. */
bool mux_split_parse(const char *text, struct mux_split *s, const bool *wide) {
    int x, y, w, h, used = 0;
    if (sscanf(text, "%d %d %d %d%n", &x, &y, &w, &h, &used) != 4 || w < 1 || h < 1 || w > MUX_ZONE || h > MUX_ZONE ||
        x < 0 || y < 0 || x > MUX_ZONE - w || y > MUX_ZONE - h)
        return false;
    *s = (struct mux_split){(signed char)x, (signed char)y, (signed char)w, (signed char)h, {0}, {0}, 0};
    const char *at = text + used;
    if (!numbers(&at, "cols", w, s->col) || !numbers(&at, "rows", h, s->row)) return false;
    while (*at == ' ') at++;
    if (!*at) s->wide = orientation(s, wide);
    else if (sscanf(at, "wide %u", &s->wide) != 1 || (s->wide & ~orientation(s, NULL))) return false;
    return true;
}

/* Zone z's views, a "split" line each, for its layout file. */
void mux_split_write(const struct mux *m, int z, FILE *file) {
    char line[160];
    /* The current arrangement goes last in the original layout 7 syntax
     * so earlier readers retain the active divider positions. */
    for (int pass = 0; pass < 2; pass++)
        for (int i = 0; i < m->splits[z].n; i++) {
            const struct mux_split *s = &m->splits[z].v[i];
            bool active = s->wide == orientation(s, m->wide + z * MUX_MAX_WINDOWS);
            if (active != (pass == 1) || mux_split_format(s, line, sizeof(line)) <= 0) continue;
            char *tag = strstr(line, " wide ");
            if (active && tag) *tag = 0;
            fprintf(file, "split %s\n", line);
        }
}

/* A layout's "split" line into s; false when the line is not one. */
bool mux_split_read(const char *line, struct mux_splits *s, const bool *wide) {
    struct mux_split v;
    if (strncmp(line, "split ", 6)) return false;
    if (mux_split_parse(line + 6, &v, wide)) (void)mux_split_put(s, &v);
    return true;
}
