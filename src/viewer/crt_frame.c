/* viewer/crt_frame.c - CRT tube shader ported from crates/libth/web/crt.js.
 *
 * Precomputes the bezel, rounded glass edge, inner black margin, barrel warp,
 * scanlines, and vignette into a compact active-pixel lookup table once per
 * source size. Each frame runs a sequential RGB-fringe + phosphor-glow pass
 * over the flat source, then one bilinear lookup per active output pixel. */
#include "backmux/config.h"
#include "crt_frame.h"
#include <math.h>

/* Matches web/player.html: border-radius 3% / 4%, 10px #0a0a0a bezel rim
 * inside a black shadow. Margin reserves room for the bezel on all sides. */
#define CRT_BEZEL_PAD 18
#define CRT_BEZEL_RIM 10.0
#define CRT_BEZEL_RGB 10u

/* Precomputed active output pixel: dst byte offset, top-left source pixel
 * index in the filtered buffer, 7-bit bilinear weights (0..128), and
 * combined scanline * vignette * 1.12 * edge-AA gain scaled for /40 >> 16. */
struct crt_tap {
    uint32_t dst_off;
    uint32_t src_idx;
    uint8_t wx;
    uint8_t wy;
    uint16_t gain;
};

struct crt_frame {
    int src_w, src_h;
    int dx, gx, gy;        /* RGB fringe and glow offsets in source pixels */
    size_t ntaps;
    struct crt_tap *taps;
    uint16_t *filt;        /* src_w * src_h * 3 pre-filtered HDR RGB (x40) */
    uint8_t *out;          /* CRT_FRAME_W * CRT_FRAME_H * 3 RGB24 */
};

struct crt_frame *crt_frame_new(void) {
    struct crt_frame *crt = calloc(1, sizeof(*crt));
    if (!crt) return NULL;
    crt->out = malloc((size_t)CRT_FRAME_W * CRT_FRAME_H * 3);
    if (!crt->out) {
        free(crt);
        return NULL;
    }
    return crt;
}

void crt_frame_free(struct crt_frame *crt) {
    if (!crt) return;
    free(crt->taps);
    free(crt->filt);
    free(crt->out);
    free(crt);
}

/* Exact signed pixel distance outside the rounded tube rectangle (<= 0 inside).
 * In the corner quadrant (dx > 0, dy > 0), the closest point (rx*cos t, ry*sin t)
 * on the quarter-ellipse solves g(t) = (ry^2 - rx^2)*sin(t)*cos(t) + rx*dx*sin(t)
 * - ry*dy*cos(t) = 0. Since g(t)/(sin t * cos t) is strictly increasing on
 * (0, pi/2) with g(0) < 0 < g(pi/2), bisection finds the unique closest point
 * at any aspect ratio without diverging. */
static double rounded_rect_dist(double x, double y, double cx, double cy, double hw, double hh, double rx, double ry) {
    static const double HALF_PI = 1.5707963267948966;
    double dx = fabs(x - cx) - (hw - rx);
    double dy = fabs(y - cy) - (hh - ry);
    if (dx <= 0.0 && dy <= 0.0) return dx > dy ? dx : dy;
    if (dx > 0.0 && dy <= 0.0) return dx - rx;
    if (dy > 0.0 && dx <= 0.0) return dy - ry;
    double diff = ry * ry - rx * rx;
    double lo = 0.0, hi = HALF_PI;
    for (int i = 0; i < 28; i++) {
        double mid = 0.5 * (lo + hi);
        double ct = cos(mid), st = sin(mid);
        double g = diff * st * ct + rx * dx * st - ry * dy * ct;
        if (g < 0.0) lo = mid;
        else hi = mid;
    }
    double t = 0.5 * (lo + hi);
    double px = rx * cos(t), py = ry * sin(t);
    double dist = hypot(dx - px, dy - py);
    double ex = dx / rx, ey = dy / ry;
    return (ex * ex + ey * ey < 1.0) ? -dist : dist;
}

