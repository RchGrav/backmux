#pragma once
/* Per-stream line coalescing for non-TTY pipe screen/recording capture.
 * Buffers remain owned by the opaque handle; callbacks borrow emitted slices
 * only for the duration of the callback invocation. */
#include <stddef.h>
#include <stdint.h>

struct bm_pipe_lines;
typedef void (*bm_pipe_emit_fn)(void *ctx, unsigned channel, const uint8_t *data, size_t len);

struct bm_pipe_lines *bm_pipe_lines_new(void);
void bm_pipe_lines_free(struct bm_pipe_lines *pl);
void bm_pipe_lines_push(struct bm_pipe_lines *pl, unsigned channel, const uint8_t *data,
                        size_t len, bm_pipe_emit_fn emit, void *ctx);
void bm_pipe_lines_flush(struct bm_pipe_lines *pl, unsigned channel, bm_pipe_emit_fn emit, void *ctx);
void bm_pipe_lines_flush_all(struct bm_pipe_lines *pl, bm_pipe_emit_fn emit, void *ctx);
void bm_pipe_lines_peek(const struct bm_pipe_lines *pl, bm_pipe_emit_fn emit, void *ctx);
