#pragma once
#ifndef BACKMUX_CONSOLE_FX_H
#define BACKMUX_CONSOLE_FX_H

/* Full-screen effects over the composed frame, private to the console layer.
 *
 * An effect takes a frame the compositor composed (comp_take_frame) and
 * returns a new frame of the same size, which the host draws with
 * comp_begin and comp_blit, as mux_slide.c draws a slide. Effects read
 * their frames and write only their own copy: a program's screen, output
 * log, recording, and input never see them.
 *
 * Every effect has the same lifecycle (enum fx_phase) and the same clock:
 * the effect advances in fixed steps of FX_STEP_MS, however often the host
 * draws, so it runs at the same speed at any drawing rate.
 *
 * The effects, and the use each was made for:
 *   crt-on   attach: an old picture tube warming up into the frame.
 *   crt-off  detach: the picture collapses to a line, then a fading point.
 *   decrypt  attach: cipher characters lock onto the frame's text.
 *   aurora   preview: curved bands of color pass across the pane.
 *   melt     switching views: the frame melts down in strips over under.
 *   burn     switching views: the frame burns like paper, showing under.
 *   vortex   switching views: a black hole swallows the frame; after
 *            fx_stop the frame it is given bursts out of it.
 *   ripple   while typing: each fx_key drops a pebble in water.
 *   ocean    a standing sea with swells, an island and aquatic life.
 *   storm    drifting clouds, lightning and rain that collects on text.
 *   snow and sand settle on text and fall through gaps.
 *   sun and flock animate birds across the screen.
 *   fog and breeze drift valley mist, wind eddies and leaves across the screen.
 *   disintegrate scatters a captured frame into Braille dots.
 *
 * A transition (crt-off, melt, burn, vortex) ends in FX_COVERED: the frame
 * is gone and the effect waits, and the host changes what it shows and
 * calls fx_stop. While a transition runs from one view to another, in is
 * the view being left, as it was when the transition began, and under is
 * the view arriving. crt-on, decrypt, aurora and disintegrate end by themselves. */

#include "backmux/screen.h"
#include "backmux_weather.h"
#include <stdbool.h>
#include <stdint.h>

#define FX_STEP_MS 16

enum fx_kind { FX_RIPPLE, FX_STORM, FX_BURN, FX_VORTEX, FX_CRT_ON, FX_CRT_OFF, FX_DECRYPT, FX_MELT, FX_AURORA,
               FX_SNOW, FX_SAND, FX_SUN, FX_FLOCK, FX_DUST, FX_FOG, FX_BREEZE, FX_OCEAN, FX_KINDS };

static inline bool fx_is_water(int kind) { return kind == FX_STORM || kind == FX_OCEAN; }

enum fx_phase {
    FX_OFF,     /* not running: fx_draw copies the frame unchanged */
    FX_RUNNING, /* started and animating */
    FX_ENDING,  /* fx_stop was called; the effect finishes by itself, then FX_OFF */
    FX_COVERED, /* a transition has hidden the frame; the effect waits for fx_stop */
};

struct fx;

/* Pane coordinates in the workspace. Screen Ocean takes rain from these
 * panes. Screen Storm hands entering drops to their independent seas. */
struct fx_rain_area {
    int row, col, rows, cols;
    struct fx *sea;
};
/* The caller owns the area array and clears it immediately after drawing. */
void fx_rain_areas(struct fx *, const struct fx_rain_area *, size_t count, bool receiving);

/* An effect of kind, stopped. seed 0 takes a seed from the clock; any
 * other seed repeats the same animation. NULL on allocation failure. */
struct fx *fx_new(enum fx_kind kind, uint32_t seed);
void fx_free(struct fx *f);
/* The RGB the terminal shows for its default text and background colors.
 * Effects need them to light or tint a cell in the default colors. Until
 * this is called they are #d8dadf and BACKMUX_THEME_BG (#16181d), the
 * colors backmux's exports use. A host that learns the terminal's colors
 * (OSC 10 and 11) passes them here. The storm uses background shading
 * for clouds when the colors are known and dots otherwise. */
void fx_set_theme(struct fx *f, const uint8_t fg[3], const uint8_t bg[3]);
/* The same colors as a host's best guess, not known: they stand in for the
 * default colors, but the looks that need the real ones are left out. */
void fx_guess_theme(struct fx *f, const uint8_t fg[3], const uint8_t bg[3]);

