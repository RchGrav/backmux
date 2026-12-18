#pragma once
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>

enum bm_air { BM_NORMAL, BM_FOG, BM_HAZE, BM_SMOKE, BM_DUST_AIR, BM_HEAT, BM_COLD, BM_BLIZZARD,
              BM_ICE, BM_SLEET, BM_TORNADO, BM_HURRICANE, BM_TROPICAL, BM_WIND };
enum bm_flow_mode { BM_FLOW_ZONE = 0, BM_FLOW_PANE = 1, BM_FLOW_POROUS = 2 };
enum bm_drain_mode { BM_DRAIN_MANUAL = 0, BM_DRAIN_OVERFLOW = 1, BM_DRAIN_OPEN = 2, BM_DRAIN_SOIL = 3 };

/* Names and labels are static. The parser borrows a non-null C string. */
enum { BM_RAIN_BANDS, BM_RAIN_REPORT };
struct bm_rain { const char *name, *label; float level; };
int bm_rain_index(const char *name);
int bm_rain_count(void);
struct bm_rain bm_rain_option(int index);

struct bm_sky {
    float arc, daylight, cloud, wind, rain, latitude, sidereal, moon;
    uint8_t snow, thunder, source, air;
};
struct bm_weather_details {
    char place[96], conditions[96], alert[128], id[256];
    int64_t until;
    uint32_t count;
    uint8_t available, emergency, unread;
};
/* The caller owns all strings and output storage. Borrows last one call.
 * The weather worker owns the notification socket for the process lifetime. */
bool bm_weather_location(const char *input, char *out, size_t capacity);
struct bm_sky bm_local_sky(const char *location, struct bm_weather_details *out);
enum bm_weather_button_state { BM_WX_HIDDEN, BM_WX_WEATHER, BM_WX_ALERT, BM_WX_PULSE, BM_WX_ACK };
enum bm_weather_button_state bm_weather_button(const struct bm_weather_details *, bool weather, int64_t now_ms);
int bm_weather_fd(void);
void bm_weather_received(void);
void bm_weather_ack(const char *id);
struct bm_divider { int at, from, to, vertical; };

/* One pane or zone owns each simulation from create to free. The solid mask is
 * borrowed for the call only. Returned pointers in bm_water are borrowed from
 * the pool until the next bm_pool_step or bm_pool_free. Discharge and divider
 * flow update the depths in place. Read between calls only. Depths are in Braille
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
    BM_WFX_GRASS = 6,
    BM_WFX_CRICKET = 7,
    BM_WFX_OCTOPUS = 8,
    BM_WFX_SAND = 9,
    BM_WFX_PALM = 10,
    BM_WFX_ANGLER = 11,
    BM_WFX_LURE = 12,
    BM_WFX_TRUNK = 13,
    BM_WFX_ROD = 14,
    BM_WFX_LINE = 16,
    BM_WFX_GLASS = 17,
    BM_WFX_BALL = 18,
    BM_WFX_FIRE = 19,
    BM_WFX_SMOKE = 20,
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
double bm_pool_volume(const struct bm_pool *);
bool bm_pool_has_water(const struct bm_pool *);
struct bm_outlet bm_pool_discharge(struct bm_pool *, const uint8_t *solid, struct bm_outlet,
                                   const struct bm_divider *lines, size_t count);
struct bm_pool *bm_pool_create(void);
void bm_pool_ocean(struct bm_pool *);
void bm_pool_anchor(struct bm_pool *, int col, int left, int width);
struct bm_camera;
struct bm_view { int x, y, width, height, anchor; };
struct bm_camera *bm_camera_create(void);
void bm_camera_track(struct bm_camera *, const struct bm_pool *);
void bm_camera_free(struct bm_camera *);
void bm_camera_pan(struct bm_camera *, int dx, int dy);
/* The occupancy mask is borrowed for this call only. */
struct bm_view bm_camera_frame(struct bm_camera *, int cols, int rows, int64_t now,
                               const uint8_t *occupied, bool drain);
float bm_pool_squall(const struct bm_pool *);
void bm_pool_configure(struct bm_pool *, int flow_mode, int drain_mode, bool life, float wind, int air,
                       float light, float rain);
double bm_pool_absorbed(const struct bm_pool *);
/* The solver borrows and updates the obstacle mask before each step.
 * 0 open, 1 text, 2 layout wall, 3 punctuation, 4 reversed or box glyph, 5 vowel. */
void bm_pool_dividers(struct bm_pool *, uint8_t *solid, int cols, int rows, const struct bm_divider *, size_t count,
                      int view_x, int view_y);
void bm_pool_free(struct bm_pool *);
/* Both masks are borrowed for this step. Each contains rows * cols bytes. */
struct bm_water bm_pool_step(struct bm_pool *, int rows, int cols, const uint8_t *solid,
                             const uint8_t *bubble_path);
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
    BM_CELL_PORT = 11,
    BM_CELL_STARBOARD = 12,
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
/* Borrow mask (rows * cols) and optional pool depth (rows * cols * 2) for this call.
 * The scene owns the returned cells until it advances, resizes or is freed. */
const struct bm_sky_cell *bm_scene_advance(struct bm_scene *, int rows, int cols, const uint8_t *mask,
                                           const float *depth, uint32_t steps);

/* The preview owns the handle. Creation borrows rows*cols source cells
 * for the call. Drawing lends rows*cols output cells until draw or free. */
struct bm_dust;
struct bm_ink { uint8_t bits[16], rgb[3], span; };
struct bm_fragment { uint8_t dots, rgb[3], tone, erase; };
struct bm_dust *bm_dust_create(int rows, int cols, const struct bm_ink *ink, uint32_t seed);
const struct bm_fragment *bm_dust_draw(struct bm_dust *, float seconds);
void bm_dust_free(struct bm_dust *);
