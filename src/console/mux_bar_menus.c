/* console/mux_bar_menus.c - thin C adapters for Rust-owned bm_bar Menu
 * (' ☰ '), Button Manager, Shelf (N) popup, and floating-window lifecycle /
 * obstruction-dodge syncing (crates/backmux-app/src/{bar,bar_menu,float_mgr}.rs). */
#include "mux.h"
#include "mux_fx.h"
#include "backmux/app_features.h"

void mux_ui_managers_open(struct mux *m) {
    m->floats = bm_float_mgr_open();
    m->bar = bm_bar_open();
    const char *home = backmux_console_home();
    if (home && home[0]) {
        char val[512] = "";
        if (backmux_settings_get(home, "bar-layout", val, sizeof(val)) == 0 && val[0])
            bm_bar_load(m->bar, val);
    }
    float_bind(&m->pn.f[PANEL_WINDOWS], m->floats, BM_FLOAT_WINDOWS);
    float_bind(&m->pn.f[PANEL_ZONES], m->floats, BM_FLOAT_ZONES);
    float_bind(&m->pn.f[PANEL_ZOOM], m->floats, BM_FLOAT_ZOOM);
    float_bind(&m->todo_win, m->floats, BM_FLOAT_TODO);
    float_bind(&m->changes_win, m->floats, BM_FLOAT_AGENTS);
    float_bind(&m->records_win, m->floats, BM_FLOAT_RECORDS);
    float_bind(&m->web_win, m->floats, BM_FLOAT_WEB);
    float_bind(&m->launcher_win, m->floats, BM_FLOAT_LAUNCHER);
    if (m->chat) chat_set_float_mgr(m->chat, m->floats);
}

void mux_ui_managers_close(struct mux *m) {
    bm_float_mgr_close(m->floats);
    m->floats = NULL;
    bm_bar_close(m->bar);
    m->bar = NULL;
}

void mux_bar_save_layout(const struct mux *m) {
    const char *home = backmux_console_home();
    if (!home || !home[0] || !m->bar) return;
    char buf[512];
    if (bm_bar_save(m->bar, buf, sizeof(buf)) < sizeof(buf))
        (void)backmux_settings_put(home, "bar-layout", buf);
}

void mux_floats_sync(struct mux *m) {
    if (!m->floats) return;
    for (int i = PANEL_WINDOWS; i < PANELS; i++) float_sync(&m->pn.f[i]);
    float_sync(&m->todo_win);
    float_sync(&m->changes_win);
    float_sync(&m->web_win);
    float_sync(&m->records_win);
    float_sync(&m->launcher_win);
    if (m->chat) {
        if (bm_float_is_shelved(m->floats, BM_FLOAT_CHAT)) {
            if (chat_has_keyboard(m->chat)) chat_toggle(m->chat);
        } else if (chat_visible(m->chat) && !bm_float_is_pinned(m->floats, BM_FLOAT_CHAT)) {
            int16_t fx = 0, fy = 0;
            uint16_t fw = 0, fh = 0;
            if (bm_float_rect(m->floats, BM_FLOAT_CHAT, &fx, &fy, &fw, &fh)) {
                int cx = 0, cy = 0, cw = 0, ch = 0;
                chat_rect(m->chat, &cx, &cy, &cw, &ch);
                if (fx != cx || fy != cy || fw != cw || fh != ch) {
                    chat_step_aside(m->chat, fx, fy, fw, fh, m->now);
                }
            }
        }
    }
}

static uint8_t active_float_id(const struct mux *m) {
    if (m->fl == FL_MANAGER) return BM_FLOAT_RECORDS;
    switch (m->pn.keys) {
    case PANEL_WINDOWS:  return BM_FLOAT_WINDOWS;
    case PANEL_ZONES:    return BM_FLOAT_ZONES;
    case PANEL_ZOOM:     return BM_FLOAT_ZOOM;
    case PANEL_TODO:     return BM_FLOAT_TODO;
    case PANEL_AGENTS:   return BM_FLOAT_AGENTS;
    case PANEL_WEB:      return BM_FLOAT_WEB;
    case PANEL_LAUNCHER: return BM_FLOAT_LAUNCHER;
    default: break;
    }
    if (m->chat && chat_has_keyboard(m->chat)) {
        return BM_FLOAT_CHAT;
    }
    return BM_FLOAT_NONE;
}

