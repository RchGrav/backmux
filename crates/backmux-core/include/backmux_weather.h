#pragma once
#include <stdint.h>

/* One pane owns each simulation from create to free. The solid mask is
 * borrowed for the call only. Depths are borrowed until the next mutation,
 * in Braille dots, two horizontal samples per terminal cell, row major. */
struct bm_pool;
struct bm_pool *bm_pool_create(void);
void bm_pool_free(struct bm_pool *);
/* Both arrays are borrowed until the next pool mutation. Cover is the
 * fraction underwater per cell (0..255), including submerged glyphs. */
struct bm_water { const float *depth; const uint8_t *cover; uint8_t full; };
struct bm_water bm_pool_step(struct bm_pool *, int rows, int cols, const uint8_t *solid);
void bm_pool_add(struct bm_pool *, int row, int dot_x, float volume);

/* One visual sample per cell. A call borrows the mask for rows*cols bytes,
 * then lends its result until the next update or destruction. */
enum bm_scene_kind { BM_SNOW, BM_SAND, BM_FLOCK, BM_SUN };
struct bm_scene;
struct bm_sky_cell { uint8_t dots, tone, light; };
struct bm_scene *bm_scene_create(int kind, uint32_t seed);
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
