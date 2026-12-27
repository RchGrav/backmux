#pragma once
/* include/backmux/app_float.h - Rust-owned unified floating-window geometry,
 * per-window Pin toggle, active-pane obstruction dodging, and Shelf (N)
 * (crates/backmux-app/src/float_mgr.rs). */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct bm_float_mgr;

/* Cell rectangles by value. Pass a zero-sized alternate for fixed layouts. */
struct bm_float_area { int x, y, w, h; };
struct bm_float_area bm_float_place(struct bm_float_area home, struct bm_float_area alternate,
                                    struct bm_float_area pane, int cols, int rows);

enum bm_float_id {
    BM_FLOAT_CHAT = 0,
    BM_FLOAT_WINDOWS = 1,
    BM_FLOAT_ZONES = 2,
    BM_FLOAT_ZOOM = 3,
    BM_FLOAT_TODO = 4,
    BM_FLOAT_AGENTS = 5,
    BM_FLOAT_WEB = 6,
    BM_FLOAT_LAUNCHER = 7,
    BM_FLOAT_RECORDS = 8,
    BM_FLOAT_COUNT = 9,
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

void bm_float_open(struct bm_float_mgr *mgr, uint8_t id, int16_t x, int16_t y,
                   uint16_t w, uint16_t h, uint16_t min_w, uint16_t min_h);
void bm_float_close(struct bm_float_mgr *mgr, uint8_t id);
void bm_float_set_user_rect(struct bm_float_mgr *mgr, uint8_t id, int16_t x, int16_t y,
                            uint16_t w, uint16_t h, uint16_t min_w, uint16_t min_h);
void bm_float_fit(struct bm_float_mgr *mgr, uint8_t id, uint16_t w, uint16_t h,
                  uint16_t rows, uint16_t cols);
/* Advances slide animation for window id. Returns true for every step including the final position. */
bool bm_float_step(struct bm_float_mgr *mgr, uint8_t id, int64_t now_ms, double motion_ms,
                   int16_t *x, int16_t *y, uint16_t *w, uint16_t *h);
/* Advances the transient minimize-to-shelf outline animation. Returns true while active. */
bool bm_float_shelve_anim(struct bm_float_mgr *mgr, int64_t now_ms, double motion_ms,
                          int16_t *x, int16_t *y, uint16_t *w, uint16_t *h);
void bm_float_set_shelf_anchor(struct bm_float_mgr *mgr, int16_t anchor_x, uint16_t bar_row);
/* Returns true if window id is open and NOT shelved, writing its current rect. */
bool bm_float_rect(const struct bm_float_mgr *mgr, uint8_t id,
                   int16_t *x, int16_t *y, uint16_t *w, uint16_t *h);
bool bm_float_is_open(const struct bm_float_mgr *mgr, uint8_t id);
bool bm_float_is_shelved(const struct bm_float_mgr *mgr, uint8_t id);
bool bm_float_is_pinned(const struct bm_float_mgr *mgr, uint8_t id);
bool bm_float_toggle_pin(struct bm_float_mgr *mgr, uint8_t id);
void bm_float_set_pinned(struct bm_float_mgr *mgr, uint8_t id, bool pinned);
void bm_float_shelve(struct bm_float_mgr *mgr, uint8_t id);
void bm_float_unshelve(struct bm_float_mgr *mgr, uint8_t id, int64_t now_ms);
uint8_t bm_float_shelf_count(const struct bm_float_mgr *mgr);
uint8_t bm_float_shelf_id_at(const struct bm_float_mgr *mgr, uint8_t index);
const char *bm_float_shelf_label(uint8_t id);

uint8_t bm_float_part_at(const struct bm_float_mgr *mgr, uint8_t id, int16_t row, int16_t col);
uint8_t bm_float_pointer(struct bm_float_mgr *mgr, uint8_t id, uint8_t b, int16_t row, int16_t col,
                         bool release, uint16_t rows, uint16_t cols);
/* Re-evaluate obstruction dodging and auto-shelving when focus enters a pane.
 * Pinned windows and active_float (BM_FLOAT_NONE for none) never dodge or
 * auto-shelve. Returns true if any window moved or changed shelf state. */
bool bm_float_on_pane_focus(struct bm_float_mgr *mgr, const char *pane_id,
                            int16_t pane_row, int16_t pane_col, uint16_t pane_rows, uint16_t pane_cols,
                            uint16_t arows, uint16_t tcols, int64_t now_ms, uint8_t active_float);

/* Shelf (N) popup list model. */
void bm_shelf_open(struct bm_float_mgr *mgr, int16_t anchor_x);
void bm_shelf_close(struct bm_float_mgr *mgr);
bool bm_shelf_is_open(const struct bm_float_mgr *mgr);
uint8_t bm_shelf_selected(const struct bm_float_mgr *mgr);
void bm_shelf_set_selected(struct bm_float_mgr *mgr, uint8_t sel);
void bm_shelf_place(const struct bm_float_mgr *mgr, uint16_t arows, uint16_t tcols,
                    uint16_t *y, uint16_t *x, uint16_t *h, uint16_t *w);
/* Returns window id (< BM_FLOAT_COUNT) to unshelve, or BM_FLOAT_NONE if no action.
 * Sets *out_pin if 'p' toggled pin on unshelve, and *out_close when Esc/Enter closed the popup. */
uint8_t bm_shelf_key(struct bm_float_mgr *mgr, const unsigned char *key, size_t len,
                     bool *out_pin, bool *out_close);
