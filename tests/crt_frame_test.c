/* Unit tests for viewer/crt_frame.c: verify every corner pixel of the rounded
 * CRT bezel against a brute-force ellipse distance reference across extreme
 * aspect ratios (including 200x24 and 40x50). */
#include "backmux/config.h"
#include "crt_frame.h"
#include <math.h>

#define CRT_BEZEL_PAD 18
#define CRT_BEZEL_RIM 10.0
#define CRT_BEZEL_RGB 10u

static double brute_rounded_rect_dist(double x, double y, double cx, double cy,
                                      double hw, double hh, double rx, double ry) {
    static const double HALF_PI = 1.5707963267948966;
    enum { LUT_N = 16 };
    static bool lut_ready = false;
    static double lut_c[LUT_N + 1], lut_s[LUT_N + 1];

    double dx = fabs(x - cx) - (hw - rx);
    double dy = fabs(y - cy) - (hh - ry);
    if (dx <= 0.0 && dy <= 0.0) return dx > dy ? dx : dy;
    if (dx > 0.0 && dy <= 0.0) return dx - rx;
    if (dy > 0.0 && dx <= 0.0) return dy - ry;

    if (!lut_ready) {
        for (int i = 0; i <= LUT_N; i++) {
            double t = HALF_PI * (double)i / (double)LUT_N;
            lut_c[i] = cos(t);
            lut_s[i] = sin(t);
        }
        lut_ready = true;
    }

    /* For dx > 0, dy > 0, squared distance f(t) = (dx - rx cos t)^2 + (dy - ry sin t)^2
     * is strictly unimodal on [0, pi/2]. Bracket the minimum with a precomputed LUT
     * using squared-distance comparison (zero trig calls), then converge to <= 1e-14
     * with bracketed Newton-Raphson refinement (bisection fallback if out of bracket). */
    int best_i = 0;
    double best_d2 = 1e300;
    for (int i = 0; i <= LUT_N; i++) {
        double px = dx - rx * lut_c[i];
        double py = dy - ry * lut_s[i];
        double d2 = px * px + py * py;
        if (d2 < best_d2) {
            best_d2 = d2;
            best_i = i;
        }
    }

    double step = HALF_PI / (double)LUT_N;
    double lo = best_i > 0 ? (double)(best_i - 1) * step : 0.0;
    double hi = best_i < LUT_N ? (double)(best_i + 1) * step : HALF_PI;
    double t = best_i == 0 ? 0.5 * step : (best_i == LUT_N ? HALF_PI - 0.5 * step : (double)best_i * step);
    double diff = ry * ry - rx * rx;
    double rxdx = rx * dx, rydy = ry * dy;
    double ct = cos(t), st = sin(t);

    for (int iter = 0; iter < 52; iter++) {
        double g = diff * st * ct + rxdx * st - rydy * ct;
        if (g < 0.0) lo = t;
        else hi = t;
        if (hi - lo <= 1e-14) break;
        double gp = diff * (ct * ct - st * st) + rxdx * ct + rydy * st;
        double next = (gp > 0.0) ? (t - g / gp) : 0.5 * (lo + hi);
        if (next <= lo || next >= hi) next = 0.5 * (lo + hi);
        double dt = fabs(next - t);
        t = next;
        ct = cos(t);
        st = sin(t);
        if (dt <= 1e-14) break;
    }

    double px = dx - rx * ct, py = dy - ry * st;
    double d2 = px * px + py * py;
    double best_d = sqrt(d2 < best_d2 ? d2 : best_d2);
    double ex = dx / rx, ey = dy / ry;
    return (ex * ex + ey * ey < 1.0) ? -best_d : best_d;
}

static bool near_half_step(double v) {
    double frac = fabs(v - floor(v) - 0.5);
    return frac < 1e-3;
}

