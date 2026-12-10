/* console/motion.h - how long things on screen take to move, and how.
 *
 * The view's slide, a pane's glide, zoom, and the chat window stepping
 * aside all use this one duration and curve, so every move reads the same.
 * The curve starts and ends slowly (cubic ease-in-out): the distance is
 * spread over the whole move, so the eye can follow where things went. A
 * curve that covers most of the distance at once reads as a jump. */
#ifndef BACKMUX_CONSOLE_MOTION_H
#define BACKMUX_CONSOLE_MOTION_H

#include <stdlib.h>

#define MOTION_MS 450

/* How long a move lasts. A test build (-DBACKMUX_TESTING) takes it from
 * BACKMUX_TEST_SLIDE_MS, so the suite can see a frame between two places on
 * a busy machine instead of sampling a short window it may miss. */
static inline int motion_ms(void) {
#ifdef BACKMUX_TESTING
    const char *t = getenv("BACKMUX_TEST_SLIDE_MS");
    if (t && atoi(t) > 0) return atoi(t);
#endif
    return MOTION_MS;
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
