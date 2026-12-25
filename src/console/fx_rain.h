#pragma once
#include "fx_internal.h"

/* Positions in Braille dots. Velocity uses the pool's impact units. */
struct fx_drop {
    float x, y, vx, vy, terminal, behind;
    uint8_t layer;
    bool passed;
};

struct fx_rain {
    struct fx_drop *drops;
    int live, capacity;
    float source;
    uint64_t emitted, collected;
};

void fx_fall(struct fx_drop *d, float wind);
void fx_rain_step(struct fx *, struct fx_rain *, float density, float wind, struct bm_pool *,
                  const struct bm_water *, const uint8_t *solid);
void fx_rain_paint(const struct fx *, const struct fx_rain *, struct fx_dots *, float surge, float flash);
