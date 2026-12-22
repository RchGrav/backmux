/* Playback speeds are positive magnitudes with a separate direction. */
#pragma once
#ifndef BACKMUX_VCR_H
#define BACKMUX_VCR_H

#include <math.h>
#include <stdbool.h>

#define VCR_V0       1.0
#define VCR_DU       0.35
#define VCR_LAMBDA   0.45
#define VCR_VMAX     256.0
#define VCR_VMIN     (1.0 / 1024.0)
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

/* One cell on each side of the stop selects minimum speed. Equal
 * distances along either half of the scale give equal speed ratios. */
static inline void vcr_jog(vcr_transport *t, int offset, int radius) {
    if (!offset || radius < 2) {
        vcr_stop(t);
        return;
    }
    double distance = fmin(fabs((double)offset), radius);
    double fraction = (distance - 1) / (radius - 1);
    *t = (vcr_transport){VCR_PLAYING, offset < 0 ? -1 : 1, VCR_VMIN * pow(VCR_PLAY_MAX / VCR_VMIN, fraction)};
}

static inline int vcr_jog_position(const vcr_transport *t, int radius) {
    if (t->mode != VCR_PLAYING || radius < 2) return 0;
    double fraction = log(t->v / VCR_VMIN) / log(VCR_PLAY_MAX / VCR_VMIN);
    return t->dir * (1 + (int)lround(fraction * (radius - 1)));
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

/* Shuttle (, and .): the speeds 1/8 1/4 1/2 1 2 4 ... 512, 1024. From a stop the
 * key plays at 1x its way. While playing, the key of the way it plays takes
 * the next speed up and the other key the next one down; below 1/8 it
 * stops. A speed between two of these, set by the fine keys, goes to the
 * nearest one in the direction of the step. */
static inline void vcr_shuttle(vcr_transport *t, int dir) {
    static const double speeds[] = {0.125, 0.25, 0.5, 1, 2, 4, 8, 16, 32, 64, 128, 256, 512, VCR_PLAY_MAX};
    enum { COUNT = sizeof(speeds) / sizeof(speeds[0]) };
    if (t->mode != VCR_PLAYING) {
        *t = (vcr_transport){.mode = VCR_PLAYING, .dir = dir, .v = VCR_V0};
    } else if (t->dir == dir) {
        int i = 0;
        while (i < COUNT - 1 && speeds[i] <= t->v * 1.0001) i++;
        t->v = speeds[i];
    } else {
        int i = COUNT - 1;
        while (i >= 0 && speeds[i] >= t->v * 0.9999) i--;
        if (i < 0) vcr_stop(t);
        else t->v = speeds[i];
    }
}

static inline void vcr_on_space(vcr_transport *t) {
    vcr_stop(t);
}

static inline double vcr_signed_rate(const vcr_transport *t) {
    return (t->mode == VCR_PLAYING) ? ((double)t->dir * t->v) : 0.0;
}

#endif /* BACKMUX_VCR_H */
