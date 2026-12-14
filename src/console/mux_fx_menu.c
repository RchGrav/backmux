/* console/mux_fx_menu.c - the Effects floating menu (prefix + e) and
 * the animation speed slider (prefix + p).
 *
 * Persists only the single setting that changed. */
#include "mux.h"
#include "mux_fx.h"
#include "motion.h"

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

static const int pane_opts[] = {-1, FX_RIPPLE, FX_STORM, FX_SNOW, FX_SAND, FX_SUN, FX_FLOCK};
static const enum fx_kind preview_opts[] = {FX_AURORA, FX_CRT_ON, FX_DECRYPT, FX_MELT, FX_BURN, FX_VORTEX, FX_CRT_OFF, FX_DUST};

/* Equal distances multiply speed by equal factors. Keep the saved
 * percentage independent of the number of columns in the menu. */
#define SPEED_RANGE ((double)BACKMUX_FX_MAX_PERCENT / BACKMUX_FX_MIN_PERCENT)

static int speed_at(int pos, int end) {
    if (pos <= 0) return BACKMUX_FX_MIN_PERCENT;
    if (pos >= end) return BACKMUX_FX_MAX_PERCENT;
    return (int)lround(BACKMUX_FX_MIN_PERCENT * pow(SPEED_RANGE, (double)pos / end));
}

static int speed_position(int percent, int end) {
    return (int)lround(end * log((double)percent / BACKMUX_FX_MIN_PERCENT) / log(SPEED_RANGE));
}

static int next_speed(int percent, int dir) {
    /* Retain the full-width slider's precision in compact terminals. */
    const int end = 26;
    int pos = speed_position(percent, end);
    if ((speed_at(pos, end) - percent) * dir <= 0) pos += dir;
    return speed_at(pos, end);
}

static enum fx_kind selected_preview(const struct mux_fx *f) {
    int idx = f->preview_idx;
    return preview_opts[idx >= 0 && idx < (int)(sizeof(preview_opts) / sizeof(preview_opts[0])) ? idx : 0];
}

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

static const char *row_label(int row, int width) {
    static const char *const compact[] = {
        "Effects", "Attach", "Detach", "End", "Program", "Weather", "Pane", "Preview", "Speed", "Here"
    };
    if (row == FX_ROW_PREVIEW && width < 8) return "Play";
    if (width < 19) return compact[row];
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
    struct mux_fx_slot *s = m->active ? mux_fx_slot_for_pane(m->fx, m->active->id) : NULL;
    if (s && fx_storm_drying(s->fx)) {
        snprintf(buf, n, "drying");
        return;
    }
    const struct sky_pane *sp = NULL;
    for (int i = 0; m->active && i < SKY_PANES && !sp; i++)
        if (f->sky.p[i].used && !strcmp(f->sky_id[i], m->active->id)) sp = &f->sky.p[i];
    if (!f->fx_enabled || !f->fx_weather || !sp) {
        snprintf(buf, n, "-");
        return;
    }
    if (m->tcols < 53) {
        const char *event[] = {"", "sun", "flock", "snow"};
        snprintf(buf, n, "%s", sp->storm_len > 0 ? "raining" :
                 sp->event ? event[sp->event] : sky_ground_name(sky_ground(sp)));
        return;
    }
    int cloud = (int)(sp->cloud * 100.0f + 0.5f), charge = (int)(sp->charge * 100.0f + 0.5f);
    if (sp->storm_len > 0.0f) snprintf(buf, n, "raining, charge %d%%", charge);
    else if (sp->event != SKY_CLEAR)
        snprintf(buf, n, "%s, cloud %d%%", sp->event == SKY_SUN ? "sun" : sp->event == SKY_SNOW ? "snow" : "flock", cloud);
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
    case FX_ROW_SPEED:   snprintf(buf, n, "%3d%%", g_motion_percent); break;
    case FX_ROW_SKY:     sky_value(m, f, buf, n); break;
    case FX_ROW_PANE:    snprintf(buf, n, "%s", kind_label(mux_fx_active_pane_kind(m))); break;
    case FX_ROW_PREVIEW: {
        const char *format = m->tcols < 32 ? "<%s>" : m->tcols < 48 ? "< %s >" : "< %s > (Enter)";
        snprintf(buf, n, format, fx_kind_name(selected_preview(f)));
        break;
    }
    default: buf[0] = '\0'; break;
    }
}

