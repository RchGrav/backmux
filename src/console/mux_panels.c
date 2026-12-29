/* console/mux_panels.c - the panels as floating windows (mux_panel.h,
 * docs/map-spec.md section 10): opening and closing them, where they open,
 * which one has the keyboard, which pointer reports are theirs, and the
 * order they and chat are drawn in.
 *
 * A panel stays open until its map on the bar (or, for the zoom bar, the
 * prefix then Z) is pressed again, its close control is clicked, or Esc is
 * pressed while it has the keyboard. A press on a panel brings it up, over
 * the other panels and chat, and gives it the keyboard; a press on chat
 * brings chat up. A panel with the keyboard takes its keys and Esc; any
 * other key goes back to the active pane, as a press on a pane does. Why
 * they stay open: the person can click through windows and zones and watch
 * the screen follow, or drag a pane from one panel into the other. */
#include "mux.h"
#include "backmux/app_web.h"
#include "backmux/app_launcher.h"

static int body_w(int which) {
    return which == PANEL_WINDOWS ? WINDOWS_PANEL_W : which == PANEL_ZONES ? ZONE_PANEL_W : ZOOM_PANEL_W;
}

static int body_h(int which) {
    return which == PANEL_WINDOWS ? WINDOWS_PANEL_H : which == PANEL_ZONES ? ZONE_PANEL_H : ZOOM_PANEL_H;
}

bool mux_panel_is_open(const struct mux *m, int which) {
    return which > PANEL_NONE && which < PANELS && m->pn.f[which].open;
}

int mux_panel_body_row(const struct mux *m, int which) {
    return m->pn.f[which].y + 1;
}

int mux_panel_body_col(const struct mux *m, int which) {
    return m->pn.f[which].x;
}

/* Where a panel opens, unless the person moved it before: above the bar,
 * the Window Panel's left edge under the left map on the bar, the zone
 * panel right of the Window Panel, and the zoom bar at the right edge.
 * The Window Panel opens further left when that leaves Terminal zones no
 * room beside it. */
static void open_at(const struct mux *m, int which, int *x, int *y) {
    int wx = 1;
    if (which == PANEL_ZOOM) {
        *x = m->tcols > ZOOM_PANEL_W ? m->tcols - ZOOM_PANEL_W : 0;
        *y = m->arows - (ZOOM_PANEL_H + 1);
        return;
    }
    for (int i = 0; i < m->nhits; i++)
        if (m->hits[i].act == BA_WINMAP) wx = m->hits[i].x0 - 1;
    if (wx > m->tcols - (WINDOWS_PANEL_W + 1 + ZONE_PANEL_W)) wx = m->tcols - (WINDOWS_PANEL_W + 1 + ZONE_PANEL_W);
    const struct float_win *w = &m->pn.f[PANEL_WINDOWS];
    if (which == PANEL_ZONES) wx = (w->open ? w->x : w->placed ? w->ux : wx) + WINDOWS_PANEL_W + 1;
    *x = wx < 0 ? 0 : wx;
    *y = m->arows - (body_h(which) + 1);
}

/* The keyboard to a panel, or back from them all (PANEL_NONE). */
static void give_keys(struct mux *m, int which) {
    m->pn.keys = which;
    if (which != PANEL_NONE) {
        m->pn.top = which;
        m->pn.chat_top = false;
        if (m->chat && chat_has_keyboard(m->chat)) chat_toggle(m->chat); /* chat's keyboard comes here */
    }
    m->dirty = true;
}

/* Opening a panel closes the Record Manager and the pane list, as opening
 * either closes the panels (mux_open_floater). */
void mux_panel_open(struct mux *m, int which) {
    struct float_win *f = &m->pn.f[which];
    m->fl = FL_NONE;
    if (!f->open) {
        int x, y;
        open_at(m, which, &x, &y);
        float_open(f, x, y, body_w(which), body_h(which) + 1);
        if ((which == PANEL_WINDOWS || which == PANEL_ZONES) &&
            !mux_panel_is_open(m, which == PANEL_WINDOWS ? PANEL_ZONES : PANEL_WINDOWS))
            mux_windows_panel_opened(m);
    }
    m->pn.temp[which] = false;
    give_keys(m, which);
}

/* A key on one map panel that goes to the other (z or t on the windows
 * panel, w, Enter or a digit on Terminal zones). A panel the keys
 * leave closes if this opened it; one already open stays, as the person
 * put it there, and only gets the keys. */
