/* One weather layer covers the visible console below floating windows. */
#include "mux.h"
#include "mux_fx.h"

#define SKY_TICK_MS 1000

void mux_fx_on_pane_gone(struct mux *m, const char *pane_id) {
    struct mux_fx *f = m ? m->fx : NULL;
    if (!f || !pane_id || !pane_id[0]) return;
    struct mux_fx_slot *s = mux_fx_slot_for_pane(f, pane_id);
    if (s) mux_fx_slot_clear(s);
}

/* Match alternate-screen private mode sequences (?1049h/l, ?1047h/l, ?47h/l)
 * specifically so normal sync updates (?2026h/l) never trigger a screen copy. */
static bool has_alt_screen_seq(const char *buf, size_t len) {
    for (size_t i = 0; i + 5 < len; i++) {
        if (buf[i] != 0x1b || buf[i + 1] != '[' || buf[i + 2] != '?') continue;
        size_t j = i + 3;
        while (j < len && ((buf[j] >= '0' && buf[j] <= '9') || buf[j] == ';')) j++;
        if (j >= len || (buf[j] != 'h' && buf[j] != 'l')) continue;
        /* Scan parameter numbers inside ESC [ ? ... h/l for 47, 1047, or 1049. */
        size_t k = i + 3;
        while (k < j) {
            unsigned num = 0;
            while (k < j && buf[k] >= '0' && buf[k] <= '9') num = num * 10u + (unsigned)(buf[k++] - '0');
            if (num == 47u || num == 1047u || num == 1049u) return true;
            if (k < j && buf[k] == ';') k++;
        }
    }
    return false;
}

void mux_fx_before_feed(struct mux *m, struct pane *p, const char *buf, size_t len, struct mux_fx_pre_feed *pre) {
    memset(pre, 0, sizeof(*pre));
    struct mux_fx *f = m->fx;
    if (!f || !f->fx_enabled || !f->fx_tui || !p || !p->visible) return;
    if (p->rows < 2 || p->cols < 4 || !has_alt_screen_seq(buf, len)) return;
    struct backmux_screen_modes modes = {0};
    backmux_screen_modes(p->scr, &modes);
    pre->alt_before = modes.alt_screen;
    if (backmux_screen_snapshot(p->scr, &pre->snap) == 0) pre->has_snap = true;
}

static void start_tui_fx(struct mux *m, struct pane *p, enum fx_kind kind, float level, struct mux_fx_pre_feed *pre) {
    struct mux_fx *f = m->fx;
    struct mux_fx_slot *s = mux_fx_slot_alloc(f, p->id);
    snprintf(s->pane_id, sizeof(s->pane_id), "%s", p->id);
    s->snap_from = pre->snap;
    memset(&pre->snap, 0, sizeof(pre->snap));
    pre->has_snap = false;
    if (!mux_fx_slot_start(m, s, kind, MUX_FX_TUI)) mux_fx_slot_clear(s);
    else fx_set_level(s->fx, level);
}

void mux_fx_after_feed(struct mux *m, struct pane *p, struct mux_fx_pre_feed *pre) {
    struct mux_fx *f = m->fx;
    if (!f || !f->fx_enabled || !p) {
        if (pre->has_snap) backmux_snapshot_free(&pre->snap);
        return;
    }
    if (pre->has_snap) {
        struct backmux_screen_modes after = {0};
        backmux_screen_modes(p->scr, &after);
        if (after.alt_screen && !pre->alt_before)
            start_tui_fx(m, p, FX_BURN, 1.0f, pre);
        else if (!after.alt_screen && pre->alt_before)
            start_tui_fx(m, p, FX_MELT, 1.0f, pre);
        if (pre->has_snap) backmux_snapshot_free(&pre->snap);
    }
}

int64_t mux_fx_weather_due(const struct mux *m) {
    const struct mux_fx *f = m ? m->fx : NULL;
    if (!f || !f->fx_enabled || !f->fx_weather || mux_selecting(m)) return -1;
    if (!f->sky_at) return 0;
    int64_t d = f->sky_at + SKY_TICK_MS - m->now;
    return d < 0 ? 0 : d;
}

