/* console/mux_fx.c - console visual effects wiring for the compositor.
 *
 * Manages persisted effect preferences (fx, fx-speed, fx-attach, fx-detach,
 * fx-kill, fx-tui, fx-weather), global pane animation speed (prefix + p,
 * slow=1200ms / medium=600ms / fast=300ms, shared via g_motion_scale),
 * concurrent per-pane effect slots (so closing pane B never interrupts an
 * effect on pane A), full-screen attach/detach/last-pane transitions, and
 * strictly event-driven poll scheduling (fx_due_in == -1 when idle). */
#include "mux.h"
#include "mux_share.h"
#include "motion.h"
#include "mux_fx.h"
#include <termios.h>

/* Re-enable ICRNL (with ECHO still off) while an exit animation runs so Enter
 * (\r) typed for the outer shell is queued as \n without echoing over the fx. */
static void prepare_exit_stdin(void) {
    struct termios t;
    if (isatty(STDIN_FILENO) && tcgetattr(STDIN_FILENO, &t) == 0) {
        t.c_iflag |= ICRNL;
        (void)tcsetattr(STDIN_FILENO, TCSANOW, &t);
    }
}

static double speed_scale(int speed) {
    if (speed == 0) return 2.0; /* slow: 1200 ms */
    if (speed == 2) return 0.5; /* fast: 300 ms */
    return 1.0;                 /* medium: 600 ms */
}

int64_t mux_fx_virt_now(const struct mux_fx *f, const struct mux_fx_slot *s, int64_t real_now) {
    int64_t dt = real_now - s->real_anchor;
    if (dt < 0) dt = 0;
    if (f->speed == 0) return s->virt_anchor + dt / 2;
    if (f->speed == 2) return s->virt_anchor + dt * 2;
    return s->virt_anchor + dt;
}

void mux_fx_slot_clear(struct mux_fx_slot *s) {
    if (!s) return;
    fx_free(s->fx);
    free(s->snap_from.cells);
    memset(s, 0, sizeof(*s));
}

struct mux_fx_slot *mux_fx_slot_for_pane(struct mux_fx *f, const char *pane_id) {
    if (!f || !pane_id || !pane_id[0]) return NULL;
    for (int i = 0; i < MUX_FX_SLOTS; i++)
        if (f->panes[i].fx && !f->panes[i].fixed_rect && !strcmp(f->panes[i].pane_id, pane_id))
            return &f->panes[i];
    return NULL;
}

struct mux_fx_slot *mux_fx_slot_alloc(struct mux_fx *f, const char *pane_id) {
    if (!f) return NULL;
    if (pane_id && pane_id[0]) {
        struct mux_fx_slot *existing = mux_fx_slot_for_pane(f, pane_id);
        if (existing) {
            mux_fx_slot_clear(existing);
            return existing;
        }
    }
    for (int i = 0; i < MUX_FX_SLOTS; i++)
        if (!f->panes[i].fx) return &f->panes[i];
    mux_fx_slot_clear(&f->panes[0]);
    return &f->panes[0];
}

bool mux_fx_slot_start(struct mux *m, struct mux_fx_slot *s, enum fx_kind kind, enum mux_fx_role role) {
    if (!m || !s) return false;
    struct fx *next = fx_new(kind, 0);
    if (!next) return false;
    if (m->fx && m->fx->term_known) fx_set_theme(next, m->fx->term_fg, m->fx->term_bg);
    fx_free(s->fx);
    s->fx = next;
    s->kind = kind;
    s->role = role;
    s->real_anchor = m->now;
    s->virt_anchor = m->now;
    s->stop_at_ms = 0;
    fx_start(s->fx, m->now);
    m->dirty = true;
    return true;
}

static bool read_on_off(const char *home, const char *key, bool def_val) {
    char val[32];
    if (backmux_settings_get(home, key, val, sizeof(val)) != 0) return def_val;
    if (!strcmp(val, "on")) return true;
    if (!strcmp(val, "off")) return false;
    return def_val;
}

void mux_fx_load_prefs_from(struct mux_fx *f, const char *home) {
    f->speed = 1; /* medium (600 ms) */
    f->fx_enabled = false;
    f->fx_attach = true;
    f->fx_detach = true;
    f->fx_kill = true;
    f->fx_tui = true;
    f->fx_weather = true;
    g_motion_scale = 1.0;
    if (!home || !*home) return;
    char val[64];
    if (backmux_settings_get(home, "fx-speed", val, sizeof(val)) == 0) {
        if (!strcmp(val, "slow")) f->speed = 0;
        else if (!strcmp(val, "fast")) f->speed = 2;
        else f->speed = 1;
        g_motion_scale = speed_scale(f->speed);
    }
    f->fx_enabled = read_on_off(home, "fx", false);
    f->fx_attach = read_on_off(home, "fx-attach", true);
    f->fx_detach = read_on_off(home, "fx-detach", true);
    f->fx_kill = read_on_off(home, "fx-kill", true);
    f->fx_tui = read_on_off(home, "fx-tui", true);
    f->fx_weather = read_on_off(home, "fx-weather", true);
}

