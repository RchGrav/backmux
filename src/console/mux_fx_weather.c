/* console/mux_fx_weather.c - the weather made visible.
 *
 * Each pane has a sky (mux_fx_sky.c), ticked once a second from the pane's
 * output, its foreground job's load and memory, and its place beside other
 * panes. What the sky says becomes effects on the pane:
 *   rain, and lightning from its charge   storm, its level the rain
 *   a bolt from a dry sky                 storm at level 0, for a moment
 *   puddles                               ripple under typed keys
 *   intervals between storms              sun, snow or a flock of birds
 *   bone-dry ground, a program starting   burn: the shell burns away
 *   damp ground, a program ending         melt: the program sinks away
 * A program here is a full-screen one: the alternate screen begins and ends
 * with it, so there is a screen before it to burn and one after it to melt
 * onto. With the weather off, every such program burns in and melts out.
 *
 * An effect the person started, or any other, keeps its pane: the weather
 * goes on under it unseen. */
#include "mux.h"
#include "mux_fx.h"
#include <math.h>
#include <sys/stat.h>
#include <time.h>

#define SKY_TICK_MS 1000
#define DRY_BOLT_MS 1500 /* how long a bolt from a dry sky shows */
/* Why: raw output runs about four times the size a recording keeps, and
 * the sky's scale is set in raw output. */
#define RECORDING_TO_RAW 4.0f

/* A pane's average output over its life, read from its recording. */
static float lifetime_bps(struct mux *m, const char *id) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(m->store->record_dir, id, &r, path, sizeof(path)) != 0) return 0.0f;
    int64_t born = r.created_unix_ns;
    backmux_free_run_record(&r);
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    double age_s = ((double)ts.tv_sec * 1e9 + (double)ts.tv_nsec - (double)born) / 1e9;
    if (born <= 0 || age_s < 60.0) return 0.0f;
    double bytes = 0.0;
    static const char *const kinds[] = {".thst", ".th5"};
    for (int k = 0; k < 2; k++) {
        struct stat st;
        if (snprintf(path, sizeof(path), "%s/%s%s", m->store->log_dir, id, kinds[k]) < (int)sizeof(path) &&
            stat(path, &st) == 0 && S_ISREG(st.st_mode))
            bytes += (double)st.st_size;
    }
    return (float)(bytes * RECORDING_TO_RAW / age_s);
}

/* The pane's sky entry; with make, a new one seeded from its history. */
static int sky_of(struct mux *m, const char *id, bool make) {
    struct mux_fx *f = m->fx;
    int spare = -1;
    for (int i = 0; i < SKY_PANES; i++) {
        if (f->sky.p[i].used && !strcmp(f->sky_id[i], id)) return i;
        if (spare < 0 && !f->sky.p[i].used) spare = i;
    }
    if (!make || spare < 0) return -1;
    memset(&f->sky.p[spare], 0, sizeof(f->sky.p[spare]));
    f->sky.p[spare].used = true;
    snprintf(f->sky_id[spare], sizeof(f->sky_id[spare]), "%s", id);
    f->sky_bytes[spare] = 0;
    sky_seed(&f->sky.p[spare], lifetime_bps(m, id));
    return spare;
}

