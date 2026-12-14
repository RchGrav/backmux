/* Motion timing and cubic easing for the viewport, pane edges and chat. */
#ifndef BACKMUX_CONSOLE_MOTION_H
#define BACKMUX_CONSOLE_MOTION_H

#include <stdlib.h>
#include <math.h>
#include <stdbool.h>

/* One slider controls navigation, chat, the pointer and visual effects. */
extern int g_motion_percent;

static inline double motion_rate(void) {
    return g_motion_percent / 25.0;
}

static inline double motion_scaled_ms(void) {
#ifdef BACKMUX_TESTING
    /* Allow tests to observe intermediate frames even on busy hosts. */
    const char *t = getenv("BACKMUX_TEST_SLIDE_MS");
    if (t && atoi(t) > 0) return atoi(t);
#endif
    return 300.0 / motion_rate();
}

/* A row spans two columns. One speed interval covers the terminal
 * height. Panes travel at half the viewport speed. */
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
