#pragma once
#include <stdint.h>
#include <stdbool.h>
struct backmux_cell;
struct bm_live_rows;
/* Pane owns the handle until free. Cell buffers are borrowed for one call.
 * Push stores a row without default trailing padding. Count returns the
 * captured row count. Drawing clips or pads at the requested width.
 * Evicted reports total oldest lines evicted so callers can reconcile offsets.
 * Draw writes up to rows*cols cells and returns the number of rows filled. */
struct bm_live_rows *bm_live_rows_new(void);
/* The console borrows two distinct, non-null rings for each operation.
 * Append moves a burst of ordinary displacements and leaves staged empty.
 * Reconcile updates an ED3 replacement in place, sharing unchanged rows
 * with resident. Anchor and result are zero-based indices in their rings.
 * UINT64_MAX means no anchor or that the old row could not be located.
 * matched is a required output indicating a recognized transcript. */
void bm_live_rows_append(struct bm_live_rows *resident, struct bm_live_rows *staged);
uint64_t bm_live_rows_reconcile(const struct bm_live_rows *resident, struct bm_live_rows *replacement,
                                uint64_t anchor, bool *matched);
/* A snapshot shares immutable lines and may transfer to a worker.
 * Only one thread owns each ring handle. Free it like a ring. */
struct bm_live_rows *bm_live_rows_snapshot(const struct bm_live_rows *rows);
/* Match at most limit archived rows to the ring prefix. The synchronous
 * callback lends height*cols cells at scroll offset up until its next call
 * or return from overlap. It may return NULL on read failure. */
uint64_t bm_live_rows_overlap(const struct bm_live_rows *rows, uint64_t limit, int height, int cols,
                              void *ctx, const struct backmux_cell *(*page)(void *ctx, uint64_t up));
void bm_live_rows_free(struct bm_live_rows *rows);
bool bm_live_rows_push(struct bm_live_rows *rows, int cols, const struct backmux_cell *cells);
uint64_t bm_live_rows_count(struct bm_live_rows *rows, int cols);
uint64_t bm_live_rows_evicted(const struct bm_live_rows *rows);
int bm_live_rows_draw(const struct bm_live_rows *rows, uint64_t top, int height, int cols, struct backmux_cell *out);
