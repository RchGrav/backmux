/* Async Pinot playback loading and the scrollback wake descriptor. */
#pragma once
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/recording.h"
#include "overlay.h"
#include "th_rec.h"

struct mux;

struct mux_play_async {
    char pinot_path[BACKMUX_PATH_MAX];
    th_play_loader *loader;
    uint64_t load_gen, target, up, preview_at;
    uint16_t rows, cols;
    bool loading, reloading, seeking, has_preview;
};

/* Derive NAME.pinot beside NAME.runs. Returns false if runs_path does not end
 * in ".runs" or overflows out. */
bool mux_play_pinot_path(const char *runs_path, char *out, size_t n);

/* Open only the lightweight .runs run-index file synchronously (no .pinot
 * decompression). On success sets *fd_out >= 0 and returns an open th_reader. */
th_reader *mux_play_open_runs_file(const char *runs_path, int *fd_out);

/* Render a lightweight centered loading overlay inside [row..row+rows, col..col+cols). */
void mux_play_draw_loading(struct compositor *comp, int row, int col, int rows, int cols,
                           const char *label);

/* Start a local cancellable background load for <log_dir>/<id>.pinot. */
bool mux_play_async_start(struct mux_play_async *a, const char *log_dir, const char *id, uint64_t run_start);
bool mux_play_async_open(struct mux_play_async *a, uint64_t run, uint64_t at);
bool mux_play_async_ready(struct mux_play_async *a, const struct backmux_moves *moves, uint64_t at, int rows, int cols);
bool mux_play_async_scroll(struct mux_play_async *a, struct backmux_moves *moves, uint64_t at, int delta);
void mux_play_reset_scroll(struct mux_play_async *a, struct backmux_moves *moves);
int mux_play_page_key(const unsigned char *k, size_t n);
void mux_play_fit_frame(struct backmux_snapshot *frame, th_cursor *cursor, int rows);
/* Probe directory and tail stamps. The worker refreshes a changed index. */
void mux_play_async_refresh(struct mux_play_async *a, const struct backmux_moves *moves);
/* Non-blocking completion check. Returns: 0 = pending/none, 1 = initial load ok,
 * 2 = reload ok, 3 = seek ok, -1 = load/seek failed. */
int mux_play_async_poll(struct mux_play_async *a, struct backmux_moves *moves);
int mux_play_async_fd(const struct mux_play_async *a);
void mux_play_async_close(struct mux_play_async *a);

/* Wake pipe fd for a pending scrollback layout or page, or -1. */
int mux_scroll_loader_fd(const struct mux *m);

/* Apply playback cursor style/blink phase onto comp_want. */
void mux_play_apply_cursor_style(const th_cursor *cursor, bool playing, uint64_t elapsed_ns,
                                 struct comp_want *want);
