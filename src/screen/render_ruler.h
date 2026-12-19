#pragma once
#include <stdbool.h>

/* Compute label positions before drawing any numbers. A regular label may
 * overlap both markers, so erasing it later could also erase a marker. */
struct ruler_label {
    int col, x, width;
};

static inline int digits_of(int n) {
    int d = 1;
    while (n >= 10) {
        n /= 10;
        d++;
    }
    return d;
}

static inline struct ruler_label ruler_label_at(int col, int cols, int lm, int right, int cw) {
    if (col >= cols) col = cols - 1;
    int width = digits_of(col) * cw;
    int x = lm + col * cw + (cw - width) / 2;
    if (x < lm) x = lm;
    if (x + width > right) x = right - width;
    return (struct ruler_label){col, x, width};
}

/* Move only the labels apart. Keep both ticks centered on the marked cells. */
static inline void separate_ruler_labels(struct ruler_label *mouse, struct ruler_label *cursor, int lm, int right) {
    if (mouse->col == cursor->col) {
        mouse->width = 0;
        return;
    }
    struct ruler_label *a = mouse->col < cursor->col ? mouse : cursor;
    struct ruler_label *b = a == mouse ? cursor : mouse;
    if (a->x + a->width <= b->x) return;
    int split = (a->x + a->width + b->x) / 2;
    if (split < lm + a->width) split = lm + a->width;
    if (split > right - b->width) split = right - b->width;
    a->x = split - a->width;
    b->x = split;
}

static inline bool ruler_label_overlaps(struct ruler_label label, int x, int w, int margin) {
    return label.width && x < label.x + label.width + margin && x + w > label.x - margin;
}
