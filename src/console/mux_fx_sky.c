/* console/mux_fx_sky.c - the weather model (mux_fx_sky.h).
 *
 * Every rate below is set so the weather keeps the times in the header at
 * a one-second tick; the comment beside each says what it gives. */
#include "mux_fx_sky.h"
#include <math.h>
#include <string.h>

#define LN2 0.6931472f

/* Output level: 30 B/s 0.25, 1 kB/s 0.5, 1 MB/s 1. Raw output runs about
 * four times a recording's size, and the scale is a log, so the rate a
 * recording grows reads nearly the same. */
#define LEVEL_DECADES 6.0f
#define LVL_HALF_S 30.0f    /* the short average */
#define HUM_HALF_S 1200.0f  /* humidity: 20 minutes */
#define HEAT_HALF_S 20.0f
#define EVAP 0.002f         /* cloud a second at level 1: a full cloud after
                               ~10 min of a tree, ~30 min at level 0.5 */
#define CLOUD_HALF_S 900.0f /* a cloud thins by half in 15 quiet minutes */
#define CLOUD_MAX 1.6f
#define CHARGE_S 240.0f     /* full charge in ~4 min of a hot cpu under cloud */
#define CHARGE_HALF_S 600.0f
#define SOAK_S 384.0f       /* soil soaked after ~8 min of strong rain */
#define POOL_S 240.0f       /* then puddles fill */
#define DRAIN_S 720.0f      /* full puddles drain in ~12 min once it stops, most in 5 to 10 */
#define DRY_S 5400.0f       /* soaked soil dries in ~1.5 h (1 to 2 h by heat and air) */
#define FILM_DRY_S 600.0f   /* blown rain dries in ~10 min */
#define FLOW_S 1200.0f      /* cloud carried by a pressure difference of 1 */
#define SPRAY_S 90.0f       /* film on a neighbor under rain and a difference of 1 */

static float clamp01(float v) {
    return v < 0.0f ? 0.0f : v > 1.0f ? 1.0f : v;
}

static float smooth(float e0, float e1, float x) {
    float t = clamp01((x - e0) / (e1 - e0));
    return t * t * (3.0f - 2.0f * t);
}

/* The part of the way to a target covered in dt, for a half-life. */
static float ease(float dt, float half_s) {
    return 1.0f - expf(-dt * LN2 / half_s);
}

static float randf(struct sky *s) {
    uint32_t x = s->rng ? s->rng : 0x9E3779B9u;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    s->rng = x;
    return (float)(x >> 8) / 16777216.0f;
}

static float level_of(float bps) {
    return clamp01(log10f(1.0f + (bps > 0.0f ? bps : 0.0f)) / LEVEL_DECADES);
}

void sky_seed(struct sky_pane *p, float lifetime_bps) {
    p->hum = p->lvl = level_of(lifetime_bps);
}

/* Neighbors share an edge across a split line; dx, dy point from a to b. */
static bool beside(const struct sky_pane *a, const struct sky_pane *b, float *dx, float *dy) {
    if (!a->shown || !b->shown) return false;
    bool rows = a->row < b->row + b->rows && b->row < a->row + a->rows;
    bool cols = a->col < b->col + b->cols && b->col < a->col + a->cols;
    int gap_r = b->col - (a->col + a->cols), gap_l = a->col - (b->col + b->cols);
    int gap_d = b->row - (a->row + a->rows), gap_u = a->row - (b->row + b->rows);
    *dx = *dy = 0.0f;
    if (rows && gap_r >= 0 && gap_r <= 2) *dx = 1.0f;
    else if (rows && gap_l >= 0 && gap_l <= 2) *dx = -1.0f;
    else if (cols && gap_d >= 0 && gap_d <= 2) *dy = 1.0f;
    else if (cols && gap_u >= 0 && gap_u <= 2) *dy = -1.0f;
    return *dx != 0.0f || *dy != 0.0f;
}

/* Why half the humidity: a pane above its own average rises, and a steady
 * busy pane still stands above a quiet one, so wind blows off it. */
static float pressure(const struct sky_pane *p) {
    return p->lvl - 0.5f * p->hum;
}

