/* console/mux_help.c - Actions popup (when actions-popup is on) and the
 * non-modal draggable Help floating window (layout, pin, close). */
#include "mux.h"
#include "backmux/help_text.h"

struct help_line {
    const char *key, *what; /* key NULL: a section heading (what) */
};

#define KEYS_MAX 56
static struct help_line g_keys[KEYS_MAX];
static char g_text[KEYS_MAX][2][48];

static int load_keys(const char *page, const char *pk, const char *dk, bool drop_help) {
    static const char default_prefix[] = "Ctrl-Space";
    bool prefix_page = !strcmp(page, "keys/prefix");
    const char *const *l = backmux_help_lines(page);
    int n = 0;
    for (; l && *l && n < KEYS_MAX; l++) {
        size_t len = strcspn(*l, "\n");
        if (len == 0) continue;
        if ((*l)[0] != ' ') {
            snprintf(g_text[n][1], sizeof(g_text[n][1]), "%.*s", (int)len, *l);
            g_keys[n] = (struct help_line){NULL, g_text[n][1]};
            n++;
            continue;
        }
        const char *k = *l + strspn(*l, " "), *gap = strstr(k, "  ");
        if (!gap || gap >= *l + len) continue;
        const char *w = gap + strspn(gap, " ");
        snprintf(g_text[n][0], sizeof(g_text[n][0]), "%.*s", (int)(gap - k), k);
        snprintf(g_text[n][1], sizeof(g_text[n][1]), "%.*s", (int)(*l + len - w), w);
        if (drop_help && prefix_page && !strcmp(g_text[n][0], "?")) continue;
        if (prefix_page && !strcmp(g_text[n][0], "]")) snprintf(g_text[n][0], sizeof(g_text[n][0]), "%s", dk);
        else if (prefix_page && !strcmp(g_text[n][0], default_prefix)) {
            snprintf(g_text[n][0], sizeof(g_text[n][0]), "%s", pk);
            const char *repeat = strstr(w, default_prefix);
            if (repeat) {
                const char *after = repeat + strlen(default_prefix);
                snprintf(g_text[n][1], sizeof(g_text[n][1]), "%.*s%s%.*s", (int)(repeat - w), w, pk,
                         (int)(*l + len - after), after);
            }
        }
        g_keys[n] = (struct help_line){g_text[n][0], g_text[n][1]};
        n++;
    }
    return n;
}

static void draw_help_lines(struct mux *m, const struct help_line *l, int n, int y, int x, int w, int keyw, int last) {
    int gaps = last - y + 1 - n;
    for (int i = 0; i < n && y <= last; i++) {
        if (!l[i].key) {
            if (i > 0 && gaps-- > 0) y++;
            if (y > last) break;
            mux_put(m, y++, x, w, l[i].what, &ST_HEAD);
            continue;
        }
        mux_put(m, y, x, keyw, l[i].key, &ST_KEY);
        mux_put(m, y++, x + keyw, w - keyw, l[i].what, &ST_BOX);
    }
}

struct help_column {
    int key_width, width, height;
};

static struct help_column measure_column(const struct help_line *l, int n) {
    int keys = 0, labels = 0, headings = 0, height = 0;
    for (int i = 0; i < n; i++) {
        int text = (int)strlen(l[i].what);
        if (l[i].key) {
            int key = (int)strlen(l[i].key);
            if (key > keys) keys = key;
            if (text > labels) labels = text;
        } else if (text > headings) {
            headings = text;
        }
        height += !l[i].key && i > 0 ? 2 : 1;
    }
    int width = keys + 1 + labels;
    return (struct help_column){keys + 1, width > headings ? width : headings, height};
}

struct help_layout {
    struct help_column left, right;
    int split, w, h, pad;
    bool two_col, fits;
};

