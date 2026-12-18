#pragma once
#ifndef BACKMUX_CONSOLE_FX_INTERNAL_H
#define BACKMUX_CONSOLE_FX_INTERNAL_H

/* What the effect files share: the effect record, the table each effect
 * fills in, and the helpers in fx_cells.c (cells and light), fx_canvas.c
 * (drawing finer than a cell), and fx_math.c (noise, easing, color ramps).
 * Only fx*.c include this file. */

#include "fx.h"
#include "indexed_rgb.h"
#include <stddef.h>

/* The functions defined in this file, not only declared, are the ones an
 * effect calls for every cell of every frame. Why here: a call into
 * another file costs more than the work these functions do, and the
 * compiler can only put a function in its caller when it sees its body. */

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

void fx_camera_free(struct fx *);
struct fx {
    struct bm_camera *camera;
    struct bm_view view;
    size_t capacity, depth_count, div_count;
    int screen_w, screen_h;
    struct backmux_cell *canvas;
    uint8_t *occupied, *edges;
    struct bm_divider *dividers;
    float *view_depth;
    const struct fx_ops *ops;
    enum fx_phase phase;
    bool begun;     /* begin ran for this start, at rows x cols */
    int rows, cols; /* the frame size the effect runs at */
    int64_t clock;  /* the time the effect has stepped up to, in ms */
    float fraction; /* fraction of a fixed step since the last integration */
    float t;        /* seconds stepped since the start */
    uint32_t rng;
    struct fx_rgb theme_fg, theme_bg; /* what the terminal's default colors are taken to be */
    bool theme_known;                 /* fx_set_theme gave them: they are the terminal's, not a guess */
    void *st;                         /* the effect's state, ops->state_size bytes */
    /* What the host asks of the effects the weather drives (fx.h): kept
     * across fx_start, so the host may set them before or after. */
    struct bm_sky sky;
    struct bm_scene *stars;
    struct fx *background;
    const uint8_t *borders;
    const float *pool_depth; /* borrowed only while drawing a second layer */
    bool weather, steady_rain, interpolate_rain, receiving;
    const struct fx_rain_area *rain_areas;
    size_t rain_count;
    struct bm_outlet outlet;
    const struct bm_divider *lines;
    size_t line_count;
    int flow_mode, drain_mode;
    bool life_on;
    float level;                      /* fx_set_level, 0 to 1; 1 until set */
    float wind;                       /* fx_set_wind, -1 to 1 */
    bool wind_set, strikes_driven;    /* fx_set_wind and fx_strike were called */
    int strikes;                      /* bolts asked for and not struck yet */
};

/* solid holds two consecutive rows * cols masks, obstacles then bubble paths. */
void fx_water_mask(const struct fx *f, const struct bm_water *water, uint8_t *solid,
                   const struct backmux_snapshot *in);
extern const struct fx_ops fx_ocean_ops, fx_ripple_ops, fx_storm_ops, fx_burn_ops, fx_vortex_ops, fx_crt_on_ops, fx_crt_off_ops,
    fx_decrypt_ops, fx_melt_ops, fx_aurora_ops, fx_snow_ops, fx_sand_ops, fx_sun_ops, fx_flock_ops, fx_dust_ops,
    fx_fog_ops, fx_breeze_ops;

/* The effect moves itself to another phase, for example storm to FX_OFF
 * when the last raindrop has fallen. FX_OFF frees the effect's state. */
void fx_set_phase(struct fx *f, enum fx_phase phase);

/* ---- fx_math.c ------------------------------------------------------------ */

/* xorshift32. */
static inline uint32_t fx_rand(struct fx *f) {
    uint32_t x = f->rng;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    return f->rng = x;
}

static inline float fx_randf(struct fx *f) { /* [0, 1] */
    return (float)(fx_rand(f) >> 8) / (float)(1u << 24);
}

static inline float fx_randr(struct fx *f, float lo, float hi) {
    return lo + (hi - lo) * fx_randf(f);
}

int fx_randi(struct fx *f, int lo, int hi); /* [lo, hi] */

/* v rounded to the nearest whole number, a half away from zero: the value
 * lroundf(v) has, for |v| below 2^31. Why not lroundf: it is a call into
 * libm, and a color has three channels to round for every cell.
 * Why it is the same value: (int)v drops v's fraction, and v - (float)(int)v
 * is that fraction with no rounding error. */
static inline int fx_round(float v) {
    int i = (int)v;
    float d = v - (float)i;
    return i + (d >= 0.5f) - (d <= -0.5f);
}

/* The largest whole number not above v: the value (int)floorf(v) has. */
static inline int fx_floor(float v) {
    int i = (int)v;
    return i - (v < (float)i);
}

