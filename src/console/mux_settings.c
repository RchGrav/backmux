/* console/mux_settings.c - non-modal draggable Settings window for prefix key,
 * Actions popup, and pane-end confirmation (no patronizing labels). */
#include "mux.h"

static void apply_prefix_change(struct mux *m, uint8_t new_lead, bool reset) {
    char label[16], canon[32];
    m->prefix = new_lead;
    unsigned char dkeys[2] = {new_lead, m->detach_key};
    (void)backmux_console_set_detach_keys(dkeys, 2);
    if (m->chat) chat_set_lead(m->chat, new_lead);
    const char *home = backmux_console_home();
    if (home && home[0]) {
        if (reset) (void)backmux_settings_put(home, "prefix-key", NULL);
        else if (bm_prefix_canonical(new_lead, canon, sizeof(canon)) > 0)
            (void)backmux_settings_put(home, "prefix-key", canon);
    }
    mux_key_label(new_lead, label);
    mux_notice(m, "Prefix key set to %s", label);
}

static void save_toggle(const char *key, bool on) {
    const char *home = backmux_console_home();
    if (home && home[0]) (void)backmux_settings_put(home, key, on ? "on" : "off");
}

static int total_rows(void) {
    return 3 + (int)bm_prefix_count();
}

static void settings_layout(struct mux *m) {
    struct mux_settings_ui *s = &m->settings_ui;
    int pcount = (int)bm_prefix_count();
    int w = m->tcols < 52 ? m->tcols : 52;
    if (w < 24) w = m->tcols;
    int h = pcount + 7;
    if (h > m->arows) h = m->arows;
    if (h < 8) h = m->arows;
    s->w = w;
    s->h = h;
    if (!s->placed) {
        s->x = (m->tcols - w) / 2;
        s->y = (m->arows - h) / 2;
    }
    if (s->x + w > m->tcols) s->x = m->tcols - w;
    if (s->y + h > m->arows) s->y = m->arows - h;
    if (s->x < 0) s->x = 0;
    if (s->y < 0) s->y = 0;
}

void mux_settings_toggle(struct mux *m) {
    struct mux_settings_ui *s = &m->settings_ui;
    m->fl = FL_NONE;
    if (!s->open) {
        bm_prefix_open(m->bar, m->prefix);
        s->open = true;
        s->focused = true;
        s->sel = 0;
        s->first = 0;
        m->help_ui.focused = false;
        m->pn.keys = PANEL_NONE;
        if (m->chat && chat_has_keyboard(m->chat)) chat_toggle(m->chat);
    } else if (!s->focused) {
        s->focused = true;
        m->help_ui.focused = false;
        m->pn.keys = PANEL_NONE;
        if (m->chat && chat_has_keyboard(m->chat)) chat_toggle(m->chat);
    } else {
        mux_settings_close(m);
    }
    m->dirty = true;
}

void mux_settings_close(struct mux *m) {
    struct mux_settings_ui *s = &m->settings_ui;
    bm_prefix_close(m->bar);
    s->open = false;
    s->focused = false;
    s->drag = false;
    m->dirty = true;
}

static void toggle_row(struct mux *m, int row_idx) {
    if (row_idx == 0) {
        m->actions_popup = !m->actions_popup;
        save_toggle("actions-popup", m->actions_popup);
    } else if (row_idx == 1) {
        m->confirm_end = !m->confirm_end;
        save_toggle("confirm-end", m->confirm_end);
    } else if (row_idx == 2) {
        bool keep = bm_zoom_motion_policy(m->zoom_motion) != BM_ZOOM_KEEP_RESOLUTION;
        bm_zoom_motion_set_policy(m->zoom_motion, keep ? BM_ZOOM_KEEP_RESOLUTION : BM_ZOOM_FIT_APPLICATION);
        save_toggle("zoom-keep-resolution", keep);
    } else {
        int pidx = row_idx - 3;
        if (pidx >= 0 && pidx < (int)bm_prefix_count()) {
            uint8_t lead = bm_prefix_byte_at((uint8_t)pidx);
            apply_prefix_change(m, lead, lead == 0);
        }
    }
    m->dirty = true;
}