static int build_lut(struct crt_frame *crt, int src_w, int src_h) {
    if (src_w < 2 || src_h < 2) return -1;
    int max_w = CRT_FRAME_W - 2 * CRT_BEZEL_PAD;
    int max_h = CRT_FRAME_H - 2 * CRT_BEZEL_PAD;
    int tube_w, tube_h;
    if ((int64_t)src_w * max_h >= (int64_t)src_h * max_w) {
        tube_w = max_w;
        tube_h = (int)lround((double)max_w * (double)src_h / (double)src_w);
    } else {
        tube_h = max_h;
        tube_w = (int)lround((double)max_h * (double)src_w / (double)src_h);
    }
    if (tube_w < 16) tube_w = 16;
    if (tube_h < 16) tube_h = 16;
    int tube_x = (CRT_FRAME_W - tube_w) / 2;
    int tube_y = (CRT_FRAME_H - tube_h) / 2;

    size_t max_taps = (size_t)tube_w * (size_t)tube_h;
    struct crt_tap *taps = malloc(max_taps * sizeof(*taps));
    uint16_t *filt = malloc((size_t)src_w * (size_t)src_h * 3 * sizeof(*filt));
    if (!taps || !filt) {
        free(taps);
        free(filt);
        return -1;
    }

    double cx = (double)tube_x + 0.5 * (double)tube_w;
    double cy = (double)tube_y + 0.5 * (double)tube_h;
    double hw = 0.5 * (double)tube_w, hh = 0.5 * (double)tube_h;
    double rx = 0.03 * (double)tube_w, ry = 0.04 * (double)tube_h;
    size_t ntaps = 0;

    for (int oy = 0; oy < CRT_FRAME_H; oy++) {
        uint8_t *row = crt->out + (size_t)oy * CRT_FRAME_W * 3;
        for (int ox = 0; ox < CRT_FRAME_W; ox++) {
            double dist = rounded_rect_dist((double)ox + 0.5, (double)oy + 0.5, cx, cy, hw, hh, rx, ry);
            uint8_t *px = row + (size_t)ox * 3;
            if (dist >= 0.5) {
                uint8_t c;
                if (dist <= CRT_BEZEL_RIM) c = (uint8_t)CRT_BEZEL_RGB;
                else if (dist < CRT_BEZEL_RIM + 1.0) c = (uint8_t)lround((CRT_BEZEL_RIM + 1.0 - dist) * CRT_BEZEL_RGB);
                else c = 0;
                px[0] = px[1] = px[2] = c;
                continue;
            }
            double inside = dist <= -0.5 ? 1.0 : 0.5 - dist;
            /* Normalized tube coords: at.x in [0,1] left-to-right, at.y in [0,1] bottom-to-top. */
            double at_x = ((double)(ox - tube_x) + 0.5) / (double)tube_w;
            double at_y = 1.0 - ((double)(oy - tube_y) + 0.5) / (double)tube_h;
            /* Barrel bulge and 1.06 inner black margin (web/crt.js bend() + main()). */
            double sx = 2.0 * at_x - 1.0;
            double sy = 1.0 - 2.0 * at_y;
            double pull_x = fabs(sy) / 6.0;
            double pull_y = fabs(sx) / 4.5;
            double ux = 0.5 + 0.53 * (sx + sx * pull_x * pull_x);
            double uy = 0.5 + 0.53 * (sy + sy * pull_y * pull_y);
            if (ux < 0.0 || ux > 1.0 || uy < 0.0 || uy > 1.0) {
                uint8_t c = (uint8_t)lround((1.0 - inside) * CRT_BEZEL_RGB);
                px[0] = px[1] = px[2] = c;
                continue;
            }
            /* Scanlines and vignette (web/crt.js main()). */
            double frag_y = (double)(tube_h - 1 - (oy - tube_y)) + 0.5;
            double scan = 0.82 + 0.18 * sin(frag_y * 2.0944);
            double edge = 16.0 * at_x * at_y * (1.0 - at_x) * (1.0 - at_y);
            double vig = edge > 0.0 ? pow(edge, 0.22) : 0.0;
            double gain = scan * vig * 1.12 * inside;
            long gq = lround(gain * (65536.0 / 40.0));
            if (gq < 0) gq = 0;
            if (gq > 65535) gq = 65535;

            /* GL_LINEAR with GL_CLAMP_TO_EDGE on src_w x src_h. */
            double fx = ux * (double)src_w - 0.5;
            double fy = uy * (double)src_h - 0.5;
            if (fx < 0.0) fx = 0.0;
            if (fy < 0.0) fy = 0.0;
            if (fx > (double)(src_w - 1)) fx = (double)(src_w - 1);
            if (fy > (double)(src_h - 1)) fy = (double)(src_h - 1);
            int x0 = (int)floor(fx), y0 = (int)floor(fy);
            int wx, wy;
            if (x0 >= src_w - 1) {
                x0 = src_w - 2;
                wx = 128;
            } else {
                wx = (int)lround((fx - (double)x0) * 128.0);
            }
            if (y0 >= src_h - 1) {
                y0 = src_h - 2;
                wy = 128;
            } else {
                wy = (int)lround((fy - (double)y0) * 128.0);
            }
            taps[ntaps++] = (struct crt_tap){
                .dst_off = (uint32_t)(((size_t)oy * CRT_FRAME_W + (size_t)ox) * 3),
                .src_idx = (uint32_t)(((size_t)y0 * (size_t)src_w + (size_t)x0) * 3),
                .wx = (uint8_t)wx,
                .wy = (uint8_t)wy,
                .gain = (uint16_t)gq,
            };
        }
    }

    int dx = (int)lround((double)src_w / (double)tube_w);
    int gx = (int)lround(2.0 * (double)src_w / (double)tube_w);
    int gy = (int)lround(2.0 * (double)src_h / (double)tube_h);
    crt->dx = dx < 1 ? 1 : dx;
    crt->gx = gx < 1 ? 1 : gx;
    crt->gy = gy < 1 ? 1 : gy;
    free(crt->taps);
    free(crt->filt);
    crt->taps = taps;
    crt->ntaps = ntaps;
    crt->filt = filt;
    crt->src_w = src_w;
    crt->src_h = src_h;
    return 0;
}

