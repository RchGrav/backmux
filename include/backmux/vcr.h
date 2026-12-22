/* Playback speeds are positive magnitudes with a separate direction. */
#pragma once
#ifndef BACKMUX_VCR_H
#define BACKMUX_VCR_H

#include <math.h>
#include <stdbool.h>
#include <stdint.h>

#define VCR_V0       1.0
#define VCR_DU       0.35
#define VCR_LAMBDA   0.45
#define VCR_VMAX     256.0
#define VCR_VMIN     (1.0 / 128.0)
#define VCR_EXP_STEP 2.0
#define VCR_PLAY_MAX 1024.0

typedef enum { VCR_LIVE = 0, VCR_PAUSED = 1, VCR_PLAYING = 2 } vcr_mode;

typedef struct {
    vcr_mode mode;
    int      dir; /* -1, 0, +1 */
    double   v;   /* >= 0.0 */
} vcr_transport;

static inline double vcr_gas(double v) {
    static const double c = 1.0618778191559852; /* cosh(0.35) */
    static const double s = 0.3571897294372719; /* sinh(0.35) */
    double next = v * c + sqrt(v * v + 1.0) * s;
    return next > VCR_VMAX ? VCR_VMAX : next;
}

static inline double vcr_brake(double v) {
    static const double k = 0.6376281516217733; /* exp(-0.45) */
    double next = v * k;
    return next < VCR_VMIN ? VCR_VMIN : next;
}

/* The log viewer starts at real-time speed. The opposite key brakes. */
static inline void vcr_on_dir_key(vcr_transport *t, int key_dir /* -1 or +1 */) {
    if (t->mode == VCR_LIVE) {
        if (key_dir > 0) return; /* nothing ahead of real time */
        t->mode = VCR_PLAYING;
        t->dir  = -1;
        t->v    = VCR_V0;
        return;
    }
    if (t->mode == VCR_PAUSED) {
        t->mode = VCR_PLAYING;
        t->dir  = key_dir;
        t->v    = VCR_V0;
        return;
    }
    t->v = (key_dir == t->dir) ? vcr_gas(t->v) : vcr_brake(t->v);
}

/* A full stop, from any speed. */
static inline void vcr_stop(vcr_transport *t) {
    t->mode = VCR_PAUSED;
    t->dir  = 0;
    t->v    = 0.0;
}

/* One column per shift. The eighth column either side is real time. */
enum { VCR_RADIUS = 18, VCR_WIDTH = 2 * VCR_RADIUS + 1 };

static inline void vcr_jog(vcr_transport *t, int offset) {
    if (!offset) { vcr_stop(t); return; }
    int x = offset < -VCR_RADIUS ? -VCR_RADIUS : offset > VCR_RADIUS ? VCR_RADIUS : offset;
    int shift = (x < 0 ? -x : x) - 8;
    *t = (vcr_transport){VCR_PLAYING, x < 0 ? -1 : 1, ldexp(1.0, shift)};
}

static inline int vcr_jog_position(const vcr_transport *t) {
    return t->mode == VCR_PLAYING ? t->dir * (ilogb(t->v) + 8) : 0;
}

/* Carry signed fractions in 1/128 ns units across pause and direction
 * changes. Never round the duration of an individual playback tick. */
static inline uint64_t vcr_elapsed(const vcr_transport *t, uint64_t ns, int *fraction) {
    if (t->mode != VCR_PLAYING) return 0;
    int shift = ilogb(t->v);
    if (shift >= 0) return ns > (UINT64_MAX >> shift) ? UINT64_MAX : ns << shift;
    int low = (int)((ns & 127) << (7 + shift)) * t->dir + *fraction;
    *fraction = low % 128;
    return ((ns >> 7) << (7 + shift)) + (uint64_t)(low / 128 * t->dir);
}

static inline void vcr_scale_speed(vcr_transport *t, double factor) {
    if (t->mode == VCR_PLAYING) t->v = fmin(fmax(t->v * factor, VCR_VMIN), VCR_PLAY_MAX);
}

/* Fine control (Left and Right): geometric steps, through the minimum
 * speed and a full stop. */
static inline void vcr_step_direction(vcr_transport *t, int dir) {
    if (t->mode != VCR_PLAYING) {
        *t = (vcr_transport){.mode = VCR_PLAYING, .dir = dir, .v = VCR_VMIN};
    } else if (t->dir != dir && t->v <= VCR_VMIN) {
        vcr_stop(t);
    } else {
        vcr_scale_speed(t, t->dir == dir ? VCR_EXP_STEP : 1.0 / VCR_EXP_STEP);
    }
}

/* Shuttle starts at real time and uses the same steps as the arrows. */
static inline void vcr_shuttle(vcr_transport *t, int dir) {
    if (t->mode != VCR_PLAYING) {
        *t = (vcr_transport){.mode = VCR_PLAYING, .dir = dir, .v = VCR_V0};
    } else if (ldexp(1.0, ilogb(t->v)) != t->v) {
        int shift = ilogb(t->v) + (dir == t->dir);
        t->v = ldexp(1.0, shift);
    } else vcr_step_direction(t, dir);
}

static inline void vcr_on_space(vcr_transport *t) {
    vcr_stop(t);
}

static inline double vcr_signed_rate(const vcr_transport *t) {
    return (t->mode == VCR_PLAYING) ? ((double)t->dir * t->v) : 0.0;
}

#endif /* BACKMUX_VCR_H */
