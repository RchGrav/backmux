/* Compositor-only borderless floating diagnostic window (`struct float_win` / `BM_FLOAT_RATIO`):
 *   Row 0: floating window title bar (`Ratio`, `◈/◇` Pin, `−` Shelve, `×` Close).
 *   Rows 1..3: stacked `1s`, `1m`, `Tot` 2-decimal `fluitty/pty` ratio + exact byte counts.
 *   Row 4 (bottom row): centered 12-char Zero-Center Bipolar Rate-of-Change Delta Gauge
 *                       (±48 sub-cell 2^block octave velocity meter, 1s-delayed 60fps). */
#pragma once
#include "floatwin.h"
#include "overlay.h"
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define PLAY_RATIO_W 30
#define PLAY_RATIO_H 5

struct play_ratio {
    uint64_t handle;
    char run_dir[1024];
    size_t *chunk_sizes;
    size_t chunk_cap;
    size_t diff16_size;
    bool has_diff16;
    bool visible;
    bool placed, dragging;
    int ux, uy, drag_dx, drag_dy;
};

void play_ratio_init(struct play_ratio *pr, struct float_win *fw,
                     int view_row, int view_col, int body_rows, int view_cols, bool has_scrollbar);
void play_ratio_close(struct play_ratio *pr, struct float_win *fw);
void play_ratio_toggle(struct play_ratio *pr, struct float_win *fw,
                       int view_row, int view_col, int body_rows, int view_cols, bool has_scrollbar);
void play_ratio_sync(struct play_ratio *pr, const char *pinot_path, uint64_t run_origin_ns);
bool play_ratio_mouse(struct play_ratio *pr, struct float_win *fw,
                      int b, int scr_row, int scr_col, bool release,
                      int term_rows, int term_cols,
                      int view_row, int view_col, int body_rows, int view_cols, bool has_scrollbar);
void play_ratio_draw(const struct play_ratio *pr, struct float_win *fw,
                     struct compositor *comp, struct comp_want *want,
                     int term_rows, int term_cols,
                     int view_row, int view_col, int body_rows, int view_cols,
                     bool has_scrollbar, uint64_t done_ns, uint64_t total_ns);