static int check_case(struct crt_frame *crt, const char *label, int src_w, int src_h) {
    uint8_t *src = calloc((size_t)src_w * (size_t)src_h * 3, 1);
    if (!src) {
        fprintf(stderr, "crt_frame_test: alloc failed for %s\n", label);
        return 1;
    }
    const uint8_t *out = crt_frame_render(crt, src, src_w, src_h);
    if (!out) {
        fprintf(stderr, "crt_frame_test: render failed for %s\n", label);
        free(src);
        return 1;
    }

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
    double cx = (double)tube_x + 0.5 * (double)tube_w;
    double cy = (double)tube_y + 0.5 * (double)tube_h;
    double hw = 0.5 * (double)tube_w, hh = 0.5 * (double)tube_h;
    double rx = 0.03 * (double)tube_w, ry = 0.04 * (double)tube_h;

    int mismatches = 0, checked = 0;
    for (int oy = 0; oy < CRT_FRAME_H; oy++) {
        for (int ox = 0; ox < CRT_FRAME_W; ox++) {
            double x = (double)ox + 0.5, y = (double)oy + 0.5;
            if (fabs(x - cx) <= hw - rx || fabs(y - cy) <= hh - ry) continue;
            checked++;
            double d = brute_rounded_rect_dist(x, y, cx, cy, hw, hh, rx, ry);
            uint8_t want = 0;
            bool boundary = false;
            if (d >= 0.5) {
                if (d <= CRT_BEZEL_RIM) want = (uint8_t)CRT_BEZEL_RGB;
                else if (d < CRT_BEZEL_RIM + 1.0) {
                    double v = (CRT_BEZEL_RIM + 1.0 - d) * CRT_BEZEL_RGB;
                    want = (uint8_t)lround(v);
                    boundary = near_half_step(v);
                } else {
                    want = 0;
                }
            } else if (d > -0.5) {
                double at_x = ((double)(ox - tube_x) + 0.5) / (double)tube_w;
                double at_y = 1.0 - ((double)(oy - tube_y) + 0.5) / (double)tube_h;
                double sx = 2.0 * at_x - 1.0, sy = 1.0 - 2.0 * at_y;
                double pull_x = fabs(sy) / 6.0, pull_y = fabs(sx) / 4.5;
                double ux = 0.5 + 0.53 * (sx + sx * pull_x * pull_x);
                double uy = 0.5 + 0.53 * (sy + sy * pull_y * pull_y);
                if (ux < 0.0 || ux > 1.0 || uy < 0.0 || uy > 1.0) {
                    double v = (0.5 + d) * CRT_BEZEL_RGB;
                    want = (uint8_t)lround(v);
                    boundary = near_half_step(v);
                }
            }
            const uint8_t *px = out + ((size_t)oy * CRT_FRAME_W + (size_t)ox) * 3;
            int diff = abs((int)px[0] - (int)want);
            if (px[0] != px[1] || px[0] != px[2] || (diff > 0 && !(boundary && diff <= 1))) {
                if (mismatches < 5) {
                    fprintf(stderr, "crt_frame_test: %s (%dx%d) mismatch at (%d,%d): d=%.6f got=(%u,%u,%u) want=%u\n",
                            label, src_w, src_h, ox, oy, d, px[0], px[1], px[2], want);
                }
                mismatches++;
            }
        }
    }

    /* Also verify a bright source never leaks past the bezel in corners and illuminates center. */
    memset(src, 240, (size_t)src_w * (size_t)src_h * 3);
    out = crt_frame_render(crt, src, src_w, src_h);
    const uint8_t *mid = out + ((size_t)(CRT_FRAME_H / 2) * CRT_FRAME_W + (size_t)(CRT_FRAME_W / 2)) * 3;
    if (mid[0] < 150 || mid[1] < 150 || mid[2] < 150) {
        fprintf(stderr, "crt_frame_test: %s center pixel too dim (%u,%u,%u)\n", label, mid[0], mid[1], mid[2]);
        mismatches++;
    }
    const uint8_t *corner = out;
    if (corner[0] > CRT_BEZEL_RGB || corner[1] > CRT_BEZEL_RGB || corner[2] > CRT_BEZEL_RGB) {
        fprintf(stderr, "crt_frame_test: %s outer corner leaked light (%u,%u,%u)\n", label, corner[0], corner[1], corner[2]);
        mismatches++;
    }

    free(src);
    if (mismatches > 0 || checked == 0) {
        fprintf(stderr, "crt_frame_test: FAIL %s (%d mismatches across %d corner pixels)\n", label, mismatches, checked);
        return 1;
    }
    return 0;
}

int main(void) {
    struct crt_frame *crt = crt_frame_new();
    if (!crt) {
        fprintf(stderr, "crt_frame_test: crt_frame_new failed\n");
        return 1;
    }
    static const struct {
        const char *label;
        int w, h;
    } cases[] = {
        {"200x24@1x", 1600, 384},
        {"200x24@2x", 3200, 768},
        {"40x50@2x", 640, 1600},
        {"160x24@1x", 1280, 384},
        {"24x60@2x", 384, 1920},
        {"1000x1000", 1000, 1000},
        {"80x24@2x", 1280, 768},
    };
    int rc = 0;
    for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); i++) {
        rc |= check_case(crt, cases[i].label, cases[i].w, cases[i].h);
    }
    crt_frame_free(crt);
    if (rc == 0) puts("crt_frame_test: PASS");
    return rc;
}
