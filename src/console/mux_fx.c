/* console/mux_fx.c - console visual effects wiring for the compositor.
 *
 * Manages persisted effect preferences (fx, fx-speed, fx-attach, fx-detach,
 * fx-tui, fx-weather), motion speed (prefix + p),
 * concurrent pane transition slots (so closing pane B never interrupts an
 * effect on pane A), full-screen attach/detach/last-pane transitions, and
 * strictly event-driven poll scheduling (fx_due_in == -1 when idle). */
#include "mux.h"
#include "mux_share.h"
#include "motion.h"
#include "mux_fx.h"
int64_t mux_fx_virt_now(const struct mux_fx_slot *s, int64_t real_now) {
    int64_t dt = real_now - s->real_anchor;
    if (dt < 0) dt = 0;
    return s->virt_anchor + dt * g_motion_percent / 100;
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
        if (f->slots[i].fx && !f->slots[i].fixed_rect && !strcmp(f->slots[i].pane_id, pane_id))
            return &f->slots[i];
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
        if (!f->slots[i].fx) return &f->slots[i];
    mux_fx_slot_clear(&f->slots[0]);
    return &f->slots[0];
}

bool mux_fx_slot_start(struct mux *m, struct mux_fx_slot *s, enum fx_kind kind, enum mux_fx_role role) {
    if (!m || !s) return false;
    struct fx *next = fx_new(kind, 0);
    if (!next) return false;
    mux_fx_give_colors(m->fx, next);
    fx_free(s->fx);
    s->fx = next;
    s->kind = kind;
    s->role = role;
    s->real_anchor = m->now;
    s->virt_anchor = m->now;
    fx_start(s->fx, m->now);
    m->dirty = true;
    return true;
}

static bool preference(struct mux_fx *f, const char *home, const char *key, char *v, size_t n) {
    char local[48];
    snprintf(local, sizeof(local), "zone%d-%s", f->zone + 1, key);
    return home && (backmux_settings_get(home, local, v, n) == 0 || backmux_settings_get(home, key, v, n) == 0);
}

static bool enabled(struct mux_fx *f, const char *home, const char *key, bool fallback) {
    char v[32];
    return preference(f, home, key, v, sizeof(v)) ? !strcmp(v, "on") : fallback;
}

void mux_fx_load_prefs_from(struct mux_fx *f, const char *home) {
    char v[64];
    int speed = preference(f, home, "fx-speed", v, sizeof(v)) ? backmux_fx_percent(v, true) : 0;
    g_motion_percent = speed ? speed : 100;
    g_slide = enabled(f, home, "slide", true);
    f->fx_enabled = enabled(f, home, "fx", false);
    f->fx_attach = enabled(f, home, "fx-attach", true);
    f->fx_detach = enabled(f, home, "fx-detach", true);
    f->fx_tui = enabled(f, home, "fx-tui", true);
    f->fx_weather = enabled(f, home, "fx-weather", true);
    f->fx_life = enabled(f, home, "fx-life", true);
    f->fx_rain = preference(f, home, "fx-rain", v, sizeof(v)) ? bm_rain_index(v) : BM_RAIN_BANDS;
    if (f->fx_rain < 0) f->fx_rain = BM_RAIN_BANDS;
    f->fx_flow = preference(f, home, "fx-flow", v, sizeof(v))
                     ? (!strcmp(v, "pane") ? BM_FLOW_PANE : !strcmp(v, "porous") ? BM_FLOW_POROUS : BM_FLOW_ZONE)
                     : BM_FLOW_ZONE;
    f->fx_drain = preference(f, home, "fx-drain", v, sizeof(v))
                      ? (!strcmp(v, "overflow") ? BM_DRAIN_OVERFLOW : !strcmp(v, "open") ? BM_DRAIN_OPEN :
                         !strcmp(v, "soil") ? BM_DRAIN_SOIL : BM_DRAIN_MANUAL)
                      : BM_DRAIN_MANUAL;
    f->drain_at = preference(f, home, "fx-drain-at", v, sizeof(v)) && strcmp(v, "auto") ? atoi(v) : -1;
    f->slots = f->zones[f->zone].slots;
    f->world = &f->slots[MUX_FX_WORLD_SLOT];
    f->scene = &f->slots[MUX_FX_SCENE_SLOT];
    f->sky_at = 0;
}

