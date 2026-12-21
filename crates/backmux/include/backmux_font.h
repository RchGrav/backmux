#pragma once
/* Hybrid font pack (BMF1) C ABI backed by crates/backmux/src/font/.
 * Unifont bitmaps and Noto Emoji 32x32 4bpp masks are unpacked lazily via
 * libth's Zstd decoder; vector glyphs render from the subsetted monospace TTF. */
#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define BACKMUX_EMOJI_PX 32

/* Copies 16 (narrow) or 32 (wide) bytes into out_bits. Returns false if absent. */
bool bm_font_unifont_glyph(uint32_t cp, uint8_t out_bits[32], uint8_t *out_wide);

/* Row shift to seat a combining mark above its base glyph's ink. */
int16_t bm_font_combining_shift(uint32_t base, uint32_t mark);

/* Static pointer to 512-byte 32x32 4bpp emoji mask, or NULL if absent. */
const uint8_t *bm_font_emoji_ptr(uint32_t cp);

/* Rasterizes cp into out_alpha (out_w * out_h, 0..255). Returns false to fall back. */
bool bm_font_rasterize_vector(uint32_t cp, uint8_t scale, uint8_t cells, uint8_t bold,
                              uint8_t *out_alpha, uint16_t out_w, uint16_t out_h);

#ifdef __cplusplus
}
#endif