void mux_panel_switch(struct mux *m, int from, int to) {
    bool was = m->pn.f[to].open, temp = m->pn.temp[to];
    if (m->pn.temp[from]) mux_panel_close(m, from);
    mux_panel_open(m, to);
    m->pn.temp[to] = was ? temp : true;
}

bool mux_panels_shown(const struct mux *m) {
    for (int i = PANEL_WINDOWS; i < PANELS; i++)
        if (m->pn.f[i].open) return true;
    return false;
}

bool mux_panel_lit(const struct mux *m, int which) {
    return m->pn.f[which].open && !m->pn.temp[which];
}

void mux_panel_close(struct mux *m, int which) {
    struct float_win *f = &m->pn.f[which];
    if (which == PANEL_WINDOWS) mux_slot_finish(m);
    float_close(f);
    m->pn.temp[which] = false;
    if (m->pn.keys == which) m->pn.keys = PANEL_NONE;
    if (m->pn.held == which) m->pn.held = PANEL_NONE;
    if (which == PANEL_WINDOWS) m->pn.drag.on = m->pn.handle = false;
    else if (which == PANEL_ZONES) m->pn.choice = (struct bm_zone_choice){0}, m->pn.hover = 0;
    if (m->pn.top == which) m->pn.top = PANEL_NONE;
    for (int i = PANEL_WINDOWS; i < PANELS && m->pn.top == PANEL_NONE; i++)
        if (m->pn.f[i].open) m->pn.top = i;
    m->dirty = true;
}

/* Its map on the bar, or the prefix then w or t: a temporary panel is
 * pinned, an open one closes, a closed one opens. */
void mux_panel_toggle(struct mux *m, int which) {
    if (m->pn.f[which].open && !m->pn.temp[which]) mux_panel_close(m, which);
    else mux_panel_open(m, which);
}

void mux_panels_stop(struct mux *m) {
    m->pn.drag.on = m->pn.handle = false;
    m->pn.held = PANEL_NONE;
    for (int i = PANEL_WINDOWS; i < PANELS; i++) m->pn.f[i].grab = FW_NONE;
    m->pn.choice = (struct bm_zone_choice){0};
    m->pn.hover = 0;
    mux_pane_menu_close(m);
}

/* ---- keys ---------------------------------------------------------------- */

bool mux_panel_key(struct mux *m, const unsigned char *k, size_t n) {
    if (m->pn.choice.owner) return mux_zone_panel_key(m, k, n);
    if (mux_pane_menu_is_open(m)) return mux_pane_menu_key(m, k, n);
    int which = m->pn.keys;
    if (!mux_panel_is_open(m, which)) {
        m->pn.keys = PANEL_NONE;
        return false;
    }
    if (which == PANEL_WINDOWS && mux_slot_editing(m) && n == 4 && !memcmp(k, "\033[3~", 4)) {
        mux_slot_delete(m, mux_slot_number(m));
        return true;
    }
    if (n == 1 && k[0] == 0x1b) {
        if (which != PANEL_WINDOWS || !mux_windows_panel_uncut(m)) mux_panel_close(m, which);
        return true;
    }
    if (n == 1 && k[0] == 0x10) { /* Ctrl-P: pin/unpin */
        bool pinned = bm_float_toggle_pin(m->floats, m->pn.f[which].bm_id);
        mux_notice(m, pinned ? "Pinned" : "Unpinned");
        m->dirty = true;
        return true;
    }
    if (n == 1 && k[0] == '?' && which != PANEL_ZOOM) { /* the panel's own keys (mux_help.c) */
        m->help = true;
        m->help_ui.focused = true;
        m->dirty = true;
        return true;
    }
    m->dirty = true;
    bool taken = which == PANEL_WINDOWS ? mux_windows_panel_key(m, k, n)
                 : which == PANEL_ZONES ? mux_zone_panel_key(m, k, n)
                                        : mux_zoom_panel_key(m, k, n);
    if (taken) return true;
    give_keys(m, PANEL_NONE); /* not a panel's key: the active pane's, and the keyboard with it */
    return false;
}

/* ---- the pointer --------------------------------------------------------- */