static inline int clamp_i(int v, int hi) {
    return v < 0 ? 0 : v > hi ? hi : v;
}

/* Pre-filter flat RGB24 source with chromatic aberration (R +dx, G 0, B -dx)
 * and 4-tap phosphor glow (+0.3 * avg of ±gx, ±gy), scaled by 40 in uint16_t. */
static void prefilter_source(const struct crt_frame *crt, const uint8_t *src) {
    int w = crt->src_w, h = crt->src_h;
    int dx = crt->dx, gx = crt->gx, gy = crt->gy;
    size_t row_bytes = (size_t)w * 3;
    uint16_t *dst = crt->filt;

    for (int y = 0; y < h; y++) {
        const uint8_t *r0 = src + (size_t)y * row_bytes;
        const uint8_t *rm = src + (size_t)clamp_i(y - gy, h - 1) * row_bytes;
        const uint8_t *rp = src + (size_t)clamp_i(y + gy, h - 1) * row_bytes;
        uint16_t *out = dst + (size_t)y * row_bytes;
        int fast_lo = gx > dx ? gx : dx;
        int fast_hi = w - fast_lo;
        if (fast_lo > fast_hi) fast_lo = fast_hi = 0;

        for (int x = 0; x < fast_lo; x++) {
            const uint8_t *c = r0 + (size_t)x * 3;
            const uint8_t *cr = r0 + (size_t)clamp_i(x + dx, w - 1) * 3;
            const uint8_t *cb = r0 + (size_t)clamp_i(x - dx, w - 1) * 3;
            const uint8_t *gm = r0 + (size_t)clamp_i(x - gx, w - 1) * 3;
            const uint8_t *gp = r0 + (size_t)clamp_i(x + gx, w - 1) * 3;
            const uint8_t *gu = rm + (size_t)x * 3;
            const uint8_t *gd = rp + (size_t)x * 3;
            uint16_t *o = out + (size_t)x * 3;
            o[0] = (uint16_t)(cr[0] * 40u + (gm[0] + gp[0] + gu[0] + gd[0]) * 3u);
            o[1] = (uint16_t)(c[1] * 40u + (gm[1] + gp[1] + gu[1] + gd[1]) * 3u);
            o[2] = (uint16_t)(cb[2] * 40u + (gm[2] + gp[2] + gu[2] + gd[2]) * 3u);
        }
        size_t dx3 = (size_t)dx * 3, gx3 = (size_t)gx * 3;
        for (int x = fast_lo; x < fast_hi; x++) {
            size_t i = (size_t)x * 3;
            const uint8_t *c = r0 + i, *gu = rm + i, *gd = rp + i;
            uint16_t *o = out + i;
            o[0] = (uint16_t)(c[dx3] * 40u + (c[-(ptrdiff_t)gx3] + c[gx3] + gu[0] + gd[0]) * 3u);
            o[1] = (uint16_t)(c[1] * 40u + (c[1 - (ptrdiff_t)gx3] + c[1 + gx3] + gu[1] + gd[1]) * 3u);
            o[2] = (uint16_t)(c[2 - (ptrdiff_t)dx3] * 40u + (c[2 - (ptrdiff_t)gx3] + c[2 + gx3] + gu[2] + gd[2]) * 3u);
        }
        for (int x = fast_hi; x < w; x++) {
            const uint8_t *c = r0 + (size_t)x * 3;
            const uint8_t *cr = r0 + (size_t)clamp_i(x + dx, w - 1) * 3;
            const uint8_t *cb = r0 + (size_t)clamp_i(x - dx, w - 1) * 3;
            const uint8_t *gm = r0 + (size_t)clamp_i(x - gx, w - 1) * 3;
            const uint8_t *gp = r0 + (size_t)clamp_i(x + gx, w - 1) * 3;
            const uint8_t *gu = rm + (size_t)x * 3;
            const uint8_t *gd = rp + (size_t)x * 3;
            uint16_t *o = out + (size_t)x * 3;
            o[0] = (uint16_t)(cr[0] * 40u + (gm[0] + gp[0] + gu[0] + gd[0]) * 3u);
            o[1] = (uint16_t)(c[1] * 40u + (gm[1] + gp[1] + gu[1] + gd[1]) * 3u);
            o[2] = (uint16_t)(cb[2] * 40u + (gm[2] + gp[2] + gu[2] + gd[2]) * 3u);
        }
    }
}