void mux_fx_on_pane_gone(struct mux *m, const char *pane_id) {
    struct mux_fx *f = m ? m->fx : NULL;
    if (!f || !pane_id || !pane_id[0]) return;
    struct mux_fx_slot *s = mux_fx_slot_for_pane(f, pane_id);
    if (s) mux_fx_slot_clear(s);
    int i = sky_of(m, pane_id, false);
    if (i >= 0) f->sky.p[i].used = false, f->sky_id[i][0] = '\0';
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

void mux_fx_after_feed(struct mux *m, struct pane *p, size_t len, struct mux_fx_pre_feed *pre) {
    struct mux_fx *f = m->fx;
    if (!f || !f->fx_enabled || !p) {
        if (pre->has_snap) backmux_snapshot_free(&pre->snap);
        return;
    }
    int i = f->fx_weather ? sky_of(m, p->id, true) : -1;
    if (i >= 0) f->sky_bytes[i] += len;
    if (pre->has_snap) {
        struct backmux_screen_modes after = {0};
        backmux_screen_modes(p->scr, &after);
        enum sky_ground g = i >= 0 ? sky_ground(&f->sky.p[i]) : SKY_DRY;
        if (after.alt_screen && !pre->alt_before) {
            if (i < 0 || g == SKY_DRY) start_tui_fx(m, p, FX_BURN, 1.0f, pre); /* the spark on dry ground */
        } else if (!after.alt_screen && pre->alt_before) {
            /* Why only damp: puddles ripple, and firmer ground holds. */
            if (i < 0) start_tui_fx(m, p, FX_MELT, 1.0f, pre);
            else if (g == SKY_DAMP) start_tui_fx(m, p, FX_MELT, fmaxf(f->sky.p[i].soil, f->sky.p[i].film), pre);
        }
        if (pre->has_snap) backmux_snapshot_free(&pre->snap);
    }
}

/* A weather effect of kind on p, in a free slot: the weather never takes a
 * slot another effect holds. */
static struct mux_fx_slot *weather_start(struct mux *m, struct pane *p, enum fx_kind kind) {
    struct mux_fx *f = m->fx;
    struct mux_fx_slot *s = NULL;
    for (int i = 0; i < MUX_FX_SLOTS && !s; i++)
        if (!f->panes[i].fx) s = &f->panes[i];
    if (!s) return NULL;
    snprintf(s->pane_id, sizeof(s->pane_id), "%s", p->id);
    if (!mux_fx_slot_start(m, s, kind, MUX_FX_WEATHER)) {
        mux_fx_slot_clear(s);
        return NULL;
    }
    return s;
}

/* What a pane's sky shows on it after a tick. */
static void show(struct mux *m, struct pane *p, struct sky_pane *sp) {
    struct mux_fx *f = m->fx;
    struct mux_fx_slot *s = mux_fx_slot_for_pane(f, p->id);
    if (s && fx_storm_drying(s->fx)) {
        // Let the pool fade before this pane can develop another storm.
        s->stop_at_ms = 0;
        sp->storm_s = sp->storm_len = sp->rain = sp->puddle = 0;
        sp->cloud = sp->charge = 0;
        sp->strikes = 0;
        sp->event = SKY_CLEAR;
        sp->event_left = 0;
        return;
    }
    if (s && s->role != MUX_FX_WEATHER) return;
    if (!p->visible || p->rows < 2 || p->cols < 4) return;
    if (sp->storm_len > 0.0f || sp->strikes > 0) {
        if (s && s->kind != FX_STORM) mux_fx_slot_clear(s), s = NULL; /* the rain comes back over the puddles */
        if (!s && !(s = weather_start(m, p, FX_STORM))) return;
        fx_set_level(s->fx, sp->rain);
        fx_set_wind(s->fx, sp->wind);
        for (int k = 0; k < sp->strikes; k++) fx_strike(s->fx);
        s->stop_at_ms = sp->storm_len > 0.0f ? 0 : m->now + DRY_BOLT_MS;
        m->dirty = true;
        return;
    }
    if (s && s->kind == FX_STORM) {
        if (!s->stop_at_ms && fx_phase(s->fx) == FX_RUNNING) fx_stop(s->fx, mux_fx_virt_now(s, m->now));
        return; /* the last rain falls; ripples wait for it */
    }
    bool puddled = sky_ground(sp) == SKY_PUDDLED;
    enum fx_kind event = sp->event == SKY_SUN ? FX_SUN : sp->event == SKY_SNOW ? FX_SNOW : FX_FLOCK;
    bool calm = !puddled && sp->event != SKY_CLEAR;
    if (s && s->kind != FX_RIPPLE && (!calm || s->kind != event)) {
        mux_fx_slot_clear(s);
        s = NULL;
        m->dirty = true;
    }
    if (calm && (!s || s->kind == event)) {
        if (!s) s = weather_start(m, p, event);
        if (s) fx_set_level(s->fx, sp->event_left / 3.0f);
    } else if (puddled) {
        if (!s) s = weather_start(m, p, FX_RIPPLE);
        if (s) fx_set_level(s->fx, sp->puddle);
    } else if (s && s->kind == FX_RIPPLE && fx_phase(s->fx) == FX_RUNNING) {
        fx_stop(s->fx, mux_fx_virt_now(s, m->now));
    }
}

int64_t mux_fx_weather_due(const struct mux *m) {
    const struct mux_fx *f = m ? m->fx : NULL;
    if (!f || !f->fx_enabled || !f->fx_weather) return -1;
    if (!f->sky_at) return 0;
    int64_t d = f->sky_at + SKY_TICK_MS - m->now;
    return d < 0 ? 0 : d;
}

void mux_fx_weather_tick(struct mux *m) {
    struct mux_fx *f = m->fx;
    if (!f) return;
    if (!f->fx_enabled || !f->fx_weather) {
        f->sky_at = 0; /* back on, it starts from now, not from when it went off */
        return;
    }
    if (f->sky_at && m->now - f->sky_at < SKY_TICK_MS) return;
    float dt = f->sky_at ? (float)(m->now - f->sky_at) / 1000.0f : 0.0f;
    f->sky_at = m->now;
#ifdef BACKMUX_TESTING
    /* A test build runs the sky faster by BACKMUX_TEST_SKY_SPEED, so the
     * suite sees a storm in seconds; output still counts at its real rate. */
    const char *speed = getenv("BACKMUX_TEST_SKY_SPEED");
    float k = speed && atof(speed) > 1.0 ? (float)atof(speed) : 1.0f;
    for (int i = 0; i < SKY_PANES; i++) f->sky_bytes[i] = (uint64_t)((float)f->sky_bytes[i] * k);
    dt *= k;
#endif
    for (int i = 0; i < SKY_PANES; i++) f->sky.p[i].shown = false;
    for (int b = 0; b < MUX_SLOTS; b++) {
        struct pane *p = m->base[b];
        int i = p && !p->ended ? sky_of(m, p->id, true) : -1;
        if (i < 0) continue;
        struct sky_pane *sp = &f->sky.p[i];
        sp->bps = dt > 0.0f ? (float)f->sky_bytes[i] / dt : 0.0f;
        f->sky_bytes[i] = 0;
        /* Why: the bar reads every pane's load once a second while it is up;
         * without it the weather reads its own. */
        if (p->pid > 0 && m->now - p->cpu_at > 2 * MUX_STATS_MS) mux_pane_load(p, m->now);
        sp->cpu = p->cpu_pct < 0 ? -1.0f : (float)p->cpu_pct / 100.0f;
        sp->rss = p->rss;
        sp->shown = p->visible;
        sp->row = p->row, sp->col = p->col, sp->rows = p->rows, sp->cols = p->cols;
    }
    sky_tick(&f->sky, dt);
    for (int b = 0; b < MUX_SLOTS; b++) {
        struct pane *p = m->base[b];
        int i = p && !p->ended ? sky_of(m, p->id, false) : -1;
        if (i >= 0) show(m, p, &f->sky.p[i]);
    }
}