void mux_floats_on_pane_focus(struct mux *m, const struct pane *p) {
    if (!m->floats || !p || !p->visible) {
        return;
    }
    if (m->chat && chat_visible(m->chat) && !bm_float_is_shelved(m->floats, BM_FLOAT_CHAT)) {
        int cx = 0, cy = 0, cw = 0, ch = 0;
        chat_rect(m->chat, &cx, &cy, &cw, &ch);
        if (!bm_float_is_open(m->floats, BM_FLOAT_CHAT)) {
            bm_float_open(m->floats, BM_FLOAT_CHAT, (int16_t)cx, (int16_t)cy,
                          (uint16_t)cw, (uint16_t)ch, 28, 6);
        }
    }
    int top = mux_info_on(m) ? p->brow : p->row;
    if (bm_float_on_pane_focus(m->floats, p->id, (int16_t)top, (int16_t)p->col,
                               (uint16_t)(p->row + p->rows - top), (uint16_t)p->cols,
                               (uint16_t)(m->arows > 0 ? m->arows : 0),
                               (uint16_t)(m->tcols > 0 ? m->tcols : 0),
                               m->now, active_float_id(m))) {
        mux_floats_sync(m);
        if (m->pn.keys >= PANEL_WINDOWS && !m->pn.f[m->pn.keys].open) {
            m->pn.keys = PANEL_NONE;
        }
        if (m->pn.keys == PANEL_TODO && !m->todo_win.open) {
            m->pn.keys = PANEL_NONE;
        }
        if (m->pn.keys == PANEL_AGENTS && !m->changes_win.open) {
            m->pn.keys = PANEL_NONE;
        }
        if (m->pn.keys == PANEL_WEB && !m->web_win.open) {
            m->pn.keys = PANEL_NONE;
        }
        if (m->pn.keys == PANEL_LAUNCHER && !m->launcher_win.open) {
            m->pn.keys = PANEL_NONE;
        }
        m->dirty = true;
    }
}

void mux_floats_unshelve(struct mux *m, int id, bool pin) {
    if (!m->floats || id < 0 || id >= BM_FLOAT_COUNT) {
        return;
    }
    uint8_t fid = (uint8_t)id;
    if (pin) {
        bm_float_set_pinned(m->floats, fid, true);
    }
    bm_float_unshelve(m->floats, fid, m->now);
    mux_floats_sync(m);
    if (id == BM_FLOAT_RECORDS && m->manager) {
        m->records_background = false;
        m->fl = FL_MANAGER;
        m->pn.keys = PANEL_NONE;
    }
    else if (id == BM_FLOAT_WINDOWS) m->pn.keys = m->pn.top = PANEL_WINDOWS, m->pn.chat_top = false;
    else if (id == BM_FLOAT_ZONES) m->pn.keys = m->pn.top = PANEL_ZONES, m->pn.chat_top = false;
    else if (id == BM_FLOAT_ZOOM) m->pn.keys = m->pn.top = PANEL_ZOOM, m->pn.chat_top = false;
    else if (id == BM_FLOAT_TODO) m->pn.keys = PANEL_TODO, m->todo_top = true, m->pn.chat_top = false;
    else if (id == BM_FLOAT_AGENTS) m->pn.keys = PANEL_AGENTS, m->todo_top = false, m->pn.chat_top = false;
    else if (id == BM_FLOAT_WEB) m->pn.keys = PANEL_WEB, m->pn.chat_top = false;
    else if (id == BM_FLOAT_LAUNCHER) {
        m->pn.keys = PANEL_LAUNCHER;
        m->pn.chat_top = false;
    }
    else if (id == BM_FLOAT_CHAT && m->chat) {
        chat_come_back(m->chat, m->now);
        m->pn.chat_top = true;
        m->pn.keys = PANEL_NONE;
    }
    m->dirty = true;
}

