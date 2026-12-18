/* console/mux_fx.c - console visual effects wiring for the compositor.
 *
 * Manages persisted effect preferences (fx, fx-speed, fx-attach, fx-detach,
 * fx-kill, fx-tui, fx-weather), motion speed (prefix + p),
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
    f->fx_kill = enabled(f, home, "fx-kill", true);
    f->fx_tui = enabled(f, home, "fx-tui", true);
    f->fx_weather = enabled(f, home, "fx-weather", true);
    f->fx_life = enabled(f, home, "fx-life", true);
    f->fx_flow = preference(f, home, "fx-flow", v, sizeof(v))
                     ? (!strcmp(v, "pane") ? BM_FLOW_PANE : !strcmp(v, "porous") ? BM_FLOW_POROUS : BM_FLOW_ZONE)
                     : BM_FLOW_ZONE;
    f->fx_drain = preference(f, home, "fx-drain", v, sizeof(v))
                      ? (!strcmp(v, "overflow") ? BM_DRAIN_OVERFLOW : !strcmp(v, "open") ? BM_DRAIN_OPEN : BM_DRAIN_MANUAL)
                      : BM_DRAIN_MANUAL;
    f->fx_aurora = preference(f, home, "fx-aurora", v, sizeof(v))
                       ? (!strcmp(v, "on") ? BM_AURORA_ON : !strcmp(v, "off") ? BM_AURORA_OFF : BM_AURORA_AUTO)
                       : BM_AURORA_AUTO;
    f->panes = f->zones[f->zone].panes;
    f->world = &f->zones[f->zone].world;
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
    mux_fx_load_colors(f, home);
    mux_fx_load_prefs_from(f, home);
    return f;
}

void mux_fx_free(struct mux_fx *f) {
    if (!f) return;
    for (int z = 0; z < MUX_ZONES; z++) {
        mux_fx_slot_clear(&f->zones[z].world);
        for (int i = 0; i < MUX_FX_TOTAL; i++) mux_fx_slot_clear(&f->zones[z].panes[i]);
    }
    mux_fx_slot_clear(&f->screen);
    free(f);
}

void mux_fx_set_speed(struct mux *m, int percent, bool save) {
    struct mux_fx *f = m->fx;
    if (!f) return;
    int64_t now = m->now;
    for (int i = 0; i < MUX_FX_TOTAL; i++) {
        if (!f->panes[i].fx) continue;
        f->panes[i].virt_anchor = mux_fx_virt_now(&f->panes[i], now);
        f->panes[i].real_anchor = now;
    }
    if (f->world->fx) {
        f->world->virt_anchor = mux_fx_virt_now(f->world, now);
        f->world->real_anchor = now;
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
    for (int i = 0; i < MUX_FX_TOTAL; i++) mux_fx_slot_clear(&f->panes[i]);
    mux_fx_slot_clear(&f->screen);
    mux_fx_slot_clear(f->world);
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
    struct mux_fx_slot *world = m->fx->world;
    if (world->role == MUX_FX_PANE) return FX_STORM;
    struct mux_fx_slot *s = mux_fx_slot_for_pane(m->fx, m->active->id);
    if (!s || s->role != MUX_FX_PANE) return -1;
    return (int)s->kind;
}

void mux_fx_start_pane_effect(struct mux *m, int kind) {
    struct mux_fx *f = m->fx;
    struct pane *p = m->active && m->active->visible ? m->active : NULL;
    if (!f || !p) return;
    struct mux_fx_slot *cur = mux_fx_slot_for_pane(f, p->id);
    struct mux_fx_slot *world = f->world;
    if (world->role == MUX_FX_PANE && kind != FX_STORM) {
        if (f->fx_weather && world->kind == FX_STORM) world->role = MUX_FX_WEATHER;
        else mux_fx_slot_clear(world);
        f->sky_at = 0;
        mux_fx_sync_world_aurora(m);
    }
    if (kind < 0) {
        if (cur && cur->role == MUX_FX_PANE) {
            fx_stop(cur->fx, mux_fx_virt_now(cur, m->now));
            m->dirty = true;
        }
        return;
    }
    if (!f->fx_enabled) {
        mux_notice(m, "Special effects are off. Enable Special effects in the Effects menu.");
        return;
    }
    if (p->rows < 2 || p->cols < 4) return;
    if (kind == FX_STORM && f->fx_flow != BM_FLOW_PANE) {
        if (cur) mux_fx_slot_clear(cur);
        if ((!world->fx || world->kind != FX_STORM) && !mux_fx_slot_start(m, world, FX_STORM, MUX_FX_PANE)) return;
        world->role = MUX_FX_PANE;
        fx_set_level(world->fx, 1);
        return;
    }
    struct mux_fx_slot *s = mux_fx_slot_alloc(f, p->id);
    snprintf(s->pane_id, sizeof(s->pane_id), "%s", p->id);
    (void)mux_fx_slot_start(m, s, (enum fx_kind)kind, MUX_FX_PANE);
}

void mux_fx_start_preview(struct mux *m, enum fx_kind kind) {
    struct mux_fx *f = m->fx;
    if (!f || !f->fx_enabled) {
        mux_notice(m, "Special effects are off. Enable Special effects in the Effects menu.");
        return;
    }
    struct pane *p = m->active && m->active->visible ? m->active : NULL;
    if (!p || p->rows < 2 || p->cols < 4) return;
    struct mux_fx_slot *s = &f->panes[MUX_FX_PREVIEW_SLOT];
    mux_fx_slot_clear(s);
    snprintf(s->pane_id, sizeof(s->pane_id), "%s", p->id);
    if (kind == FX_DUST || kind == FX_MELT || kind == FX_BURN || kind == FX_VORTEX || kind == FX_CRT_OFF) {
        if (!mux_fx_capture_rect(m, true, p->row, p->col, p->rows, p->cols, &s->snap_from)) return;
    }
    if (!mux_fx_slot_start(m, s, kind, MUX_FX_PREVIEW)) mux_fx_slot_clear(s);
}

void mux_fx_on_resize(struct mux *m) {
    struct mux_fx *f = m->fx;
    if (!f) return;
    for (int i = 0; i < MUX_FX_TOTAL; i++) {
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

void mux_fx_set_flow(struct mux *m, int flow_mode, bool save) {
    struct mux_fx *f = m ? m->fx : NULL;
    if (!f) return;
    if (flow_mode < BM_FLOW_ZONE || flow_mode > BM_FLOW_POROUS) flow_mode = BM_FLOW_ZONE;
    int prev = f->fx_flow;
    f->fx_flow = flow_mode;
    if (save) {
        const char *name = flow_mode == BM_FLOW_PANE ? "pane" : flow_mode == BM_FLOW_POROUS ? "porous" : "zone";
        mux_fx_save_key(m, "fx-flow", name);
    }
    /* Transition an active-pane storm between zone-wide and per-pane containment. */
    if (prev != flow_mode && m->active && m->active->visible) {
        if (flow_mode == BM_FLOW_PANE && f->world->role == MUX_FX_PANE) {
            mux_fx_slot_clear(f->world);
            f->sky_at = 0;
            struct mux_fx_slot *s = mux_fx_slot_alloc(f, m->active->id);
            snprintf(s->pane_id, sizeof(s->pane_id), "%s", m->active->id);
            (void)mux_fx_slot_start(m, s, FX_STORM, MUX_FX_PANE);
        } else if (prev == BM_FLOW_PANE && flow_mode != BM_FLOW_PANE) {
            struct mux_fx_slot *cur = mux_fx_slot_for_pane(f, m->active->id);
            if (cur && cur->role == MUX_FX_PANE && cur->kind == FX_STORM) {
                mux_fx_slot_clear(cur);
                if (!f->world->fx) (void)mux_fx_slot_start(m, f->world, FX_STORM, MUX_FX_PANE);
                if (f->world->fx) {
                    f->world->role = MUX_FX_PANE;
                    fx_set_level(f->world->fx, 1);
                }
            }
        }
    }
    m->dirty = true;
}