static struct help_layout compute_layout(const struct mux *m, const struct help_line *l, int n, bool want_two) {
    struct help_column tall = measure_column(l, n);
    struct help_column bl = tall, br = {0};
    int split = n, best = INT_MAX;
    for (int i = 1; i < n; i++) {
        if (l[i].key) continue;
        struct help_column a = measure_column(l, i), b = measure_column(l + i, n - i);
        int imb = abs(a.height - b.height);
        if (a.width + b.width + 6 <= m->tcols && imb < best) {
            bl = a;
            br = b;
            split = i;
            best = imb;
        }
    }
    bool has_two = split < n;
    struct help_column chosen_l = (want_two && has_two) ? bl : tall;
    struct help_column chosen_r = (want_two && has_two) ? br : (struct help_column){0};
    int chosen_split = (want_two && has_two) ? split : n;
    int inner_h = chosen_l.height > chosen_r.height ? chosen_l.height : chosen_r.height;
    int pad = inner_h + 4 <= m->arows ? 1 : 0;
    int w = chosen_l.width + 4 + (chosen_split < n ? chosen_r.width + 2 : 0);
    int h = inner_h + 2 + 2 * pad;
    bool fits = (want_two ? has_two : true) && w <= m->tcols && h <= m->arows;
    return (struct help_layout){chosen_l, chosen_r, chosen_split, w, h, pad, chosen_split < n, fits};
}

enum key_page { PREFIX_KEYS, WINDOW_KEYS, ZONE_KEYS, PLAY_KEYS, SCROLL_KEYS };

static enum key_page help_page(struct mux *m) {
    int panel = mux_panel_is_open(m, m->pn.keys) ? m->pn.keys : PANEL_NONE;
    if (panel == PANEL_WINDOWS) return WINDOW_KEYS;
    if (panel == PANEL_ZONES) return ZONE_KEYS;
    if (mux_play_on(m, m->active)) return PLAY_KEYS;
    if (mux_scroll_on(m, m->active)) return SCROLL_KEYS;
    return PREFIX_KEYS;
}

bool mux_help_key(struct mux *m, const unsigned char *k, size_t n) {
    switch (help_page(m)) {
    case PREFIX_KEYS: return false;
    case WINDOW_KEYS:
    case ZONE_KEYS: (void)mux_panel_key(m, k, n); break;
    case PLAY_KEYS:
        if (n == 1 && *k == 'h') {
            m->help = false;
            m->help_ui.focused = false;
        } else {
            (void)mux_play_key(m, k, n);
        }
        break;
    case SCROLL_KEYS: (void)mux_scroll_key(m, k, n); break;
    }
    return true;
}

void mux_help_toggle(struct mux *m) {
    if (!m->help) {
        m->help = true;
        m->help_ui.focused = true;
        m->settings_ui.focused = false;
        if (m->chat && chat_has_keyboard(m->chat)) chat_toggle(m->chat);
    } else if (!m->help_ui.focused) {
        m->help_ui.focused = true;
        m->settings_ui.focused = false;
        if (m->chat && chat_has_keyboard(m->chat)) chat_toggle(m->chat);
    } else {
        m->help = false;
        m->help_ui.focused = false;
    }
    m->dirty = true;
}

static void save_help_layout(bool tall) {
    const char *home = backmux_console_home();
    if (home && home[0]) (void)backmux_settings_put(home, "help-layout", tall ? "tall" : "wide");
}

static void clamp_help(struct mux *m, int w, int h) {
    struct mux_help_ui *u = &m->help_ui;
    u->w = w;
    u->h = h;
    if (u->x + w > m->tcols) u->x = m->tcols - w;
    if (u->y + h > m->arows) u->y = m->arows - h;
    if (u->x < 0) u->x = 0;
    if (u->y < 0) u->y = 0;
}

