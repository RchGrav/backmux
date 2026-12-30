#pragma once
#include <stdint.h>
#include <stdbool.h>
struct backmux_cell;
struct bm_live_rows;
/* Pane owns the handle until free. Cell buffers are borrowed for one call.
 * Push copies cols cells into a bounded ring buffer and reports whether the
 * row was accepted. Count prepares the layout for cols before draw.
 * Evicted reports total oldest lines evicted so callers can reconcile offsets.
 * Draw writes up to rows*cols cells and returns the number of rows filled. */
struct bm_live_rows *bm_live_rows_new(void);
/* Snapshot shares immutable lines on the compositor thread. Free it like a ring.
 * Overlap borrows height*cols archive cells ending at its history boundary
 * and returns the number of leading ring rows already in that archive. */
struct bm_live_rows *bm_live_rows_snapshot(const struct bm_live_rows *rows);
uint64_t bm_live_rows_overlap(const struct bm_live_rows *rows, const struct backmux_cell *cells,
                              int height, int cols, uint64_t limit);
void bm_live_rows_free(struct bm_live_rows *rows);
bool bm_live_rows_push(struct bm_live_rows *rows, int cols, const struct backmux_cell *cells);
uint64_t bm_live_rows_count(struct bm_live_rows *rows, int cols);
uint64_t bm_live_rows_evicted(const struct bm_live_rows *rows);
int bm_live_rows_draw(const struct bm_live_rows *rows, uint64_t top, int height, int cols, struct backmux_cell *out);
