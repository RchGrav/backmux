#pragma once
#ifndef BACKMUX_CONSOLE_FX_STORM_H
#define BACKMUX_CONSOLE_FX_STORM_H

/* Shared storm state between precipitation/pool physics (fx_storm.c) and
 * cloud decks + branched lightning illumination (fx_lightning.c). */

#include "fx_internal.h"
#include "backmux_weather.h"

#define STORM_DROPS 180
#define STORM_SPLASHES 320
#define STORM_BOLT_MAX 720
#define STORM_AFTER_S 0.5f
#define STORM_SCORCH_S 1.6f
#define STORM_CLOUD_MAX 10

struct storm_drop {
    float x, y, speed, mass;
    uint8_t layer;
    bool live;
};

struct storm_splash {
    float x, y, vx, vy, life, mass;
    bool spark;
};

struct storm_seg {
    float x0, y0, x1, y1, level;
};

struct storm {
    struct fx_dots dots;
    struct bm_pool *pool;
    uint8_t *solid;
    struct bm_water water;
    struct ripple rings;
    unsigned wave_step;
    bool sheet;
    float surge, target, next_band, strength;
    double sky_emitted;
    struct storm_drop drop[STORM_DROPS];
    struct storm_splash splash[STORM_SPLASHES];
    struct storm_seg bolt[STORM_BOLT_MAX];
    int nbolt;
    float bolt_at, next_bolt;
    float stopped_at;
    bool stopping;
    float wind, drift;
    int pw;
    float *glow;
    struct fx_cloud *layers;
    float pulse_at, next_pulse, pulse_x, pulse_y;
};

float fx_storm_cloud_rows(const struct fx *f);
int fx_storm_cloud_alloc(struct storm *s, int rows, int cols);
float fx_storm_stroke(const struct storm *s, float t);
void fx_storm_strike(struct fx *f, struct storm *s);
void fx_storm_flash_paint(const struct fx *f, const struct storm *s, struct backmux_snapshot *out, float flash,
                          float ember);
void fx_storm_clouds_paint(const struct fx *f, struct storm *s, struct backmux_snapshot *out, float cov, float flash);
void fx_storm_bolts_paint(const struct fx *f, const struct storm *s, struct fx_dots *dots, float flash, float since);

#endif /* BACKMUX_CONSOLE_FX_STORM_H */