void mux_draw_actions(struct mux *m) {
    char pk[16], dk[16];
    mux_key_label(m->prefix, pk);
    mux_key_label(m->detach_key, dk);
    int n = load_keys("keys/prefix", pk, dk, true);
    if (n == 0) return;
    struct help_layout wide = compute_layout(m, g_keys, n, true);
    struct help_layout tall = compute_layout(m, g_keys, n, false);
    struct help_layout lay = wide.two_col ? wide : tall;
    int w = lay.w > m->tcols ? m->tcols : lay.w;
    int h = lay.h > m->arows ? m->arows : lay.h;
    if (w < 20 || h < 3 + 2 * lay.pad) return;
    int lw = lay.left.width > w - 4 ? w - 4 : lay.left.width;
    int kw = lay.left.key_width > lw / 2 ? lw / 2 : lay.left.key_width;
    int x = (m->tcols - w) / 2, y = (m->arows - h) / 2;
    int top = y + 1 + lay.pad, last = y + h - 2 - lay.pad;
    mux_draw_frame(m, y, x, h, w, "Actions", "Esc to abort");
    draw_help_lines(m, g_keys, lay.split, top, x + 2, lw, kw, last);
    if (lay.split < n)
        draw_help_lines(m, g_keys + lay.split, n - lay.split, top, x + lw + 4, lay.right.width, lay.right.key_width, last);
}

void mux_draw_help(struct mux *m) {
    char pk[16], dk[16];
    mux_key_label(m->prefix, pk);
    mux_key_label(m->detach_key, dk);
    static const char *const pages[] = {"keys/prefix", "keys/windows", "keys/terminal", "keys/playback", "keys/scrollback"};
    enum key_page which = help_page(m);
    const char *page = which == WINDOW_KEYS && mux_slot_editing(m) ? "keys/custom-layouts" : pages[which];
    int n = load_keys(page, pk, dk, false);
    const struct help_line *l = g_keys;
    if (n == 0) return;
    char title[64];
    if (which == PREFIX_KEYS) snprintf(title, sizeof(title), "Help");
    else if (!l[0].key) {
        snprintf(title, sizeof(title), "%s", l[0].what);
        l++, n--;
    } else snprintf(title, sizeof(title), "Help");

    struct help_layout wide = compute_layout(m, l, n, true);
    struct help_layout tall = compute_layout(m, l, n, false);
    bool both_fit = wide.two_col && wide.fits && tall.fits;
    m->help_ui.toggle_fits = both_fit;
    bool prefer_tall = m->help_ui.pinned ? m->help_ui.pin_tall : m->help_ui.tall;
    bool use_wide = wide.two_col && (wide.fits || !tall.fits) && !(prefer_tall && tall.fits);
    struct help_layout lay = use_wide ? wide : tall;
    int w = lay.w > m->tcols ? m->tcols : lay.w;
    int h = lay.h > m->arows ? m->arows : lay.h;
    if (w < 20 || h < 3 + 2 * lay.pad) return;
    struct mux_help_ui *u = &m->help_ui;
    u->x = u->placed ? u->home_x : m->tcols - w - 2;
    u->y = u->placed ? u->home_y : 1;
    if (u->pinned) {
        u->x = u->pin_left;
        u->y = u->pin_y;
    }
    clamp_help(m, w, h);
    const struct pane *p = m->active;
    if (!u->focused && !u->pinned && !u->drag && p && p->visible) {
        int top = mux_info_on(m) ? p->brow : p->row;
        struct help_layout alt = use_wide ? tall : wide;
        struct bm_float_area other = {0};
        if (both_fit) other = (struct bm_float_area){0, 0, alt.w, alt.h};
        struct bm_float_area pos = bm_float_place((struct bm_float_area){u->x, u->y, w, h}, other,
            (struct bm_float_area){p->col, top, p->cols, p->row + p->rows - top}, m->tcols, m->arows);
        if (pos.w != w || pos.h != h) {
            lay = alt;
            use_wide = !use_wide;
        }
        u->x = pos.x;
        u->y = pos.y;
        w = pos.w;
        h = pos.h;
        clamp_help(m, w, h);
    }
    u->shown_wide = use_wide;
    int x = u->x, y = u->y;
    int lw = lay.left.width > w - 4 ? w - 4 : lay.left.width;
    int kw = lay.left.key_width > lw / 2 ? lw / 2 : lay.left.key_width;
    int top = y + 1 + lay.pad, last = y + h - 2 - lay.pad;

    char footer[48];
    if (m->help_ui.focused) snprintf(footer, sizeof(footer), "Press a key   Esc to dismiss");
    else if (m->lead) snprintf(footer, sizeof(footer), "Press a key   Esc to abort");
    else snprintf(footer, sizeof(footer), "Press %s + key", pk);
    mux_draw_frame(m, y, x, h, w, title, footer);

    bool active = m->help_ui.focused || m->lead;
    const struct comp_style *tst = float_title_style(active);
    if (w > 8) {
        comp_fill(m->comp, y, x, w, tst);
        mux_put(m, y, x + 1, w - (both_fit ? 15 : 8), title, tst);
        u->pin_x = x + w - 6;
        comp_put(m->comp, y, u->pin_x, u->pinned ? 0x25c8 : 0x25c7, tst);
        m->help_ui.close_x = x + w - 4;
        mux_put(m, y, m->help_ui.close_x, 3, "[\xc3\x97]", tst);
        if (both_fit) {
            m->help_ui.toggle_x = x + w - 13;
            mux_put(m, y, m->help_ui.toggle_x, 6, use_wide ? "[Tall]" : "[Wide]", tst);
        } else {
            m->help_ui.toggle_x = -1;
        }
    }
    draw_help_lines(m, l, lay.split, top, x + 2, lw, kw, last);
    if (lay.split < n)
        draw_help_lines(m, l + lay.split, n - lay.split, top, x + lw + 4, lay.right.width, lay.right.key_width, last);
}

