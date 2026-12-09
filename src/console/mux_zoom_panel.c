/* console/mux_zoom_panel.c - zoom, and the zoom bar that sets the view's
 * size (docs/view-redesign.md, section 4).
 *
 * The prefix then z toggles zoom: the active pane fills the screen, and
 * the view comes back. The prefix then Z opens the zoom bar, a small
 * floating window in the lower right: Left and Right change the view's
 * width, Up and Down its height, each 1 to 6 quads; Esc or the prefix then
 * Z close it. A change of size ends zoom: the view it sets is shown. The
 * bar's size box shows the size and opens the zoom bar. */
#include "mux.h"
#include "mux_share.h"

static const char HINT[] = "\xe2\x86\x90\xe2\x86\x92 width  \xe2\x86\x91\xe2\x86\x93 height";
_Static_assert(ZOOM_PANEL_W >= 1 + 5 + 2 + 21 + 1, "mux_panel.h gives the zoom bar room for its size and its hint");

/* The prefix then z. One pane in view: nothing to zoom from. */
void mux_zoom_toggle(struct mux *m) {
    bool zoom = !m->zoom && m->active && m->active->visible && mux_pane_here(m) > 1;
    if (zoom == m->zoom) return;
    mux_zoom_begin(m); /* its edges travel (mux_slide.c) */
    m->zoom = zoom;
    mux_relayout(m);
}

/* The view's size as the bar's size box shows it: " 2x2 ". */
void mux_zoom_size_label(const struct mux *m, char *out, size_t size) {
    snprintf(out, size, " %dx%d ", mux_view_w(m), mux_view_h(m));
}

void mux_zoom_panel_draw(struct mux *m) {
    const struct float_win *f = &m->pn.f[PANEL_ZOOM];
    char label[16];
    mux_zoom_size_label(m, label, sizeof(label));
    comp_fill(m->comp, f->y + 1, f->x, ZOOM_PANEL_W, &ST_BOX);
    mux_put(m, f->y + 1, f->x + 1, 5, label, &ST_BTN_OFF);
    mux_put(m, f->y + 1, f->x + 8, ZOOM_PANEL_W - 9, HINT, &ST_BOX);
}

bool mux_zoom_panel_key(struct mux *m, const unsigned char *k, size_t n) {
    int modifier, w, h;
    char arrow = mux_arrow_of(k, n, &modifier, false);
    if (!arrow) return false;
    if (m->zoom) mux_zoom_toggle(m);
    mux_view_wanted(m, &w, &h);
    if (arrow == 'C' || arrow == 'D') w += arrow == 'C' ? 1 : -1;
    else h += arrow == 'B' ? 1 : -1;
    mux_view_size_set(m, w, h);
    return true;
}
