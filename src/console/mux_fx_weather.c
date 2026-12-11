/* console/mux_fx_weather.c - event-driven full-screen program transitions
 * (burn/melt) and load-driven storms with post-storm typing ripples.
 *
 * Driven strictly by PTY output events (mux_fx_before_feed / mux_fx_after_feed)
 * using only the CPU/RAM values the bar's sampler already reads: zero
 * background timers or polling when terminals are idle. */
#include "mux.h"
#include "mux_fx.h"

static uint32_t next_rng(struct mux_fx *f) {
    uint32_t x = f->rng ? f->rng : 0x9E3779B9u;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    f->rng = x;
    return x;
}

static struct mux_fx_pane_env *env_find(struct mux_fx *f, const char *pane_id) {
    if (!f || !pane_id || !pane_id[0]) return NULL;
    for (int i = 0; i < MUX_FX_WEATHER_MAX; i++)
        if (!strcmp(f->env[i].pane_id, pane_id)) return &f->env[i];
    return NULL;
}

static struct mux_fx_pane_env *env_for(struct mux_fx *f, const char *pane_id, int64_t now) {
    if (!f || !pane_id || !pane_id[0]) return NULL;
    int free_idx = -1;
    for (int i = 0; i < MUX_FX_WEATHER_MAX; i++) {
        if (!strcmp(f->env[i].pane_id, pane_id)) return &f->env[i];
        if (free_idx < 0 && !f->env[i].pane_id[0]) free_idx = i;
    }
    int idx = free_idx >= 0 ? free_idx : 0;
    if (free_idx < 0 && f->env[idx].pane_id[0]) {
        /* Evicting an old entry: clear any lingering ripple slot it held. */
        struct mux_fx_slot *s = mux_fx_slot_for_pane(f, f->env[idx].pane_id);
        if (s && s->role == MUX_FX_PANE && s->kind == FX_RIPPLE) mux_fx_slot_clear(s);
    }
    memset(&f->env[idx], 0, sizeof(f->env[idx]));
    snprintf(f->env[idx].pane_id, sizeof(f->env[idx].pane_id), "%s", pane_id);
    f->env[idx].dryness = 0.5f; /* newly opened idle pane starts dry */
    f->env[idx].env_at_ms = now;
    return &f->env[idx];
}

static void drop_wetness(struct mux *m, struct mux_fx_pane_env *env, const char *pane_id, float amount) {
    if (env->wetness <= 0.0f || amount <= 0.0f) return;
    env->wetness -= amount;
    if (env->wetness <= 0.05f) {
        env->wetness = 0.0f;
        if (env->wet_ripple) {
            env->wet_ripple = false;
            struct mux_fx_slot *s = mux_fx_slot_for_pane(m->fx, pane_id);
            if (s && s->role == MUX_FX_PANE && s->kind == FX_RIPPLE) {
                fx_stop(s->fx, mux_fx_virt_now(m->fx, s, m->now));
                m->dirty = true;
            }
        }
    }
}

void mux_fx_weather_decay_env(struct mux *m, struct pane *p) {
    if (!m || !m->fx || !p) return;
    struct mux_fx_pane_env *env = env_find(m->fx, p->id);
    if (!env) return;
    int64_t dt = env->env_at_ms ? m->now - env->env_at_ms : 0;
    if (dt < 0) dt = 0;
    env->env_at_ms = m->now;
    if (dt == 0) return;

    /* Quiet / low-CPU intervals rebuild dryness for burn on full-screen start. */
    if (dt > 3000 && p->cpu_pct <= 15) {
        env->dryness += (float)dt * 0.00004f;
        if (env->dryness > 1.0f) env->dryness = 1.0f;
    }

    /* Post-storm wetness dries over elapsed time. */
    drop_wetness(m, env, p->id, (float)dt * 0.00005f);
}