void mux_fx_sync_world_aurora(struct mux *m) {
    struct mux_fx *f = m ? m->fx : NULL;
    if (!f || !f->fx_enabled) return;
    struct mux_fx_slot *s = f->world;
    if (s->role == MUX_FX_PANE) return;
    if (f->fx_weather) {
        if (s->fx && s->kind == FX_AURORA) {
            mux_fx_slot_clear(s);
            f->sky_at = 0;
        } else if (s->fx) {
            fx_set_aurora_mode(s->fx, f->fx_aurora);
        }
        return;
    }
    if (f->fx_aurora == BM_AURORA_ON) {
        if (!s->fx || s->kind != FX_AURORA) {
            (void)mux_fx_slot_start(m, s, FX_AURORA, MUX_FX_WEATHER);
        } else if (fx_phase(s->fx) == FX_ENDING) {
            fx_start(s->fx, mux_fx_virt_now(s, m->now));
            m->dirty = true;
        }
    } else if (s->fx && s->role == MUX_FX_WEATHER) {
        if (s->kind == FX_AURORA) {
            fx_stop(s->fx, mux_fx_virt_now(s, m->now));
            m->dirty = true;
        } else {
            mux_fx_slot_clear(s);
        }
    }
}

void mux_fx_set_aurora_mode(struct mux *m, int aurora_mode, bool save) {
    struct mux_fx *f = m ? m->fx : NULL;
    if (!f) return;
    if (aurora_mode < BM_AURORA_AUTO || aurora_mode > BM_AURORA_OFF) aurora_mode = BM_AURORA_AUTO;
    f->fx_aurora = aurora_mode;
    if (save) {
        const char *name = aurora_mode == BM_AURORA_ON ? "on" : aurora_mode == BM_AURORA_OFF ? "off" : "auto";
        mux_fx_save_key(m, "fx-aurora", name);
    }
    mux_fx_sync_world_aurora(m);
    m->dirty = true;
}

/* Hidden zones retain their simulation and clocks. Only the visible zone
 * schedules frames. Wall-clock light and reports refresh on return. */
void mux_fx_sync_zone(struct mux *m) {
    struct mux_fx *f = m->fx;
    int zone = mux_view_zone(m);
    if (!f || f->zone == zone || zone < 0 || zone >= MUX_ZONES) return;
    f->world->virt_anchor = mux_fx_virt_now(f->world, m->now);
    for (int i = 0; i < MUX_FX_TOTAL; i++) {
        struct mux_fx_slot *s = &f->panes[i];
        if (s->role == MUX_FX_PANE) s->virt_anchor = mux_fx_virt_now(s, m->now);
        else mux_fx_slot_clear(s);
    }
    f->zone = zone;
    mux_fx_load_prefs_from(f, backmux_console_home());
    f->world->real_anchor = m->now;
    mux_fx_give_colors(f, f->world->fx);
    for (int i = 0; i < MUX_FX_TOTAL; i++) {
        f->panes[i].real_anchor = m->now;
        mux_fx_give_colors(f, f->panes[i].fx);
    }
    if (!f->fx_enabled) mux_fx_stop_all(m);
    else {
        mux_fx_sync_world_aurora(m);
        mux_fx_ask_colors(m);
    }
    f->speed_drag = f->preview_pressed = false;
    m->dirty = true;
}

void mux_fx_weather_tick(struct mux *m) {
    mux_fx_sync_zone(m);
    mux_fx_sync_world_aurora(m);
    if (mux_fx_weather_due(m) != 0) return;
    struct mux_fx *f = m->fx;
    f->sky_at = m->now;
    f->sky = bm_local_sky(f->location);
    struct mux_fx_slot *s = f->world;
    if (s->role == MUX_FX_PANE) return;
    if ((!s->fx || s->kind != FX_STORM) && !mux_fx_slot_start(m, s, FX_STORM, MUX_FX_WEATHER)) return;
    fx_set_aurora_mode(s->fx, f->fx_aurora);
    fx_set_level(s->fx, f->sky.rain);
    fx_set_wind(s->fx, f->sky.wind);
    m->dirty = true;
}
