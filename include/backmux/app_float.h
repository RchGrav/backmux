#pragma once
/* include/backmux/app_float.h - Rust-owned unified floating-window geometry,
 * per-window Pin toggle, active-pane obstruction dodging, and Shelf (N)
 * (crates/backmux-app/src/float_mgr.rs). */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct bm_float_mgr;

enum bm_float_id {
    BM_FLOAT_CHAT = 0,
    BM_FLOAT_WINDOWS = 1,
    BM_FLOAT_ZONES = 2,
    BM_FLOAT_ZOOM = 3,
    BM_FLOAT_TODO = 4,
    BM_FLOAT_AGENTS = 5,
    BM_FLOAT_WEB = 6,
    BM_FLOAT_LAUNCHER = 7,
    BM_FLOAT_COUNT = 8,
    BM_FLOAT_NONE = 0xFF
};

enum bm_float_part {
    BM_FP_NONE = 0,
    BM_FP_TITLE = 1,
    BM_FP_PIN = 2,
    BM_FP_SHELVE = 3,
    BM_FP_CLOSE = 4,
    BM_FP_BODY = 5,
    BM_FP_RESIZE = 6
};

enum bm_float_event {
    BM_FE_NONE = 0,
    BM_FE_TOOK = 1,
    BM_FE_CLOSED = 2,
    BM_FE_PINNED = 3,
    BM_FE_SHELVED = 4
};

struct bm_float_mgr *bm_float_mgr_open(void);
void bm_float_mgr_close(struct bm_float_mgr *mgr);

void bm_float_open(struct bm_float_mgr *mgr, int id, int x, int y, int w, int h, int min_w, int min_h);
void bm_float_close(struct bm_float_mgr *mgr, int id);
void bm_float_set_user_rect(struct bm_float_mgr *mgr, int id, int x, int y, int w, int h,
                            int min_w, int min_h);
void bm_float_fit(struct bm_float_mgr *mgr, int id, int w, int h, int rows, int cols);
/* Advances slide animation for window id. Returns true while still animating. */
bool bm_float_step(struct bm_float_mgr *mgr, int id, int64_t now_ms, double motion_ms,
                   int *x, int *y, int *w, int *h);
/* Returns true if window id is open and NOT shelved, writing its current rect. */
bool bm_float_rect(const struct bm_float_mgr *mgr, int id, int *x, int *y, int *w, int *h);
bool bm_float_is_open(const struct bm_float_mgr *mgr, int id);
bool bm_float_is_shelved(const struct bm_float_mgr *mgr, int id);
bool bm_float_is_pinned(const struct bm_float_mgr *mgr, int id);
bool bm_float_toggle_pin(struct bm_float_mgr *mgr, int id);
void bm_float_set_pinned(struct bm_float_mgr *mgr, int id, bool pinned);
void bm_float_shelve(struct bm_float_mgr *mgr, int id);
void bm_float_unshelve(struct bm_float_mgr *mgr, int id, int64_t now_ms);
size_t bm_float_shelf_count(const struct bm_float_mgr *mgr);
int bm_float_shelf_id_at(const struct bm_float_mgr *mgr, size_t index);
const char *bm_float_shelf_label(int id);

int bm_float_part_at(const struct bm_float_mgr *mgr, int id, int row, int col);
int bm_float_pointer(struct bm_float_mgr *mgr, int id, int b, int row, int col,
                     bool release, int rows, int cols);
/* Re-evaluate obstruction dodging and auto-shelving when focus enters a pane.
 * Pinned windows and active_float (BM_FLOAT_NONE for none) never dodge or
 * auto-shelve. Returns true if any window moved or changed shelf state. */
bool bm_float_on_pane_focus(struct bm_float_mgr *mgr, const char *pane_id,
                            int pane_row, int pane_col, int pane_rows, int pane_cols,
                            int arows, int tcols, int64_t now_ms, uint8_t active_float);

/* Shelf (N) popup list model. */
void bm_shelf_open(struct bm_float_mgr *mgr, int anchor_x);
void bm_shelf_close(struct bm_float_mgr *mgr);
bool bm_shelf_is_open(const struct bm_float_mgr *mgr);
size_t bm_shelf_selected(const struct bm_float_mgr *mgr);
void bm_shelf_set_selected(struct bm_float_mgr *mgr, size_t sel);
void bm_shelf_place(const struct bm_float_mgr *mgr, int arows, int tcols,
                    int *y, int *x, int *h, int *w);
/* Returns >= 0 window id to unshelve, or -1 if no action. Sets *out_pin if 'p'
 * toggled pin on unshelve, and *out_close when Esc/Enter closed the popup. */
int bm_shelf_key(struct bm_float_mgr *mgr, const unsigned char *key, size_t len,
                 bool *out_pin, bool *out_close);
