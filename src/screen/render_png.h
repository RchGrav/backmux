#pragma once
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

/* The largest framebuffer backmux will render: 1 GiB of RGB. */
#define PNG_MAX_FB_BYTES ((uint64_t)1 << 30)

/* Encodes an in-place PNG scanline buffer (h rows, each 1 filter byte + w*3 RGB bytes) to f. */
int backmux_render_write_png_scanlines(uint8_t *px, int w, int h, FILE *f);