/* The larger of two numbers, neither NaN: fmaxf without the call into libm. */
static inline float fx_max(float a, float b) {
    return a > b ? a : b;
}

static inline float fx_clamp01(float v) {
    return v < 0.0f ? 0.0f : v > 1.0f ? 1.0f : v;
}

static inline float fx_smoothstep(float e0, float e1, float v) {
    float t = fx_clamp01((v - e0) / (e1 - e0));
    return t * t * (3.0f - 2.0f * t);
}

float fx_ease_out_cubic(float t);
float fx_ease_in_cubic(float t);
float fx_ease_out_expo(float t);
float fx_ease_in_expo(float t);
float fx_ease_out_back(float t);
float fx_ease_in_out_sine(float t);

/* A well-mixed 32-bit hash of a seed and three integers: a random value
 * that is the same for the same place. */
static inline uint32_t fx_hash3(uint32_t seed, int x, int y, int z) {
    uint32_t h = seed ^ (uint32_t)x * 0x8da6b343u ^ (uint32_t)y * 0xd8163841u ^ (uint32_t)z * 0xcb1ab31fu;
    h ^= h >> 16;
    h *= 0x7feb352du;
    h ^= h >> 15;
    h *= 0x846ca68bu;
    h ^= h >> 16;
    return h;
}
/* Smooth value noise in [0, 1], and the sum of octaves of it (fractal
 * noise), also in [0, 1]. seed picks an independent field. */
float fx_noise3(uint32_t seed, float x, float y, float z);
float fx_fbm3(uint32_t seed, float x, float y, float z, int octaves);
/* fx_fbm3 for an effect that asks for many places close together, such as
 * the cells along a row: the same value, for less work. Why: the noise at
 * a place mixes the random values of the 8 corners of the lattice cell the
 * place is in. Places close together share a lattice cell, and a run
 * remembers each octave's last lattice cell, so it hashes the 8 corners
 * again only when a place leaves it. Start a run zeroed. */
#define FX_RUN_OCTAVES 4
struct fx_noise_run {
    struct fx_lattice {
        bool known;
        uint32_t seed;
        int x0, y0, z0;
        float corner[8];
    } octave[FX_RUN_OCTAVES];
};
float fx_fbm3_run(struct fx_noise_run *run, uint32_t seed, float x, float y, float z, int octaves);

struct fx_cloud_row { struct fx_noise_run far_run, near_run, warp_run; };
struct fx_cloud { float back, front; };
static inline float fx_cloud_cover(struct fx_cloud layer) {
    return layer.back * 0.65f + layer.front * (1 - layer.back * 0.65f);
}
const struct bm_sky_cell *fx_stars(struct fx *f);
void fx_star(const struct fx *f, struct backmux_snapshot *out, int y, int x, const struct bm_sky_cell *p, float opacity);
struct fx_cloud fx_cloud_sample(struct fx_cloud_row *row, int px, int py, float depth,
                                float cov, float drift, float z);

static inline struct fx_rgb fx_lerp(struct fx_rgb a, struct fx_rgb b, float t) {
    t = fx_clamp01(t);
    return (struct fx_rgb){
        (uint8_t)fx_round((float)a.r + ((float)b.r - (float)a.r) * t),
        (uint8_t)fx_round((float)a.g + ((float)b.g - (float)a.g) * t),
        (uint8_t)fx_round((float)a.b + ((float)b.b - (float)a.b) * t),
    };
}

static inline uint8_t fx_clamp8(float v) {
    return v <= 0.0f ? 0 : v >= 255.0f ? 255 : (uint8_t)fx_round(v);
}

struct fx_rgb fx_scale(struct fx_rgb c, float k);
/* a plus b times k, each channel clamped: light added to a color. */
static inline struct fx_rgb fx_add(struct fx_rgb a, struct fx_rgb b, float k) {
    return (struct fx_rgb){fx_clamp8((float)a.r + (float)b.r * k), fx_clamp8((float)a.g + (float)b.g * k),
                           fx_clamp8((float)a.b + (float)b.b * k)};
}
/* The color of a fully saturated hue h in [0, 1). */
struct fx_rgb fx_hue(float h);
/* Incandescence: t = 0 is dark red, 0.5 orange, 0.8 yellow, 1 white-hot. */
static inline struct fx_rgb fx_heat(float t) {
    static const struct fx_rgb ramp[] = {{0x20, 0x02, 0x00}, {0x7a, 0x0c, 0x00}, {0xd2, 0x3a, 0x00},
                                         {0xff, 0x80, 0x10}, {0xff, 0xc8, 0x40}, {0xff, 0xf4, 0xb0},
                                         {0xff, 0xff, 0xff}};
    const int n = (int)(sizeof(ramp) / sizeof(ramp[0]));
    float at = fx_clamp01(t) * (float)(n - 1);
    int i = (int)at < n - 1 ? (int)at : n - 2;
    return fx_lerp(ramp[i], ramp[i + 1], at - (float)i);
}

