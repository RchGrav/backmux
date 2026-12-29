/* Resolve internal splits before expanding panes over empty neighbors. */
#include "mux.h"

static int fill(const struct mux *m, struct pane *const *map, const bool *wide, struct pane **cell) {
    int w = mux_view_w(m), h = mux_view_h(m), start = mux_view_zone(m) * 9;
    struct bm_fill_input panes = {0};
    bool empty = false;
    struct pane *original[MUX_VIEW_CELLS] = {0};
    for (int c = 0; c < w * h; c++) {
        int x = m->vx + c % w, y = m->vy + c / w, slot = y * MUX_MAP + x;
        original[c] = mux_place_owner(wide, map, x, y);
        if (!original[c]) {
            empty = true;
            continue;
        }
        int pane = mux_slot_window(slot);
        if (pane < start || pane >= start + 9) continue;
        unsigned bit = 1u << (pane - start);
        panes.occupied |= bit;
        if (wide[pane]) panes.horizontal |= bit;
        if (map[slot]) {
            panes.homes |= bit;
            if (mux_window_residents(map, pane) == 1) panes.solo |= bit;
        }
    }
    if (!empty || !panes.occupied) {
        memcpy(cell, original, sizeof(*cell) * (size_t)(w * h));
        return 0;
    }
    struct bm_fill plan = bm_fill_panes(m->vx % MUX_ZONE, m->vy % MUX_ZONE, w, h, panes);
    int given = 0;
    for (int c = 0; c < w * h; c++) {
        cell[c] = original[plan.source[c]];
        given += !original[c] && cell[c];
    }
    return given;
}

int mux_view_fill(const struct mux *m, struct pane **cell) {
    return fill(m, mux_display_map(m), mux_display_wide(m), cell);
}

/* The control can change an internal split or the direction in which
 * a pane expands, even when only one process occupies it. */
static bool hv_matters(const struct mux *m, int w, struct pane *const *map, const bool *wide) {
    if (w < 0 || w >= MUX_WINDOWS) return false;
    for (int q = 0; q < 4; q++) {
        int s = mux_rank_slot(w * 4 + q), x = s % MUX_MAP, y = s / MUX_MAP;
        if (!map[s] && map[y * MUX_MAP + (x ^ 1)] && map[(y ^ 1) * MUX_MAP + x]) return true;
    }
    if (w / 9 != mux_view_zone(m) || !mux_window_residents(map, w)) return false;
    bool flipped[MUX_WINDOWS];
    struct pane *a[MUX_VIEW_CELLS], *b[MUX_VIEW_CELLS];
    memcpy(flipped, wide, sizeof(flipped));
    flipped[w] = !flipped[w];
    fill(m, map, wide, a);
    fill(m, map, flipped, b);
    return memcmp(a, b, sizeof(a[0]) * (size_t)(mux_view_w(m) * mux_view_h(m))) != 0;
}

bool mux_window_hv_matters(const struct mux *m, int w) {
    return hv_matters(m, w, mux_display_map(m), mux_display_wide(m));
}

bool mux_panel_hv_matters(const struct mux *m, int w) {
    return hv_matters(m, w, mux_panel_map(m), mux_panel_wide(m));
}