void mux_fx_on_pane_gone(struct mux *m, const char *pane_id) {
    struct mux_fx *f = m ? m->fx : NULL;
    if (!f || !pane_id || !pane_id[0]) return;
    struct mux_fx_slot *s = mux_fx_slot_for_pane(f, pane_id);
    if (s) mux_fx_slot_clear(s);
    for (int i = 0; i < MUX_FX_WEATHER_MAX; i++) {
        if (!strcmp(f->env[i].pane_id, pane_id)) {
            memset(&f->env[i], 0, sizeof(f->env[i]));
            break;
        }
    }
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

static void start_tui_fx(struct mux *m, struct pane *p, enum fx_kind kind, struct mux_fx_pre_feed *pre) {
    struct mux_fx *f = m->fx;
    struct mux_fx_slot *s = mux_fx_slot_alloc(f, p->id);
    snprintf(s->pane_id, sizeof(s->pane_id), "%s", p->id);
    s->snap_from = pre->snap;
    memset(&pre->snap, 0, sizeof(pre->snap));
    pre->has_snap = false;
    if (!mux_fx_slot_start(m, s, kind, MUX_FX_TUI)) mux_fx_slot_clear(s);
}

static void update_weather(struct mux *m, struct pane *p, size_t bytes) {
    struct mux_fx *f = m->fx;
    struct mux_fx_pane_env *env = env_for(f, p->id, m->now);
    if (!env) return;

    int64_t dt_pane = env->last_io_ms ? m->now - env->last_io_ms : 0;
    if (dt_pane < 0) dt_pane = 0;
    env->last_io_ms = m->now;

    /* Decay global load charge toward 0 while the system is idle. */
    if (f->atmo_at_ms > 0 && m->now > f->atmo_at_ms) {
        float decay = (float)(m->now - f->atmo_at_ms) * 0.00008f; /* ~12.5 s full decay */
        f->atmo_charge = f->atmo_charge > decay ? f->atmo_charge - decay : 0.0f;
    }
    f->atmo_at_ms = m->now;

    /* Scale charge accumulation and storm roll by elapsed seconds (clamped to
     * [0, 2.0]) so fragmented small PTY reads do not disproportionately charge
     * or trigger storms. */
    float dt_s = (float)dt_pane * 0.001f;
    if (dt_s > 2.0f) dt_s = 2.0f;

    /* Output rate (bytes/sec, ignoring slow interactive typing < 512 B/s),
     * CPU load (>= 25%), and memory use (>= 75%) raise storm charge. */
    float rate_bps = dt_pane > 0 ? ((float)bytes * 1000.0f / (float)dt_pane) : 0.0f;
    float rate_add = rate_bps >= 512.0f
                         ? ((rate_bps > 65536.0f ? 65536.0f : rate_bps) / 65536.0f) * 0.16f * dt_s
                         : 0.0f;
    int cpu_pct = p->cpu_pct > m->sys_cpu ? p->cpu_pct : m->sys_cpu;
    float cpu_add = cpu_pct >= 25 ? ((float)(cpu_pct - 25) / 75.0f) * 0.15f * dt_s : 0.0f;
    float mem_ratio = m->mem_total > 0 ? (float)m->mem_used / (float)m->mem_total : 0.0f;
    float mem_add = mem_ratio >= 0.75f ? ((mem_ratio - 0.75f) / 0.25f) * 0.08f * dt_s : 0.0f;
    float add = rate_add + cpu_add + mem_add;
    f->atmo_charge += add;
    if (f->atmo_charge > 1.0f) f->atmo_charge = 1.0f;

    /* Active output further dries post-storm wetness (time decay ran earlier). */
    drop_wetness(m, env, p->id, add * 0.6f);

    if (!f->fx_weather || f->atmo_charge < 0.75f || add <= 0.0f) return;
    if (!p->visible || p->rows < 2 || p->cols < 4) return;
    if (mux_fx_slot_for_pane(f, p->id) != NULL) return;

    float p_trigger = (f->atmo_charge - 0.70f) * 0.35f * dt_s;
    float roll = (float)(next_rng(f) & 0xFFFFFFu) / 16777216.0f;
    if (roll < p_trigger) {
        struct mux_fx_slot *s = mux_fx_slot_alloc(f, p->id);
        snprintf(s->pane_id, sizeof(s->pane_id), "%s", p->id);
        if (mux_fx_slot_start(m, s, FX_STORM, MUX_FX_PANE)) {
            int64_t dur = 2500 + (int64_t)(f->atmo_charge * 3500.0f);
            s->stop_at_ms = mux_fx_virt_now(f, s, m->now) + dur;
            env->wetness = 1.0f;
            env->dryness = 0.0f;
            f->atmo_charge *= 0.25f;
        }
    }
}

void mux_fx_after_feed(struct mux *m, struct pane *p, size_t len, struct mux_fx_pre_feed *pre) {
    struct mux_fx *f = m->fx;
    if (!f || !f->fx_enabled || !p) {
        if (pre->has_snap) backmux_snapshot_free(&pre->snap);
        return;
    }
    mux_fx_weather_decay_env(m, p);
    if (pre->has_snap) {
        struct backmux_screen_modes after = {0};
        backmux_screen_modes(p->scr, &after);
        if (after.alt_screen != pre->alt_before) {
            struct mux_fx_pane_env *env = env_for(f, p->id, m->now);
            if (!pre->alt_before && after.alt_screen) {
                /* Full-screen program starts: burn when the pane is dry. */
                if (!env || (env->dryness >= 0.2f && env->wetness <= 0.1f)) {
                    if (env) env->dryness = 0.0f;
                    start_tui_fx(m, p, FX_BURN, pre);
                }
            } else {
                /* Full-screen program ends: melt back to the normal screen. */
                start_tui_fx(m, p, FX_MELT, pre);
            }
        }
        if (pre->has_snap) backmux_snapshot_free(&pre->snap);
    }
    update_weather(m, p, len);
}

/* After a storm finishes on a pane, enable typing ripples while wetness > 0.15. */
void mux_fx_on_storm_done(struct mux *m, const char *pane_id) {
    struct mux_fx *f = m->fx;
    if (!f || !f->fx_enabled || !f->fx_weather) return;
    struct mux_fx_pane_env *env = env_for(f, pane_id, m->now);
    if (!env || env->wetness <= 0.15f) return;
    struct mux_fx_slot *s = mux_fx_slot_alloc(f, pane_id);
    snprintf(s->pane_id, sizeof(s->pane_id), "%s", pane_id);
    if (mux_fx_slot_start(m, s, FX_RIPPLE, MUX_FX_PANE)) env->wet_ripple = true;
}
