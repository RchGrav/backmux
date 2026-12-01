/* The log viewer's own header: what its files share.
 *
 * These files contain the viewer's page, playback, and terminal logic:
 *
 *   term.c    the terminal it draws on, its keys, and the bars it draws
 *   page.c    the one page of matching lines it holds, and how it is filled
 *   play.c    the timing index, a screen recording's repaint, the transport
 *   render.c  a line's prefix, the help for each mode, the chrome, the indicator
 *   nav.c     pages, single lines, the tail, a line number
 *   tty.c     the loop
 *
 * The code was moved, not rewritten. What changed:
 * - A function called from another file is no longer static and carries the
 *   viewer_ prefix; the prototypes below are those functions.
 * - The timing index is no longer read from a sidecar file beside the log.
 *   The caller supplies it (backmux_log_viewer_context.load_index), because in
 *   backmux it will come from the recording. With none, the viewer shows no
 *   timestamps, line numbers or source, and has no playback.
 * - The title reads "backmux logs".
 * - A row written out to its last column is no longer followed by an erase
 *   to the end of the line (or of the screen). The cursor is still on the
 *   last column then, so the erase took the last character: the header read
 *   "VIEWING EXITE", and every line too long for the screen lost a column.
 *   Seen in backmux's own terminal, which is where the viewer will run.
 *
 * - The ladder of playback rates (1, 2, 3, 4, 8, 16) is replaced by the
 *   transport in backmux/vcr.h: any rate from a thousandth of
 *   real time to 256 times it. The key against the way playback is going
 *   slows it down.
 * - The playback screen is new (clock.c).
 *   A transport row above the footer shows the state, a timecode that rolls
 *   at 60 frames a second, and where the playhead is in the recording; / puts
 *   the timecode over the page in large digits.
 * - For the timecode to roll, the playhead is a moment in time that moves
 *   all the while playback does.
 * - A frame is put together in memory and written in one write, so the
 *   screen never shows half of one.
 *
 * Repaint starts at the nearest clear when replaying a log (play.c). */
#pragma once
#ifndef BACKMUX_VIEWER_INTERNAL_H
#define BACKMUX_VIEWER_INTERNAL_H

#include "backmux/vcr.h"
#include "backmux/timecode.h"

#define VIEWER_FILTER_MAX 255
#define VIEWER_OFFSET_HISTORY_MAX 1024
#define VIEWER_SCAN_BYTES_PER_ROW (64u * 1024u)
#define VIEWER_SCAN_BUDGET_FLOOR (1024u * 1024u)

enum viewer_scan_mode { VIEWER_SCAN_FORWARD = 0, VIEWER_SCAN_BACKWARD };

/* The timecode's frames a second (backmux/timecode.h): while playback is
 * moving the screen is brought up to date that often. */
#define VIEWER_FPS BACKMUX_TIMECODE_FPS
#define VIEWER_FRAME_MS (1000 / VIEWER_FPS)

/* What a playback tick asks to have redrawn. */
enum { VIEWER_TICK_NONE = 0, VIEWER_TICK_CLOCK = 1, VIEWER_TICK_PAGE = 2 };

enum viewer_key {
    VIEWER_KEY_NONE = 0, VIEWER_KEY_QUIT, VIEWER_KEY_SUSPEND,
    VIEWER_KEY_UP, VIEWER_KEY_DOWN, VIEWER_KEY_PAGE_UP, VIEWER_KEY_PAGE_DOWN,
    VIEWER_KEY_TOP, VIEWER_KEY_BOTTOM, VIEWER_KEY_BACKSPACE, VIEWER_KEY_TOGGLE,
    VIEWER_KEY_HELP, VIEWER_KEY_RESET, VIEWER_KEY_TS_CYCLE, VIEWER_KEY_TZ_TOGGLE,
    VIEWER_KEY_WRAP_TOGGLE, VIEWER_KEY_SOURCE_COL, VIEWER_KEY_LINE_NUMBERS,
    VIEWER_KEY_JUMP, VIEWER_KEY_WHEEL_UP, VIEWER_KEY_WHEEL_DOWN,
    VIEWER_KEY_CTRL_P, VIEWER_KEY_QUOTE, VIEWER_KEY_PRINTABLE, VIEWER_KEY_POINTER
};

struct viewer_pointer { unsigned col, row; bool motion, release; };
struct viewer_row { char *line; off_t offset; };