static void storm_begin(struct sky *s, struct sky_pane *p, float hot) {
    /* Why the output that feeds it, not the cloud: a cloud breaks soon after
     * it is full, so how full says little; a tree pours, a log drizzles. */
    p->storm_peak = clamp01(0.25f + 0.5f * p->lvl + 0.25f * hot);
    p->storm_len = 300.0f + 600.0f * clamp01(0.5f * p->storm_peak + 0.5f * p->mass); /* 5 to 15 min */
    p->storm_drain = p->cloud / p->storm_len;
    p->storm_s = 0.0f;
    p->storm_began = true;
    (void)s;
}

/* A bolt from p's charge: into p, or across a front into the neighbor
 * whose pressure differs most, when the difference is strong. */
static void strike_from(struct sky *s, int i, float spend, float front_odds) {
    struct sky_pane *p = &s->p[i];
    p->charge = p->charge > spend ? p->charge - spend : 0.0f;
    int to = i;
    float most = 0.3f, dx, dy;
    for (int j = 0; j < SKY_PANES; j++) {
        if (j == i || !s->p[j].used || !beside(p, &s->p[j], &dx, &dy)) continue;
        float d = fabsf(pressure(p) - pressure(&s->p[j]));
        if (d > most) most = d, to = j;
    }
    if (to != i && randf(s) >= front_odds) to = i;
    s->p[to].strikes++;
}

/* One step of at most a second for one pane, apart from its neighbors. */
static void step_pane(struct sky *s, int i, float dt) {
    struct sky_pane *p = &s->p[i];
    p->lvl += (level_of(p->bps) - p->lvl) * ease(dt, LVL_HALF_S);
    p->hum += (p->lvl - p->hum) * ease(dt, HUM_HALF_S);
    p->heat += (clamp01(p->cpu) - p->heat) * ease(dt, HEAT_HALF_S);
    p->mass = clamp01(log2f(1.0f + (float)p->rss / (32.0f * 1048576.0f)) / 7.0f); /* 4 GB: 1 */
    float hot = clamp01((p->heat - 0.15f) / 0.85f);

    p->cloud += EVAP * p->lvl * dt - p->cloud * (LN2 / CLOUD_HALF_S) * dt;
    p->cloud = p->cloud < 0.0f ? 0.0f : p->cloud > CLOUD_MAX ? CLOUD_MAX : p->cloud;
    float under = p->cloud < 1.0f ? p->cloud : 1.0f;
    p->charge += hot * (0.4f + 0.6f * under) * dt / CHARGE_S - p->charge * (LN2 / CHARGE_HALF_S) * dt;
    p->charge = clamp01(p->charge);

    /* Why: a full cloud waits a while to break, sooner over heat, so storms
     * do not keep time with the output that filled them. */
    if (p->storm_len == 0.0f && p->cloud >= 1.0f && randf(s) < (1.0f + 3.0f * hot) / 180.0f * dt) storm_begin(s, p, hot);
    p->rain = 0.0f;
    if (p->storm_len > 0.0f) {
        p->storm_s += dt;
        p->cloud = p->cloud > p->storm_drain * dt ? p->cloud - p->storm_drain * dt : 0.0f;
        p->rain = p->storm_peak * smooth(0.0f, 60.0f, p->storm_s) *
                  (1.0f - smooth(p->storm_len - 120.0f, p->storm_len, p->storm_s));
        if (p->storm_s >= p->storm_len) {
            p->storm_len = p->storm_s = p->rain = 0.0f;
            p->storm_ended = true;
        }
    }
    /* Lightning spends charge: often in a charged storm, now and then
     * from a dry sky once the charge is full. */
    if (p->rain > 0.0f && p->charge > 0.25f && randf(s) < (0.08f + 0.25f * p->charge) * dt) strike_from(s, i, 0.12f, 0.3f);
    else if (p->storm_len == 0.0f && p->charge >= 0.95f && p->cloud < 0.6f && randf(s) < dt / 120.0f)
        strike_from(s, i, 0.5f, 0.4f);

    if (p->rain > 0.0f) {
        p->soil += p->rain * dt / SOAK_S;
        if (p->soil >= 1.0f) p->soil = 1.0f, p->puddle += p->rain * dt / POOL_S;
        p->puddle -= dt / (DRAIN_S * 4.0f); /* some soaks away under the rain */
    } else {
        p->puddle -= dt / DRAIN_S * (1.0f + p->heat);
        /* Why: puddles keep the soil under them soaked. */
        if (p->puddle <= 0.0f)
            p->soil -= dt / DRY_S * (1.0f + 1.5f * p->heat + 0.5f * fabsf(p->wind)) * (1.0f - 0.5f * p->hum);
    }
    if (!p->shown || p->storm_len > 0 || p->strikes || p->puddle > 0.05f) {
        p->event = SKY_CLEAR;
        p->event_left = 0;
    } else if (p->event_left > dt) {
        p->event_left -= dt;
    } else {
        if (p->event != SKY_CLEAR || p->event_left <= 0) {
            p->event = SKY_CLEAR;
            p->event_left = 65 + randf(s) * 145;
        } else {
            float choice = randf(s);
            p->event = choice < 0.33f && p->heat < 0.15f ? SKY_SNOW : choice < 0.66f ? SKY_FLOCK : SKY_SUN;
            p->event_left = 10 + randf(s) * 12;
        }
    }
    p->film -= dt / FILM_DRY_S * (1.0f + p->heat);
    p->puddle = clamp01(p->puddle), p->soil = clamp01(p->soil), p->film = clamp01(p->film);
}