void mux_settings_draw(struct mux *m, struct comp_want *want) {
    struct mux_settings_ui *s = &m->settings_ui;
    if (!s->open) return;
    settings_layout(m);
    if (s->w < 16 || s->h < 5) return;
    const char *hint = s->focused ? "Space/Enter Toggle  r Default prefix  Esc" : NULL;
    mux_draw_frame(m, s->y, s->x, s->h, s->w, "Settings", hint);
    const struct comp_style *tst = float_title_style(s->focused);
    if (s->w > 6) {
        comp_fill(m->comp, s->y, s->x, s->w, tst);
        mux_put(m, s->y, s->x + 1, s->w - 6, "Settings", tst);
        mux_put(m, s->y, s->x + s->w - 4, 3, "[\xc3\x97]", tst);
    }

    int inner = s->w - 2;
    char line[128];
    const struct comp_style *st0 = (s->focused && s->sel == 0) ? &ST_SEL : &ST_BOX;
    snprintf(line, sizeof(line), " [%c] Show Actions popup", m->actions_popup ? 'x' : ' ');
    comp_fill(m->comp, s->y + 1, s->x + 1, inner, st0);
    mux_put(m, s->y + 1, s->x + 1, inner, line, st0);

    const struct comp_style *st1 = (s->focused && s->sel == 1) ? &ST_SEL : &ST_BOX;
    snprintf(line, sizeof(line), " [%c] Confirm ending panes", m->confirm_end ? 'x' : ' ');
    comp_fill(m->comp, s->y + 2, s->x + 1, inner, st1);
    mux_put(m, s->y + 2, s->x + 1, inner, line, st1);

    bool keep_res = bm_zoom_motion_policy(m->zoom_motion) == BM_ZOOM_KEEP_RESOLUTION;
    const struct comp_style *st2 = (s->focused && s->sel == 2) ? &ST_SEL : &ST_BOX;
    snprintf(line, sizeof(line), " [%c] Maximize keeps resolution", keep_res ? 'x' : ' ');
    comp_fill(m->comp, s->y + 3, s->x + 1, inner, st2);
    mux_put(m, s->y + 3, s->x + 1, inner, line, st2);

    char pkl[16];
    mux_key_label(m->prefix, pkl);
    snprintf(line, sizeof(line), " Prefix key: %s (or press Ctrl-<key>)", pkl);
    mux_put(m, s->y + 4, s->x + 1, inner, line, &ST_HEAD);

    int pcount = (int)bm_prefix_count();
    int prows = s->h - 6;
    if (prows < 0) prows = 0;
    int psel = s->sel >= 3 ? s->sel - 3 : 0;
    if (psel < s->first) s->first = psel;
    if (prows > 0 && psel >= s->first + prows) s->first = psel - prows + 1;
    if (s->first > pcount - prows) s->first = pcount - prows;
    if (s->first < 0) s->first = 0;
    for (int i = 0; i < prows && s->first + i < pcount; i++) {
        int idx = s->first + i;
        bool cur = bm_prefix_byte_at((uint8_t)idx) == m->prefix;
        const struct comp_style *st = (s->focused && s->sel == idx + 3) ? &ST_SEL : &ST_BOX;
        snprintf(line, sizeof(line), " %c %s", cur ? '*' : ' ', bm_prefix_label_at((uint8_t)idx));
        comp_fill(m->comp, s->y + 5 + i, s->x + 1, inner, st);
        mux_put(m, s->y + 5 + i, s->x + 1, inner, line, st);
    }
    if (s->focused) want->cursor_visible = false;
}

bool mux_settings_key(struct mux *m, const unsigned char *k, size_t n) {
    struct mux_settings_ui *s = &m->settings_ui;
    if (!s->open || !s->focused) return false;
    m->dirty = true;
    int count = total_rows();
    if (n == 1 && k[0] == 0x1b) {
        mux_settings_close(m);
        return true;
    }
    if (n == 3 && k[0] == 0x1b && (k[1] == '[' || k[1] == 'O') && k[2] == 'A') {
        s->sel = (s->sel + count - 1) % count;
        return true;
    }
    if (n == 3 && k[0] == 0x1b && (k[1] == '[' || k[1] == 'O') && k[2] == 'B') {
        s->sel = (s->sel + 1) % count;
        return true;
    }
    if (n == 1 && (k[0] == ' ' || k[0] == '\r' || k[0] == '\n')) {
        toggle_row(m, s->sel);
        return true;
    }
    if (n == 1 && (k[0] == 'r' || k[0] == 'R')) {
        apply_prefix_change(m, 0, true);
        return true;
    }
    int chord = backmux_term_ctrl_chord_byte(k, n);
    if (chord >= 0 && chord < 0x20 && chord != '\r' && chord != '\n' && chord != 0x1b && chord != '\t') {
        apply_prefix_change(m, (uint8_t)chord, chord == 0);
        return true;
    }
    if (n == 1 && k[0] < 0x20 && k[0] != '\r' && k[0] != '\n' && k[0] != 0x1b && k[0] != '\t') {
        apply_prefix_change(m, k[0], k[0] == 0);
        return true;
    }
    return true;
}

bool mux_settings_mouse(struct mux *m, int b, int row, int col, bool release) {
    struct mux_settings_ui *s = &m->settings_ui;
    if (!s->open || m->fl != FL_NONE) return false;
    bool motion = (b & 32) != 0, wheel = (b & 64) != 0;
    bool press = !motion && !release && !wheel;
    if (s->drag) {
        if (motion) {
            s->x = col - s->dx;
            s->y = row - s->dy;
            s->placed = true;
            settings_layout(m);
            m->dirty = true;
            return true;
        }
        if (release || (b & 3) == 3) s->drag = false;
        return true;
    }
    if (!press) return false;
    bool inside = row >= s->y && row < s->y + s->h && col >= s->x && col < s->x + s->w;
    if (!inside) {
        if (s->focused) {
            s->focused = false;
            m->dirty = true;
        }
        return false;
    }
    s->focused = true;
    m->help_ui.focused = false;
    m->pn.keys = PANEL_NONE;
    if (m->chat && chat_has_keyboard(m->chat)) chat_toggle(m->chat);
    m->dirty = true;
    if (row == s->y) {
        if (col >= s->x + s->w - 4 && col <= s->x + s->w - 2) {
            mux_settings_close(m);
            return true;
        }
        s->drag = true;
        s->dx = col - s->x;
        s->dy = row - s->y;
        return true;
    }
    if (row == s->y + 1) toggle_row(m, (s->sel = 0));
    else if (row == s->y + 2) toggle_row(m, (s->sel = 1));
    else if (row == s->y + 3) toggle_row(m, (s->sel = 2));
    else if (row >= s->y + 5 && row < s->y + s->h - 1) {
        int idx = s->first + (row - (s->y + 5));
        if (idx >= 0 && idx < (int)bm_prefix_count()) toggle_row(m, (s->sel = idx + 3));
    }
    return true;
}