struct viewer_state {
    int fd;
    const char *title;
    bool debug_stats, colors, follow, follow_exited;
    backmux_log_viewer_running_fn is_running;
    backmux_log_viewer_exit_code_fn get_exit_code;
    void *running_userdata;
    struct backmux_log_viewer_context context;
    struct backmux_log_filter_options base_opts;
    char filter[VIEWER_FILTER_MAX + 1];
    char *examples[BACKMUX_LOG_VIEWER_MAX_EXAMPLES];
    size_t example_count;
    bool help_open, line_numbers, jump_active;
    char jump_buf[12];
    /* Presentation-only view controls (never change stored records or filtering). */
    enum backmux_ts_mode ts_mode;
    int ts_zone; /* 0 local, 1 UTC, 2 elapsed since capture start (monotonic display) */
    bool wrap, source_column;
    /* Playback: a mode of the viewer, one set of physics with browsing. The
     * playhead is a moment of the recording, and it moves all the time
     * playback does, at the transport's rate, so the timecode rolls. The
     * page shows the records at or before the playhead (play_pos of them)
     * and is anchored at the byte edge of the last. */
    vcr_transport vcr;     /* at the live edge, stopped, or playing at a signed rate (vcr.h) */
    uint64_t play_us;      /* the playhead, on the index's clock (microseconds) */
    size_t play_pos;       /* records revealed: those at or before the playhead */
    uint64_t play_wall_us; /* when the playhead was last moved (monotonic) */
    double play_carry;     /* the part of a microsecond not yet moved: slow motion loses none */
    bool dragging_playhead, big_clock;
    char clock_drawn[16];  /* the large timecode as it stands on screen; empty: draw all of it */
    unsigned source_mask; /* 0 == all sources visible */
    struct backmux_logidx_map idx_map;
    bool idx_loaded;
    off_t idx_loaded_raw_size;
    /* Content kind (playback spec): pty-tagged records make this a terminal
     * recording — screen physics (transport, timestamps, seek), no line
     * controls, and repaint by replay-from-nearest-clear. */
    bool screen_kind;
    /* Attached-console session being drained while the viewer runs; a second
     * Ctrl-P double-tap returns to the console (500 ms pairing window). */
    bool drain_enabled;
    int drain_fd;
    uint64_t ctrl_p_last_ms;
    bool proc_active, has_exit_code;
    int exit_code;
    off_t start_offset;
    off_t history[VIEWER_OFFSET_HISTORY_MAX];
    size_t history_count;
    enum viewer_scan_mode scan_mode;
    bool cache_valid, cache_scan_limited, cache_reached_eof;
    bool at_live_edge, at_oldest_edge, newer_available;
    struct viewer_row *visible;
    size_t visible_count, visible_capacity;
    off_t prev_offset, next_offset, tail_anchor;
    off_t newer_scan_offset, newer_floor_offset;
    bool local_scan_limit_active, cache_local_limited;
    off_t local_scan_limit_end;
    size_t cache_bytes_read, cache_lines_scanned, cache_match_count;
    size_t scan_generation, selected;
    bool select_resolve;
    off_t select_offset;
    size_t rows, cols;
};

/*
 * The TTY viewer keeps exactly one rendered page in `visible`.
 *
 * cache_valid means that page was filtered from `start_offset` using
 * `scan_mode`; `prev_offset` and `next_offset` are the directional anchors
 * produced by that scan. Cursor movement inside `visible` must not invalidate
 * the cache. PgUp/PgDn are the operations that deliberately move the anchor and
 * request a new bounded scan.
 *
 * In follow mode, `at_live_edge` means the next refill is anchored at EOF.
 * `tail_anchor` is the newest file size the viewer has observed.
 * `newer_floor_offset` is the file size at the moment the user left the live
 * edge; only matches at or beyond that floor count as "newer below".
 * `newer_scan_offset` is the newest appended byte offset examined for the
 * browsed-away notification. When the user browses away, each follow tick scans
 * a bounded appended slice and advances `newer_scan_offset`; sparse matches in
 * large bursts are therefore deferred, not skipped.
 *
 * A budget-limited page is a slice, not an answer: while the viewport is
 * unfilled and this page's boundary is unexplored, idle poll ticks resume the
 * scan from `next_offset` (forward) or `prev_offset` (backward) until the
 * page fills or the boundary is exhausted. The scan budget bounds per-tick
 * latency, never total coverage.
 */

