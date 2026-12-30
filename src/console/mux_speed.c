#include "mux.h"
#include "motion.h"

static bool preference(int zone, const char *home, const char *key, char *v, size_t n) {
    char local[48];
    snprintf(local, sizeof(local), "zone%d-%s", zone, key);
    return home && (backmux_settings_get(home, local, v, n) == 0 || backmux_settings_get(home, key, v, n) == 0);
}

void mux_motion_load(struct mux *m) {
    int zone = mux_view_zone(m) + 1;
    if (zone == m->motion_zone) return;
    m->motion_zone = zone;
    const char *home = backmux_console_home();
    char v[64];
    int speed = preference(zone, home, "fx-speed", v, sizeof(v)) ? backmux_fx_percent(v, true) : 0;
    if (!m->scene.session_speed) g_motion_percent = speed ? speed : 100;
    g_slide = !preference(zone, home, "slide", v, sizeof(v)) || !strcmp(v, "on");
}

void mux_motion_save(struct mux *m, const char *key, const char *val) {
    const char *home = backmux_console_home();
    char local[48];
    snprintf(local, sizeof(local), "zone%d-%s", mux_view_zone(m) + 1, key);
    if (!home || backmux_settings_put(home, local, val) != 0)
        mux_notice(m, "Could not save the setting for this zone.");
}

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

static void change_speed(struct mux *m, int percent, bool save) {
    g_motion_percent = percent;
    if (save) {
        char v[16];
        snprintf(v, sizeof(v), "%d", percent);
        m->scene.session_speed = m->fl == FL_SCENE;
        if (m->scene.session_speed) {
            const char *home = backmux_console_home();
            if (!home || backmux_settings_put(home, "fx-speed", v) != 0)
                mux_notice(m, "Could not save the animation speed.");
        } else mux_motion_save(m, "fx-speed", v);
    }
    m->dirty = true;
}

static int width(struct mux *m) { return m->tcols < 37 ? m->tcols : 37; }

void mux_speed_draw(struct mux *m) {
    int w = width(m), x = (m->tcols - w) / 2, y = (m->arows - 5) / 2;
    if (w < 16 || m->arows < 5) {
        m->fl = FL_NONE;
        return;
    }
    mux_draw_frame(m, y, x, 5, w, "Animation speed", "Esc Close");
    mux_speed_track(m, x + 2, y + 2, w - 11, false);
}

void mux_speed_track(struct mux *m, int x, int y, int end, bool selected) {
    int knob = speed_position(g_motion_percent, end);
    for (int j = 0; j <= end; j++)
        mux_put(m, y, x + j, 1, j == knob ? "●" : j < knob ? "━" : "─", selected ? &ST_SEL : &ST_KEY);
    char value[16];
    snprintf(value, sizeof(value), "%3d%%", g_motion_percent);
    mux_put(m, y, x + end + 3, 4, value, selected ? &ST_SEL : &ST_HEAD);
}

void mux_speed_step(struct mux *m, int dir) {
    change_speed(m, next_speed(g_motion_percent, dir), true);
}

void mux_speed_drag(struct mux *m, int pos, int end, bool release) {
    m->speed_drag = !release;
    change_speed(m, speed_at(pos, end), release);
}

void mux_speed_key(struct mux *m, const unsigned char *seq, size_t n) {
    if (n == 3 && seq[0] == 27 && seq[1] == '[' && (seq[2] == 'D' || seq[2] == 'C'))
        mux_speed_step(m, seq[2] == 'D' ? -1 : 1);
    else if (n == 1 && (seq[0] == 27 || seq[0] == 'q' || seq[0] == '\r'))
        m->fl = FL_NONE;
    m->dirty = true;
}

void mux_speed_mouse(struct mux *m, int b, int col, int row, bool release) {
    int w = width(m), x = (m->tcols - w) / 2, y = (m->arows - 5) / 2;
    if (!m->speed_drag && (release || (b & 99))) return;
    if (m->speed_drag || (row == y + 2 && col >= x + 2 && col <= x + w - 9)) {
        mux_speed_drag(m, col - x - 2, w - 11, release);
    } else if (col < x || col >= x + w || row < y || row >= y + 5) {
        m->fl = FL_NONE;
        m->dirty = true;
    }
}