void mux_fx_save_key(const char *key, const char *val) {
    const char *home = backmux_console_home();
    if (!home || !*home || !key) return;
    (void)backmux_settings_put(home, key, val);
}

struct mux_fx *mux_fx_new(struct mux *m) {
    (void)m;
    struct mux_fx *f = calloc(1, sizeof(*f));
    if (!f) return NULL;
    f->sky.rng = 0x9E3779B9u ^ (uint32_t)(uintptr_t)f;
    memcpy(f->term_fg, (uint8_t[3]){0xd8, 0xda, 0xdf}, 3); /* fx.c's, for a terminal that answers 11 and not 10 */
    mux_fx_load_prefs_from(f, backmux_console_home());
    return f;
}

void mux_fx_free(struct mux_fx *f) {
    if (!f) return;
    for (int i = 0; i < MUX_FX_SLOTS; i++) mux_fx_slot_clear(&f->panes[i]);
    mux_fx_slot_clear(&f->screen);
    free(f);
}

void mux_fx_set_speed(struct mux_fx *f, int speed, int64_t now) {
    if (!f || speed < 0 || speed > 2) return;
    for (int i = 0; i < MUX_FX_SLOTS; i++) {
        if (!f->panes[i].fx) continue;
        f->panes[i].virt_anchor = mux_fx_virt_now(f, &f->panes[i], now);
        f->panes[i].real_anchor = now;
    }
    if (f->screen.fx) {
        f->screen.virt_anchor = mux_fx_virt_now(f, &f->screen, now);
        f->screen.real_anchor = now;
    }
    f->speed = speed;
    g_motion_scale = speed_scale(speed);
}

void mux_fx_cycle_speed(struct mux *m) {
    struct mux_fx *f = m->fx;
    if (!f) return;
    /* Medium (1) -> Fast (2) -> Slow (0) -> Medium (1). */
    static const int next_speed[3] = {1, 2, 0};
    static const char *const names[3] = {"slow", "medium", "fast"};
    int next = next_speed[f->speed >= 0 && f->speed <= 2 ? f->speed : 1];
    mux_fx_set_speed(f, next, m->now);
    mux_fx_save_key("fx-speed", names[next]);
    f->speed_osd_until = m->now + MUX_FX_OSD_MS;
    m->dirty = true;
}

void mux_fx_stop_all(struct mux *m) {
    struct mux_fx *f = m->fx;
    if (!f) return;
    for (int i = 0; i < MUX_FX_SLOTS; i++) mux_fx_slot_clear(&f->panes[i]);
    mux_fx_slot_clear(&f->screen);
    f->close_hold = false;
    m->dirty = true;
}

void mux_fx_ask_colors(struct mux *m) {
    struct mux_fx *f = m->fx;
    if (!f || !f->fx_enabled || f->term_asked) return;
    f->term_asked = true;
    /* Why ST, not BEL: a terminal answers in the terminator it was asked in,
     * and a BEL in the answer would ring in a terminal that echoes it. */
    (void)backmux_write_all(STDOUT_FILENO, "\033]10;?\033\\\033]11;?\033\\", 16);
}

/* One color of an answer: "rgb:R/G/B", each 1 to 4 hex digits. */
static bool parse_rgb(const char *s, uint8_t out[3]) {
    if (strncmp(s, "rgb:", 4) != 0) return false;
    s += 4;
    for (int i = 0; i < 3; i++) {
        char *end;
        unsigned long v = strtoul(s, &end, 16);
        int digits = (int)(end - s);
        if (digits < 1 || digits > 4 || (i < 2 && *end != '/')) return false;
        unsigned long max = (1ul << (4 * digits)) - 1;
        out[i] = (uint8_t)((v * 255ul + max / 2) / max);
        s = end + 1;
    }
    return true;
}

