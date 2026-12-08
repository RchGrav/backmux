/* console/mux_zoom_panel.c - the zoom level, its slider, and the zoom
 * panel (the prefix then Z).
 *
 * The zoom level is one setting: 1 is the active pane alone on the screen
 * (zoom), and 2 to 6 is the view's size in quads, 2 by 2 being the usual
 * view. The slider sets it, on the zoom panel and on the windows panel's
 * title bar alike. The prefix then z goes from the usual view to the level
 * last set other than 2 by 2, and back: 1 by 1 until the slider is moved,
 * so z zooms the active pane as before. Zoom on the bar is lit at every
 * level but 2 by 2.
 *
 * The zoom panel is a small floating window in the lower right: Left and
 * Right step the level, and Esc or the prefix then Z close it. */
#include "mux.h"
#include "mux_share.h"

#define TRACK (3 * (MUX_ZONE - 1) + 1) /* a step every 3 cells, levels 1 to 6 */
_Static_assert(ZOOM_SLIDER_W == 4 + TRACK, "mux_panel.h gives the slider's width");

int mux_zoom_level(const struct mux *m) {
    return m->zoom ? 1 : mux_view_wanted(m);
}

void mux_zoom_set(struct mux *m, int level) {
    if (level < 1) level = 1;
    if (level > MUX_ZONE) level = MUX_ZONE;
    if (level != 2) m->zoom_to = level;
    bool zoom = level == 1 && m->active && mux_pane_here(m) > 1; /* one pane: nothing to zoom from */
    if (zoom == m->zoom && !m->zoom_temp && (zoom || level == mux_view_wanted(m))) return;
    if (zoom != m->zoom) mux_zoom_begin(m); /* its edges travel (mux_slide.c) */
    m->zoom = zoom;
    m->zoom_temp = false;
    if (level >= 2) mux_view_size_set(m, level);
    mux_relayout(m);
}

/* The prefix then z, and Zoom on the bar. A temporary zoom is not a level
 * the person chose: z ends it and keeps the level z goes to. */
void mux_zoom_toggle(struct mux *m) {
    int level = mux_zoom_level(m);
    if (level != 2 && !m->zoom_temp) m->zoom_to = level;
    mux_zoom_set(m, level != 2 ? 2 : m->zoom_to ? m->zoom_to : 1);
}

/* The slider at (row, col): the size shown, as "3x3", then the track, its
 * knob at the level. The levels the terminal has no room for are dotted. */
void mux_zoom_slider_draw(struct mux *m, int row, int col, const struct comp_style *st) {
    int fit = mux_view_fit(m), n = m->zoom ? 1 : mux_view_n(m), at = col + 4;
    char label[16];
    snprintf(label, sizeof(label), "%d\xc3\x97%d", n, n);
    mux_put(m, row, col, 3, label, st);
    for (int i = 0; i < TRACK; i++) comp_put(m->comp, row, at + i, 1 + (i + 1) / 3 > fit ? 0x254c : 0x2500, st);
    comp_put(m->comp, row, at + 3 * (mux_zoom_level(m) - 1), 0x25cf, st);
}

/* A press on the slider at (row, col), and a drag from it. True when the
 * pointer report was the slider's. */
bool mux_zoom_slider_mouse(struct mux *m, int b, int row, int col, bool release, int srow, int scol) {
    bool motion = (b & 32) != 0, press = (b & 96) == 0 && !release && (b & 3) == 0;
    int at = scol + 4;
    if (press && row == srow && col >= at - 1 && col <= at + TRACK) m->pn.slider = true;
    else if (!m->pn.slider || (!motion && !release)) return false;
    if (release) m->pn.slider = false;
    else mux_zoom_set(m, 1 + (col - at + 1) / 3);
    return true;
}

void mux_zoom_panel_draw(struct mux *m) {
    const struct float_win *f = &m->pn.f[PANEL_ZOOM];
    comp_fill(m->comp, f->y + 1, f->x, ZOOM_PANEL_W, &ST_MAP_LINE);
    mux_zoom_slider_draw(m, f->y + 1, f->x + 1, &ST_MAP_LINE);
}

bool mux_zoom_panel_key(struct mux *m, const unsigned char *k, size_t n) {
    int modifier;
    char arrow = mux_arrow_of(k, n, &modifier, false);
    if (arrow != 'C' && arrow != 'D') return false;
    mux_zoom_set(m, mux_zoom_level(m) + (arrow == 'C' ? 1 : -1));
    return true;
}

bool mux_zoom_panel_mouse(struct mux *m, int b, int row, int col, bool release) {
    const struct float_win *f = &m->pn.f[PANEL_ZOOM];
    return mux_zoom_slider_mouse(m, b, row, col, release, f->y + 1, f->x + 1);
}
