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

static void restore_focus_id(struct mux *m, const char *id) {
    if (id && id[0]) {
        for (int i = 0; i < MUX_SLOTS; i++) {
            if (m->base[i] && !strcmp(m->base[i]->id, id)) {
                m->active = m->base[i];
                if (m->chat && m->active->agent[0]) chat_show_call(m->chat, m->active->id, m->active->name);
                else if (m->chat) m->app = m->active, chat_set_screen(m->chat, m->active->scr, m->active->name);
                return;
            }
        }
    }
    mux_focus_in_view(m);
}

void mux_zoom_exit(struct mux *m) {
    const char *zid = bm_zoom_pane_id(m->zoom_peek);
    struct pane *zp = NULL;
    for (int i = 0; i < MUX_SLOTS && !zp; i++)
        if (m->base[i] && zid[0] && !strcmp(m->base[i]->id, zid)) zp = m->base[i];
    struct bm_zoom_rect from = zp ? (struct bm_zoom_rect){zp->row, zp->col, zp->row + zp->rows, zp->col + zp->cols}
                                  : (struct bm_zoom_rect){0};
    char restore[ID_STR_LEN] = "";
    if (!bm_zoom_exit(m->zoom_peek, restore, sizeof(restore))) return;
    mux_relayout(m);
    restore_focus_id(m, restore);
    mux_relayout(m);
    if (zp && zp->visible) {
        struct bm_zoom_rect to = {zp->row, zp->col, zp->row + zp->rows, zp->col + zp->cols};
        mux_zoom_motion_start(m, zp, from, to);
    } else {
        bm_zoom_motion_cancel(m->zoom_motion);
    }
    mux_floats_on_pane_focus(m, m->active);
}

/* Toggle non-destructive full-screen zoom/peek for pane p without mutating
 * (m->vx, m->vy, m->vw_want, m->vh_want). */
void mux_zoom_pane(struct mux *m, struct pane *p) {
    if (!p || !p->id[0] || mux_base_slot(m, p) < 0) return;
    const char *cur = m->active ? m->active->id : "";
    bool allow = mux_pane_total(m) > 1;
    bool was_visible = p->visible;
    struct bm_zoom_rect from = {p->row, p->col, p->row + p->rows, p->col + p->cols};
    char restore[ID_STR_LEN] = "";
    int rc = bm_zoom_toggle(m->zoom_peek, p->id, cur, allow, restore, sizeof(restore));
    if (rc < 0) return;
    mux_relayout(m);
    if (rc == 0) {
        restore_focus_id(m, restore);
        mux_relayout(m);
    } else if (m->chat && p->agent[0]) {
        chat_show_call(m->chat, p->id, p->name);
    } else if (m->chat) {
        m->app = p;
        chat_set_screen(m->chat, p->scr, p->name);
    }
    if (was_visible && p->visible) {
        struct bm_zoom_rect to = {p->row, p->col, p->row + p->rows, p->col + p->cols};
        mux_zoom_motion_start(m, p, from, to);
    } else {
        bm_zoom_motion_cancel(m->zoom_motion);
    }
    mux_floats_on_pane_focus(m, m->active);
    m->dirty = m->advertise = true;
}

/* The prefix then z. One pane total: nothing to zoom from. */
void mux_zoom_toggle(struct mux *m) {
    if (mux_is_zoomed(m)) {
        mux_zoom_exit(m);
        return;
    }
    if (m->active && m->active->visible && mux_pane_here(m) > 1) mux_zoom_pane(m, m->active);
}

/* The view's size as the zoom bar shows it: " 2x2 ". */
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
    if (mux_is_zoomed(m)) mux_zoom_exit(m);
    mux_view_wanted(m, &w, &h);
    if (arrow == 'C' || arrow == 'D') w += arrow == 'C' ? 1 : -1;
    else h += arrow == 'B' ? 1 : -1;
    mux_view_size_set(m, w, h);
    return true;
}