/* The open panel drawn at a cell, the one on top first; PANEL_NONE if none. */
static int panel_at(const struct mux *m, int row, int col) {
    int order[PANELS] = {m->pn.top, PANEL_WINDOWS, PANEL_ZONES, PANEL_ZOOM};
    for (int i = 0; i < PANELS; i++)
        if (order[i] != PANEL_NONE && float_part_at(&m->pn.f[order[i]], row, col) != FP_NONE) return order[i];
    return PANEL_NONE;
}

/* Chat is drawn over the panels at this cell. */
static bool under_chat(const struct mux *m, int row, int col) {
    return m->pn.chat_top && m->chat && chat_covers(m->chat, row, col);
}

/* A held gesture or a confirmation owns pointer input across panels. */
bool mux_panels_first(struct mux *m, int b, int row, int col, bool release) {
    (void)b;
    (void)release;
    if (m->fl != FL_NONE || m->prompt != PROMPT_NONE) return false;
    if (mux_pane_menu_is_open(m) || m->pn.choice.owner || m->pn.held != PANEL_NONE) return true;
    if (m->chat && chat_dragging(m->chat)) return false;
    return panel_at(m, row, col) != PANEL_NONE && !under_chat(m, row, col);
}

/* The help control on the Window Panel's title bar, left of its controls.
 * Terminal zones omits "(?)" so its full title fits; '?' still shows help. */
static const char *help_label(int which) {
    return which == PANEL_WINDOWS ? "(?) Help" : NULL;
}

static int help_col(const struct mux *m, int which) {
    const struct float_win *f = &m->pn.f[which];
    int right = (f->mgr && f->w >= 28) ? 10 : (f->mgr && f->w >= 16) ? 7 : 3;
    return f->x + f->w - right - (int)strlen(help_label(which));
}

static const char zoom_off[] = "Zoom off";

/* Use the same title cells for drawing and hit testing. */
static int zoom_off_col(const struct mux *m, int which) {
    if (which != PANEL_WINDOWS || !mux_is_zoomed(m)) return -1;
    const struct float_win *f = &m->pn.f[which];
    int x = help_col(m, which) - (int)sizeof(zoom_off);
    return x >= f->x + 14 ? x : -1;
}

static bool on_help(const struct mux *m, int which, int row, int col) {
    if (!help_label(which) || row != m->pn.f[which].y) return false;
    int c = help_col(m, which);
    return col >= c && col < c + (int)strlen(help_label(which));
}

/* A pointer report, routed: true when it was the panels'. */
bool mux_panels_mouse(struct mux *m, int b, int row, int col, bool release) {
    if (m->fl != FL_NONE) return false;
    if (m->pn.choice.owner) {
        mux_zone_panel_mouse(m, b, row, col, release);
        return true;
    }
    if (mux_pane_menu_is_open(m)) return mux_pane_menu_mouse(m, b, row, col, release);
    bool motion = (b & 32) != 0, press = (b & 96) == 0 && !release;
    if (motion && (b & 3) == 3 && m->pn.held != PANEL_NONE) { /* no button held: its release went elsewhere */
        m->pn.f[m->pn.held].grab = FW_NONE;
        m->pn.drag.on = m->pn.handle = false;
        m->pn.hover = 0;
        m->pn.held = PANEL_NONE;
    }
    int which = m->pn.held;
    if (which == PANEL_NONE) {
        which = panel_at(m, row, col);
        if (which == PANEL_NONE || under_chat(m, row, col)) {
            if (press && !(mux_bar_on(m) && row == m->trows - 1)) give_keys(m, PANEL_NONE);
            return false;
        }
        if (!press) return true; /* motion, a release or the wheel over a panel: nobody's */
    }
    if (press) {
        m->pn.held = which;
        m->pn.temp[which] = false; /* a click pins it */
        give_keys(m, which);
        int x = zoom_off_col(m, which);
        if ((b & 3) == 0 && x >= 0 && row == m->pn.f[which].y &&
            col >= x && col < x + (int)strlen(zoom_off)) {
            m->pn.held = PANEL_NONE;
            mux_zoom_exit(m);
            m->dirty = m->advertise = true;
            return true;
        }
        if (on_help(m, which, row, col)) {
            m->help = true; /* the panel's keys, now that it has the keyboard */
            m->help_ui.focused = true;
            m->pn.held = PANEL_NONE;
            m->dirty = true;
            return true;
        }
    }
    m->dirty = true;
    enum float_event ev = float_pointer(&m->pn.f[which], b, row, col, release, m->arows, m->tcols);
    if (ev == FE_CLOSED) mux_panel_close(m, which);
    else if (ev == FE_SHELVED) {
        if (which == PANEL_WINDOWS) mux_slot_finish(m);
        if (m->pn.keys == which) m->pn.keys = PANEL_NONE;
        if (m->pn.held == which) m->pn.held = PANEL_NONE;
    } else if (ev == FE_PINNED) {
        mux_notice(m, float_is_pinned(&m->pn.f[which]) ? "Pinned" : "Unpinned");
    } else if (ev == FE_NONE && which == PANEL_WINDOWS) mux_windows_panel_mouse(m, b, row, col, release);
    else if (ev == FE_NONE && which == PANEL_ZONES) mux_zone_panel_mouse(m, b, row, col, release);
    if (release && m->pn.held == which) m->pn.held = PANEL_NONE;
    return true;
}

