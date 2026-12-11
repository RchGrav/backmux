#pragma once
#ifndef BACKMUX_CONSOLE_FX_INTERNAL_H
#define BACKMUX_CONSOLE_FX_INTERNAL_H

/* What the effect files share: the effect record, the table each effect
 * fills in, and the helpers in fx_cells.c (cells and light), fx_canvas.c
 * (drawing finer than a cell), and fx_math.c (noise, easing, color ramps).
 * Only fx*.c include this file. */

#include "fx.h"
#include <stddef.h>

#define FX_PI 3.14159265358979323846f
#define FX_STEP_S (FX_STEP_MS / 1000.0f)
/* The most steps one fx_draw takes. Why: after a long pause (a suspended
 * process, a busy machine) the effect skips ahead instead of replaying
 * every step at once. */
#define FX_MAX_STEPS 6
/* A cell's height over its width. Effects that draw circles measure rows
 * this many times longer than columns, so circles look round. */
#define FX_ASPECT 2.0f

struct fx_rgb {
    uint8_t r, g, b;
};

/* What makes one effect different from another. The core (fx.c) owns the
 * lifecycle and the clock and calls these. Every function may be NULL. */
struct fx_ops {
    const char *name;
    size_t state_size; /* bytes of the effect's state, zeroed at each start */
    /* The effect keeps state for each cell: a change in frame size ends it. */
    bool per_cell;
    bool cursor_shown;
    /* The effect is starting at f->rows x f->cols. -1 on allocation failure. */
    int (*begin)(struct fx *f, const struct backmux_snapshot *in);
    /* fx_stop was called while the effect ran or was FX_COVERED. The effect
     * sets the phase it goes to (fx_set_phase). NULL: it ends at once. */
    void (*end)(struct fx *f);
    void (*key)(struct fx *f, int row, int col);
    /* One FX_STEP_MS step. in is the newest frame. */
    void (*step)(struct fx *f, const struct backmux_snapshot *in);
    /* Compose the frame. out holds a copy of in on entry. */
    void (*paint)(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                  struct backmux_snapshot *out);
    /* Something moves: the host needs frames. NULL: always while not OFF. */
    bool (*busy)(const struct fx *f);
    /* Free what begin allocated. The core frees the state itself. */
    void (*release)(struct fx *f);
};

struct fx {
    const struct fx_ops *ops;
    enum fx_phase phase;
    bool begun;     /* begin ran for this start, at rows x cols */
    int rows, cols; /* the frame size the effect runs at */
    int64_t clock;  /* the time the effect has stepped up to, in ms */
    float t;        /* seconds stepped since the start */
    uint32_t rng;
    struct fx_rgb theme_fg, theme_bg; /* what the terminal's default colors are taken to be */
    void *st;                         /* the effect's state, ops->state_size bytes */
};

extern const struct fx_ops fx_ripple_ops, fx_storm_ops, fx_burn_ops, fx_vortex_ops, fx_crt_on_ops, fx_crt_off_ops,
    fx_decrypt_ops, fx_melt_ops;

/* The effect moves itself to another phase, for example storm to FX_OFF
 * when the last raindrop has fallen. FX_OFF frees the effect's state. */
void fx_set_phase(struct fx *f, enum fx_phase phase);

/* ---- fx_math.c ------------------------------------------------------------ */

/* xorshift32. */
uint32_t fx_rand(struct fx *f);
float fx_randf(struct fx *f);               /* [0, 1] */
float fx_randr(struct fx *f, float lo, float hi);
int fx_randi(struct fx *f, int lo, int hi); /* [lo, hi] */

float fx_clamp01(float v);
float fx_smoothstep(float e0, float e1, float v);
float fx_ease_out_cubic(float t);
float fx_ease_in_cubic(float t);
float fx_ease_out_expo(float t);
float fx_ease_in_expo(float t);
float fx_ease_out_back(float t);
float fx_ease_in_out_sine(float t);

/* A well-mixed 32-bit hash of a seed and three integers: a random value
 * that is the same for the same place. */
uint32_t fx_hash3(uint32_t seed, int x, int y, int z);
/* Smooth value noise in [0, 1], and the sum of octaves of it (fractal
 * noise), also in [0, 1]. seed picks an independent field. */
float fx_noise3(uint32_t seed, float x, float y, float z);
float fx_fbm3(uint32_t seed, float x, float y, float z, int octaves);

struct fx_rgb fx_lerp(struct fx_rgb a, struct fx_rgb b, float t);
struct fx_rgb fx_scale(struct fx_rgb c, float k);
/* a plus b times k, each channel clamped: light added to a color. */
struct fx_rgb fx_add(struct fx_rgb a, struct fx_rgb b, float k);
/* The color of a fully saturated hue h in [0, 1). */
struct fx_rgb fx_hue(float h);
/* Incandescence: t = 0 is dark red, 0.5 orange, 0.8 yellow, 1 white-hot. */
struct fx_rgb fx_heat(float t);

/* ---- fx_cells.c ----------------------------------------------------------- */

/* The cell at (row, col); NULL outside the frame. */
struct backmux_cell *fx_at(struct backmux_snapshot *s, int row, int col);
const struct backmux_cell *fx_get(const struct backmux_snapshot *s, int row, int col);
struct backmux_cell fx_blank(void);
/* Whether a cell shows a character, not a space or nothing. */
bool fx_has_text(const struct backmux_cell *c);
/* A cell's colors as RGB, with the theme standing in for default colors,
 * and reverse video applied. */
