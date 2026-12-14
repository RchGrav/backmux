#include "backmux/config.h"
#include "render_png.h"

#include <pthread.h>

/* Self-contained PNG encoder (fixed-Huffman deflate with greedy LZ77). */

static uint32_t crc_table[256];
static pthread_once_t crc_once = PTHREAD_ONCE_INIT;

static void crc_init(void) {
    for (uint32_t n = 0; n < 256; n++) {
        uint32_t c = n;
        for (int k = 0; k < 8; k++) c = (c & 1) ? 0xedb88320u ^ (c >> 1) : c >> 1;
        crc_table[n] = c;
    }
}

static uint32_t crc_update(uint32_t crc, const uint8_t *buf, size_t n) {
    for (size_t i = 0; i < n; i++) crc = crc_table[(crc ^ buf[i]) & 0xff] ^ (crc >> 8);
    return crc;
}

struct bitw {
    uint8_t *out;
    size_t len, cap;
    uint32_t acc;
    int nbits;
    bool oom;
};

static void bw_byte(struct bitw *w, uint8_t b) {
    if (w->len == w->cap) {
        size_t cap = w->cap ? w->cap * 2 : 65536;
        uint8_t *p = realloc(w->out, cap);
        if (!p) {
            w->oom = true;
            return;
        }
        w->out = p;
        w->cap = cap;
    }
    w->out[w->len++] = b;
}

static void bw_bits(struct bitw *w, uint32_t v, int n) { /* LSB-first */
    w->acc |= v << w->nbits;
    w->nbits += n;
    while (w->nbits >= 8) {
        bw_byte(w, (uint8_t)w->acc);
        w->acc >>= 8;
        w->nbits -= 8;
    }
}

static void bw_huff(struct bitw *w, uint32_t code, int n) { /* Huffman codes go MSB-first */
    uint32_t rev = 0;
    for (int i = 0; i < n; i++) rev |= ((code >> i) & 1) << (n - 1 - i);
    bw_bits(w, rev, n);
}

static void emit_literal(struct bitw *w, int sym) {
    if (sym < 144) bw_huff(w, 0x30 + sym, 8);
    else if (sym < 256) bw_huff(w, 0x190 + sym - 144, 9);
    else if (sym < 280) bw_huff(w, sym - 256, 7);
    else bw_huff(w, 0xc0 + sym - 280, 8);
}

static const uint16_t len_base[29] = {3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31,
                                      35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258};
static const uint8_t len_extra[29] = {0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0};
static const uint16_t dist_base[30] = {1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193,
                                       257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577};
static const uint8_t dist_extra[30] = {0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13};

static void emit_match(struct bitw *w, int len, int dist) {
    int li = 28;
    while (len_base[li] > len) li--;
    emit_literal(w, 257 + li);
    bw_bits(w, (uint32_t)(len - len_base[li]), len_extra[li]);
    int di = 29;
    while (dist_base[di] > dist) di--;
    bw_huff(w, (uint32_t)di, 5);
    bw_bits(w, (uint32_t)(dist - dist_base[di]), dist_extra[di]);
}

#define HASH_BITS 15
#define WINDOW 32768
#define MAX_CHAIN 48

