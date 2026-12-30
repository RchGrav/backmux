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
/* Sparse paint journal, capacity rows*cols. One entry per painted cell.
 * The console owns all arrays and the borrowed screen views until presentation. */
enum bm_layer {
    BM_LABEL = 1, BM_SPLITS, BM_BAR, BM_HELP, BM_CHAT, BM_TODO, BM_CHANGES, BM_WEB,
    BM_LAUNCHER, BM_MENU, BM_APPROVAL, BM_SELECTION_UI, BM_RECORDS, BM_SETTINGS,
    BM_SEARCH, BM_TITLE, BM_PANELS = 20, BM_POPUPS = 40, BM_WATERMARK = 100, BM_FEEDBACK
};
struct bm_paint {
    uint32_t *indices;
    uint16_t *tags;
    size_t count, capacity;
    /* Final value of each indexed draw, valid until the next frame. */
    struct backmux_cell *values;
};
struct bm_source {
    uint64_t id, generation, base;
    int32_t row, col, rows, cols;
    uint16_t height, width, pan_up, pan_right;
    bool alternate;
    const struct backmux_cell *cells;
    const struct backmux_row_damage *damage;
};
struct bm_perimeter { int32_t top, left, bottom, right; bool heavy; };
struct bm_display {
    const struct bm_source *sources;
    size_t count;
    const struct bm_perimeter *edges;
    size_t edge_count;
    const struct bm_paint *paint;
    bool snapshot;
    struct backmux_cell *shown; /* exclusive rows*cols host shadow, updated after accepted output */
};
struct bm_pick {
    uint64_t revision, source;
    int32_t row, col;
    uint16_t layer;
    bool grabbed, stroke, program;
};
/* phase 0 down, 1 drag, 2 up, 3 hover, 4 inspect without changing capture. */
bool bm_display_pick(void *session, uint32_t pointer, uint8_t phase, int row, int col, struct bm_pick *out);
/* A press forwarded to a mouse-aware PTY owns its drag and release. */
void bm_display_program_grab(void *session, uint32_t pointer, const struct bm_pick *press);
void bm_present_drop(void *session);
int bm_present_frame(void **session, const struct backmux_cell *cells, const struct backmux_cell *previous,
                     const bool *chrome, const uint8_t *roles, const uint16_t geometry[4], const uint8_t modes[10], const char *title, size_t title_len,
                     const uint32_t *(*marks)(uint32_t), int (*write_all)(void *, const void *, size_t),
                     /* Context and previous are borrowed synchronously. Assume only on inline entry. */
                     void *context, bool assume, const struct bm_display *display);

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
/* Changes in the pre-overlay mask and roles since base. Nonzero generations
 * identify a complete snapshot. Indices are borrowed for prepare only. */
struct bm_protection_delta {
    uint64_t base, generation;
    const uint32_t *indices;
    size_t count;
};
struct bm_scene_copies {
    size_t mask_bytes, role_bytes, view_bytes, protection_visits;
};
/* Last retained prepare, excluding the later terminal presentation. */
bool bm_scene_copy_stats(const void *session, struct bm_scene_copies *out);
/* Session-wide water flow and drainage IDs for EnvironmentReport. */
enum bm_water_flow { BM_FLOW_ACROSS, BM_FLOW_PER_PANE, BM_FLOW_POROUS, BM_FLOW_COUNT };
enum bm_drainage { BM_DRAIN_AUTO, BM_DRAIN_SOIL, BM_DRAIN_MANUAL, BM_DRAIN_OPEN, BM_DRAIN_COUNT };
/* One unambiguous row translation in a half-open display rectangle.
 * id names the surface (0 if absent), base the previous live generation
 * (0 for history). Positive moves displayed content down, negative up. */
struct bm_scroll_motion {
    uint64_t id, base;
    int32_t top, left, bottom, right, offset_rows;
};
struct bm_scene_input {
    int64_t now;
    float wind, celsius, rain;
    uint16_t percent;
    uint8_t severity;
    bool snow;
    bool smooth_scroll; /* opt-in display animation, independent of weather */
    bool clear, snowman, hidden;
    bool bar, names, local, thunder;
    uint8_t air;
    float sky[6];
    const struct bm_surface_view *views;
    size_t view_count;
    const struct bm_display *display;
    const uint8_t *borders; /* borrowed cols × (rows - bar) role mask or NULL */
    /* NULL uses the previous and current pre-overlay paint journals. */
    const struct bm_protection_delta *protection;
    uint8_t water_flow, drainage;
    bool inhabitants, drain_open; /* drain_open requests a temporary outlet unless drainage is Open */
    struct bm_scroll_motion scroll;
};
/* With display and nonempty views, prepare queues owned metadata.
 * Attach or drain behavior after bm_present_frame commits that source. */
