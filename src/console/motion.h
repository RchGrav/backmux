/* Motion timing and cubic easing for the viewport, pane edges and chat. */
#ifndef BACKMUX_CONSOLE_MOTION_H
#define BACKMUX_CONSOLE_MOTION_H

#include <stdlib.h>
#include <math.h>
#include <stdbool.h>

#define MOTION_MS 600

/* Global speed scale for slides, pane glides, zoom, and chat step-aside
 * (2.0 = slow/1200ms, 1.0 = medium/600ms, 0.5 = fast/300ms). Updated by mux_fx.c. */
extern double g_motion_scale;

/* Time to travel one terminal height. A test build (-DBACKMUX_TESTING) takes it from
 * BACKMUX_TEST_SLIDE_MS, so the suite can see a frame between two places on
 * a busy machine instead of sampling a short window it may miss. */
static inline int motion_ms(void) {
#ifdef BACKMUX_TESTING
    const char *t = getenv("BACKMUX_TEST_SLIDE_MS");
    if (t && atoi(t) > 0) return atoi(t);
#endif
    return MOTION_MS;
}

static inline double motion_scaled_ms(void) {
    return (double)motion_ms() * (g_motion_scale > 0.0 ? g_motion_scale : 1.0);
}

/* A row spans two columns. One speed interval covers the terminal
 * height. Pane edges travel at half the viewport speed. */
static inline double motion_travel_ms(int dx, int dy, int height, bool edge) {
    return motion_scaled_ms() * hypot(0.5 * dx, dy) * (edge ? 2.0 : 1.0) / height;
}

/* The part of the distance covered at time t (0 to 1) of a move. */
static inline double motion_ease(double t) {
    if (t <= 0.0) return 0.0;
    if (t >= 1.0) return 1.0;
    if (t < 0.5) return 4.0 * t * t * t;
    double u = -2.0 * t + 2.0;
    return 1.0 - u * u * u / 2.0;
}

#endif
