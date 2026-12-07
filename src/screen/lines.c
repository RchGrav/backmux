/* screen/lines.c - box-drawing lines on a grid of cells, light and heavy,
 * joined into one piece per cell (include/backmux/screen.h).
 *
 * Each cell keeps a weight for each of its four arms: up, down, left and
 * right, each none, light or heavy. A line sets the arms along it, and a
 * cell where lines meet is drawn as the one piece with all their arms.
 * Unicode's box-drawing block (U+2500 to U+257F) has a piece for every mix
 * of light and heavy arms, so a heavy box laid over light lines stays one
 * closed box and still shows where each light line meets it. Why weights
 * per arm and not one glyph per cell: two lines drawn into the same cell
 * then join, in any order. */
#include "backmux/config.h"
#include "backmux/screen.h"

/* The arms of a cell, two bits each: up 6, down 4, left 2, right 0. */
#define ARM_SHIFT(dir) ((dir) == BACKMUX_LINE_UP ? 6 : (dir) == BACKMUX_LINE_DOWN ? 4 : (dir) == BACKMUX_LINE_LEFT ? 2 : 0)

void backmux_lines_init(struct backmux_lines *l, uint8_t *cells, int w, int h) {
    l->w = w > 0 ? w : 0;
    l->h = h > 0 ? h : 0;
    l->cell = cells;
    memset(cells, 0, (size_t)l->w * (size_t)l->h);
}

static uint8_t *cell_at(const struct backmux_lines *l, int x, int y) {
    return x >= 0 && y >= 0 && x < l->w && y < l->h ? &l->cell[(size_t)y * (size_t)l->w + (size_t)x] : NULL;
}

int backmux_lines_arm(const struct backmux_lines *l, int x, int y, unsigned dir) {
    const uint8_t *c = cell_at(l, x, y);
    return c ? (*c >> ARM_SHIFT(dir)) & 3 : 0;
}

/* An arm gets the heavier of its weight and w. */
static void raise_arm(struct backmux_lines *l, int x, int y, unsigned dir, int w) {
    uint8_t *c = cell_at(l, x, y);
    int s = ARM_SHIFT(dir);
    if (c && ((*c >> s) & 3) < w) *c = (uint8_t)((*c & ~(3 << s)) | (w << s));
}

void backmux_lines_hline(struct backmux_lines *l, int y, int x0, int x1, int weight) {
    if (x0 > x1) {
        int t = x0;
        x0 = x1, x1 = t;
    }
    for (int x = x0 < 0 ? 0 : x0; x <= x1 && x < l->w; x++) {
        if (x > x0) raise_arm(l, x, y, BACKMUX_LINE_LEFT, weight);
        if (x < x1) raise_arm(l, x, y, BACKMUX_LINE_RIGHT, weight);
    }
}

void backmux_lines_vline(struct backmux_lines *l, int x, int y0, int y1, int weight) {
    if (y0 > y1) {
        int t = y0;
        y0 = y1, y1 = t;
    }
    for (int y = y0 < 0 ? 0 : y0; y <= y1 && y < l->h; y++) {
        if (y > y0) raise_arm(l, x, y, BACKMUX_LINE_UP, weight);
        if (y < y1) raise_arm(l, x, y, BACKMUX_LINE_DOWN, weight);
    }
}

void backmux_lines_rect(struct backmux_lines *l, int x, int y, int w, int h, int weight) {
    if (w < 2 || h < 2) return;
    backmux_lines_hline(l, y, x, x + w - 1, weight);
    backmux_lines_hline(l, y + h - 1, x, x + w - 1, weight);
    backmux_lines_vline(l, x, y, y + h - 1, weight);
    backmux_lines_vline(l, x + w - 1, y, y + h - 1, weight);
}

void backmux_lines_cut(struct backmux_lines *l, int x, int y, int w, int h) {
    for (int cy = y; cy < y + h; cy++)
        for (int cx = x; cx < x + w; cx++) {
            uint8_t *c = cell_at(l, cx, cy);
            if (!c) continue;
            if (cy > y) *c &= (uint8_t)~(3 << ARM_SHIFT(BACKMUX_LINE_UP));
            if (cy < y + h - 1) *c &= (uint8_t)~(3 << ARM_SHIFT(BACKMUX_LINE_DOWN));
            if (cx > x) *c &= (uint8_t)~(3 << ARM_SHIFT(BACKMUX_LINE_LEFT));
            if (cx < x + w - 1) *c &= (uint8_t)~(3 << ARM_SHIFT(BACKMUX_LINE_RIGHT));
        }
}

int backmux_lines_weight(const struct backmux_lines *l, int x, int y) {
    int w = 0;
    for (unsigned dir = 1; dir <= 8; dir <<= 1) {
        int a = backmux_lines_arm(l, x, y, dir);
        if (a > w) w = a;
    }
    return w;
}

uint32_t backmux_line_piece(int up, int down, int left, int right) {
    static const uint16_t piece[81] = { /* by arm weight: up * 27 + down * 9 + left * 3 + right */
        0x0000, 0x2576, 0x257a, 0x2574, 0x2500, 0x257c, 0x2578, 0x257e, 0x2501,
        0x2577, 0x250c, 0x250d, 0x2510, 0x252c, 0x252e, 0x2511, 0x252d, 0x252f,
        0x257b, 0x250e, 0x250f, 0x2512, 0x2530, 0x2532, 0x2513, 0x2531, 0x2533,
        0x2575, 0x2514, 0x2515, 0x2518, 0x2534, 0x2536, 0x2519, 0x2535, 0x2537,
        0x2502, 0x251c, 0x251d, 0x2524, 0x253c, 0x253e, 0x2525, 0x253d, 0x253f,
        0x257d, 0x251f, 0x2522, 0x2527, 0x2541, 0x2546, 0x252a, 0x2545, 0x2548,
        0x2579, 0x2516, 0x2517, 0x251a, 0x2538, 0x253a, 0x251b, 0x2539, 0x253b,
        0x257f, 0x251e, 0x2521, 0x2526, 0x2540, 0x2544, 0x2529, 0x2543, 0x2547,
        0x2503, 0x2520, 0x2523, 0x2528, 0x2542, 0x254a, 0x252b, 0x2549, 0x254b,
    };
    if (up < 0 || up > 2 || down < 0 || down > 2 || left < 0 || left > 2 || right < 0 || right > 2) return 0;
    return piece[up * 27 + down * 9 + left * 3 + right];
}

uint32_t backmux_lines_piece(const struct backmux_lines *l, int x, int y) {
    return backmux_line_piece(backmux_lines_arm(l, x, y, BACKMUX_LINE_UP), backmux_lines_arm(l, x, y, BACKMUX_LINE_DOWN),
                              backmux_lines_arm(l, x, y, BACKMUX_LINE_LEFT), backmux_lines_arm(l, x, y, BACKMUX_LINE_RIGHT));
}