static void dispatch_menu_action(struct mux *m, int act) {
    m->fl = FL_NONE;
    switch (act) {
    case BM_MENU_CHAT:    mux_chat_key_pressed(m); break;
    case BM_MENU_RECORDS: (void)mux_command(m, 'r'); break;
    case BM_MENU_EXPORT:  mux_manager_export_active(m); break;
    case BM_MENU_RECOVER_LOST: mux_recovery_open_menu(m); break;
    case BM_MENU_ZOOM_BAR: mux_panel_open(m, PANEL_ZOOM); break;
    case BM_MENU_BUTTONS:
        bm_btns_open(m->bar);
        m->fl = FL_BUTTONS;
        break;
    case BM_MENU_PREFIX:
        bm_prefix_open(m->bar, m->prefix);
        m->fl = FL_PREFIX;
        break;
    case BM_MENU_TODO:
        if (bm_has_feature(BM_FEAT_AI)) {
            mux_todo_toggle(m);
        } else {
            mux_notice(m, "Todo is not enabled in this build.");
        }
        break;
    case BM_MENU_AGENTS:
        if (bm_has_feature(BM_FEAT_AI)) {
            mux_agents_toggle(m);
        } else {
            mux_notice(m, "Agents are not enabled in this build.");
        }
        break;
    case BM_MENU_LAUNCHER:
        if (bm_has_feature(BM_FEAT_AI)) {
            mux_launcher_toggle(m);
        } else {
            mux_notice(m, "Agent Launcher is not enabled in this build.");
        }
        break;
    case BM_MENU_WEATHER: mux_weather_open(m); break;
    case BM_MENU_EFFECTS:
        if (bm_has_feature(BM_FEAT_FX)) {
            mux_fx_menu_open(m, false);
        } else {
            mux_notice(m, "Effects are not enabled in this build.");
        }
        break;
    case BM_MENU_VAULT:   mux_notice(m, "Vault: run 'backmux vault' or use the CLI"); break;
    case BM_MENU_SERVER:
        if (bm_has_feature(BM_FEAT_WEB)) {
            mux_web_toggle(m);
        } else {
            mux_notice(m, "Web server is not enabled in this build.");
        }
        break;
    case BM_MENU_HELP:    m->help = true; break;
    default: break;
    }
    m->dirty = true;
}

void mux_menu_toggle(struct mux *m, int anchor_x) {
    if (m->fl == FL_MENU) {
        bm_menu_close(m->bar);
        m->fl = FL_NONE;
    } else {
        bm_menu_open(m->bar, (int16_t)anchor_x);
        m->fl = FL_MENU;
    }
    m->dirty = true;
}

void mux_shelf_toggle(struct mux *m, int anchor_x) {
    if (m->fl == FL_SHELF) {
        bm_shelf_close(m->floats);
        m->fl = FL_NONE;
    } else if (bm_float_shelf_count(m->floats) > 0) {
        bm_shelf_open(m->floats, (int16_t)anchor_x);
        m->fl = FL_SHELF;
    }
    m->dirty = true;
}

void mux_menu_draw(struct mux *m) {
    uint16_t y = 0, x = 0, h = 0, w = 0;
    bm_menu_place(m->bar, (uint16_t)(m->arows > 0 ? m->arows : 0),
                  (uint16_t)(m->tcols > 0 ? m->tcols : 0), &y, &x, &h, &w);
    mux_draw_frame(m, y, x, h, w, "Menu", NULL);
    uint8_t count = bm_menu_count(m->bar), sel = bm_menu_selected(m->bar);
    for (uint8_t i = 0; i < count && i + 2 < h; i++) {
        const struct comp_style *st = i == sel ? &ST_SEL : &ST_BOX;
        comp_fill(m->comp, y + 1 + i, x + 1, w - 2, st);
        mux_put(m, y + 1 + i, x + 2, w - 4, bm_menu_label(m->bar, i), st);
    }
}

void mux_menu_key(struct mux *m, const unsigned char *k, size_t n) {
    bool close = false;
    uint8_t act = bm_menu_key(m->bar, k, n, &close);
    if (close) {
        m->fl = FL_NONE;
    }
    if (act != BM_MENU_NONE) {
        dispatch_menu_action(m, act);
    }
    m->dirty = true;
}

void mux_menu_mouse(struct mux *m, int b, int row, int col, bool release) {
    if (release || (b & 96) != 0) {
        return;
    }
    uint16_t y = 0, x = 0, h = 0, w = 0;
    bm_menu_place(m->bar, (uint16_t)(m->arows > 0 ? m->arows : 0),
                  (uint16_t)(m->tcols > 0 ? m->tcols : 0), &y, &x, &h, &w);
    if (row > y && row < y + h - 1 && col > x && col < x + w - 1) {
        uint8_t idx = (uint8_t)(row - y - 1);
        bm_menu_set_selected(m->bar, idx);
        bm_menu_close(m->bar);
        dispatch_menu_action(m, bm_menu_action(m->bar, idx));
    } else {
        bm_menu_close(m->bar);
        m->fl = FL_NONE;
    }
    m->dirty = true;
}

static void buttons_rect(const struct mux *m, int *y, int *x, int *h, int *w) {
    int count = (int)bm_btns_count();
    *w = m->tcols < 52 ? m->tcols : 52;
    *h = count + 4;
    if (*h > m->arows) {
        *h = m->arows;
    }
    *x = (m->tcols - *w) / 2;
    *y = (m->arows - *h) / 2;
}