void mux_fx_set_drain_mode(struct mux *m, int drain_mode, bool save) {
    struct mux_fx *f = m ? m->fx : NULL;
    if (!f) return;
    if (drain_mode < BM_DRAIN_MANUAL || drain_mode > BM_DRAIN_OPEN) drain_mode = BM_DRAIN_MANUAL;
    f->fx_drain = drain_mode;
    if (save) {
        const char *name = drain_mode == BM_DRAIN_OVERFLOW ? "overflow" : drain_mode == BM_DRAIN_OPEN ? "open" : "manual";
        mux_fx_save_key(m, "fx-drain", name);
    }
    m->dirty = true;
}

bool mux_fx_has_storm(const struct mux *m) {
    const struct mux_fx *f = m ? m->fx : NULL;
    if (!f) return false;
    if (f->world->fx && f->world->kind == FX_STORM) return true;
    for (int i = 0; i < MUX_FX_SLOTS; i++)
        if (f->panes[i].fx && f->panes[i].kind == FX_STORM) return true;
    return false;
}

bool mux_fx_drain(struct mux *m, int left, bool toggle) {
    struct mux_fx *f = m ? m->fx : NULL;
    if (!f) return false;
    bool any = false;
    if (f->world->fx && f->world->kind == FX_STORM)
        any |= fx_drain(f->world->fx, left, toggle, NULL);
    for (int i = 0; i < MUX_FX_SLOTS; i++)
        if (f->panes[i].fx && f->panes[i].kind == FX_STORM)
            any |= fx_drain(f->panes[i].fx, left, toggle, NULL);
    return any;
}

