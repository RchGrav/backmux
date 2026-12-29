/* console/mux_map_keys.c - the Window Panel's keys (docs/view-redesign.md,
 * section 5).
 *
 * The panel has a cursor on a quad of the zone in view. Arrows move it;
 * 1-9 moves it to that window's first quad, and a-d then to that quad, so
 * a pane's label (3D) is typed as it is shown. Enter moves the view's
 * top-left corner as close to the cursor as the zone allows; Shift and an
 * arrow changes the view's size, and against the zone's edge the view
 * grows the other way. / toggles the [|] or [-] of the window under the
 * cursor, | or \ sets it to [|], and - to [-]. ] cuts the pane under the
 * cursor: its quad shows halftone blocks and its process keeps running;
 * [ pastes it at the cursor, into a zone another terminal shows too. z
 * or t goes to Terminal zones (mux_panel_switch). Esc cancels a cut, or else closes the panel
 * (mux_panels.c). Why keys on the panel: every move the mouse makes there
 * can be typed, and a sequence such as 1/5/ reads as what it does. */
#include "mux.h"

static int zone_x(const struct mux *m) {
    return mux_view_zone(m) % 3 * MUX_ZONE;
}

static int zone_y(const struct mux *m) {
    return mux_view_zone(m) / 3 * MUX_ZONE;
}

/* The place under the cursor. */
static int cursor_slot(const struct mux *m) {
    return (zone_y(m) + m->pn.cy) * MUX_MAP + zone_x(m) + m->pn.cx;
}

/* Both maps select one placement, even when a pane spans several quads. */
int mux_panel_selection(const struct mux *m) {
    if (m->pn.keys == PANEL_WINDOWS || m->pn.keys == PANEL_ZONES) return cursor_slot(m);
    return m->active ? mux_base_slot(m, m->active) : -1;
}

/* The window under the cursor, zone * 9 + window. */
static int cursor_window(const struct mux *m) {
    return mux_view_zone(m) * 9 + m->pn.cy / 2 * 3 + m->pn.cx / 2;
}

/* Opened: the cursor on the active pane's home in the zone in view, else
 * on the view's top-left quad. */
void mux_windows_panel_opened(struct mux *m) {
    int s = mux_panel_slot(m, m->active), x = m->vx, y = m->vy;
    if (s >= 0 && mux_slot_rank(s) / 36 == mux_view_zone(m)) x = s % MUX_MAP, y = s / MUX_MAP;
    m->pn.cx = x % MUX_ZONE, m->pn.cy = y % MUX_ZONE;
}

/* The pane cut, while it is still on the map. */
struct pane *mux_windows_panel_cut(const struct mux *m) {
    for (int i = 0; m->pn.cut[0] && i < MUX_SLOTS; i++)
        if (m->base[i] && !strcmp(m->base[i]->id, m->pn.cut)) return m->base[i];
    return NULL;
}

bool mux_windows_panel_uncut(struct mux *m) {
    bool held = mux_windows_panel_cut(m) != NULL;
    m->pn.cut[0] = '\0';
    return held;
}

static void set_wide(struct mux *m, int w, bool wide) {
    if (mux_panel_wide(m)[w] == wide) return;
    if (!mux_slot_editing(m) && mux_slot_number(m)) {
        m->wide[w] = wide;
        mux_move_layout(m);
    } else mux_change_edges(m, w);
}

static void paste(struct mux *m) {
    struct pane *p = mux_windows_panel_cut(m);
    if (!p) {
        m->pn.cut[0] = '\0';
        mux_notice(m, "no pane is cut: ] cuts the pane under the cursor");
        return;
    }
    const char *why = NULL;
    if (mux_slot_editing(m)) mux_slot_swap(m, mux_display_slot(m, p), cursor_slot(m), false);
    else why = mux_base_send(m, p, cursor_slot(m));
    if (why) {
        mux_notice(m, "%s", why);
        return;
    }
    m->pn.cut[0] = '\0';
    mux_move_layout(m);
    mux_focus_in_view(m);
}

static void cut(struct mux *m) {
    struct pane *p = mux_panel_map(m)[cursor_slot(m)];
    if (!p) {
        mux_notice(m, "no pane under the cursor");
        return;
    }
    snprintf(m->pn.cut, sizeof(m->pn.cut), "%s", p->id);
}

/* Shift and an arrow: the view one quad wider, narrower, taller or
 * shorter. */
static void resize(struct mux *m, char arrow) {
    int w, h;
    mux_view_wanted(m, &w, &h);
    if (mux_is_zoomed(m)) mux_zoom_exit(m);
    w += arrow == 'C' ? 1 : arrow == 'D' ? -1 : 0;
    h += arrow == 'B' ? 1 : arrow == 'A' ? -1 : 0;
    mux_view_size_set(m, w, h);
}

bool mux_windows_panel_key(struct mux *m, const unsigned char *k, size_t n) {
    int mod;
    char arrow = mux_arrow_of(k, n, &mod, false);
    if (arrow && mod == 2) {
        mux_panel_use_base(m);
        resize(m, arrow);
        return true;
    }
    if (arrow && mod == 1) {
        int dx = arrow == 'C' ? 1 : arrow == 'D' ? -1 : 0, dy = arrow == 'B' ? 1 : arrow == 'A' ? -1 : 0;
        m->pn.cx = m->pn.cx + dx < 0 ? 0 : m->pn.cx + dx >= MUX_ZONE ? MUX_ZONE - 1 : m->pn.cx + dx;
        m->pn.cy = m->pn.cy + dy < 0 ? 0 : m->pn.cy + dy >= MUX_ZONE ? MUX_ZONE - 1 : m->pn.cy + dy;
        return true;
    }
    if (n != 1) return false;
    unsigned char c = k[0];
    if (c >= '1' && c <= '9') { /* a window: its first quad */
        m->pn.cx = (c - '1') % 3 * 2, m->pn.cy = (c - '1') / 3 * 2;
        return true;
    }
    if ((c >= 'a' && c <= 'd') || (c >= 'A' && c <= 'D')) { /* a quad of the window under the cursor */
        int q = (c | 0x20) - 'a';
        m->pn.cx = m->pn.cx / 2 * 2 + q % 2, m->pn.cy = m->pn.cy / 2 * 2 + q / 2;
        return true;
    }
    switch (c) {
    case '\r': case '\n':
        mux_panel_use_base(m);
        mux_view_to(m, zone_x(m) + m->pn.cx, zone_y(m) + m->pn.cy);
        mux_focus_in_view(m);
        return true;
    case '/': set_wide(m, cursor_window(m), !mux_panel_wide(m)[cursor_window(m)]); return true;
    case '|': case '\\': set_wide(m, cursor_window(m), false); return true;
    case '-': set_wide(m, cursor_window(m), true); return true;
    case ']': cut(m); return true;
    case '[': paste(m); return true;
    case 'z': case 't': mux_panel_switch(m, PANEL_WINDOWS, PANEL_ZONES); return true; /* Terminal zones */
    default: return false;
    }
}
