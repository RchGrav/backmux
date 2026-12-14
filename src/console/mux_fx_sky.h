#pragma once
#ifndef BACKMUX_CONSOLE_MUX_FX_SKY_H
#define BACKMUX_CONSOLE_MUX_FX_SKY_H

/* console/mux_fx_sky.h - the weather over the panes, as numbers: what makes
 * a storm, where lightning goes, how wet the ground is. mux_fx_weather.c
 * feeds it each pane's output, load and place once a second and turns
 * what it says into effects. It knows nothing of panes or effects itself.
 *
 * The ingredients, per pane:
 *   output   moisture. How fast the pane's screen changes, on a log scale,
 *            averaged over minutes (lvl) and over most of an hour (hum,
 *            the humidity). Pressure is output above half the pane's own
 *            average: a pane busier than usual rises, and a steadily busy
 *            pane stands above a quiet one.
 *   cpu      heat. It makes charge, so lightning, and dries the ground.
 *            Output and cpu are separate: a busy screen with an idle cpu
 *            (a log scrolling) rains without lightning; a hot cpu with a
 *            still screen is dry heat, and dry lightning.
 *   memory   mass: a heavy program's storms last longer.
 *
 * Moisture rises into a cloud. A full cloud rains: a storm of 5 to 15
 * minutes. The soil soaks up rain first; once it is soaked, puddles form
 * (about halfway through a strong storm) and drain 5 to 10 minutes after
 * it. The soil then dries over 1 to 2 hours. Wind blows from high to low
 * pressure between neighboring panes and carries cloud with it, so a quiet
 * pane beside a busy one can be rained on, and rain blown across wets a
 * neighbor's surface (film), which dries in minutes, not hours.
 *
 * All times are real seconds. */

#include <stdbool.h>
#include <stdint.h>

#define SKY_PANES 32

enum sky_ground {
    SKY_DRY,     /* bone dry: a program starting here burns the screen away */
    SKY_HUMID,   /* dry ground under humid air: nothing happens */
    SKY_DAMP,    /* soft ground: a program ending here melts away */
    SKY_PUDDLED, /* standing water: keys typed here ripple */
};

enum sky_event { SKY_CLEAR, SKY_SUN, SKY_FLOCK, SKY_SNOW };

struct sky_pane {
    enum sky_event event;
    float event_left; /* seconds until the event or the interval between events ends */
    /* Filled in by the host before each sky_tick. */
    bool used;
    bool shown;                 /* on screen at row, col: it has neighbors */
    int row, col, rows, cols;
    float bps;                  /* output bytes a second since the last tick */
    float cpu;                  /* its foreground job's load, 1 a core; < 0 not known */
    uint64_t rss;               /* its foreground job's memory, bytes */

    /* The weather, for the host to read. */
    float lvl, hum;             /* output level, short and long averages, 0 to 1 */
    float heat, mass;           /* 0 to 1 */
    float cloud, charge;        /* cloud 0 to 1.6 (1 is full), charge 0 to 1 */
    float soil, puddle, film;   /* 0 to 1 */
    float rain;                 /* falling now, 0 to 1 */
    float wind;                 /* across the screen, -1 (to the left) to 1 */
    float storm_s, storm_len;   /* seconds into the storm, its length; 0: no storm */

    /* What happened since the last tick; sky_tick clears them first. */
    bool storm_began, storm_ended;
    int strikes; /* bolts that struck here, rain or not */

    /* The model's own. */
    float storm_peak, storm_drain, wy;
};

struct sky {
    struct sky_pane p[SKY_PANES];
    uint32_t rng;
};

/* A pane's weather from its history: its average output over its life,
 * in bytes a second, sets its humidity, so a long busy pane does not start
 * bone dry. */
void sky_seed(struct sky_pane *p, float lifetime_bps);
/* Advance every used pane by dt seconds (at most an hour is taken). */
void sky_tick(struct sky *s, float dt);
enum sky_ground sky_ground(const struct sky_pane *p);
const char *sky_ground_name(enum sky_ground g);

#endif /* BACKMUX_CONSOLE_MUX_FX_SKY_H */
