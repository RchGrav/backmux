/* console/mux_fx_menu.c - the Effects floating menu (prefix + e) and
 * the 1500 ms pane animation speed OSD (prefix + p).
 *
 * Persists only the single setting that changed. */
#include "mux.h"
#include "mux_fx.h"

enum fx_menu_row {
    FX_ROW_ENABLED,
    FX_ROW_ATTACH,
    FX_ROW_DETACH,
    FX_ROW_KILL,
    FX_ROW_TUI,
    FX_ROW_WEATHER,
    FX_ROW_PANE,
    FX_ROW_PREVIEW,
    FX_ROW_SPEED,
    FX_ROW_SKY, /* the active pane's weather: shown, not chosen */
    FX_ROW_COUNT,
};

static const int pane_opts[] = {-1, FX_RIPPLE, FX_STORM};
static const enum fx_kind preview_opts[] = {FX_AURORA, FX_CRT_ON, FX_DECRYPT, FX_MELT, FX_BURN, FX_VORTEX, FX_CRT_OFF};

static int cycle_int(int cur, const int *opts, int count, int dir) {
    int idx = 0;
    for (int i = 0; i < count; i++)
        if (opts[i] == cur) idx = i;
    return opts[(idx + dir + count) % count];
}

static const char *kind_label(int kind) {
    if (kind < 0) return "Off";
    const char *name = fx_kind_name((enum fx_kind)kind);
    return name ? name : "Off";
}

static const char *row_label(int row) {
    switch (row) {
    case FX_ROW_ENABLED: return "Special effects";
    case FX_ROW_ATTACH:  return "Attach effect";
    case FX_ROW_DETACH:  return "Detach effect";
    case FX_ROW_KILL:    return "Kill effect";
    case FX_ROW_TUI:     return "Full-screen switch";
    case FX_ROW_WEATHER: return "Weather";
    case FX_ROW_SPEED:   return "Animation speed";
    case FX_ROW_SKY:     return "Weather here";
    case FX_ROW_PANE:    return "Active pane";
    case FX_ROW_PREVIEW: return "Preview";
    default:             return "";
    }
}

/* The active pane's weather, in a few words. */
static void sky_value(const struct mux *m, const struct mux_fx *f, char *buf, size_t n) {
    const struct sky_pane *sp = NULL;
    for (int i = 0; m->active && i < SKY_PANES && !sp; i++)
        if (f->sky.p[i].used && !strcmp(f->sky_id[i], m->active->id)) sp = &f->sky.p[i];
    if (!f->fx_enabled || !f->fx_weather || !sp) {
        snprintf(buf, n, "-");
        return;
    }
    int cloud = (int)(sp->cloud * 100.0f + 0.5f), charge = (int)(sp->charge * 100.0f + 0.5f);
    if (sp->storm_len > 0.0f) snprintf(buf, n, "raining, charge %d%%", charge);
    else snprintf(buf, n, "%s, cloud %d%%, charge %d%%", sky_ground_name(sky_ground(sp)), cloud, charge);
}

static void row_value(const struct mux *m, const struct mux_fx *f, int row, char *buf, size_t n) {
    switch (row) {
    case FX_ROW_ENABLED: snprintf(buf, n, "%s", f->fx_enabled ? "On" : "Off"); break;
    case FX_ROW_ATTACH:  snprintf(buf, n, "%s", f->fx_attach ? "On" : "Off"); break;
    case FX_ROW_DETACH:  snprintf(buf, n, "%s", f->fx_detach ? "On" : "Off"); break;
    case FX_ROW_KILL:    snprintf(buf, n, "%s", f->fx_kill ? "On" : "Off"); break;
    case FX_ROW_TUI:     snprintf(buf, n, "%s", f->fx_tui ? "On" : "Off"); break;
    case FX_ROW_WEATHER: snprintf(buf, n, "%s", f->fx_weather ? "On" : "Off"); break;
    case FX_ROW_SPEED:   snprintf(buf, n, "%s", f->speed == 0 ? "Slow" : f->speed == 1 ? "Medium" : "Fast"); break;
    case FX_ROW_SKY:     sky_value(m, f, buf, n); break;
    case FX_ROW_PANE:    snprintf(buf, n, "%s", kind_label(mux_fx_active_pane_kind(m))); break;
    case FX_ROW_PREVIEW: {
        int idx = f->preview_idx >= 0 && f->preview_idx < (int)(sizeof(preview_opts) / sizeof(preview_opts[0]))
                      ? f->preview_idx : 0;
        snprintf(buf, n, "< %s > (Enter)", fx_kind_name(preview_opts[idx]));
        break;
    }
    default: buf[0] = '\0'; break;
    }
}

void mux_fx_menu_open(struct mux *m) {
    if (m->tcols < 24 || m->arows < 5) {
        mux_notice(m, "terminal too small for Effects menu");
        return;
    }
    if (m->fx) m->fx->preview_pressed = false;
    mux_open_floater(m, FL_FX);
}

