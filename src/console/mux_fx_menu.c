/* console/mux_fx_menu.c - the Effects floating menu (prefix + e) and
 * the animation speed slider (prefix + p).
 *
 * Persists only the single setting that changed. */
#include "mux.h"
#include "mux_fx.h"
#include "motion.h"
#include "backmux/app_features.h"

enum fx_menu_row {
    FX_ROW_ENABLED,
    FX_ROW_ATTACH,
    FX_ROW_DETACH,
    FX_ROW_KILL,
    FX_ROW_TUI,
    FX_ROW_WEATHER,
    FX_ROW_SCENE,
    FX_ROW_PANE,
    FX_ROW_RAIN,
    FX_ROW_FLOW,
    FX_ROW_DRAIN,
    FX_ROW_LIFE,
    FX_ROW_PREVIEW,
    FX_ROW_SPEED,
    FX_ROW_SKY, /* Click or press w to open the report. */
    FX_ROW_COUNT,
};

static const int scene_opts[] = {-1, FX_RIPPLE, FX_STORM, FX_FOG, FX_BREEZE, FX_SNOW, FX_SAND, FX_SUN, FX_FLOCK, FX_OCEAN};
static const int flow_opts[] = {BM_FLOW_ZONE, BM_FLOW_PANE, BM_FLOW_POROUS};
static const int drain_opts[] = {BM_DRAIN_MANUAL, BM_DRAIN_OVERFLOW, BM_DRAIN_OPEN, BM_DRAIN_SOIL};
static const enum fx_kind preview_opts[] = {FX_AURORA, FX_CRT_ON, FX_DECRYPT, FX_MELT, FX_BURN, FX_VORTEX, FX_CRT_OFF, FX_DUST};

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

static const char *flow_label(int mode, bool compact) {
    switch (mode) {
    case BM_FLOW_PANE:   return compact ? "Pane" : "Per pane";
    case BM_FLOW_POROUS: return compact ? "Porous" : "Through text";
    default:             return compact ? "Zone" : "Across panes";
    }
}

static const char *drain_label(int mode, bool compact) {
    switch (mode) {
    case BM_DRAIN_OVERFLOW: return compact ? "Auto" : "Auto-level";
    case BM_DRAIN_SOIL:     return "Soil";
    case BM_DRAIN_OPEN:     return "Open";
    default:                return "Manual";
    }
}

static const char *row_label(int row, int width) {
    static const char *const compact[] = {
        "Effects", "Attach", "Detach", "End", "Program", "Weather",
        "Screen", "Pane", "Storm rain", "Flow", "Drain", "Life", "Preview", "Speed", "Local (w)"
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
    case FX_ROW_PANE:    return "Active pane";
    case FX_ROW_SCENE:   return "Screen effect";
    case FX_ROW_RAIN:    return "Storm intensity";
    case FX_ROW_FLOW:    return "Water flow";
    case FX_ROW_DRAIN:   return "Drain";
    case FX_ROW_LIFE:    return "Inhabitants";
    case FX_ROW_PREVIEW: return "Preview";
    case FX_ROW_SPEED:   return "Animation speed";
    case FX_ROW_SKY:     return "Weather here (w)";
    default:             return "";
    }
}

