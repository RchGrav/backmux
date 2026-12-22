#pragma once
#include <stdint.h>
#include <stdbool.h>
struct backmux_cell;
struct bm_live_rows;
/* Pane owns the handle until free. Cell buffers are borrowed for one call.
 * Push copies cols cells and reports whether history still fits in memory.
 * Count prepares the layout for cols before draw.
 * Draw writes up to rows*cols cells and returns the number of rows filled. */
struct bm_live_rows *bm_live_rows_new(void);
void bm_live_rows_free(struct bm_live_rows *rows);
bool bm_live_rows_push(struct bm_live_rows *rows, int cols, const struct backmux_cell *cells);
uint64_t bm_live_rows_count(struct bm_live_rows *rows, int cols);
int bm_live_rows_draw(const struct bm_live_rows *rows, uint64_t top, int height, int cols, struct backmux_cell *out);
