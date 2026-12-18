#pragma once
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>

enum bm_air { BM_NORMAL, BM_FOG, BM_HAZE, BM_SMOKE, BM_DUST_AIR, BM_HEAT, BM_COLD, BM_BLIZZARD,
              BM_ICE, BM_SLEET, BM_TORNADO, BM_HURRICANE, BM_TROPICAL, BM_WIND };
enum bm_flow_mode { BM_FLOW_ZONE = 0, BM_FLOW_PANE = 1, BM_FLOW_POROUS = 2 };
enum bm_drain_mode { BM_DRAIN_MANUAL = 0, BM_DRAIN_OVERFLOW = 1, BM_DRAIN_OPEN = 2 };
enum bm_aurora_mode { BM_AURORA_AUTO = 0, BM_AURORA_ON = 1, BM_AURORA_OFF = 2 };
enum bm_alert_level { BM_ALERT_NONE = 0, BM_ALERT_ADVISORY = 1, BM_ALERT_WATCH = 2, BM_ALERT_WARNING = 3 };

struct bm_sky {
    float arc, daylight, cloud, wind, rain, latitude, sidereal, moon;
    float temp_c, gust, aurora;
    uint8_t snow, thunder, source, air;
    uint8_t temp_known, alert_level, pad[2];
    char alert_event[40];
    char alert_headline[96];
};
/* Borrow the configured coordinates for this call. Fetches run asynchronously. */
struct bm_sky bm_local_sky(const char *location);
struct bm_divider { int at, from, to, vertical; };

/* One pane or zone owns each simulation from create to free. The solid mask is
 * borrowed for the call only. Returned pointers in bm_water are borrowed from
 * the pool until the next pool mutation or bm_pool_free. Depths are in Braille
 * dots (0..4), two horizontal samples per terminal cell, row major. */
struct bm_pool;
/* The bar button spans seven cells. Physical floor outlets open automatically at
 * the most effective positions in each basin and aggregate their discharge into
 * stream/travel for the bar button without shifting other bar items. */
enum { BM_DRAIN_WIDTH = 7 };
struct bm_outlet {
    int left;
    float head, flow, opening;
    uint8_t stream[4][2 * BM_DRAIN_WIDTH];
    float travel[2 * BM_DRAIN_WIDTH];
};
enum bm_water_fx {
    BM_WFX_NONE = 0,
    BM_WFX_STREAM = 1,
    BM_WFX_BUBBLE = 2,
    BM_WFX_FISH = 3,
    BM_WFX_FOWL = 4,
    BM_WFX_ICE = 5,
    BM_WFX_FROG = 6,
    BM_WFX_BOAT = 7,
};
struct bm_water {
    const float *depth;
    const uint8_t *cover;
    const uint8_t *foam;
    const uint8_t *sub_depth;
    const uint8_t *fx_dots;
    const uint8_t *fx_kind;
    const uint8_t *fx_tone;
};
enum bm_glyph_class {
    BM_GLYPH_OPEN = 0,
    BM_GLYPH_TEXT = 1,
    BM_GLYPH_SEALED = 2,
    BM_GLYPH_SPARSE = 3,
    BM_GLYPH_SLANT = 4,
    BM_GLYPH_DENSE = 5,
    BM_GLYPH_CUP = 6,
    BM_GLYPH_CAVITY = 7,
};
uint8_t bm_classify_glyph(uint32_t ch, uint8_t attrs, uint8_t width);
float bm_glyph_drop_permeation(uint8_t glyph_class);
double bm_pool_accounted_water(const struct bm_pool *);

bool bm_pool_has_water(const struct bm_pool *);
struct bm_outlet bm_pool_discharge(struct bm_pool *, const uint8_t *solid, struct bm_outlet);
struct bm_pool *bm_pool_create(void);
void bm_pool_configure(struct bm_pool *, int flow_mode, int drain_mode, bool life, float wind, int air);
void bm_pool_set_thermal(struct bm_pool *, float temp_c, bool temp_known, bool raining);
/* The solver borrows and updates the obstacle mask before each step. */
void bm_pool_dividers(struct bm_pool *, uint8_t *solid, int cols, int rows, const struct bm_divider *, size_t count);
void bm_pool_free(struct bm_pool *);
struct bm_water bm_pool_step(struct bm_pool *, int rows, int cols, const uint8_t *solid);
void bm_pool_add(struct bm_pool *, int row, int dot_x, float volume);
void bm_pool_impact(struct bm_pool *, int row, int dot_x, float volume, float speed);
void bm_pool_disturb(struct bm_pool *, int row, int col, float strength, bool bubbles);

/* One visual sample per cell. A call borrows the mask for rows*cols bytes,
 * then lends its result until the next update or destruction. */
enum bm_scene_kind { BM_SNOW, BM_SAND, BM_FLOCK, BM_SUN, BM_FOG_SCENE, BM_BREEZE_SCENE };
enum bm_cell_kind {
    BM_CELL_DEFAULT = 0,
    BM_CELL_MOON = 1,
    BM_CELL_METEOR = 2,
    BM_CELL_FIREFLY = 3,
    BM_CELL_BAT = 4,
    BM_CELL_SPARROW = 5,
    BM_CELL_LEAF = 6,
    BM_CELL_FROST = 7,
    BM_CELL_MIST = 8,
    BM_CELL_DUST_MOTE = 9,
    BM_CELL_FUNNEL = 10,
    BM_CELL_CRICKET = 11,
    BM_CELL_CARDINAL = 12,
    BM_CELL_OWL = 13,
    BM_CELL_SNAIL = 14,
};
enum bm_cell_tint {
    BM_TINT_SKY = 0,
    BM_TINT_TWILIGHT = 1,
    BM_TINT_FOG = 2,
    BM_TINT_HAZE = 3,
    BM_TINT_SMOKE = 4,
    BM_TINT_HEAT = 5,
    BM_TINT_FROST = 6,
    BM_TINT_TORNADO = 7,
};
struct bm_scene;
struct bm_sky_cell {
    uint8_t dots, tone, light, flakes, kind, tint;
};
struct bm_scene *bm_scene_create(int kind, uint32_t seed);
void bm_scene_set_sky(struct bm_scene *, struct bm_sky);
void bm_scene_set_life(struct bm_scene *, bool enabled);
void bm_scene_disturb(struct bm_scene *, int row, int col);
const struct bm_sky_cell *bm_scene_stars(struct bm_scene *, struct bm_sky, uint16_t rows, uint16_t cols, float time);
void bm_scene_free(struct bm_scene *);
const struct bm_sky_cell *bm_scene_advance(struct bm_scene *, int rows, int cols, const uint8_t *mask, uint32_t steps);

/* The preview owns the handle. Creation borrows rows*cols source cells
 * for the call. Drawing lends rows*cols output cells until draw or free. */
struct bm_dust;
struct bm_ink { uint8_t bits[16], rgb[3], span; };
struct bm_fragment { uint8_t dots, rgb[3], tone, erase; };
struct bm_dust *bm_dust_create(int rows, int cols, const struct bm_ink *ink, uint32_t seed);
const struct bm_fragment *bm_dust_draw(struct bm_dust *, float seconds);
void bm_dust_free(struct bm_dust *);