static void sky_value(const struct mux *m, const struct mux_fx *f, char *buf, size_t n) {
    const struct bm_sky *sky = &f->sky;
    const char *source[] = {"clock", "loading", "offline", "NWS", "forecast", "cached"};
    const char *phase = sky->daylight < 0.5f ? "Night" : sky->arc < 0.08f ? "Dawn" :
                        sky->arc > 0.92f ? "Dusk" : "Day";
    const char *rain = sky->rain <= 0.1f ? "drizzle" : sky->rain <= 0.25f ? "light rain" :
                       sky->rain < 0.75f ? "rain" : sky->rain < 1 ? "heavy rain" : "torrential rain";
    const char *weather = sky->thunder ? "thunder" : sky->snow ? "snow" : sky->rain > 0 ? rain :
                          sky->cloud > 0.65f ? "cloudy" : sky->cloud > 0.1f ? "partly cloudy" : "clear";
    static const char *air[] = {NULL, "fog", "haze", "smoke", "dust", "heat", "cold", "blizzard",
                                "ice", "sleet", "tornado", "hurricane", "tropical storm", "wind"};
    char combined[36];
    if (sky->air) {
        snprintf(combined, sizeof(combined), "%s%s", air[sky->air],
                 sky->thunder ? " + thunder" : sky->rain && sky->air <= BM_ICE ? " + rain" : "");
        weather = combined;
    }
    if (!f->fx_enabled || !f->fx_weather) {
        if (f->details.count > 0 && f->details.alert[0])
            snprintf(buf, n, "%.*s", (int)(n > 0 ? n - 1 : 0), f->details.alert);
        else snprintf(buf, n, "-");
    } else if (sky->source == 5) snprintf(buf, n, "Expired report (clock)");
    else if (sky->source < 3) snprintf(buf, n, "%s (%s)", phase, source[sky->source]);
    else if (m->tcols < 42) snprintf(buf, n, "%s %s", source[sky->source], weather);
    else snprintf(buf, n, "%s %s (%s)", phase, weather, source[sky->source]);
}

static void row_value(const struct mux *m, const struct mux_fx *f, int row, char *buf, size_t n) {
    bool narrow = m->tcols < 36;
    switch (row) {
    case FX_ROW_ENABLED: snprintf(buf, n, "%s", f->fx_enabled ? "On" : "Off"); break;
    case FX_ROW_ATTACH:  snprintf(buf, n, "%s", f->fx_attach ? "On" : "Off"); break;
    case FX_ROW_DETACH:  snprintf(buf, n, "%s", f->fx_detach ? "On" : "Off"); break;
    case FX_ROW_KILL:    snprintf(buf, n, "%s", f->fx_kill ? "On" : "Off"); break;
    case FX_ROW_TUI:     snprintf(buf, n, "%s", f->fx_tui ? "On" : "Off"); break;
    case FX_ROW_WEATHER:
        snprintf(buf, n, "%s", !f->fx_weather ? "Off" : f->fx_enabled ? "On" :
                 m->tcols >= 50 ? "On (needs Special effects)" : "On (inactive)");
        break;
    case FX_ROW_PANE:
        snprintf(buf, n, "%s%s", kind_label(mux_fx_active_pane_kind(m)),
                 !narrow && mux_fx_active_pane_kind(m) >= 0 ? " (this pane only)" : "");
        break;
    case FX_ROW_SCENE:
        snprintf(buf, n, "%s%s", kind_label(mux_fx_scene_kind(m)),
                 !narrow && mux_fx_scene_kind(m) >= 0 ? " (all panes)" : "");
        break;
    case FX_ROW_RAIN: {
        const char *label = bm_rain_option(f->fx_rain).label;
        if (f->fx_rain == BM_RAIN_REPORT && narrow) label = "Report";
        if (f->fx_rain == BM_RAIN_BANDS && !narrow) label = "Varying (automatic)";
        snprintf(buf, n, "%s", label);
        break;
    }
    case FX_ROW_FLOW:    snprintf(buf, n, "%s", flow_label(f->fx_flow, narrow)); break;
    case FX_ROW_DRAIN:   snprintf(buf, n, "%s", drain_label(f->fx_drain, narrow)); break;
    case FX_ROW_LIFE:    snprintf(buf, n, "%s", f->fx_life ? "On" : "Off"); break;
    case FX_ROW_SPEED:   snprintf(buf, n, "%3d%%", g_motion_percent); break;
    case FX_ROW_SKY:     sky_value(m, f, buf, n); break;
    case FX_ROW_PREVIEW: {
        const char *format = m->tcols < 32 ? "<%s>" : m->tcols < 48 ? "< %s >" : "< %s > (Enter)";
        snprintf(buf, n, format, fx_kind_name(selected_preview(f)));
        break;
    }
    default: buf[0] = '\0'; break;
    }
}