void mux_fx_menu_open(struct mux *m, bool speed) {
    if (m->tcols < 24 || m->arows < 5) {
        mux_notice(m, "terminal too small for Effects menu");
        return;
    }
    if (m->fx) {
        m->fx->preview_pressed = m->fx->speed_drag = false;
        m->fx->menu_sel = speed ? FX_ROW_SPEED : FX_ROW_ENABLED;
    }
    mux_open_floater(m, FL_FX);
}

struct menu_layout {
    int x, y, w, h, extra, label, preview, rows, first, speed_x, speed_end;
};

/* A single input batch can open the menu and click it before the next frame. */
static struct menu_layout menu_layout(const struct mux *m) {
    int w = 56;
    int extra = m->arows >= FX_ROW_COUNT + 6 && m->tcols >= 54 ? 2 : 0;
    int h = FX_ROW_COUNT + 4 + extra;
    if (w > m->tcols) w = m->tcols;
    if (h > m->arows) h = m->arows;
    int x = (m->tcols - w) / 2;
    int y = (m->arows - h) / 2;
    int inner_w = w - 4;
    int label_w = w >= 40 ? 20 : w >= 32 ? inner_w - 16 : inner_w / 2;
    int preview_w = w < 32 ? inner_w - 14 : label_w;
    int max_rows = h - 4 - extra;
    int first = m->fx->menu_sel < max_rows ? 0 : m->fx->menu_sel - max_rows + 1;
    /* Keep a center cell for 100% even in a narrow terminal. */
    int end = (inner_w - label_w - 6) & ~1;
    return (struct menu_layout){x, y, w, h, extra, label_w, preview_w, max_rows, first, x + 2 + label_w + 5, end};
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
        "Off  ripple  storm  snow  sand  sun  flock",
        "Left/Right selects an effect. Enter plays it.",
        "Drag or use Left/Right. 20% to 500%, center 100%.",
    };
    struct menu_layout box = menu_layout(m);
    int x = box.x, y = box.y, w = box.w, h = box.h, inner_w = w - 4;
    const char *keys = w >= 48 ? "Up/Down  Left/Right  Enter  Esc Close" :
                       w >= 30 ? "Left/Right  Enter  Esc" : "h/l  Enter  Esc";
    mux_draw_frame(m, y, x, h, w, "Effects", keys);
    if (box.extra && f->menu_sel < FX_ROW_SKY) {
        bool needs_fx = !f->fx_enabled && (f->menu_sel == FX_ROW_PANE || f->menu_sel == FX_ROW_PREVIEW);
        const char *hint = help[f->menu_sel];
        if (needs_fx) hint = "Turn on Special effects to play this effect.";
        else if (f->menu_sel == FX_ROW_PANE) {
            switch (mux_fx_active_pane_kind(m)) {
            case FX_RIPPLE: hint = "Type in the pane to make ripples."; break;
            case FX_STORM: hint = "Type underwater for ripples. Resize for waves."; break;
            case FX_SNOW: hint = "Snow settles on text and reversed spaces."; break;
            case FX_SAND: hint = "Sand slides down slopes and through gaps."; break;
            case FX_SUN: hint = "Gulls glide through the sunbeams."; break;
            case FX_FLOCK: hint = "Arrowheads turn and regroup with nearby birds."; break;
            }
        } else if (f->menu_sel == FX_ROW_PREVIEW && selected_preview(f) == FX_DUST)
            hint = "Enter scatters the letters and brings them back.";
        mux_put(m, y + h - 2, x + 2, inner_w, hint, &ST_KEY);
    }
    for (int i = box.first; i < FX_ROW_COUNT && i < box.first + box.rows; i++) {
        int ry = y + 2 + i - box.first;
        bool sel = i == f->menu_sel;
        const struct comp_style *lst = sel ? &ST_SEL : &ST_BOX;
        const struct comp_style *vst = sel ? &ST_SEL : (i < FX_ROW_SKY && (i >= FX_ROW_PANE || f->fx_enabled) ? &ST_KEY : &ST_BOX_DIM);
        char val[48];
        row_value(m, f, i, val, sizeof(val));
        if (sel) comp_fill(m->comp, ry, x + 2, inner_w, &ST_SEL);
        int width = i == FX_ROW_PREVIEW ? box.preview : box.label;
        mux_put(m, ry, x + 2, width - 1, row_label(i, width), lst);
        mux_put(m, ry, x + 2 + width, inner_w - width, val, vst);
        if (i == FX_ROW_SPEED) {
            int end = box.speed_end;
            int knob = speed_position(g_motion_percent, end);
            for (int j = 0; j <= end; j++)
                mux_put(m, ry, box.speed_x + j, 1, j == knob ? "●" : j < knob ? "━" : "─", vst);
        }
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
        if (!f->fx_weather) {
            for (int i = 0; i < MUX_FX_SLOTS; i++)
                if (f->panes[i].role == MUX_FX_WEATHER) mux_fx_slot_clear(&f->panes[i]);
            f->sky_at = 0;
        }
        mux_fx_save_key("fx-weather", f->fx_weather ? "on" : "off");
        break;
    case FX_ROW_PANE: {
        int next = cycle_int(mux_fx_active_pane_kind(m), pane_opts, sizeof(pane_opts)/sizeof(pane_opts[0]), dir);
        mux_fx_start_pane_effect(m, next);
        break;
    }
    case FX_ROW_SPEED:
        if (activate) m->fl = FL_NONE;
        else mux_fx_set_speed(m, next_speed(g_motion_percent, dir), true);
        break;
    case FX_ROW_PREVIEW:
        if (activate && !f->fx_enabled) {
            f->menu_sel = FX_ROW_ENABLED;
            break;
        }
        if (activate) {
            m->fl = FL_NONE;
            mux_fx_start_preview(m, selected_preview(f));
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
    if (!f) return;
    if (m->tcols < 24 || m->arows < 5) return;
    struct menu_layout box = menu_layout(m);
    if (f->speed_drag) {
        if (button & 32 || release) {
            mux_fx_set_speed(m, speed_at(col - box.speed_x, box.speed_end), release);
        }
        if (release) f->speed_drag = false;
        return;
    }
    if (button & 32) return;
    bool play = f->preview_pressed;
    f->preview_pressed = false;
    if (button & 64) {
        mux_fx_menu_key(m, (const unsigned char *)(button & 1 ? "j" : "k"), 1);
        return;
    }
    if (button & 3) return;
    int offset = row - (box.y + 2);
    if (col < box.x || col >= box.x + box.w ||
        offset < 0 || offset >= box.rows) {
        if (!release) m->fl = FL_NONE, m->dirty = true;
        return;
    }
    int item = box.first + offset;
    if (item >= FX_ROW_SKY) return;
    if (release) {
        if (play && item == FX_ROW_PREVIEW && f->menu_sel == item)
            change_row(m, 1, true);
        m->dirty = true;
        return;
    }
    m->dirty = true;
    f->menu_sel = item;
    if (item == FX_ROW_SPEED) {
        if (col >= box.speed_x && col <= box.speed_x + box.speed_end) {
            f->speed_drag = true;
            mux_fx_set_speed(m, speed_at(col - box.speed_x, box.speed_end), false);
        }
    } else if (item == FX_ROW_PREVIEW) {
        char value[48];
        row_value(m, f, item, value, sizeof(value));
        int pos = col - (box.x + 2 + box.preview);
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