bool bm_scene_prepare(void *session, const struct bm_scene_input *input, uint16_t rows, uint16_t cols,
                      const struct backmux_cell *cells, const bool *chrome, const uint32_t *(*marks)(uint32_t));
/* Secondary button phases 0 down, 1 drag, 2 up. Phase 3 observes hover. Returns consumed. */
bool bm_scene_pointer(void *session, uint8_t phase, int col, int row, int64_t now);
/* Half-open screen coordinates of live primary output. */
void bm_scene_scroll(void *session, int left, int right, int top, int bottom, int lines);
int64_t bm_scene_due(const void *session, int64_t now);
void bm_scene_capture(const void *session, struct backmux_cell *copy, size_t len);
/* Opt-in sparse behavioral sidecar (<stem>.fbeh) + live multiplexed FBEH v1 packet bridge.
 * Default state is Detached (0 behavioral bytes). pinot_path_utf8 is borrowed for this call
 * only (NULL selects in-memory live multiplexed packet queueing without touching disk).
 * bm_scene_behavior_drain_packet peeks the oldest queued FBEH v1 packet: if dst == NULL or
 * dst_cap < packet_len, it returns packet_len WITHOUT popping so packets are never truncated;
 * otherwise it pops and copies the exact packet bytes and returns packet_len (0 if empty).
 * bm_scene_behavior_ingest_live feeds a drained FBEH v1 packet into the live LiveBehaviorSync
 * receiver (UINT64_MAX selects the contiguous committed horizon).
 * bm_scene_behavior_status returns -1 detached, 0 Synced, 1 Lagging, 2 GapDetected. */
bool bm_scene_behavior_attach(void *session, const char *pinot_path_utf8,
                              uint64_t session_id, uint64_t stream_epoch, uint16_t channel_id);
void bm_scene_behavior_detach(void *session);
size_t bm_scene_behavior_drain_packet(void *session, uint8_t *dst, size_t dst_cap);
bool bm_scene_behavior_ingest_live(void *session, const uint8_t *data, size_t len, uint64_t terminal_ns);
bool bm_scene_behavior_checkpoint(void *session, bool pre_boundary_input);
bool bm_scene_behavior_seek(void *session, uint64_t target_ns, uint64_t *out_checkpoint_ns, size_t *out_suffix_count);
int32_t bm_scene_behavior_status(const void *session, uint64_t *out_behavior_ns,
                                 uint64_t *out_missing_start, uint64_t *out_missing_end);
/* Open validates the StreamStart header. NULL means disabled, missing or invalid.
 * origin_ns is the timeline_id supplied by the recording session. Seek takes
 * simulation nanoseconds and validates the indexed checkpoint and input suffix.
 * A checkpoint covers its own cut even before the first Progress. A failed
 * seek leaves terminal playback available and invalidates the rendered frame.
 * Drop the owned player after use. See docs/fluitty/integration.md. */
void *bm_behavior_player_open(const char *pinot_path_utf8, bool enabled);
bool bm_behavior_player_seek(void *player, uint64_t target_ns, uint64_t *out_checkpoint_ns, size_t *out_suffix_count);
void bm_behavior_player_drop(void *player);
/* Borrow the independent follower until producer detach/drop. Do not free it.
 * UINT64_MAX on ingest follows the contiguous committed simulation horizon.
 * Compare the two physical digests and rendered layers over the same source. */
void *bm_scene_behavior_follower(void *producer);
bool bm_scene_behavior_matches(void *producer, const void *follower);
uint64_t bm_behavior_player_origin_ns(const void *player);
/* After a successful seek, composite into a private rows*cols display copy
 * and write the engine's 32-byte canonical digest. All buffers borrowed. */
bool bm_behavior_player_render(void *player, struct backmux_cell *cells, uint16_t rows, uint16_t cols,
                               uint8_t digest[32], const uint32_t *(*marks)(uint32_t));