/* Wind between neighbors, high pressure to low: it carries cloud, and
 * blows rain across as film. */
static void step_air(struct sky *s, float dt) {
    float wx[SKY_PANES] = {0}, wy[SKY_PANES] = {0}, dx, dy;
    for (int i = 0; i < SKY_PANES; i++) {
        struct sky_pane *a = &s->p[i];
        if (!a->used || !a->shown) continue;
        for (int j = 0; j < SKY_PANES; j++) {
            struct sky_pane *b = &s->p[j];
            if (j == i || !b->used || !beside(a, b, &dx, &dy)) continue;
            float d = pressure(a) - pressure(b);
            wx[i] += d * dx, wy[i] += d * dy;
            if (d <= 0.05f) continue; /* each pair once, from the high side */
            float flow = a->cloud * d * dt / FLOW_S;
            a->cloud -= flow, b->cloud += flow;
            if (b->cloud > CLOUD_MAX) b->cloud = CLOUD_MAX;
            if (a->rain > 0.0f) b->film = clamp01(b->film + a->rain * d * dt / SPRAY_S);
        }
    }
    for (int i = 0; i < SKY_PANES; i++) {
        float x = wx[i] * 1.5f;
        s->p[i].wind = x < -1.0f ? -1.0f : x > 1.0f ? 1.0f : x;
        s->p[i].wy = wy[i];
    }
}

void sky_tick(struct sky *s, float dt) {
    for (int i = 0; i < SKY_PANES; i++) {
        s->p[i].storm_began = s->p[i].storm_ended = false;
        s->p[i].strikes = 0;
    }
    if (!(dt > 0.0f)) return;
    if (dt > 3600.0f) dt = 3600.0f;
    while (dt > 0.0f) {
        float step = dt > 1.0f ? 1.0f : dt;
        dt -= step;
        for (int i = 0; i < SKY_PANES; i++)
            if (s->p[i].used) step_pane(s, i, step);
        step_air(s, step);
    }
}

enum sky_ground sky_ground(const struct sky_pane *p) {
    if (p->puddle > 0.05f) return SKY_PUDDLED;
    if (p->soil > 0.2f || p->film > 0.2f) return SKY_DAMP;
    if (p->soil < 0.03f && p->film < 0.03f && p->hum < 0.2f) return SKY_DRY;
    return SKY_HUMID;
}

const char *sky_ground_name(enum sky_ground g) {
    static const char *const names[] = {"dry", "humid", "damp", "puddled"};
    return (unsigned)g < 4u ? names[g] : "?";
}
