#pragma once

/* One handle per compositor, released at close. The descriptor is borrowed.
 * Draw borrows rows * cols cells, pane descriptors, strings and theme for
 * this call. The worker owns its copies of harness IDs and SVG data. */
struct bm_watermarks;
struct backmux_cell;
struct bm_logo_pane {
    const char *harness;
    int x, y, width, height;
};
struct bm_logo_theme { uint8_t fg[3], bg[3]; };
struct bm_watermarks *bm_watermarks_new(void);
struct bm_paint;
void bm_watermarks_free(struct bm_watermarks *);
int bm_watermarks_fd(const struct bm_watermarks *);
bool bm_watermarks_ready(struct bm_watermarks *);
void bm_watermarks_draw(struct bm_watermarks *, struct backmux_cell *, int rows, int cols,
                        const struct bm_logo_pane *, size_t count, const struct bm_logo_theme *, const bool *chrome, struct bm_paint *paint);
