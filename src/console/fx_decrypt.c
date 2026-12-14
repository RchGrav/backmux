/* console/fx_decrypt.c - the frame decrypts itself: for a terminal attaching.
 *
 * Every cell with text starts as a churning cipher character in a dim
 * green. One by one, in a ragged sweep from left to right, each cell locks
 * onto its own character: it flashes white and cools to its own colors.
 * Blank cells stay blank. About 1.2 s; then the effect ends by itself.
 *
 * Each cell's lock time comes from a hash of its place, so the effect keeps
 * no state per cell and text that appears while it runs is decrypted too. */
#include "fx_internal.h"

#define START_S 0.12f /* nothing locks before this */
#define SPREAD_S 0.68f /* the sweep's length */
#define JITTER_S 0.23f /* how far a cell's lock strays from the sweep */
#define FLASH_S 0.19f
#define END_S (START_S + SPREAD_S + JITTER_S + FLASH_S)

static const struct fx_rgb CIPHER_DIM = {0x14, 0x5a, 0x40}, CIPHER = {0x46, 0xe0, 0x9c}, LOCK = {0xf2, 0xff, 0xf6};

/* Printable ASCII and a few narrow symbols: no character that a terminal
 * might draw two columns wide. */
static const uint32_t CIPHERS[] = {'#', '$', '%', '&', '*', '+', '=', '?', '@', '0', '1', '7', '9', 'A', 'F', 'K', 'X',
                                   'Z', 'x', 'k', '<', '>', '/', '\\', '|', ':', ';', '~', 0x28a5, 0x285a, 0x00a7,
                                   0x00b1, 0x00d7, 0x03a3, 0x03a9, 0x03bb, 0x2206, 0x2261};
#define NCIPHERS ((int)(sizeof(CIPHERS) / sizeof(CIPHERS[0])))

static void decrypt_step(struct fx *f, const struct backmux_snapshot *in) {
    (void)in;
    if (f->t >= END_S) fx_set_phase(f, FX_OFF);
}

static void decrypt_paint(struct fx *f, const struct backmux_snapshot *in, const struct backmux_snapshot *under,
                          struct backmux_snapshot *out) {
    (void)under;
    for (int r = 0; r < f->rows; r++)
        for (int c = 0; c < f->cols; c++) {
            const struct backmux_cell *src = fx_get(in, r, c);
            if ((!fx_has_text(src) && src->width != 0) || (src->attrs & BACKMUX_ATTR_REVERSE)) continue;
            int lead = src->width == 0 && c ? c - 1 : c;
            uint32_t h = fx_hash3(0xdec1u, lead, r, 0);
            float sweep = (float)lead / (float)(f->cols > 1 ? f->cols - 1 : 1);
            sweep = 0.85f * sweep + 0.15f * (float)r / f->rows;
            float line = (float)(fx_hash3(0x311au, 0, r, 0) & 255) / 255;
            float lock = START_S + sweep * SPREAD_S + (line * 0.70f + 0.30f * (h & 255) / 255) * JITTER_S;
            float since = f->t - lock;
            struct backmux_cell *d = fx_at(out, r, c);
            if (since >= 0.0f) { /* locked: a flash that cools to the cell's own look */
                float k = 1.0f - fx_clamp01(since / FLASH_S);
                struct fx_rgb glow = fx_lerp(CIPHER, LOCK, k * k);
                fx_light(f, d, glow, k, k * k * 0.16f);
                continue;
            }
            if (src->width == 0) continue; /* the right half follows its left half */
            /* still a cipher: a new character every few steps, at each cell's own pace */
            int tick = (int)(f->t * (14.0f + (float)(h >> 28) * 2.0f));
            uint32_t g = fx_hash3(0xc1f3u, c, r, tick);
            float near = fx_clamp01(1.0f + since / 0.5f); /* brighter as its lock comes */
            struct fx_rgb fg = fx_lerp(CIPHER_DIM, CIPHER, 0.3f + 0.7f * near * (float)(g >> 24) / 255.0f);
            float charge = fx_smoothstep(-0.16f, 0.0f, since);
            fg = fx_lerp(fg, CIPHER, charge);
            uint32_t ch = since > -0.08f ? (uint32_t)"0123456789ABCDEF"[h % 16] : CIPHERS[g % NCIPHERS];
            fx_glyph(out, r, c, ch, fg, NULL);
            if (src->width == 2 && c + 1 < f->cols) /* a wide character is two ciphers until it locks */
                fx_glyph(out, r, c + 1, CIPHERS[(g >> 8) % NCIPHERS], fg, NULL);
        }
}

const struct fx_ops fx_decrypt_ops = {
    .name = "decrypt",
    .step = decrypt_step,
    .paint = decrypt_paint,
};