/* The kind's name (the names in the list above), and the kind a name
 * gives: -1 for a name that is not one of them. */
const char *fx_kind_name(enum fx_kind kind);
int fx_kind_of(const char *name);

/* Start, or start again from the beginning. The effect takes its size from
 * the next frame fx_draw is given. */
void fx_start(struct fx *f, int64_t now);
/* Ask the effect to end. ripple lets the water settle and storm lets the
 * last rain fall (FX_ENDING); vortex bursts the frame back out (FX_ENDING);
 * the others end at once. */
void fx_stop(struct fx *f, int64_t now);
/* A key typed at (row, col) of the frame: ripple drops a pebble there. The
 * host decides which keys count, for example printable characters, at the
 * cursor. Storm also accepts keys where water covers the cursor. */
void fx_key(struct fx *f, int row, int col);
/* The bottom bar owns the outlet position. Borders are borrowed for one draw. */
void fx_world(struct fx *f, const uint8_t *borders, bool weather);
#define FX_DRAIN_LABEL " DRAIN "
/* Layout checks availability. A click toggles the same seven cells. */
bool fx_drain(struct fx *f, int left, bool toggle, struct bm_outlet *state);
void fx_drain_cells(const struct fx *f, struct backmux_cell cells[BM_DRAIN_WIDTH]);
/* For the effects a weather drives, which keep these across fx_start:
 * how strong it is, 0 to 1 (1 until set): storm's rain, where 0 is
 * lightning from a dry sky; ripple's water depth; how soft melt's ground
 * is, softer falling sooner and faster. For sun, flock, sand and snow,
 * the level controls opacity. */
void fx_set_level(struct fx *f, float level);
/* Select the report or a manual storm after supplying the current sky. */
void fx_set_rain(struct fx *f, int option);
/* Borrow the divider array through the next draw only. */
void fx_set_sky(struct fx *f, struct bm_sky sky, const struct bm_divider *lines, size_t count);
/* Configure water flow containment (BM_FLOW_*), drain policy (BM_DRAIN_*),
 * and natural wildlife inhabitants across weather and ambient scenes. */
void fx_set_water_prefs(struct fx *f, int flow_mode, int drain_mode, bool life);
/* Storm's wind, -1 (to the left) to 1 (to the right). Until it is set the
 * storm's wind gusts by itself. */
void fx_set_wind(struct fx *f, float wind);
/* Storm: lightning strikes at the next step. From the first call the
 * storm strikes only when asked. */
void fx_strike(struct fx *f);

enum fx_phase fx_phase(const struct fx *f);
/* Milliseconds until the effect needs another frame, 0 if it needs one now,
 * or -1 when nothing moves (stopped, still water, a transition waiting in
 * FX_COVERED). */
int64_t fx_due_in(const struct fx *f, int64_t now);
/* Whether an effect keeps the live frame in place at the cursor.
 * The compositor retains the program's cursor settings in both cases. */
bool fx_cursor_shown(const struct fx *f);

/* Borrow until the next storm update. A resize can precede that update. */
int fx_ocean_view(struct fx *, const struct backmux_snapshot *, struct backmux_snapshot *, int64_t now);
const float *fx_view_depth(struct fx *, int rows, int cols);
void fx_pan(struct fx *, int dx, int dy);
const float *fx_storm_depth(const struct fx *f, int rows, int cols);
/* Restore terminal and pane controls after painting a same-size layer.
 * The optional border mask has one byte per cell. A hidden cursor has row -1. */
void fx_restore_pane(const struct backmux_snapshot *live, struct backmux_snapshot *out,
                     const uint8_t *border, int cursor_row, int cursor_col);

/* Paint over a sky using the original terminal cells as obstacles. Borrow
 * both frames and optional two-sample depths until return. The caller frees out->cells. */
int fx_draw_layer(struct fx *f, const struct backmux_snapshot *sky, const struct backmux_snapshot *terminal,
                  const float *depth, struct backmux_snapshot *out, int64_t now);

/* Advance the effect to now and compose its frame of in into out (free
 * out->cells with free()). under is what shows where the frame has gone;
 * NULL, or a frame of another size, shows blank cells. crt-on, crt-off,
 * burn, and melt keep state for each cell, so a change in the size of in
 * ends them (FX_OFF); the others follow the new size. -1 on allocation
 * failure, with out left empty. */
int fx_draw(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
            struct backmux_snapshot *out, int64_t now);

#endif /* BACKMUX_CONSOLE_FX_H */