struct fx_rgb fx_fg_of(const struct fx *f, const struct backmux_cell *c);
struct fx_rgb fx_bg_of(const struct fx *f, const struct backmux_cell *c);
void fx_set_fg(struct backmux_cell *c, struct fx_rgb v);
void fx_set_bg(struct backmux_cell *c, struct fx_rgb v);
/* Draw one narrow character in an RGB color, on bg or, with bg NULL, on
 * the cell's background as it was. Outside the frame it is dropped. */
void fx_glyph(struct backmux_snapshot *out, int row, int col, uint32_t ch, struct fx_rgb fg, const struct fx_rgb *bg);
/* Shine light of color c on a cell: k of it reaches the text and kb of it
 * the background. Light below 1/64 is ignored, so a cell no light reaches
 * keeps its palette colors. Why: a palette or default color changed to RGB
 * would show backmux's guess of the person's colors, not their colors. */
void fx_light(const struct fx *f, struct backmux_cell *c, struct fx_rgb light, float k, float kb);
/* Move a cell's colors toward c by k: fog, smoke, a tint. */
void fx_tint(const struct fx *f, struct backmux_cell *c, struct fx_rgb tint, float k, float kb);
/* Copy a cell to (row, col). A wide character also takes the cell to its
 * right, if that cell is in the frame. */
void fx_place(struct backmux_snapshot *out, int row, int col, const struct backmux_cell *c);
/* The under cell at (row, col), or a blank cell when under is NULL or of
 * another size than out. */
struct backmux_cell fx_under_cell(const struct backmux_snapshot *under, const struct backmux_snapshot *out, int row,
                                  int col);
void fx_fill_under(struct backmux_snapshot *out, const struct backmux_snapshot *under);
/* Make every half of a wide character whose other half is missing a space,
 * in the colors the cell has. Why: effects move and overwrite cells one at a
 * time, and half a wide character would shift the rest of the row on the
 * terminal. fx_draw runs this after every paint. */
void fx_repair_wide(struct backmux_snapshot *out);

/* ---- fx_canvas.c: finer than a cell ---------------------------------------
 * A dot canvas has 2 x 4 dots in each cell and draws them as Braille
 * characters (U+2800); a cell's color is that of its brightest dot.
 * Particles and thin lines are drawn on it. A pixel canvas has 1 x 2 pixels
 * in each cell and draws them as half blocks (U+2580, U+2584), so each
 * pixel has its own color. Flames and beams are drawn on it. Both are drawn
 * over the frame, and cells with nothing on them keep what they had. */

struct fx_dots {
    int rows, cols;
    uint8_t *bits;       /* one per cell: the Braille dot bits */
    float *level;        /* one per cell: the brightest dot's intensity */
    struct fx_rgb *color; /* one per cell: that dot's color */
};

int fx_dots_init(struct fx_dots *d, int rows, int cols);
void fx_dots_free(struct fx_dots *d);
void fx_dots_clear(struct fx_dots *d);
/* A dot at (x, y) in dots: x across, 2 per cell; y down, 4 per cell. */
void fx_dot(struct fx_dots *d, float x, float y, struct fx_rgb c, float level);
void fx_dot_line(struct fx_dots *d, float x0, float y0, float x1, float y1, struct fx_rgb c, float level);
/* Draw the dots over out. glow > 0 also lights the background of each cell
 * with dots by glow times the dot's intensity. A cell with text keeps its
 * text, lit by the dots' color, unless its brightest dot is at least
 * over_text: so faint particles do not erase what is under them. */
void fx_dots_paint(const struct fx *f, const struct fx_dots *d, struct backmux_snapshot *out, float glow, float over_text);

struct fx_pixels {
    int rows, cols;
    struct fx_rgb *c; /* rows * 2 by cols */
    float *a;         /* the same: how opaque, 0 is not drawn */
};

int fx_pixels_init(struct fx_pixels *p, int rows, int cols);
void fx_pixels_free(struct fx_pixels *p);
void fx_pixels_clear(struct fx_pixels *p);
/* Paint pixel (x, y), y in half-rows, mixing c in by a in [0, 1]. */
void fx_pixel(struct fx_pixels *p, int x, int y, struct fx_rgb c, float a);
/* Draw the pixels over out. A cell with only one half drawn keeps the
 * other half's color from the cell's background. */
void fx_pixels_paint(const struct fx *f, const struct fx_pixels *p, struct backmux_snapshot *out);

/* ---- fx_storm_clouds.c: volumetric storm clouds --------------------------- */

struct fx_bolt_seg {
    float x0, y0, x1, y1, level;
};

struct fx_storm_sky {
    float drift;
    float dark;
    float flash;
    float after;
    float scorch;
    float hit_x, hit_y;
    const struct fx_bolt_seg *bolt;
    int nbolt;
};

/* Paint multi-layer parallax storm clouds, localized lightning illumination,
 * and struck-text glow onto out. */
void fx_storm_clouds_paint(const struct fx *f, const struct fx_storm_sky *sky, struct backmux_snapshot *out);
/* Foreground cloud density in [0, 1] at cell position (col, row), used to
 * partially occlude lightning passing behind foreground clouds. */
float fx_storm_cloud_front(const struct fx *f, float drift, float col, float row);

#endif /* BACKMUX_CONSOLE_FX_INTERNAL_H */