void mux_fx_menu_draw(struct mux *m) {
    struct mux_fx *f = m->fx;
    if (!f) return;
    if (m->tcols < 24 || m->arows < 5) {
        m->fl = FL_NONE;
        return;
    }
    static const char *const help[] = {
        "Enter toggles effects for this terminal.",
        "Local panes use crt-on. Remote panes use decrypt.",
        "Play crt-off when detaching a pane.",
        "Play vortex when ending or killing a process.",
        "Use burn and melt for full-screen programs.",
        "Output and system load drive pane weather.",
        "Left/Right selects Off, ripple or storm.",
        "Left/Right selects an effect. Enter plays it.",
        "Left/Right changes the speed and saves it.",
    };
    int w = 56;
    int extra = m->arows >= FX_ROW_COUNT + 6 ? 2 : 0;
    int h = FX_ROW_COUNT + 4 + extra;
    if (w > m->tcols) w = m->tcols;
    if (h > m->arows) h = m->arows;
    int x = (m->tcols - w) / 2;
    int y = (m->arows - h) / 2;
    mux_draw_frame(m, y, x, h, w, "Effects", w >= 48 ? "Up/Down  Left/Right  Enter  Esc Close" : "Enter  Esc Close");
    int inner_w = w - 4;
    int label_w = 20;
    if (label_w > inner_w / 2) label_w = inner_w / 2;
    int val_w = inner_w - label_w;
    int max_rows = h - 4 - extra;
    int first = f->menu_sel < max_rows ? 0 : f->menu_sel - max_rows + 1;
    f->menu_left = x;
    f->menu_top = y + 2;
    f->menu_width = w;
    f->menu_rows = max_rows;
    f->menu_first = first;
    f->menu_value = x + 2 + label_w;
    if (extra && f->menu_sel < FX_ROW_SKY) {
        bool needs_fx = !f->fx_enabled && (f->menu_sel == FX_ROW_PANE || f->menu_sel == FX_ROW_PREVIEW);
        mux_put(m, y + h - 2, x + 2, inner_w, needs_fx ? "Enable Special effects above to play this effect." :
                help[f->menu_sel], &ST_KEY);
    }
    for (int i = first; i < FX_ROW_COUNT && i < first + max_rows; i++) {
        int ry = y + 2 + i - first;
        bool sel = i == f->menu_sel;
        const struct comp_style *lst = sel ? &ST_SEL : &ST_BOX;
        const struct comp_style *vst = sel ? &ST_SEL : (i < FX_ROW_SKY && (i >= FX_ROW_PANE || f->fx_enabled) ? &ST_KEY : &ST_BOX_DIM);
        char val[48];
        row_value(m, f, i, val, sizeof(val));
        if (sel) comp_fill(m->comp, ry, x + 2, inner_w, &ST_SEL);
        mux_put(m, ry, x + 2, label_w, row_label(i), lst);
        mux_put(m, ry, x + 2 + label_w, val_w, val, vst);
    }
}

static void change_row(struct mux *m, int dir, bool activate) {
    struct mux_fx *f = m->fx;
    if (!f) return;
    int nprev = (int)(sizeof(preview_opts) / sizeof(preview_opts[0]));
    switch (f->menu_sel) {
    case FX_ROW_ENABLED:
        f->fx_enabled = !f->fx_enabled;
        if (!f->fx_enabled) mux_fx_stop_all(m);
        else mux_fx_ask_colors(m);
        mux_fx_save_key("fx", f->fx_enabled ? "on" : "off");
        break;
    case FX_ROW_ATTACH:
        f->fx_attach = !f->fx_attach;
        mux_fx_save_key("fx-attach", f->fx_attach ? "on" : "off");
        break;
    case FX_ROW_DETACH:
        f->fx_detach = !f->fx_detach;
        mux_fx_save_key("fx-detach", f->fx_detach ? "on" : "off");
        break;
    case FX_ROW_KILL:
        f->fx_kill = !f->fx_kill;
        mux_fx_save_key("fx-kill", f->fx_kill ? "on" : "off");
        break;
    case FX_ROW_TUI:
        f->fx_tui = !f->fx_tui;
        mux_fx_save_key("fx-tui", f->fx_tui ? "on" : "off");
        break;
    case FX_ROW_WEATHER:
        f->fx_weather = !f->fx_weather;
        mux_fx_save_key("fx-weather", f->fx_weather ? "on" : "off");
        break;
    case FX_ROW_PANE: {
        int next = cycle_int(mux_fx_active_pane_kind(m), pane_opts, 3, dir);
        mux_fx_start_pane_effect(m, next);
        break;
    }
    case FX_ROW_SPEED: {
        static const char *const speeds[] = {"slow", "medium", "fast"};
        mux_fx_set_speed(f, (f->speed + dir + 3) % 3, m->now);
        mux_fx_save_key("fx-speed", speeds[f->speed]);
        break;
    }
    case FX_ROW_PREVIEW:
        if (activate && !f->fx_enabled) {
            f->menu_sel = FX_ROW_ENABLED;
            break;
        }
        if (activate) {
            int idx = f->preview_idx >= 0 && f->preview_idx < nprev ? f->preview_idx : 0;
            m->fl = FL_NONE;
            mux_fx_start_preview(m, preview_opts[idx]);
        } else {
            f->preview_idx = (f->preview_idx + dir + nprev) % nprev;
        }
        break;
    default:
        break;
    }
}

