#pragma once
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>
/* The console thread owns *session from first full-screen frame to drop.
 * The cells, rows*cols UI mask, previous shadow (NULL on reset), geometry, modes, title and
 * callback buffers are borrowed only during this synchronous submission.
 * Geometry is rows, columns, cursor row and column. Modes are visibility,
 * DECSCUSR, cursor keys, keypad, paste, focus, mouse, sync, bell and bar.
 * The writer returns zero only after accepting the entire span. */
struct backmux_cell;
void bm_present_drop(void *session);
int bm_present_frame(void **session, const struct backmux_cell *cells, const struct backmux_cell *previous,
                     const bool *chrome, const uint8_t *roles, const uint16_t geometry[4], const uint8_t modes[10], const char *title, size_t title_len,
                     const uint32_t *(*marks)(uint32_t), int (*write_all)(int, const void *, size_t));

/* Same owner as bm_present_frame. Borrow the source before overlays.
 * Capture accepts only a writable copy for explicit visual recording. */
/* Display-space rectangles in painter order. IDs and revisions are screen-owned.
 * roles is a borrowed byte per cell, cleared by every opaque overwrite. */
enum { BM_DIVIDER = 2, BM_SELECTION = 16 };
struct bm_surface_view {
    uint64_t id, generation;
    int32_t row, col, rows, cols;
    bool alternate;
};
struct bm_scene_input {
    int64_t now;
    float wind, celsius, rain;
    uint16_t percent;
    uint8_t severity;
    bool snow, living, clear, snowman;
    bool bar, names, local, thunder;
    uint8_t air;
    float sky[6];
    const struct bm_surface_view *views;
    size_t view_count;
    const uint8_t *borders; /* borrowed cols × (rows - bar) role mask or NULL */
};
bool bm_scene_prepare(void *session, const struct bm_scene_input *input, uint16_t rows, uint16_t cols,
                      const struct backmux_cell *cells, const bool *chrome, const uint32_t *(*marks)(uint32_t));
/* Secondary button phases 0 down, 1 drag, 2 up. Phase 3 observes hover. Returns consumed. */
bool bm_scene_pointer(void *session, uint8_t phase, int col, int row, int64_t now);
/* Half-open screen coordinates of live primary output. */
void bm_scene_scroll(void *session, int left, int right, int top, int bottom, int lines);
int64_t bm_scene_due(const void *session, int64_t now);
void bm_scene_capture(const void *session, struct backmux_cell *copy, size_t len);