bool mux_panels_want_motion(const struct mux *m) {
    return m->fl == FL_NONE && mux_pane_menu_is_open(m);
}

/* ---- drawing --------------------------------------------------------------- */

static void draw_one(struct mux *m, int which) {
    struct float_win *f = &m->pn.f[which];
    if (!f->open) return;
    float_fit(f, body_w(which), body_h(which) + 1, m->arows, m->tcols);
    char title[48];
    if (which == PANEL_WINDOWS && mux_slot_editing(m))
        snprintf(title, sizeof(title), "Layout Panel %d · zone %d", mux_slot_number(m), mux_view_zone(m) + 1);
    else if (which == PANEL_WINDOWS) snprintf(title, sizeof(title), "Window Panel \xc2\xb7 zone %d", mux_view_zone(m) + 1);
    else snprintf(title, sizeof(title), which == PANEL_ZONES ? "Terminal zones" : "Zoom bar");
    int x = zoom_off_col(m, which);
    if (x >= 0 && x - f->x < 24) {
        if (mux_slot_editing(m)) snprintf(title, sizeof(title), "Layout Panel %d", mux_slot_number(m));
        else snprintf(title, sizeof(title), "Window Panel");
    }
    float_draw_title(f, m->comp, title, m->pn.keys == which);
    if (x >= 0) mux_put(m, f->y, x, (int)strlen(zoom_off), zoom_off, &ST_BTN_ON);
    const char *help = help_label(which);
    if (help)
        comp_text(m->comp, f->y, help_col(m, which), (int)strlen(help), help, strlen(help), float_title_style(m->pn.keys == which));
    if (which == PANEL_WINDOWS) mux_windows_panel_draw(m);
    else if (which == PANEL_ZONES) mux_zone_panel_draw(m);
    else mux_zoom_panel_draw(m);
}

void mux_panels_draw(struct mux *m, struct comp_want *want) {
    if (m->fl != FL_NONE) return;
    int last = m->pn.top == PANEL_NONE ? PANEL_ZONES : m->pn.top;
    for (int i = PANEL_WINDOWS; i < PANELS; i++)
        if (i != last) draw_one(m, i);
    draw_one(m, last);
    if (m->pn.keys != PANEL_NONE) want->cursor_visible = false;
}

void mux_rust_panels_open(struct mux *m, const struct pane *first) {
    m->changes = bm_changes_open(m->store->base);
    char init_cwd[BACKMUX_PATH_MAX] = "";
    if (first && first->pid > 0) (void)backmux_proc_cwd(first->pid, init_cwd, sizeof(init_cwd));
    const char *cwd = init_cwd[0] ? init_cwd : NULL;
    m->todo = bm_todo_open(m->store->base, cwd);
    m->web = bm_web_open(m->store->base, cwd);
    m->launcher = bm_launcher_open(m->store->base, cwd);
    if (m->todo) {
        char note[192];
        if (bm_todo_take_notice(m->todo, note, sizeof(note)) > 0) mux_notice(m, "%s", note);
    }
}

void mux_rust_panels_close(struct mux *m) {
    if (m->changes) { bm_changes_close(m->changes); m->changes = NULL; }
    if (m->todo) { bm_todo_close(m->todo); m->todo = NULL; }
    if (m->web) { bm_web_close(m->web); m->web = NULL; }
    if (m->launcher) { bm_launcher_close(m->launcher); m->launcher = NULL; }
    if (m->comp_cap) { bm_comp_capture_close(m->comp_cap); m->comp_cap = NULL; }
}