void mux_fx_menu_mouse(struct mux *m, int button, int col, int row, bool release) {
    struct mux_fx *f = m->fx;
    if (!f || (button & 32)) return;
    bool play = f->preview_pressed;
    f->preview_pressed = false;
    if (button & 64) {
        mux_fx_menu_key(m, (const unsigned char *)(button & 1 ? "j" : "k"), 1);
        return;
    }
    if (button & 3) return;
    int offset = row - f->menu_top;
    if (col < f->menu_left || col >= f->menu_left + f->menu_width ||
        offset < 0 || offset >= f->menu_rows) {
        if (!release) m->fl = FL_NONE, m->dirty = true;
        return;
    }
    int item = f->menu_first + offset;
    if (item >= FX_ROW_SKY) return;
    if (release) {
        if (play && item == FX_ROW_PREVIEW && f->menu_sel == item)
            change_row(m, 1, true);
        m->dirty = true;
        return;
    }
    m->dirty = true;
    f->menu_sel = item;
    if (item == FX_ROW_PREVIEW) {
        char value[48];
        row_value(m, f, item, value, sizeof(value));
        int pos = col - f->menu_value;
        if (pos == 0 || pos == (int)strcspn(value, ">")) change_row(m, pos ? 1 : -1, false);
        else f->preview_pressed = true; /* Start on release so it cannot skip the preview. */
    } else change_row(m, 1, true);
}

void mux_fx_menu_key(struct mux *m, const unsigned char *seq, size_t n) {
    struct mux_fx *f = m->fx;
    if (!f) {
        m->fl = FL_NONE;
        return;
    }
    bool esc = n == 1 && (seq[0] == 0x1b || seq[0] == 'q');
    bool up = (n == 3 && seq[0] == 0x1b && (seq[1] == '[' || seq[1] == 'O') && seq[2] == 'A') ||
              (n == 1 && seq[0] == 'k');
    bool down = (n == 3 && seq[0] == 0x1b && (seq[1] == '[' || seq[1] == 'O') && seq[2] == 'B') ||
                (n == 1 && seq[0] == 'j');
    bool right = (n == 3 && seq[0] == 0x1b && (seq[1] == '[' || seq[1] == 'O') && seq[2] == 'C') ||
                 (n == 1 && seq[0] == 'l');
    bool left = (n == 3 && seq[0] == 0x1b && (seq[1] == '[' || seq[1] == 'O') && seq[2] == 'D') ||
                (n == 1 && seq[0] == 'h');
    bool enter = n == 1 && (seq[0] == '\r' || seq[0] == '\n' || seq[0] == ' ');
    m->dirty = true;
    if (esc) {
        m->fl = FL_NONE;
        return;
    }
    if (up || down) {
        do f->menu_sel = (f->menu_sel + (up ? FX_ROW_COUNT - 1 : 1)) % FX_ROW_COUNT;
        while (f->menu_sel == FX_ROW_SKY);
    }
    else if (left) change_row(m, -1, false);
    else if (right) change_row(m, 1, false);
    else if (enter) change_row(m, 1, true);
}

/* Temporary 1500 ms OSD overlay shown on prefix + p. */
void mux_fx_osd_draw(struct mux *m) {
    struct mux_fx *f = m->fx;
    if (!f || f->speed_osd_until <= 0) return;
    if (m->now >= f->speed_osd_until) {
        f->speed_osd_until = 0;
        return;
    }
    static const char *const labels[3] = {
        "Pane animation speed: Slow (1200 ms)",
        "Pane animation speed: Medium (600 ms)",
        "Pane animation speed: Fast (300 ms)",
    };
    const char *text = labels[f->speed >= 0 && f->speed <= 2 ? f->speed : 1];
    int len = (int)strlen(text);
    int w = len + 4;
    int h = 3;
    if (w > m->tcols) w = m->tcols;
    if (h > m->arows || w < 12) return;
    int x = (m->tcols - w) / 2;
    int y = (m->arows - h) / 2;
    mux_draw_frame(m, y, x, h, w, "Speed", NULL);
    mux_put(m, y + 1, x + 2, w - 4, text, &ST_KEY);
}