bool mux_fx_on_osc(struct mux *m, const unsigned char *s, size_t n) {
    struct mux_fx *f = m->fx;
    char buf[64];
    if (!f || n < 6 || n >= sizeof(buf) || s[2] != '1' || (s[3] != '0' && s[3] != '1') || s[4] != ';') return false;
    size_t len = n - 5;
    while (len && (s[5 + len - 1] == 0x07 || s[5 + len - 1] == 0x1b || s[5 + len - 1] == '\\')) len--;
    memcpy(buf, s + 5, len);
    buf[len] = '\0';
    uint8_t rgb[3];
    if (!parse_rgb(buf, rgb)) return true; /* ours, but not a color: dropped all the same */
    memcpy(s[3] == '0' ? f->term_fg : f->term_bg, rgb, 3);
    if (s[3] == '0') return true;
    f->term_known = true;
    /* effects already running take them too: the attach effect starts before the answer comes */
    for (int i = 0; i < MUX_FX_SLOTS; i++)
        if (f->panes[i].fx) fx_set_theme(f->panes[i].fx, f->term_fg, f->term_bg);
    if (f->screen.fx) fx_set_theme(f->screen.fx, f->term_fg, f->term_bg);
    m->dirty = true;
    return true;
}

void mux_fx_on_attach(struct mux *m, bool remote) {
    struct mux_fx *f = m->fx;
    if (!f || !f->fx_enabled || !f->fx_attach || m->panel) return;
    if (m->tcols < 10 || m->arows < 4) return;
    mux_fx_slot_clear(&f->screen);
    (void)mux_fx_slot_start(m, &f->screen, remote ? FX_DECRYPT : FX_CRT_ON, MUX_FX_ATTACH);
}

void mux_fx_on_pane_attach(struct mux *m, struct pane *p) {
    struct mux_fx *f = m->fx;
    if (!f || !f->fx_enabled || !f->fx_attach || m->dry || m->panel) return;
    if (!p || !p->visible || p->rows < 2 || p->cols < 4) return;
    if (f->screen.fx && f->screen.role == MUX_FX_ATTACH) return; /* initial full-screen attach already running */
    struct mux_fx_slot *s = mux_fx_slot_alloc(f, p->id);
    snprintf(s->pane_id, sizeof(s->pane_id), "%s", p->id);
    enum fx_kind kind = p->machine[0] ? FX_DECRYPT : FX_CRT_ON;
    (void)mux_fx_slot_start(m, s, kind, MUX_FX_ATTACH);
}

bool mux_fx_begin_detach(struct mux *m) {
    struct mux_fx *f = m->fx;
    if (!f || !f->fx_enabled || !f->fx_detach || m->panel) return false;
    if (f->screen.role == MUX_FX_DETACH) return true;
    if (m->tcols < 10 || m->arows < 4) return false;
    mux_fx_slot_clear(&f->screen);
    if (!mux_fx_capture_rect(m, false, 0, 0, 0, 0, &f->screen.snap_from)) return false;
    if (!mux_fx_slot_start(m, &f->screen, FX_CRT_OFF, MUX_FX_DETACH)) {
        mux_fx_slot_clear(&f->screen);
        return false;
    }
    prepare_exit_stdin();
    return true;
}

void mux_fx_on_last_detach(struct mux *m) {
    struct mux_fx *f = m->fx;
    if (!f || !f->fx_enabled || !f->fx_detach || m->panel) return;
    if (m->tcols < 10 || m->arows < 4) return;
    mux_fx_slot_clear(&f->screen);
    if (!mux_fx_capture_rect(m, false, 0, 0, 0, 0, &f->screen.snap_from)) return;
    if (!mux_fx_slot_start(m, &f->screen, FX_CRT_OFF, MUX_FX_CLOSE)) {
        mux_fx_slot_clear(&f->screen);
        return;
    }
    f->close_hold = true;
    prepare_exit_stdin();
}

void mux_fx_on_pane_detach(struct mux *m, struct pane *p) {
    struct mux_fx *f = m->fx;
    if (!f || !f->fx_enabled || !f->fx_detach || m->dry || m->panel) return;
    if (!p || !p->visible || p->rows < 2 || p->cols < 4) return;
    struct mux_fx_slot *own = mux_fx_slot_for_pane(f, p->id);
    if (own) mux_fx_slot_clear(own);
    struct mux_fx_slot *s = mux_fx_slot_alloc(f, NULL);
    if (!mux_fx_capture_rect(m, true, p->row, p->col, p->rows, p->cols, &s->snap_from)) return;
    if (!mux_fx_slot_start(m, s, FX_CRT_OFF, MUX_FX_CLOSE)) {
        mux_fx_slot_clear(s);
        return;
    }
    s->fixed_rect = true;
    s->rect_row = p->row, s->rect_col = p->col, s->rect_rows = p->rows, s->rect_cols = p->cols;
}

bool mux_fx_detach_ready(const struct mux *m) {
    return m && m->fx && m->fx->detach_ready;
}