/* ---- fx_cells.c ----------------------------------------------------------- */

/* The cell at (row, col); NULL outside the frame. */
static inline struct backmux_cell *fx_at(struct backmux_snapshot *s, int row, int col) {
    if (row < 0 || col < 0 || row >= s->rows || col >= s->cols) return NULL;
    return &s->cells[(size_t)row * s->cols + col];
}

static inline const struct backmux_cell *fx_get(const struct backmux_snapshot *s, int row, int col) {
    if (row < 0 || col < 0 || row >= s->rows || col >= s->cols) return NULL;
    return &s->cells[(size_t)row * s->cols + col];
}

static inline struct backmux_cell fx_blank(void) {
    return (struct backmux_cell){
        .ch = ' ', .width = 1, .flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT};
}

/* Whether a cell shows a character, not a space or nothing. */
static inline bool fx_has_text(const struct backmux_cell *c) {
    return c->ch != 0 && c->ch != ' ' && !(c->attrs & BACKMUX_ATTR_CONCEAL);
}
/* Scrollback and compositor labels may carry a palette index without
 * a cached RGB value. Resolve it only when the effect needs RGB. */
static inline struct fx_rgb fx_color(const uint8_t rgb[3], bool indexed, uint8_t index) {
    uint8_t palette[3];
    if (indexed && !(rgb[0] | rgb[1] | rgb[2])) {
        indexed_rgb(index, palette);
        rgb = palette;
    }
    return (struct fx_rgb){rgb[0], rgb[1], rgb[2]};
}

static inline struct fx_rgb fx_raw_fg(const struct fx *f, const struct backmux_cell *c) {
    return c->flags & BACKMUX_CELL_FG_DEFAULT ? f->theme_fg : fx_color(c->fg, c->flags & BACKMUX_CELL_FG_INDEXED, c->fg_idx);
}

static inline struct fx_rgb fx_raw_bg(const struct fx *f, const struct backmux_cell *c) {
    return c->flags & BACKMUX_CELL_BG_DEFAULT ? f->theme_bg : fx_color(c->bg, c->flags & BACKMUX_CELL_BG_INDEXED, c->bg_idx);
}

static inline struct fx_rgb fx_fg_of(const struct fx *f, const struct backmux_cell *c) {
    bool reverse = c->attrs & BACKMUX_ATTR_REVERSE;
    struct fx_rgb v = reverse ? fx_raw_bg(f, c) : fx_raw_fg(f, c);
    if (!(c->attrs & BACKMUX_ATTR_DIM)) return v;
    return fx_lerp(reverse ? fx_raw_fg(f, c) : fx_raw_bg(f, c), v, 0.6f);
}

static inline struct fx_rgb fx_bg_of(const struct fx *f, const struct backmux_cell *c) {
    return c->attrs & BACKMUX_ATTR_REVERSE ? fx_raw_fg(f, c) : fx_raw_bg(f, c);
}
static inline void fx_set_fg(struct backmux_cell *c, struct fx_rgb v) {
    c->flags &= (uint8_t)~(BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_FG_INDEXED);
    c->fg[0] = v.r, c->fg[1] = v.g, c->fg[2] = v.b;
}

static inline void fx_set_bg(struct backmux_cell *c, struct fx_rgb v) {
    c->flags &= (uint8_t)~(BACKMUX_CELL_BG_DEFAULT | BACKMUX_CELL_BG_INDEXED);
    c->bg[0] = v.r, c->bg[1] = v.g, c->bg[2] = v.b;
}
/* Draw one narrow character in an RGB color, on bg or, with bg NULL, on
 * the cell's background as it was. Outside the frame it is dropped. */
void fx_glyph(struct backmux_snapshot *out, int row, int col, uint32_t ch, struct fx_rgb fg, const struct fx_rgb *bg);
/* Shine light of color c on a cell: k of it reaches the text and kb of it
 * the background. Light below 1/64 is ignored, so a cell no light reaches
 * keeps its palette colors. Why: a palette or default color changed to RGB
 * would show backmux's guess of the person's colors, not their colors.
 * fx_light_cell and fx_tint_cell do the work for a cell that light reaches.
 * Why the test is here: most cells of most frames get no light, and they
 * then cost a comparison, not a call. */
#define FX_LIGHT_MIN (1.0f / 64.0f)
void fx_light_cell(const struct fx *f, struct backmux_cell *c, struct fx_rgb light, float k, float kb);
void fx_tint_cell(const struct fx *f, struct backmux_cell *c, struct fx_rgb tint, float k, float kb);