void mux_fx_save_key(struct mux *m, const char *key, const char *val) {
    const char *home = backmux_console_home();
    char local[48];
    snprintf(local, sizeof(local), "zone%d-%s", mux_view_zone(m) + 1, key);
    if (!home || backmux_settings_put(home, local, val) != 0)
        mux_notice(m, "Could not save the setting for this zone.");
}

struct mux_fx *mux_fx_new(struct mux *m) {
    struct mux_fx *f = calloc(1, sizeof(*f));
    if (!f) return NULL;
    f->zone = mux_view_zone(m);
    f->sky = (struct bm_sky){.arc = 0.5f, .daylight = 1};
    const char *home = backmux_console_home();
    if (home) (void)backmux_settings_get(home, "fx-location", f->location, sizeof(f->location));
    /* Keep NWS alert polling active even when weather screen effects are off,
     * unless fx-location is explicitly "off" (or unset inside hermetic tests). */
    f->monitoring = strcmp(f->location, "off") != 0 &&
                    (f->location[0] != '\0' || getenv("BACKMUX_TEST_SYSTEM_STATE_DIR") == NULL);
    mux_fx_load_colors(f, home);
    mux_fx_load_prefs_from(f, home);
    return f;
}

void mux_fx_free(struct mux_fx *f) {
    if (!f) return;
    for (int z = 0; z < MUX_ZONES; z++) {
        for (int i = 0; i < MUX_FX_TOTAL; i++) mux_fx_slot_clear(&f->zones[z].slots[i]);
    }
    mux_fx_slot_clear(&f->screen);
    for (int i = 0; i < 4; i++) free(f->scratch[i]);
    free(f);
}

void mux_fx_set_speed(struct mux *m, int percent, bool save) {
    struct mux_fx *f = m->fx;
    if (!f) return;
    int64_t now = m->now;
    for (int i = 0; i < MUX_FX_TOTAL; i++) {
        if (!f->slots[i].fx) continue;
        f->slots[i].virt_anchor = mux_fx_virt_now(&f->slots[i], now);
        f->slots[i].real_anchor = now;
    }
    if (f->screen.fx) {
        f->screen.virt_anchor = mux_fx_virt_now(&f->screen, now);
        f->screen.real_anchor = now;
    }
    if (percent < BACKMUX_FX_MIN_PERCENT) percent = BACKMUX_FX_MIN_PERCENT;
    if (percent > BACKMUX_FX_MAX_PERCENT) percent = BACKMUX_FX_MAX_PERCENT;
    g_motion_percent = percent;
    if (save) {
        char value[8];
        snprintf(value, sizeof(value), "%d", g_motion_percent);
        mux_fx_save_key(m, "fx-speed", value);
    }
    m->dirty = true;
}

void mux_fx_stop_all(struct mux *m) {
    struct mux_fx *f = m->fx;
    if (!f) return;
    for (int i = 0; i < MUX_FX_TOTAL; i++) mux_fx_slot_clear(&f->slots[i]);
    mux_fx_slot_clear(&f->screen);
    f->sky_at = 0;
    f->close_hold = false;
    m->dirty = true;
}