void mux_fx_menu_open(struct mux *m, bool speed) {
    if (!bm_has_feature(BM_FEAT_FX)) {
        mux_notice(m, "Effects are not enabled in this build.");
        return;
    }
    if (m->tcols < 24 || m->arows < 5) {
        mux_notice(m, "terminal too small for Effects menu");
        return;
    }
    if (m->fx) {
        m->fx->camera_mode = m->fx->rain_mode = m->fx->preview_pressed = m->fx->speed_drag = false;
        m->fx->menu_sel = speed ? FX_ROW_SPEED : FX_ROW_ENABLED;
    }
    mux_open_floater(m, FL_FX);
}

struct menu_layout {
    int x, y, w, h, extra, label, preview, rows, first, speed_x, speed_end;
};

static struct menu_layout menu_layout(const struct mux *m) {
    int w = 56;
    int extra = m->arows >= FX_ROW_COUNT + 5 && m->tcols >= 54 ? 1 : 0;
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
    int end = (inner_w - label_w - 6) & ~1;
    return (struct menu_layout){x, y, w, h, extra, label_w, preview_w, max_rows, first, x + 2 + label_w + 5, end};
}

void mux_fx_menu_draw(struct mux *m) {
    struct mux_fx *f = m->fx;
    if (!f || f->slots[MUX_FX_PREVIEW_SLOT].fx) return;
    if (m->tcols < 24 || m->arows < 5) {
        m->fl = FL_NONE;
        return;
    }
    if (f->rain_mode) {
        char value[40], strip[120];
        row_value(m, f, FX_ROW_RAIN, value, sizeof(value));
        snprintf(strip, sizeof(strip), m->tcols >= 64 ? "Storm   %s   Left/Right change   Esc return" :
                 m->tcols >= 40 ? "%s  Left/Right  Esc" : "%s  h/l  Esc", value);
        char label[120];
        snprintf(label, sizeof(label), "%-*s", (int)sizeof(label)-1, strip);
        mux_put(m, 0, 0, m->tcols, label, &ST_KEY);
        return;
    }
    if (f->camera_mode) {
        mux_put(m, 0, 0, m->tcols, "Ocean   Arrows pan   A auto   Esc return", &ST_KEY);
        return;
    }
    static const char *const help[] = {
        "Enter toggles effects for this zone.",
        "Local panes use crt-on. Remote panes use decrypt.",
        "Play crt-off when detaching a pane.",
        "Play vortex when ending or killing a process.",
        "Use burn and melt for full-screen programs.",
        "Press w for local weather, alerts and location.",
        "Choose one effect for all panes in this zone.",
        "F moves this pane effect to the full screen.",
        "R adjusts intensity while you watch Storm.",
        "Choose pane boundaries or immediate seepage.",
        "Storm only. Soil absorbs rain. Puddles can form.",
        "Show wildlife and grass on soil.",
        "Enter previews across all panes.",
        "Drag or use Left/Right. 20% to 500%, center 100%.",
    };
    struct menu_layout box = menu_layout(m);
    int x = box.x, y = box.y, w = box.w, h = box.h, inner_w = w - 4;
    const char *keys = w >= 48 ? "Up/Down  Left/Right  Enter  Esc Close" :
                       w >= 30 ? "Left/Right  Enter  Esc" : "h/l  Enter  Esc";
    char title[40];
    snprintf(title, sizeof(title), "Effects · Zone %d", f->zone + 1);
    mux_draw_frame(m, y, x, h, w, title, keys);
    if (box.extra && f->menu_sel < FX_ROW_SKY) {
        bool needs_fx = !f->fx_enabled && (f->menu_sel == FX_ROW_SCENE || f->menu_sel == FX_ROW_PANE || f->menu_sel == FX_ROW_PREVIEW);
        const char *hint = help[f->menu_sel];
        if (f->menu_sel == FX_ROW_WEATHER && !f->fx_enabled && f->fx_weather)
            hint = "Weather appears when Special effects is on.";
        else if (needs_fx) hint = "Turn on Special effects to play this effect.";
        else if (f->menu_sel == FX_ROW_WEATHER && (!f->location[0] || !strcmp(f->location, "auto")))
            hint = "Location uses your public IP. Press w to change.";
        else if (f->menu_sel == FX_ROW_SCENE) {
            switch (mux_fx_scene_kind(m)) {
            case FX_RIPPLE: hint = "Type in any pane to make ripples."; break;
            case FX_STORM:
                hint = f->fx_flow == BM_FLOW_PANE
                           ? "Rain spans the screen. Each pane holds its water."
                           : "Storm spans all panes. Move a split for waves.";
                break;
            case FX_OCEAN:  hint = "C pans the camera. DRAIN empties the sea."; break;
            case FX_FOG:    hint = "Valley mist drifts near the ground and over text."; break;
            case FX_BREEZE: hint = "Leaves ride gusts and rest briefly on ledges."; break;
            case FX_SNOW:   hint = "Snow settles on text and reversed spaces."; break;
            case FX_SAND:   hint = "Click or drag to pour sand. Input passes through."; break;
            case FX_SUN:    hint = "Sunbeams by day; stars and lunar phase by night."; break;
            case FX_FLOCK:  hint = "Arrowheads turn and regroup with nearby birds."; break;
            }
        } else if (f->menu_sel == FX_ROW_PANE && mux_fx_active_pane_kind(m) == FX_OCEAN) {
            hint = "C pans this pane. F expands to all panes.";
        } else if (f->menu_sel == FX_ROW_PANE && mux_fx_active_pane_kind(m) < 0) {
            hint = mux_fx_scene_kind(m) < 0 ? "Choose an effect for this pane only."
                                            : "F moves the screen effect to this pane only.";
        } else if (f->menu_sel == FX_ROW_RAIN && f->fx_rain == BM_RAIN_BANDS) {
            hint = "R adjusts rain. Left selects Torrential.";
        } else if (f->menu_sel == FX_ROW_RAIN && f->fx_rain == BM_RAIN_REPORT) {
            hint = f->sky.source == 3 || f->sky.source == 4
                ? "Storm follows the report. Press w for details."
                : "No current report. Press w to check location.";
        } else if (f->menu_sel == FX_ROW_FLOW) {
            hint = f->fx_flow == BM_FLOW_PANE
                       ? "Pane borders hold water inside each pane separately."
                       : f->fx_flow == BM_FLOW_POROUS
                             ? "Water crosses panes and seeps through text immediately."
                             : "Water pools on letters and spills off their edges.";
        } else if (f->menu_sel == FX_ROW_PREVIEW && selected_preview(f) == FX_DUST)
            hint = "Enter scatters the letters and brings them back.";
        mux_put(m, y + h - 2, x + 2, inner_w, hint, &ST_KEY);
    }
    for (int i = box.first; i < FX_ROW_COUNT && i < box.first + box.rows; i++) {
        int ry = y + 2 + i - box.first;
        bool sel = i == f->menu_sel;
        const struct comp_style *lst = sel ? &ST_SEL : &ST_BOX;
        const struct comp_style *vst = sel ? &ST_SEL : (i < FX_ROW_SKY && (i >= FX_ROW_PREVIEW || f->fx_enabled) ? &ST_KEY : &ST_BOX_DIM);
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
        f->sky_at = 0;
        f->fx_enabled = !f->fx_enabled;
        if (!f->fx_enabled) mux_fx_stop_all(m);
        else mux_fx_ask_colors(m);
        mux_fx_save_key(m, "fx", f->fx_enabled ? "on" : "off");
        break;
    case FX_ROW_ATTACH:
        f->fx_attach = !f->fx_attach;
        mux_fx_save_key(m, "fx-attach", f->fx_attach ? "on" : "off");
        break;
    case FX_ROW_DETACH:
        f->fx_detach = !f->fx_detach;
        mux_fx_save_key(m, "fx-detach", f->fx_detach ? "on" : "off");
        break;
    case FX_ROW_KILL:
        f->fx_kill = !f->fx_kill;
        mux_fx_save_key(m, "fx-kill", f->fx_kill ? "on" : "off");
        break;
    case FX_ROW_TUI:
        f->fx_tui = !f->fx_tui;
        mux_fx_save_key(m, "fx-tui", f->fx_tui ? "on" : "off");
        break;
    case FX_ROW_WEATHER:
        f->sky_at = 0;
        f->fx_weather = !f->fx_weather;
        if (!f->fx_weather) {
            if (f->world->role == MUX_FX_WEATHER) mux_fx_slot_clear(f->world);
            f->sky_at = 0;
        }
        mux_fx_save_key(m, "fx-weather", f->fx_weather ? "on" : "off");
        break;
    case FX_ROW_PANE: {
        int n = sizeof(scene_opts) / sizeof(scene_opts[0]);
        int next = cycle_int(mux_fx_active_pane_kind(m), scene_opts, n, dir);
        if (next >= 0 && next == mux_fx_scene_kind(m)) next = cycle_int(next, scene_opts, n, dir);
        mux_fx_start_pane_effect(m, next);
        break;
    }
    case FX_ROW_SCENE: {
        int next = cycle_int(mux_fx_scene_kind(m), scene_opts, sizeof(scene_opts) / sizeof(scene_opts[0]), dir);
        mux_fx_start_scene(m, next);
        break;
    }
    case FX_ROW_RAIN:
        f->fx_rain = (f->fx_rain + dir + bm_rain_count()) % bm_rain_count();
        f->sky_at = 0;
        mux_fx_save_key(m, "fx-rain", bm_rain_option(f->fx_rain).name);
        break;
    case FX_ROW_FLOW: {
        int next = cycle_int(f->fx_flow, flow_opts, sizeof(flow_opts) / sizeof(flow_opts[0]), dir);
        mux_fx_set_flow(m, next, true);
        break;
    }
    case FX_ROW_DRAIN: {
        int next = cycle_int(f->fx_drain, drain_opts, sizeof(drain_opts) / sizeof(drain_opts[0]), dir);
        mux_fx_set_drain_mode(m, next, true);
        break;
    }
    case FX_ROW_LIFE:
        f->fx_life = !f->fx_life;
        mux_fx_save_key(m, "fx-life", f->fx_life ? "on" : "off");
        break;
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
    if (f->camera_mode || f->rain_mode) {
        if (!release && !(button & 32)) f->camera_mode = f->rain_mode = false;
        m->dirty = true;
        return;
    }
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
    if (f->slots[MUX_FX_PREVIEW_SLOT].fx) {
        if (!release) {
            mux_fx_slot_clear(&f->slots[MUX_FX_PREVIEW_SLOT]);
            m->dirty = true;
        }
        return;
    }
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
    if (item == FX_ROW_SKY && !release) mux_weather_open(m);
    if (item >= FX_ROW_SKY || (item == FX_ROW_PANE && !f->fx_enabled)) return;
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
        else f->preview_pressed = true;
    } else change_row(m, 1, true);
}