const uint8_t *crt_frame_render(struct crt_frame *crt, const uint8_t *src, int src_w, int src_h) {
    if (!crt || !src) return NULL;
    if (crt->src_w != src_w || crt->src_h != src_h) {
        if (build_lut(crt, src_w, src_h) != 0) return NULL;
    }
    prefilter_source(crt, src);

    const uint16_t *filt = crt->filt;
    uint8_t *out = crt->out;
    size_t row_stride = (size_t)src_w * 3;
    const struct crt_tap *taps = crt->taps;
    size_t ntaps = crt->ntaps;

    for (size_t i = 0; i < ntaps; i++) {
        const struct crt_tap t = taps[i];
        const uint16_t *p00 = filt + t.src_idx;
        const uint16_t *p10 = p00 + 3;
        const uint16_t *p01 = p00 + row_stride;
        const uint16_t *p11 = p01 + 3;
        uint32_t wx = t.wx, wy = t.wy, ix = 128u - wx, iy = 128u - wy;
        uint32_t w00 = ix * iy, w10 = wx * iy, w01 = ix * wy, w11 = wx * wy;
        uint32_t g = t.gain;
        uint8_t *d = out + t.dst_off;

        uint32_t r = ((w00 * p00[0] + w10 * p10[0] + w01 * p01[0] + w11 * p11[0]) >> 14) * g + 32768u;
        uint32_t gr = ((w00 * p00[1] + w10 * p10[1] + w01 * p01[1] + w11 * p11[1]) >> 14) * g + 32768u;
        uint32_t b = ((w00 * p00[2] + w10 * p10[2] + w01 * p01[2] + w11 * p11[2]) >> 14) * g + 32768u;
        r >>= 16;
        gr >>= 16;
        b >>= 16;
        d[0] = r > 255u ? 255u : (uint8_t)r;
        d[1] = gr > 255u ? 255u : (uint8_t)gr;
        d[2] = b > 255u ? 255u : (uint8_t)b;
    }
    return out;
}