bool mux_fx_attaching(const struct mux *m) {
    return m && m->fx && m->fx->screen.fx && m->fx->screen.role == MUX_FX_ATTACH;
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

int mux_fx_scene_kind(const struct mux *m) {
    const struct mux_fx *f = m ? m->fx : NULL;
    if (!f) return -1;
    if (f->world->role == MUX_FX_SCENE) return f->world->kind;
    return f->scene->fx ? (int)f->scene->kind : -1;
}

void mux_fx_start_scene(struct mux *m, int kind) {
    struct mux_fx *f = m->fx;
    if (!f) return;
    if (kind >= 0 && !f->fx_enabled) {
        mux_notice(m, "Special effects are off. Enable Special effects in the Effects menu.");
        return;
    }
    /* Storm shares the weather layer so switching to rain keeps the water. */
    struct mux_fx_slot *world = f->world;
    if (fx_is_water(kind)) {
        if ((!world->fx || (int)world->kind != kind) &&
            !mux_fx_slot_start(m, world, (enum fx_kind)kind, MUX_FX_SCENE)) return;
        mux_fx_slot_clear(f->scene);
        world->role = MUX_FX_SCENE;
        f->sky_at = 0;
    } else {
        if (kind < 0) mux_fx_slot_clear(f->scene);
        else if (!mux_fx_slot_start(m, f->scene, (enum fx_kind)kind, MUX_FX_SCENE)) return;
        if (world->role == MUX_FX_SCENE) {
            if (f->fx_weather && world->kind == FX_STORM) world->role = MUX_FX_WEATHER;
            else mux_fx_slot_clear(world);
            f->sky_at = 0;
        }
    }
    m->dirty = true;
}

void mux_fx_start_preview(struct mux *m, enum fx_kind kind) {
    struct mux_fx *f = m->fx;
    if (!f || !f->fx_enabled) {
        mux_notice(m, "Special effects are off. Enable Special effects in the Effects menu.");
        return;
    }
    if (m->arows < 2 || m->tcols < 4) return;
    struct mux_fx_slot *s = &f->slots[MUX_FX_PREVIEW_SLOT];
    mux_fx_slot_clear(s);
    if (kind == FX_DUST || kind == FX_MELT || kind == FX_BURN || kind == FX_CRT_OFF) {
        if (!mux_fx_capture_rect(m, true, 0, 0, m->arows, m->tcols, &s->snap_from)) return;
    }
    if (!mux_fx_slot_start(m, s, kind, MUX_FX_PREVIEW)) mux_fx_slot_clear(s);
}

void mux_fx_on_resize(struct mux *m) {
    struct mux_fx *f = m->fx;
    if (!f) return;
    for (int i = 0; i < MUX_FX_TOTAL; i++) {
        if (f->slots[i].fx && (f->slots[i].snap_from.cells || f->slots[i].fixed_rect)) {
            mux_fx_slot_clear(&f->slots[i]);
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

void mux_fx_set_flow(struct mux *m, int flow_mode, bool save) {
    struct mux_fx *f = m ? m->fx : NULL;
    if (!f) return;
    if (flow_mode < BM_FLOW_ZONE || flow_mode > BM_FLOW_POROUS) flow_mode = BM_FLOW_ZONE;
    f->fx_flow = flow_mode;
    if (save) {
        const char *name = flow_mode == BM_FLOW_PANE ? "pane" : flow_mode == BM_FLOW_POROUS ? "porous" : "zone";
        mux_fx_save_key(m, "fx-flow", name);
    }
    m->dirty = true;
}

void mux_fx_set_drain_mode(struct mux *m, int drain_mode, bool save) {
    struct mux_fx *f = m ? m->fx : NULL;
    if (!f) return;
    if (drain_mode < BM_DRAIN_MANUAL || drain_mode > BM_DRAIN_SOIL) drain_mode = BM_DRAIN_MANUAL;
    f->fx_drain = drain_mode;
    if (save) {
        const char *name = drain_mode == BM_DRAIN_OVERFLOW ? "overflow" : drain_mode == BM_DRAIN_OPEN ? "open" :
                           drain_mode == BM_DRAIN_SOIL ? "soil" : "manual";
        mux_fx_save_key(m, "fx-drain", name);
    }
    m->dirty = true;
}

bool mux_fx_has_water_scene(const struct mux *m) {
    if (!m || !m->fx) return false;
    for (int i = 0; i < MUX_FX_TOTAL; i++)
        if (m->fx->slots[i].fx && fx_is_water(m->fx->slots[i].kind)) return true;
    return false;
}

bool mux_fx_drain(struct mux *m, int left, bool toggle) {
    if (!m || !m->fx) return false;
    struct fx *target = m->fx->world->fx;
    return fx_drain(target, left, toggle, NULL);
}

void mux_fx_drain_cells(struct mux *m, struct backmux_cell cells[BM_DRAIN_WIDTH]) {
    fx_drain_cells(m->fx->world->fx, cells);
}

void mux_fx_on_key(struct mux *m, const unsigned char *k, size_t n) {
    struct mux_fx *f = m->fx;
    if (!f || !m->active || !m->active->visible) return;
    if (!f->scene->fx && !f->world->fx) return;
    bool printable = (n == 1 && k[0] >= 0x20 && k[0] < 0x7f) || (n > 1 && k[0] >= 0xc0);
    if (!printable) return;
    int row, col;
    backmux_screen_cursor(m->active->scr, &row, &col);
    for (int i = MUX_FX_WORLD_SLOT; i < MUX_FX_TOTAL; i++) {
        struct mux_fx_slot *s = &f->slots[i];
        if (!s->fx || s->kind == FX_SAND || fx_phase(s->fx) != FX_RUNNING) continue;
        fx_key(s->fx, row + m->active->row, col + m->active->col);
        m->dirty = true;
    }
}

/* Non-blocking transitions skip on input while passing every key through. */
void mux_fx_skip_on_input(struct mux *m) {
    struct mux_fx *f = m->fx;
    if (!f) return;
    if (f->screen.fx && f->screen.role == MUX_FX_ATTACH) {
        mux_fx_slot_clear(&f->screen);
        m->dirty = true;
    }
    for (int i = 0; i < MUX_FX_TOTAL; i++) {
        if (!f->slots[i].fx) continue;
        if (f->slots[i].role == MUX_FX_CLOSE ||
            f->slots[i].role == MUX_FX_TUI || f->slots[i].role == MUX_FX_ATTACH) {
            mux_fx_slot_clear(&f->slots[i]);
            m->dirty = true;
        }
    }
}

bool mux_fx_keeps_mux(const struct mux *m) {
    if (!m) return false;
    if (m->fl == FL_FX) return true;
    if (!m->fx) return false;
    if (m->fx->screen.fx) return true;
    for (int i = 0; i < MUX_FX_TOTAL; i++)
        if (m->fx->slots[i].fx) return true;
    return false;
}

static int64_t slot_due(const struct mux_fx_slot *s, int64_t now) {
    if (!s->fx) return -1;
    int64_t due = fx_due_in(s->fx, mux_fx_virt_now(s, now));
    if (due > 0) {
        due = (due * 100 + g_motion_percent - 1) / g_motion_percent;
        if (due < MUX_FRAME_MS) due = MUX_FRAME_MS;
    }
    return due;
}

/* Host focus changes never suspend the visible console clock. */
void mux_fx_on_focus(struct mux *m, bool focused) {
    if (!m || m->term_focused == focused) return;
    m->term_focused = focused;
    if (focused) m->dirty = true;
}

static int64_t frames_due(const struct mux *m) {
    if (!m || !m->fx) return -1;
    const struct mux_fx *f = m->fx;
    int64_t best = slot_due(&f->screen, m->now);
    bool hold = mux_sliding(m) || mux_selecting(m);
    for (int i = 0; i < MUX_FX_TOTAL; i++) {
        if (hold && i < MUX_FX_WORLD_SLOT) continue;
        if (i == MUX_FX_SCENE_SLOT && mux_fx_shared_sun(f)) continue;
        int64_t d = slot_due(&f->slots[i], m->now);
        if (d >= 0 && (best < 0 || d < best)) best = d;
    }
    return best;
}

int64_t mux_fx_due_in(const struct mux *m) {
    int64_t best = frames_due(m), sky = mux_fx_weather_due(m);
    return sky >= 0 && (best < 0 || sky < best) ? sky : best;
}

/* Weather schedules its own redraw when it updates the sky. */
bool mux_fx_needs_frame(const struct mux *m) {
    if (!m || !m->fx) return false;
    return frames_due(m) == 0;
}