void mux_buttons_draw(struct mux *m) {
    int y = 0, x = 0, h = 0, w = 0;
    buttons_rect(m, &y, &x, &h, &w);
    mux_draw_frame(m, y, x, h, w, "Button Manager", "Space Show  s Side  r Reset  Esc");
    uint8_t sel = bm_btns_selected(m->bar);
    int count = (int)bm_btns_count();
    int rows = h - 3;
    int first = (int)sel >= rows ? (int)sel - rows + 1 : 0;
    for (int i = 0; i < rows && first + i < count; i++) {
        uint8_t row_idx = (uint8_t)(first + i);
        uint8_t id = bm_btns_id_at(row_idx);
        if (id == BM_BTN_NONE) {
            continue;
        }
        bool automatic = id == BM_BTN_CHAT && bm_bar_auto_chat(m->bar);
        bool vis = bm_bar_btn_visible(m->bar, id);
        uint8_t side = bm_bar_btn_side(m->bar, id);
        const struct comp_style *st = row_idx == sel ? &ST_SEL : &ST_BOX;
        char line[96];
        snprintf(line, sizeof(line), " [%c] %-5s  %s", automatic ? 'A' : vis ? 'x' : ' ', side == 0 ? "Left" : "Right",
                 automatic ? "Chat (auto with agents)" : bm_btns_label(id));
        comp_fill(m->comp, y + 1 + i, x + 1, w - 2, st);
        mux_put(m, y + 1 + i, x + 1, w - 2, line, st);
    }
    mux_put(m, y + h - 2, x + 2, w - 4, "[A] Auto   [x] Always   [ ] Hidden", &ST_BOX_DIM);
}

void mux_buttons_key(struct mux *m, const unsigned char *k, size_t n) {
    bool close = false;
    if (bm_btns_key(m->bar, k, n, &close)) {
        mux_bar_save_layout(m);
    }
    if (close) {
        m->fl = FL_NONE;
    }
    m->dirty = true;
}

void mux_buttons_mouse(struct mux *m, int b, int row, int col, bool release) {
    if (release || (b & 96) != 0) {
        return;
    }
    int y = 0, x = 0, h = 0, w = 0;
    buttons_rect(m, &y, &x, &h, &w);
    if (row > y && row < y + h - 2 && col > x && col < x + w - 1) {
        uint8_t sel = bm_btns_selected(m->bar);
        int count = (int)bm_btns_count();
        int rows = h - 3;
        int first = (int)sel >= rows ? (int)sel - rows + 1 : 0;
        int row_idx = first + (row - y - 1);
        if (row_idx >= 0 && row_idx < count) {
            uint8_t bid = bm_btns_id_at((uint8_t)row_idx);
            if (bid != BM_BTN_NONE) {
                bm_btns_set_selected(m->bar, (uint8_t)row_idx);
                if (col >= x + 6 && col < x + 12) {
                    bm_bar_btn_switch_side(m->bar, bid);
                } else {
                    bm_bar_btn_toggle(m->bar, bid);
                }
                mux_bar_save_layout(m);
            }
        }
    } else {
        bm_btns_close(m->bar);
        m->fl = FL_NONE;
    }
    m->dirty = true;
}

static void apply_prefix_change(struct mux *m, uint8_t new_lead, bool reset) {
    char label[16], canon[32];
    m->prefix = new_lead;
    unsigned char dkeys[2] = {new_lead, m->detach_key};
    (void)backmux_console_set_detach_keys(dkeys, 2);
    if (m->chat) {
        chat_set_lead(m->chat, new_lead);
    }
    const char *home = backmux_console_home();
    if (home && home[0]) {
        if (reset) {
            (void)backmux_settings_put(home, "prefix-key", NULL);
        } else if (bm_prefix_canonical(new_lead, canon, sizeof(canon)) > 0) {
            (void)backmux_settings_put(home, "prefix-key", canon);
        }
    }
    mux_key_label(new_lead, label);
    mux_notice(m, "Prefix key set to %s", label);
}

static void prefix_rect(const struct mux *m, int *y, int *x, int *h, int *w) {
    int count = (int)bm_prefix_count();
    *w = m->tcols < 50 ? m->tcols : 50;
    *h = count + 4;
    if (*h > m->arows) {
        *h = m->arows;
    }
    *x = (m->tcols - *w) / 2;
    *y = (m->arows - *h) / 2;
}

