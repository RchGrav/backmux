#pragma once
/* include/backmux/app_zoom.h - Rust-owned non-destructive pane zoom/peek,
 * centered "Add to bar" terminal buttons, Window Panel double-click detector,
 * and right-click context menu model (crates/backmux-app/src/zoom_peek.rs). */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct bm_zoom_peek;

enum bm_pane_menu_act {
    BM_PM_NONE = 0,
    BM_PM_ZOOM = 1,
    BM_PM_BAR_TOGGLE = 2,
    BM_PM_NEW_TERM = 3,
    BM_PM_ATTACH = 4,
    BM_PM_INFO = 5,
    BM_PM_EDIT = 6,
    BM_PM_SAVE = 7,
    BM_PM_DETACH = 8,
    BM_PM_KILL = 9
};

struct bm_zoom_peek *bm_zoom_peek_open(void);
void bm_zoom_peek_close(struct bm_zoom_peek *z);

/* Non-destructive zoom/peek state (independent of viewport vx/vy/vw/vh). */
bool bm_zoom_active(const struct bm_zoom_peek *z);
const char *bm_zoom_pane_id(const struct bm_zoom_peek *z);
/* Returns 1 when entered/switched zoom, 0 when exited zoom (writing prior
 * focus ID into restore_focus if provided), or -1 for a no-op. */
int bm_zoom_toggle(struct bm_zoom_peek *z, const char *target_id, const char *current_focus_id,
                   bool allow_single, char *restore_focus, size_t cap);
bool bm_zoom_exit(struct bm_zoom_peek *z, char *restore_focus, size_t cap);
void bm_zoom_follow(struct bm_zoom_peek *z, const char *pane_id);
/* Removes pane_id from pinned bar buttons and exits zoom if it was zoomed.
 * Returns true if zoom was exited. */
bool bm_zoom_on_pane_gone(struct bm_zoom_peek *z, const char *pane_id, char *restore_focus, size_t cap);

/* Centered "Add to bar" quick-peek terminal buttons (group = 1). */
bool bm_zoom_bar_has(const struct bm_zoom_peek *z, const char *pane_id);
/* Returns true if added, false if removed or invalid. */
bool bm_zoom_bar_toggle(struct bm_zoom_peek *z, const char *pane_id);
size_t bm_zoom_bar_count(const struct bm_zoom_peek *z);
const char *bm_zoom_bar_at(const struct bm_zoom_peek *z, size_t index);

/* Window Panel double-click detector (400 ms window per pane_id). */
bool bm_zoom_panel_click(struct bm_zoom_peek *z, const char *pane_id, int64_t now_ms);

/* Window Panel right-click context menu model (replaces C menu state). */
void bm_pane_menu_open(struct bm_zoom_peek *z, const char *pane_id, const char *title,
                       bool has_record, bool is_remote, bool is_zoomed,
                       int free_slot, int row, int col);
void bm_pane_menu_close(struct bm_zoom_peek *z);
bool bm_pane_menu_is_open(const struct bm_zoom_peek *z);
const char *bm_pane_menu_title(const struct bm_zoom_peek *z);
const char *bm_pane_menu_target_id(const struct bm_zoom_peek *z);
int bm_pane_menu_target_slot(const struct bm_zoom_peek *z);
size_t bm_pane_menu_count(const struct bm_zoom_peek *z);
const char *bm_pane_menu_label(const struct bm_zoom_peek *z, size_t index);
bool bm_pane_menu_usable(const struct bm_zoom_peek *z, size_t index);
int bm_pane_menu_action(const struct bm_zoom_peek *z, size_t index);
size_t bm_pane_menu_selected(const struct bm_zoom_peek *z);
void bm_pane_menu_set_selected(struct bm_zoom_peek *z, size_t sel);
void bm_pane_menu_place(const struct bm_zoom_peek *z, int arows, int tcols,
                        int *y, int *x, int *h, int *w);
/* Returns an action enum to run (>0) or BM_PM_NONE. Sets *out_close if closed. */
int bm_pane_menu_key(struct bm_zoom_peek *z, const unsigned char *key, size_t len, bool *out_close);