bool mux_help_mouse(struct mux *m, int b, int row, int col, bool release) {
    struct mux_help_ui *u = &m->help_ui;
    bool wheel = (b & 64) != 0, motion = (b & 32) != 0;
    bool press = !release && !wheel && !motion;
    if (u->drag) {
        if (motion) {
            u->x = col - u->dx;
            u->y = row - u->dy;
            u->placed = true;
            clamp_help(m, u->w, u->h);
            u->home_x = u->pin_left = u->x;
            u->home_y = u->pin_y = u->y;
            m->dirty = true;
            return true;
        }
        if (release || (b & 3) == 3) u->drag = false;
        return true;
    }
    if (!m->help) {
        if (m->dismiss_press && !wheel) {
            if (release) m->dismiss_press = false;
            return true;
        }
        return false;
    }
    if (!press) return false;
    bool inside = row >= u->y && row < u->y + u->h && col >= u->x && col < u->x + u->w;
    if (!inside) {
        if (u->focused) {
            u->focused = false;
            m->dirty = true;
        }
        return false;
    }
    u->focused = true;
    m->settings_ui.focused = false;
    m->pn.keys = PANEL_NONE;
    if (m->chat && chat_has_keyboard(m->chat)) chat_toggle(m->chat);
    m->dirty = true;
    if (row == u->y) {
        if (u->close_x >= 0 && col >= u->close_x && col <= u->close_x + 2) {
            m->help = false;
            u->focused = false;
            m->dismiss_press = true;
            return true;
        }
        if (col == u->pin_x) {
            u->pinned = !u->pinned;
            if (u->pinned) {
                u->pin_left = u->x;
                u->pin_y = u->y;
                u->pin_tall = !u->shown_wide;
            }
            return true;
        }
        if (u->toggle_fits && u->toggle_x >= 0 && col >= u->toggle_x && col <= u->toggle_x + 5) {
            u->tall = u->pin_tall = u->shown_wide;
            save_help_layout(u->tall);
            return true;
        }
        u->drag = true;
        u->home_x = u->x;
        u->home_y = u->y;
        u->placed = true;
        u->dx = col - u->x;
        u->dy = row - u->y;
        return true;
    }
    return true;
}