void mux_fx_drain_cells(struct mux *m, struct backmux_cell cells[BM_DRAIN_WIDTH]) {
    struct mux_fx *f = m ? m->fx : NULL;
    if (f && f->world->fx && f->world->kind == FX_STORM) {
        struct bm_outlet st = {0};
        if (fx_drain(f->world->fx, 1, false, &st)) {
            fx_drain_cells(f->world->fx, cells);
            return;
        }
    }
    if (f) {
        for (int i = 0; i < MUX_FX_SLOTS; i++)
            if (f->panes[i].fx && f->panes[i].kind == FX_STORM) {
                fx_drain_cells(f->panes[i].fx, cells);
                return;
            }
    }
    if (f && f->world->fx) fx_drain_cells(f->world->fx, cells);
}

void mux_fx_on_key(struct mux *m, const unsigned char *k, size_t n) {
    struct mux_fx *f = m->fx;
    if (!f || !m->active || !m->active->visible) return;
    struct mux_fx_slot *s = mux_fx_slot_for_pane(f, m->active->id);
    if (!s) s = f->world;
    if (!s->fx || (s->role != MUX_FX_PANE && s->role != MUX_FX_WEATHER)) return;
    if (s->kind != FX_RIPPLE && s->kind != FX_STORM && s->kind != FX_SUN &&
        s->kind != FX_FOG && s->kind != FX_BREEZE) return;
    if (fx_phase(s->fx) != FX_RUNNING) return;
    bool printable = (n == 1 && k[0] >= 0x20 && k[0] < 0x7f) || (n > 1 && k[0] >= 0xc0);
    if (!printable) return;
    int row, col;
    backmux_screen_cursor(m->active->scr, &row, &col);
    if (s == f->world) row += m->active->row, col += m->active->col;
    fx_key(s->fx, row, col);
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
    for (int i = 0; i < MUX_FX_TOTAL; i++) {
        if (!f->panes[i].fx) continue;
        if (f->panes[i].role == MUX_FX_CLOSE ||
            f->panes[i].role == MUX_FX_TUI || f->panes[i].role == MUX_FX_ATTACH) {
            mux_fx_slot_clear(&f->panes[i]);
            m->dirty = true;
        }
    }
}

bool mux_fx_keeps_mux(const struct mux *m) {
    if (!m) return false;
    if (m->fl == FL_FX || (m->fx && m->fx->world->fx)) return true;
    if (!m->fx) return false;
    if (m->fx->screen.fx) return true;
    for (int i = 0; i < MUX_FX_TOTAL; i++)
        if (m->fx->panes[i].fx) return true;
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

/* When the next frame is due for an effect. */
static int64_t frames_due(const struct mux *m) {
    if (!m || !m->fx) return -1;
    const struct mux_fx *f = m->fx;
    int64_t best = slot_due(&f->screen, m->now);
    if (mux_selecting(m)) return best;
    int64_t weather = slot_due(f->world, m->now);
    if (weather >= 0 && (best < 0 || weather < best)) best = weather;
    if (!mux_sliding(m)) { /* pane effects pause during a view slide or pane playback: never spin at 0 */
        for (int i = 0; i < MUX_FX_TOTAL; i++) {
            const struct mux_fx_slot *s = &f->panes[i];
            if (s->fx && !s->fixed_rect && s->role != MUX_FX_PREVIEW &&
                m->active && mux_play_on(m, m->active) && !strcmp(s->pane_id, m->active->id))
                continue;
            int64_t d = slot_due(s, m->now);
            if (d >= 0 && (best < 0 || d < best)) best = d;
        }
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