void mux_prefix_draw(struct mux *m) {
    int y = 0, x = 0, h = 0, w = 0;
    prefix_rect(m, &y, &x, &h, &w);
    mux_draw_frame(m, y, x, h, w, "Prefix Key", "Enter Set  r Default  Esc");
    uint8_t sel = bm_prefix_selected(m->bar);
    int count = (int)bm_prefix_count();
    int rows = h - 3;
    int first = (int)sel >= rows ? (int)sel - rows + 1 : 0;
    for (int i = 0; i < rows && first + i < count; i++) {
        uint8_t idx = (uint8_t)(first + i);
        bool cur = bm_prefix_byte_at(idx) == m->prefix;
        const struct comp_style *st = idx == sel ? &ST_SEL : &ST_BOX;
        char line[96];
        snprintf(line, sizeof(line), " %c %s", cur ? '*' : ' ', bm_prefix_label_at(idx));
        comp_fill(m->comp, y + 1 + i, x + 1, w - 2, st);
        mux_put(m, y + 1 + i, x + 1, w - 2, line, st);
    }
    mux_put(m, y + h - 2, x + 2, w - 4, "Or press any Ctrl-<key> chord directly", &ST_BOX_DIM);
}

void mux_prefix_key(struct mux *m, const unsigned char *k, size_t n) {
    uint8_t lead = 0;
    bool reset = false, close = false;
    int chord = backmux_term_ctrl_chord_byte(k, n);
    bool changed = bm_prefix_key(m->bar, k, n, chord, &lead, &reset, &close);
    if (close) {
        m->fl = FL_NONE;
    }
    if (changed) {
        apply_prefix_change(m, lead, reset);
    }
    m->dirty = true;
}

void mux_prefix_mouse(struct mux *m, int b, int row, int col, bool release) {
    if (release || (b & 96) != 0) {
        return;
    }
    int y = 0, x = 0, h = 0, w = 0;
    prefix_rect(m, &y, &x, &h, &w);
    if (row > y && row < y + h - 2 && col > x && col < x + w - 1) {
        uint8_t sel = bm_prefix_selected(m->bar);
        int count = (int)bm_prefix_count();
        int rows = h - 3;
        int first = (int)sel >= rows ? (int)sel - rows + 1 : 0;
        int idx = first + (row - y - 1);
        if (idx >= 0 && idx < count) {
            uint8_t lead = bm_prefix_byte_at((uint8_t)idx);
            bm_prefix_close(m->bar);
            m->fl = FL_NONE;
            apply_prefix_change(m, lead, lead == 0);
        }
    } else {
        bm_prefix_close(m->bar);
        m->fl = FL_NONE;
    }
    m->dirty = true;
}

void mux_shelf_draw(struct mux *m) {
    uint16_t y = 0, x = 0, h = 0, w = 0;
    bm_shelf_place(m->floats, (uint16_t)(m->arows > 0 ? m->arows : 0),
                   (uint16_t)(m->tcols > 0 ? m->tcols : 0), &y, &x, &h, &w);
    mux_draw_frame(m, y, x, h, w, "Shelf", "Enter  p Pin");
    uint8_t count = bm_float_shelf_count(m->floats), sel = bm_shelf_selected(m->floats);
    for (uint8_t i = 0; i < count && i + 2 < h; i++) {
        uint8_t id = bm_float_shelf_id_at(m->floats, i);
        const struct comp_style *st = i == sel ? &ST_SEL : &ST_BOX;
        comp_fill(m->comp, y + 1 + i, x + 1, w - 2, st);
        mux_put(m, y + 1 + i, x + 2, w - 4, bm_float_shelf_label(id), st);
    }
}

void mux_shelf_key(struct mux *m, const unsigned char *k, size_t n) {
    bool pin = false, close = false;
    uint8_t id = bm_shelf_key(m->floats, k, n, &pin, &close);
    if (close) {
        m->fl = FL_NONE;
    }
    if (id != BM_FLOAT_NONE) {
        mux_floats_unshelve(m, id, pin);
    }
    m->dirty = true;
}

void mux_shelf_mouse(struct mux *m, int b, int row, int col, bool release) {
    if (release || (b & 96) != 0) {
        return;
    }
    uint16_t y = 0, x = 0, h = 0, w = 0;
    bm_shelf_place(m->floats, (uint16_t)(m->arows > 0 ? m->arows : 0),
                   (uint16_t)(m->tcols > 0 ? m->tcols : 0), &y, &x, &h, &w);
    if (row > y && row < y + h - 1 && col > x && col < x + w - 1) {
        uint8_t idx = (uint8_t)(row - y - 1);
        uint8_t id = bm_float_shelf_id_at(m->floats, idx);
        bm_shelf_close(m->floats);
        m->fl = FL_NONE;
        if (id != BM_FLOAT_NONE) {
            mux_floats_unshelve(m, id, false);
        }
    } else {
        bm_shelf_close(m->floats);
        m->fl = FL_NONE;
    }
    m->dirty = true;
}