struct raw_terminal { struct termios original; bool active; };

/* term.c */
int viewer_write_all(int fd, const char *buf, size_t n);
int viewer_puts(const char *s);
void viewer_frame_begin(void);
int viewer_frame_end(void);
int viewer_raw_terminal_enter(struct raw_terminal *raw);
void viewer_raw_terminal_leave(struct raw_terminal *raw);
bool viewer_byte_ready(int timeout_ms);
enum viewer_key viewer_read_key(unsigned char *printable, int timeout_ms, struct viewer_pointer *pointer);
const char *viewer_run_label(const struct viewer_state *state);
char *viewer_make_bar(size_t width, const char *left, const char *right);
int viewer_put_capped(const char *s, size_t max);

/* page.c */
void viewer_free_examples(struct viewer_state *state);
void viewer_cache_free(struct viewer_state *state);
void viewer_cache_invalidate(struct viewer_state *state);
bool viewer_refresh_terminal_size(struct viewer_state *state);
off_t viewer_current_page_anchor(const struct viewer_state *state);
void viewer_reset_filter_navigation(struct viewer_state *state);
size_t viewer_body_rows(const struct viewer_state *state);
void viewer_configure_probe_opts(const struct viewer_state *state, struct backmux_log_filter_options *opts);
size_t viewer_scan_budget_floor(const struct viewer_state *state);
int viewer_handle_follow_tick(struct viewer_state *state);
int viewer_mark_newer_before_quit(struct viewer_state *state);
int viewer_toggle_example(struct viewer_state *state, const char *line);
int viewer_refill_cache(struct viewer_state *state);
bool viewer_continuation_pending(const struct viewer_state *state);
int viewer_continue_scan_tick(struct viewer_state *state);

/* play.c */
void viewer_reload_idx(struct viewer_state *state);
uint64_t viewer_now_ms(void);
off_t viewer_playback_edge_offset(const struct viewer_state *state);
void viewer_playback_anchor(struct viewer_state *state);
uint64_t viewer_now_us(void);
uint64_t viewer_playback_elapsed_us(const struct viewer_state *state);
uint64_t viewer_playback_total_us(const struct viewer_state *state);
double viewer_playback_fraction(const struct viewer_state *state);
void viewer_playback_seek(struct viewer_state *state, bool to_end);
void viewer_playback_scrub(struct viewer_state *state, size_t column, size_t last);
void viewer_playback_enter(struct viewer_state *state, bool at_end, int dir, bool paused);
void viewer_playback_leave(struct viewer_state *state, bool to_tail);
int viewer_playback_tick(struct viewer_state *state);
void viewer_transport_space(struct viewer_state *state);
void viewer_transport_rate(struct viewer_state *state, int dir);

/* render.c */
int viewer_render(struct viewer_state *state);

/* clock.c */
void viewer_timecode(uint64_t us, char out[16]);
void viewer_rate_text(double v, char out[8]);
int viewer_render_transport(const struct viewer_state *state);
bool viewer_transport_pointer(struct viewer_state *state, const struct viewer_pointer *pointer);
int viewer_render_big_clock(struct viewer_state *state, bool whole);
int viewer_render_clock(struct viewer_state *state);

/* nav.c */
int viewer_screen_follow_tick(struct viewer_state *state);
bool viewer_drain_console(struct viewer_state *state);
void viewer_page_down(struct viewer_state *state);
void viewer_clear_local_scan_limit(struct viewer_state *state);
void viewer_pin_to_oldest_visible_page(struct viewer_state *state);
void viewer_enter_browsing_mode(struct viewer_state *state, bool stabilize_visible_page);
void viewer_jump_to_newest_page(struct viewer_state *state);
void viewer_perform_jump(struct viewer_state *state);
void viewer_page_up(struct viewer_state *state);
void viewer_handle_key_down(struct viewer_state *state);
void viewer_handle_key_up(struct viewer_state *state);

/* The transport is the one place that says whether the viewer is in
 * playback, and whether playback is stopped. */
static inline bool viewer_in_playback(const struct viewer_state *state) {
    return state->vcr.mode != VCR_LIVE;
}

static inline bool viewer_stopped(const struct viewer_state *state) {
    return state->vcr.mode == VCR_PAUSED;
}

#endif /* BACKMUX_VIEWER_INTERNAL_H */