static inline void fx_light(const struct fx *f, struct backmux_cell *c, struct fx_rgb light, float k, float kb) {
    if (!c || (k < FX_LIGHT_MIN && kb < FX_LIGHT_MIN)) return;
    fx_light_cell(f, c, light, k, kb);
}

/* Move a cell's colors toward c by k: fog, smoke, a tint. */
static inline void fx_tint(const struct fx *f, struct backmux_cell *c, struct fx_rgb tint, float k, float kb) {
    if (!c || (k < FX_LIGHT_MIN && kb < FX_LIGHT_MIN)) return;
    fx_tint_cell(f, c, tint, k, kb);
}
/* One light or tint for many cells: what it makes of each of the 256 values
 * a color's channel can have, for the text (fg) and the background (bg).
 * fx_ramp_cell(m) then changes a cell exactly as fx_light or fx_tint with
 * the ramp's color and strengths does. Why: an overcast or a glow has the
 * same color and strength over a whole frame, so a table of 256 results a
 * channel replaces the arithmetic for six channels of every cell.
 * fx_light_ramp and fx_tint_ramp leave a ramp that is already for the same
 * light as it is, so an effect that keeps one in its state fills it only
 * when the light changes. Before the first call, made must be false. */
struct fx_ramp {
    bool made, on; /* on: false when the light is below FX_LIGHT_MIN, and cells stay as they are */
    bool tint;
    struct fx_rgb color;
    float k, kb;
    uint8_t fg[3][256], bg[3][256];
};
void fx_light_ramp(struct fx_ramp *m, struct fx_rgb light, float k, float kb);
void fx_tint_ramp(struct fx_ramp *m, struct fx_rgb tint, float k, float kb);

static inline void fx_ramp_cell(const struct fx *f, const struct fx_ramp *m, struct backmux_cell *c) {
    if (!m->on) return;
    struct fx_rgb fg = fx_fg_of(f, c), bg = fx_bg_of(f, c);
    bool text_only = m->kb < FX_LIGHT_MIN && !(c->attrs & BACKMUX_ATTR_REVERSE); /* as fx_light_cell */
    if (m->k < FX_LIGHT_MIN && !(c->attrs & BACKMUX_ATTR_REVERSE)) {
        fx_set_bg(c, (struct fx_rgb){m->bg[0][bg.r], m->bg[1][bg.g], m->bg[2][bg.b]});
        return;
    }
    c->attrs &= (uint8_t)~(BACKMUX_ATTR_REVERSE | BACKMUX_ATTR_DIM);
    fx_set_fg(c, (struct fx_rgb){m->fg[0][fg.r], m->fg[1][fg.g], m->fg[2][fg.b]});
    if (!text_only) fx_set_bg(c, (struct fx_rgb){m->bg[0][bg.r], m->bg[1][bg.g], m->bg[2][bg.b]});
}

/* Copy a cell to (row, col). A wide character also takes the cell to its
 * right, if that cell is in the frame. */
static inline void fx_place(struct backmux_snapshot *out, int row, int col, const struct backmux_cell *c) {
    struct backmux_cell *d = fx_at(out, row, col);
    if (!d) return;
    *d = *c;
    if (c->width != 2) return;
    struct backmux_cell *right = fx_at(out, row, col + 1);
    if (!right) return;
    *right = *c; /* the right half: the same pen, no character of its own */
    right->ch = 0, right->marks = 0, right->width = 0;
}
/* under's cells, row-major as out's are; NULL when under is NULL or of
 * another size than out, and blank cells show in its place. */
const struct backmux_cell *fx_under_cells(const struct backmux_snapshot *under, const struct backmux_snapshot *out);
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

/* The storm allocates its ripple field on the first submerged keystroke. */
struct ripple {
    float *now, *was; /* (rows * 2) x cols heights */
    int w, h;
    bool moving;
};

void fx_rings_free(struct ripple *s);
void fx_rings_key(struct ripple *s, const struct fx *f, int row, int col, float level);
void fx_rings_step(struct ripple *s, const struct fx *f, const struct backmux_snapshot *in, float level);
bool fx_horizontal_rule(uint32_t ch);
void fx_rings_paint(const struct fx *f, const struct ripple *s, const struct backmux_snapshot *in,
                    struct backmux_snapshot *out, const uint8_t *cover, float fade);
struct bm_water;
void fx_submerge(const struct fx *f, struct backmux_cell *cell, float fill);
void fx_water_paint(const struct fx *f, const struct bm_water *water, struct fx_dots *dots, const uint8_t *solid,
                    const struct backmux_snapshot *in, struct backmux_snapshot *out,
                    const float *glow, float flash, float fade);
void fx_rainbow_paint(const struct fx *f, struct backmux_snapshot *out, bool has_water, float rain_rate, float fade);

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

#endif /* BACKMUX_CONSOLE_FX_INTERNAL_H */
