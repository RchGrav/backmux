#pragma once
/* FluiTTY 1.0 RC2 §5: Lower-left viewport pinning, cropped wide-glyph guard,
 * transient scrollbar geometry, pan/follow cursor reveal, and Hermite zoom
 * pose & maximize policy (KeepResolution vs FitApplication). */
#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

struct bm_viewport_map {
    uint16_t visible_cols;
    uint16_t visible_rows;
    uint16_t max_x;
    uint16_t max_y;
    uint16_t src_x;
    uint16_t src_y;
    uint16_t dst_x;
    uint16_t dst_y;
};

struct bm_scrollbar_thumb {
    uint16_t thumb;
    uint16_t offset;
    bool visible;
};

enum bm_zoom_policy {
    BM_ZOOM_KEEP_RESOLUTION = 0,
    BM_ZOOM_FIT_APPLICATION = 1,
};

struct bm_zoom_rect {
    int32_t r0;
    int32_t c0;
    int32_t r1;
    int32_t c1;
};

struct bm_zoom_motion;

/* Exact §5 lower-left viewport mapping for source (C, R) inside pane (W, H). */
struct bm_viewport_map bm_viewport_compute(uint16_t source_cols, uint16_t source_rows,
                                           uint16_t pane_cols, uint16_t pane_rows,
                                           uint16_t pan_right, uint16_t pan_up);

/* Inverse mapping inside visible destination rectangle; false on blank padding. */
bool bm_viewport_pane_to_mouse(struct bm_viewport_map vp, int32_t pane_col, int32_t pane_row,
                               uint16_t *out_src_col, uint16_t *out_src_row);

/* Forward mapping from source cell to visible pane cell; false when cropped out. */
bool bm_viewport_source_to_pane(struct bm_viewport_map vp, int32_t src_col, int32_t src_row,
                                uint16_t *out_pane_col, uint16_t *out_pane_row);

/* True when a 2-column glyph at relative visible column rel_col is cut at an edge. */
bool bm_viewport_is_cropped_wide(uint16_t rel_col, uint16_t visible_cols, uint8_t cell_width);

/* Transient scrollbar thumb size and top/left-origin offset; visible=false when T==0 or S<=V. */
struct bm_scrollbar_thumb bm_viewport_scrollbar(uint16_t track_len, uint16_t visible_extent,
                                                uint16_t source_extent, uint16_t source_origin);

/* Invert thumb offset during scrollbar drag to sourceOrigin where travel exists. */
bool bm_viewport_scrollbar_drag(uint16_t track_len, uint16_t visible_extent,
                                uint16_t source_extent, int32_t thumb_offset,
                                uint16_t *out_origin);

/* Smallest pan delta to reveal (cursor_col, cursor_row) inside (pane_cols, pane_rows). */
void bm_viewport_reveal_cursor(uint16_t source_cols, uint16_t source_rows,
                               uint16_t pane_cols, uint16_t pane_rows,
                               uint16_t cursor_col, uint16_t cursor_row,
                               uint16_t *pan_right, uint16_t *pan_up);

/* Zoom motion & policy state machine (V06). */
struct bm_zoom_motion *bm_zoom_motion_new(void);
void bm_zoom_motion_free(struct bm_zoom_motion *zm);
void bm_zoom_motion_set_policy(struct bm_zoom_motion *zm, uint8_t policy);
uint8_t bm_zoom_motion_policy(const struct bm_zoom_motion *zm);
void bm_zoom_motion_begin(struct bm_zoom_motion *zm, const char *pane_id,
                          struct bm_zoom_rect from_if_idle, struct bm_zoom_rect target,
                          int64_t now_ms, double duration_ms);
bool bm_zoom_motion_sample(struct bm_zoom_motion *zm, int64_t now_ms, struct bm_zoom_rect *out_rect);
bool bm_zoom_motion_active(const struct bm_zoom_motion *zm);
const char *bm_zoom_motion_pane_id(const struct bm_zoom_motion *zm);
void bm_zoom_motion_cancel(struct bm_zoom_motion *zm);
bool bm_zoom_motion_take_settled_fit(struct bm_zoom_motion *zm,
                                     uint16_t current_committed_cols,
                                     uint16_t current_committed_rows,
                                     uint16_t *out_cols, uint16_t *out_rows);

#ifdef __cplusplus
}
#endif