bool mux_fx_close_holding(const struct mux *m) {
    return m && m->fx && m->fx->close_hold;
}

bool mux_fx_exiting(const struct mux *m) {
    if (!m || !m->fx) return false;
    return m->fx->screen.role == MUX_FX_DETACH || m->fx->close_hold;
}

/* Snapshot the closing pane for vortex before immediate removal + end/kill.
 * Never touches active effects on other panes (separate slot per pane). */
void mux_fx_on_close(struct mux *m, struct pane *p) {
    struct mux_fx *f = m->fx;
    if (!f || !f->fx_enabled || !f->fx_kill || m->dry || m->panel) return;
    if (!p || !p->visible || f->screen.role == MUX_FX_DETACH) return;
    if (m->tcols < 10 || m->arows < 4) return;
    bool last = mux_pane_here(m) <= 1;
    if (!last && (p->rows < 2 || p->cols < 4)) return;
    /* Drop any effect currently running on this specific pane only. */
    struct mux_fx_slot *own = mux_fx_slot_for_pane(f, p->id);
    if (own) mux_fx_slot_clear(own);
    if (last) {
        mux_fx_slot_clear(&f->screen);
        if (!mux_fx_capture_rect(m, false, 0, 0, 0, 0, &f->screen.snap_from)) return;
        if (!mux_fx_slot_start(m, &f->screen, FX_VORTEX, MUX_FX_CLOSE)) {
            mux_fx_slot_clear(&f->screen);
            return;
        }
        f->close_hold = true;
        prepare_exit_stdin();
        return;
    }
    struct mux_fx_slot *s = mux_fx_slot_alloc(f, NULL);
    if (!mux_fx_capture_rect(m, true, p->row, p->col, p->rows, p->cols, &s->snap_from)) return;
    if (!mux_fx_slot_start(m, s, FX_VORTEX, MUX_FX_CLOSE)) {
        mux_fx_slot_clear(s);
        return;
    }
    s->fixed_rect = true;
    s->rect_row = p->row, s->rect_col = p->col, s->rect_rows = p->rows, s->rect_cols = p->cols;
}

int mux_fx_active_pane_kind(const struct mux *m) {
    if (!m || !m->fx || !m->active) return -1;
    struct mux_fx_slot *s = mux_fx_slot_for_pane(m->fx, m->active->id);
    if (!s || s->role != MUX_FX_PANE) return -1;
    return (int)s->kind;
}

void mux_fx_start_pane_effect(struct mux *m, int kind) {
    struct mux_fx *f = m->fx;
    struct pane *p = m->active && m->active->visible ? m->active : NULL;
    if (!f || !p) return;
    struct mux_fx_slot *cur = mux_fx_slot_for_pane(f, p->id);
    if (kind < 0) {
        if (cur && cur->role == MUX_FX_PANE) {
            fx_stop(cur->fx, mux_fx_virt_now(f, cur, m->now));
            m->dirty = true;
        }
        return;
    }
    if (!f->fx_enabled) {
        mux_notice(m, "Special effects are off");
        return;
    }
    if (p->rows < 2 || p->cols < 4) return;
    struct mux_fx_slot *s = mux_fx_slot_alloc(f, p->id);
    snprintf(s->pane_id, sizeof(s->pane_id), "%s", p->id);
    (void)mux_fx_slot_start(m, s, (enum fx_kind)kind, MUX_FX_PANE);
}

void mux_fx_start_preview(struct mux *m, enum fx_kind kind) {
    struct mux_fx *f = m->fx;
    if (!f || !f->fx_enabled) {
        if (m) mux_notice(m, "Special effects are off");
        return;
    }
    struct pane *p = m->active && m->active->visible ? m->active : NULL;
    if (!p || p->rows < 2 || p->cols < 4) return;
    struct mux_fx_slot *s = mux_fx_slot_alloc(f, p->id);
    snprintf(s->pane_id, sizeof(s->pane_id), "%s", p->id);
    if (kind == FX_MELT || kind == FX_BURN || kind == FX_VORTEX || kind == FX_CRT_OFF) {
        if (!mux_fx_capture_rect(m, true, p->row, p->col, p->rows, p->cols, &s->snap_from)) return;
    }
    if (!mux_fx_slot_start(m, s, kind, MUX_FX_PREVIEW)) mux_fx_slot_clear(s);
}

