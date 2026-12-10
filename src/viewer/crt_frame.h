#pragma once
/* viewer/crt_frame.h - CRT (cathode-ray tube) monitor frame renderer for MP4
 * export. Ports crates/libth/web/crt.js (barrel bulge, inner black margin, RGB
 * color fringes, phosphor glow, scanlines, vignette) and web/player.html's
 * rounded dark bezel to pure C with a precomputed lookup table. */
#include <stddef.h>
#include <stdint.h>

enum { CRT_FRAME_W = 1280, CRT_FRAME_H = 768 };

struct crt_frame;

/* Allocates an empty CRT renderer context (call crt_frame_free to release). */
struct crt_frame *crt_frame_new(void);
void crt_frame_free(struct crt_frame *crt);

/* Renders a flat row-major RGB24 terminal framebuffer (src_w x src_h, with
 * cursor already drawn) through the CRT tube into a 1280x768 RGB24 frame.
 * Rebuilds the lookup table only when src_w or src_h changes.
 * Returns a pointer to the internal 1280*768*3 RGB24 buffer, or NULL on error. */
const uint8_t *crt_frame_render(struct crt_frame *crt, const uint8_t *src, int src_w, int src_h);