void mux_fx_menu_key(struct mux *m, const unsigned char *seq, size_t n) {
    struct mux_fx *f = m->fx;
    if (!f) {
        m->fl = FL_NONE;
        return;
    }
    if (f->slots[MUX_FX_PREVIEW_SLOT].fx) {
        mux_fx_slot_clear(&f->slots[MUX_FX_PREVIEW_SLOT]);
        m->dirty = true;
        return;
    }
    if (!f->camera_mode && n == 1 && (seq[0] == 'r' || seq[0] == 'R')) {
        f->menu_sel = FX_ROW_RAIN;
        f->rain_mode = !f->rain_mode;
        m->dirty = true;
        return;
    }
    bool right = (n == 3 && seq[0] == 0x1b && (seq[1] == '[' || seq[1] == 'O') && seq[2] == 'C') ||
                 (n == 1 && seq[0] == 'l');
    bool left = (n == 3 && seq[0] == 0x1b && (seq[1] == '[' || seq[1] == 'O') && seq[2] == 'D') ||
                (n == 1 && seq[0] == 'h');
    if (f->rain_mode) {
        m->dirty = true;
        if (left || right) change_row(m, right ? 1 : -1, false);
        else f->rain_mode = false;
        return;
    }
    struct mux_fx_slot *ocean = mux_fx_scene_kind(m) == FX_OCEAN ? f->world :
        mux_fx_active_pane_kind(m) == FX_OCEAN ? mux_fx_slot_for_pane(f, m->active->id) : NULL;
    if (f->camera_mode && !ocean) f->camera_mode = false;
    if (f->camera_mode) {
        m->dirty = true;
        if (n == 3 && seq[0] == 0x1b && (seq[1] == '[' || seq[1] == 'O') &&
            seq[2] >= 'A' && seq[2] <= 'D') {
            fx_pan(ocean->fx, (seq[2]=='C') - (seq[2]=='D'), (seq[2]=='B') - (seq[2]=='A'));
        } else {
            if (n == 1 && (seq[0] == 'a' || seq[0] == 'A')) fx_pan(ocean->fx, 0, 0);
            f->camera_mode = false;
        }
        return;
    }
    if (n == 1 && (seq[0] == 'c' || seq[0] == 'C') && ocean) {
        f->camera_mode = true;
        m->dirty = true;
        return;
    }
    if (n == 1 && (seq[0] == 'f' || seq[0] == 'F')) {
        int kind = mux_fx_active_pane_kind(m);
        if (kind >= 0) {
            mux_fx_start_scene(m, kind);
            f->menu_sel = FX_ROW_SCENE;
        } else if (mux_fx_scene_kind(m) >= 0 && m->active && m->active->visible) {
            kind = mux_fx_scene_kind(m);
            mux_fx_start_scene(m, -1);
            mux_fx_start_pane_effect(m, kind);
            if (mux_fx_active_pane_kind(m) != kind) mux_fx_start_scene(m, kind);
            else f->menu_sel = FX_ROW_PANE;
        } else f->menu_sel = FX_ROW_SCENE;
        m->dirty = true;
        return;
    }
    if (n == 1 && (seq[0] == 'w' || seq[0] == 'W')) {
        mux_weather_open(m);
        return;
    }
    bool esc = n == 1 && (seq[0] == 0x1b || seq[0] == 'q');
    bool up = (n == 3 && seq[0] == 0x1b && (seq[1] == '[' || seq[1] == 'O') && seq[2] == 'A') ||
              (n == 1 && seq[0] == 'k');
    bool down = (n == 3 && seq[0] == 0x1b && (seq[1] == '[' || seq[1] == 'O') && seq[2] == 'B') ||
                (n == 1 && seq[0] == 'j');
    bool enter = n == 1 && (seq[0] == '\r' || seq[0] == '\n' || seq[0] == ' ');
    m->dirty = true;
    if (esc) {
        m->fl = FL_NONE;
        return;
    }
    if (up || down) {
        do f->menu_sel = (f->menu_sel + (up ? FX_ROW_COUNT - 1 : 1)) % FX_ROW_COUNT;
        while (f->menu_sel == FX_ROW_SKY || (!f->fx_enabled && f->menu_sel == FX_ROW_PANE));
    }
    else if (left) change_row(m, -1, false);
    else if (right) change_row(m, 1, false);
    else if (enter) change_row(m, 1, true);
}
