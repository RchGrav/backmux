/* console/mux_preset.c - tmux's preset layouts (the prefix then Alt-1 to
 * Alt-5, the keys tmux binds to them) for the active pane's window: its
 * panes placed as tmux's select-layout places a window's panes, with the
 * active pane as the main one, first in reading order, and the window's
 * columns and rows at even sizes.
 *
 * A window has four quads and a pane stays in its window, so a preset
 * places only as many panes as it can show in one window: two for the even
 * layouts, three for the main ones, four tiled. A window with more is left
 * as it is, with a notice. A free quad goes to a pane beside it or above
 * it, as the window's H or V says (mux_place_owner), so three panes set it. */
#include "mux.h"

enum { A, B, C, D };

static const struct preset {
    const char *name;
    int fits;               /* the most panes it shows in one window */
    signed char quad[4][4]; /* with 1 to 4 panes: each one's quad, the active pane's first */
    bool wide3;             /* with three panes: the free quad goes to the pane beside it */
    bool even_cols, even_rows;
} presets[MUX_PRESETS] = {
    {"even-horizontal", 2, {{A}, {A, B}}, false, true, false},
    {"even-vertical", 2, {{A}, {A, C}}, false, false, true},
    {"main-horizontal", 3, {{A}, {A, C}, {A, C, D}}, true, true, true},
    {"main-vertical", 3, {{A}, {A, B}, {A, B, D}}, false, true, true},
    {"tiled", 4, {{A}, {A, B}, {A, B, C}, {A, B, C, D}}, true, true, true},
};

/* Alt-1 to Alt-5 as 0 to 4: ESC and the digit, or a CSI u report with
 * the Alt modifier (3); -1 for any other key. */
int mux_preset_key(const unsigned char *s, size_t n) {
    if (n == 2 && s[0] == 0x1b && s[1] >= '1' && s[1] < '1' + MUX_PRESETS) return s[1] - '1';
    if (n == 7 && !memcmp(s, "\x1b[49;3u", 7)) return 0;
    if (n == 7 && !memcmp(s, "\x1b[5", 3) && s[3] >= '0' && s[3] <= '3' && !memcmp(s + 4, ";3u", 3)) return s[3] - '0' + 1;
    return -1;
}

void mux_preset(struct mux *m, int which) {
    if (which < 0 || which >= MUX_PRESETS) return;
    const struct preset *p = &presets[which];
    struct pane *f = m->active, *panes[4] = {f};
    int s = f ? mux_base_slot(m, f) : -1, n = 1;
    if (s < 0) {
        mux_notice(m, "no pane here to arrange");
        return;
    }
    if (m->sort || m->arr != ARR_BASE) { /* those views put panes elsewhere */
        mux_notice(m, "%s needs the base layout. Turn off %s first.", p->name,
                   m->sort ? "Sort" : m->arr == ARR_SPREAD ? "Spread" : "Quadrants");
        return;
    }
    int w = mux_slot_window(s);
    for (int q = 0; q < 4; q++) {
        struct pane *o = m->base[mux_rank_slot(w * 4 + q)];
        if (o && o != f) panes[n++] = o;
    }
    if (n > p->fits) {
        mux_notice(m, "%s fits %d panes, not %d", p->name, p->fits, n); /* in one window: a half-width name bar shows it */
        return;
    }
    for (int q = 0; q < 4; q++) m->base[mux_rank_slot(w * 4 + q)] = NULL;
    for (int i = 0; i < n; i++) m->base[mux_rank_slot(w * 4 + p->quad[n - 1][i])] = panes[i];
    if (n == 3) m->wide[w] = p->wide3;
    mux_adjust_even_window(m, w, p->even_cols, p->even_rows);
    m->zoom = m->zoom_temp = false; /* as select-layout unzooms */
    mux_relayout(m);
    mux_set_focus(m, f);
    mux_notice(m, "%s", p->name);
}