/* zlib stream: one final fixed-Huffman block with greedy LZ77 matching. */
static int zlib_compress(const uint8_t *in, size_t n, uint8_t **out, size_t *out_len) {
    if (n > INT32_MAX) return -1; /* positions are kept as int32_t */
    struct bitw w = {0};
    int32_t *head = malloc(sizeof(int32_t) << HASH_BITS);
    int32_t *prev = malloc(sizeof(int32_t) * WINDOW);
    if (!head || !prev) {
        free(head);
        free(prev);
        return -1;
    }
    for (size_t i = 0; i < (1u << HASH_BITS); i++) head[i] = -1;
    bw_byte(&w, 0x78);
    bw_byte(&w, 0x01);
    bw_bits(&w, 1, 1); /* BFINAL */
    bw_bits(&w, 1, 2); /* fixed Huffman */
    size_t i = 0;
    while (i < n) {
        int best_len = 0, best_dist = 0;
        if (i + 3 <= n) {
            uint32_t h = ((uint32_t)in[i] << 10 ^ (uint32_t)in[i + 1] << 5 ^ in[i + 2]) & ((1u << HASH_BITS) - 1);
            int32_t cand = head[h];
            int chain = MAX_CHAIN;
            while (cand >= 0 && chain-- > 0 && i - (size_t)cand <= WINDOW - 1) {
                size_t max = n - i < 258 ? n - i : 258;
                size_t l = 0;
                while (l < max && in[cand + l] == in[i + l]) l++;
                if ((int)l > best_len) {
                    best_len = (int)l;
                    best_dist = (int)(i - (size_t)cand);
                    if (l == max) break;
                }
                cand = prev[cand % WINDOW];
            }
            prev[i % WINDOW] = head[h];
            head[h] = (int32_t)i;
        }
        if (best_len >= 3) {
            emit_match(&w, best_len, best_dist);
            for (size_t k = 1; k < (size_t)best_len && i + k + 3 <= n; k++) {
                size_t p = i + k;
                uint32_t h = ((uint32_t)in[p] << 10 ^ (uint32_t)in[p + 1] << 5 ^ in[p + 2]) & ((1u << HASH_BITS) - 1);
                prev[p % WINDOW] = head[h];
                head[h] = (int32_t)p;
            }
            i += (size_t)best_len;
        } else {
            emit_literal(&w, in[i]);
            i++;
        }
    }
    emit_literal(&w, 256);
    if (w.nbits) bw_bits(&w, 0, 8 - w.nbits);
    uint32_t a = 1, b = 0;
    for (size_t k = 0; k < n; k++) {
        a = (a + in[k]) % 65521;
        b = (b + a) % 65521;
    }
    uint32_t adler = b << 16 | a;
    for (int k = 3; k >= 0; k--) bw_byte(&w, (uint8_t)(adler >> (8 * k)));
    free(head);
    free(prev);
    if (w.oom) {
        free(w.out);
        return -1;
    }
    *out = w.out;
    *out_len = w.len;
    return 0;
}

static int write_chunk(FILE *f, const char *type, const uint8_t *data, size_t n) {
    uint8_t hdr[8] = {(uint8_t)(n >> 24), (uint8_t)(n >> 16), (uint8_t)(n >> 8), (uint8_t)n,
                      (uint8_t)type[0], (uint8_t)type[1], (uint8_t)type[2], (uint8_t)type[3]};
    uint32_t crc = crc_update(0xffffffffu, hdr + 4, 4);
    crc = crc_update(crc, data, n) ^ 0xffffffffu;
    uint8_t tail[4] = {(uint8_t)(crc >> 24), (uint8_t)(crc >> 16), (uint8_t)(crc >> 8), (uint8_t)crc};
    if (fwrite(hdr, 1, 8, f) != 8 || (n && fwrite(data, 1, n, f) != n) || fwrite(tail, 1, 4, f) != 4) return -1;
    return 0;
}

/* Filters the framebuffer in place (laid out as PNG scanlines), so the image
 * is held once, not twice: a 1000x1000 screen is 384 MB of pixels. */
int backmux_render_write_png_scanlines(uint8_t *px, int w, int h, FILE *f) {
    pthread_once(&crc_once, crc_init);
    size_t stride = (size_t)w * 3 + 1;
    for (int y = 0; y < h; y++) {
        uint8_t *row = px + (size_t)y * stride + 1;
        row[-1] = 1; /* Sub filter: flat runs become zeros; right to left keeps the left neighbor intact */
        for (size_t i = (size_t)w * 3; i-- > 3;) row[i] = (uint8_t)(row[i] - row[i - 3]);
    }
    uint8_t *z = NULL;
    size_t zn = 0;
    int rc = zlib_compress(px, stride * (size_t)h, &z, &zn);
    if (rc != 0) return -1;
    static const uint8_t sig[8] = {0x89, 'P', 'N', 'G', '\r', '\n', 0x1a, '\n'};
    uint8_t ihdr[13] = {(uint8_t)(w >> 24), (uint8_t)(w >> 16), (uint8_t)(w >> 8), (uint8_t)w,
                        (uint8_t)(h >> 24), (uint8_t)(h >> 16), (uint8_t)(h >> 8), (uint8_t)h,
                        8, 2, 0, 0, 0};
    rc = (fwrite(sig, 1, 8, f) == 8 && write_chunk(f, "IHDR", ihdr, 13) == 0 && write_chunk(f, "IDAT", z, zn) == 0 &&
          write_chunk(f, "IEND", NULL, 0) == 0)
             ? 0
             : -1;
    free(z);
    return rc;
}