void mux_fx_on_resize(struct mux *m) {
    struct mux_fx *f = m->fx;
    if (!f) return;
    for (int i = 0; i < MUX_FX_SLOTS; i++) {
        if (f->panes[i].fx && (f->panes[i].snap_from.cells || f->panes[i].fixed_rect)) {
            mux_fx_slot_clear(&f->panes[i]);
            m->dirty = true;
        }
    }
    if (f->screen.fx && f->screen.snap_from.cells) {
        bool was_detach = f->screen.role == MUX_FX_DETACH;
        mux_fx_slot_clear(&f->screen);
        f->close_hold = false;
        if (was_detach) f->detach_ready = true;
        m->dirty = true;
    }
}

void mux_fx_on_key(struct mux *m, const unsigned char *k, size_t n) {
    struct mux_fx *f = m->fx;
    if (!f || !m->active || !m->active->visible) return;
    struct mux_fx_slot *s = mux_fx_slot_for_pane(f, m->active->id);
    if (!s || !s->fx || (s->role != MUX_FX_PANE && s->role != MUX_FX_WEATHER) || s->kind != FX_RIPPLE) return;
    if (fx_phase(s->fx) != FX_RUNNING) return;
    bool printable = (n == 1 && k[0] >= 0x20 && k[0] < 0x7f) || (n > 1 && k[0] >= 0xc0);
    if (!printable) return;
    struct backmux_snapshot snap;
    if (backmux_screen_snapshot(m->active->scr, &snap) != 0) return;
    fx_key(s->fx, snap.cursor_row, snap.cursor_col);
    backmux_snapshot_free(&snap);
    m->dirty = true;
}

/* Non-blocking transitions skip on input while passing every key through. */
void mux_fx_skip_on_input(struct mux *m) {
    struct mux_fx *f = m->fx;
    if (!f) return;
    if (f->screen.fx && f->screen.role == MUX_FX_ATTACH) {
        mux_fx_slot_clear(&f->screen);
        m->dirty = true;
    }
    for (int i = 0; i < MUX_FX_SLOTS; i++) {
        if (!f->panes[i].fx) continue;
        if (f->panes[i].role == MUX_FX_PREVIEW || f->panes[i].role == MUX_FX_CLOSE ||
            f->panes[i].role == MUX_FX_TUI || f->panes[i].role == MUX_FX_ATTACH) {
            mux_fx_slot_clear(&f->panes[i]);
            m->dirty = true;
        }
    }
}

bool mux_fx_keeps_mux(const struct mux *m) {
    if (!m) return false;
    if (m->fl == FL_FX) return true;
    if (!m->fx) return false;
    if (m->fx->screen.fx || m->fx->speed_osd_until > 0) return true;
    for (int i = 0; i < MUX_FX_SLOTS; i++)
        if (m->fx->panes[i].fx) return true;
    return false;
}

static int64_t slot_due(const struct mux_fx *f, const struct mux_fx_slot *s, int64_t now) {
    if (!s->fx) return -1;
    int64_t due = fx_due_in(s->fx, mux_fx_virt_now(f, s, now));
    if (due > 0) {
        if (f->speed == 0) due *= 2;
        else if (f->speed == 2) {
            due = (due + 1) / 2;
            if (due < MUX_FRAME_MS) due = MUX_FRAME_MS; /* cap at 60 fps */
        }
    }
    if (s->stop_at_ms > 0) {
        int64_t rem = s->stop_at_ms - now;
        if (rem < 0) rem = 0;
        if (due < 0 || rem < due) due = rem;
    }
    return due;
}

/* When the next frame is due for an effect or the speed display. */
static int64_t frames_due(const struct mux *m) {
    if (!m || !m->fx) return -1;
    const struct mux_fx *f = m->fx;
    int64_t best = slot_due(f, &f->screen, m->now);
    if (!mux_sliding(m)) { /* pane effects pause during a view slide: never spin at 0 */
        for (int i = 0; i < MUX_FX_SLOTS; i++) {
            int64_t d = slot_due(f, &f->panes[i], m->now);
            if (d >= 0 && (best < 0 || d < best)) best = d;
        }
    }
    if (f->speed_osd_until > 0) {
        int64_t d = f->speed_osd_until - m->now;
        if (d < 0) d = 0;
        if (best < 0 || d < best) best = d;
    }
    return best;
}

int64_t mux_fx_due_in(const struct mux *m) {
    int64_t best = frames_due(m), sky = mux_fx_weather_due(m);
    return sky >= 0 && (best < 0 || sky < best) ? sky : best;
}

/* Why not mux_fx_due_in: the weather's tick changes numbers, not the screen. */
bool mux_fx_needs_frame(const struct mux *m) {
    if (!m || !m->fx) return false;
    if (m->fx->speed_osd_until > 0 && m->now >= m->fx->speed_osd_until) return true;
    return frames_due(m) == 0;
}
