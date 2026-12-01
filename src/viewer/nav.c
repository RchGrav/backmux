/* The log viewer: moving through the log: pages, single lines, the tail, a line number.
 */
#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/log_viewer.h"
#include "viewer.h"

static void push_history(struct viewer_state *state, off_t off);
static void scroll_line_down(struct viewer_state *state);
static void scroll_line_up(struct viewer_state *state);

/* Follow tick for a terminal recording at the live edge: no filter probes,
 * just growth (repaint) and process exit. */
int viewer_screen_follow_tick(struct viewer_state *state) {
    bool changed = false;
    off_t end = lseek(state->fd, 0, SEEK_END);
    if (end >= 0 && end > state->tail_anchor) {
        state->tail_anchor = end;
        if (state->at_live_edge) changed = true;
    }
    if (state->follow && state->is_running && !state->is_running(state->running_userdata)) {
        state->follow = false;
        state->follow_exited = true;
        state->proc_active = false;
        int code = 0;
        if (state->get_exit_code && state->get_exit_code(state->running_userdata, &code)) {
            state->exit_code = code;
            state->has_exit_code = true;
        }
        changed = true;
    }
    return changed ? 1 : 0;
}

/* Attached-console drain (docs/future/playback.md): the never-released
 * session's live fan-out is read and discarded — the same bytes are already
 * in the indexed log being rendered. EOF means the console ended while
 * time-traveling. Returns true when the frame must repaint. */
bool viewer_drain_console(struct viewer_state *state) {
    if (!state->drain_enabled || state->drain_fd < 0) return false;
    char buf[4096];
    for (int guard = 256; guard > 0; guard--) {
        struct pollfd pfd = {.fd = state->drain_fd, .events = POLLIN, .revents = 0};
        int pr = poll(&pfd, 1, 0);
        if (pr < 0 && errno == EINTR) continue;
        if (pr <= 0 || !(pfd.revents & (POLLIN | POLLHUP | POLLERR))) return false;
        ssize_t n = read(state->drain_fd, buf, sizeof(buf));
        if (n < 0 && errno == EINTR) continue;
        if (n > 0) continue;
        if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) return false;
        state->drain_enabled = false;
        state->follow = false;
        state->follow_exited = true;
        state->proc_active = false;
        viewer_cache_invalidate(state);
        return true;
    }
    return false;
}

static void push_history(struct viewer_state *state, off_t off) {
    if (state->history_count < VIEWER_OFFSET_HISTORY_MAX) { state->history[state->history_count++] = off; return; }
    memmove(state->history, state->history + 1, sizeof(state->history[0]) * (VIEWER_OFFSET_HISTORY_MAX - 1));
    state->history[VIEWER_OFFSET_HISTORY_MAX - 1] = off;
}

void viewer_page_down(struct viewer_state *state) {
    viewer_clear_local_scan_limit(state);
    if (state->scan_mode == VIEWER_SCAN_BACKWARD) {
        if (state->at_live_edge) return;
        if (state->visible_count == 0 || state->next_offset <= state->start_offset) return;
        /*
         * A manual PageDown after browsing older log content should advance to
         * the next real page, not replay the initial EOF anchor that was saved
         * when PageUp left the live tail.  Reusing that history entry is the
         * classic "snap back to bottom" loop: one PageUp followed by PageDown
         * jumps straight to the live edge instead of the adjacent newer page.
         */
        push_history(state, viewer_current_page_anchor(state));
        state->scan_mode = VIEWER_SCAN_FORWARD;
        state->start_offset = state->next_offset;
        state->at_live_edge = false;
        /* spec:190 — PageDown parks the selector on the bottom row; past any
         * refill count, cache_load_result clamps to the last row. */
        state->selected = viewer_body_rows(state);
        viewer_cache_invalidate(state);
        return;
    }
    if (state->visible_count == 0 || state->next_offset <= state->start_offset) return;
    /*
     * A forward scan that reached EOF is already showing the newest available
     * browsed page.  EOF itself is not a page.  Advancing to next_offset here
     * creates the apparent wrap/loop back to the bottom (or an empty tail
     * page) while the operator is trying to stay in manual navigation.
     *
     * The filter can stop exactly after filling the screen with the final real
     * line before it performs the read that would mark reached_eof.  Treat a
     * next anchor at-or-past the observed file end as EOF too, so repeated
     * PageDown stops on the last real page instead of moving to an empty
     * bottom page.
     *
     * When the call is still live, paging past the newest page has one honest
     * meaning left: return to the tail and keep following.
     */
    if (state->cache_reached_eof) {
        if (state->follow) viewer_jump_to_newest_page(state);
        return;
    }
    off_t end = state->follow ? state->tail_anchor : lseek(state->fd, 0, SEEK_END);
    if (end >= 0 && state->next_offset >= end) {
        if (state->follow) viewer_jump_to_newest_page(state);
        return;
    }
    push_history(state, state->start_offset);
    state->start_offset = state->next_offset;
    /* spec:190 — PageDown parks the selector on the bottom row (clamped). */
    state->selected = viewer_body_rows(state);
    viewer_cache_invalidate(state);
}

void viewer_clear_local_scan_limit(struct viewer_state *state) {
    state->local_scan_limit_active = false;
    state->local_scan_limit_end = 0;
}

void viewer_pin_to_oldest_visible_page(struct viewer_state *state) {
    state->at_live_edge = false;
    state->scan_mode = VIEWER_SCAN_FORWARD;
    state->history_count = 0;
    state->selected = 0;
    /*
     * The oldest page is a file boundary, not merely the first row currently
     * visible from the last backward scan.  Re-anchor at byte zero and refill
     * forward so repeated Up/PageUp at the top is idempotent and cannot reuse
     * any live-tail/history anchor that would feel like looping back down.
     * Literal/exclusion filters still start at byte zero; the filter engine
     * simply skips nonmatching lines until it finds the first visible match.
     */
    state->start_offset = 0;
    state->at_oldest_edge = true;
    viewer_clear_local_scan_limit(state);
    viewer_cache_invalidate(state);
}

void viewer_enter_browsing_mode(struct viewer_state *state, bool stabilize_visible_page) {
    if (!state->follow || !state->at_live_edge) return;
    state->at_live_edge = false;
    state->newer_scan_offset = state->newer_floor_offset = state->tail_anchor;
    if (stabilize_visible_page && state->cache_valid && state->visible_count > 0) {
        state->start_offset = state->visible[0].offset;
        state->scan_mode = VIEWER_SCAN_FORWARD;
        state->history_count = 0;
        viewer_cache_invalidate(state);
    }
}

void viewer_jump_to_newest_page(struct viewer_state *state) {
    viewer_clear_local_scan_limit(state);
    state->history_count = 0;
    state->selected = 0;
    state->newer_available = false;
    state->scan_mode = VIEWER_SCAN_BACKWARD;
    off_t end = lseek(state->fd, 0, SEEK_END);
    if (end < 0) end = state->tail_anchor;
    if (end < 0) end = 0;
    state->start_offset = state->tail_anchor = end;
    state->newer_scan_offset = state->newer_floor_offset = end;
    state->at_live_edge = state->follow;
    state->at_oldest_edge = false;
    viewer_cache_invalidate(state);
}

/* Jump to a 1-based record ordinal from the sidecar index. Filters stay
 * active: the page starts at the first visible match at or after that line. */
void viewer_perform_jump(struct viewer_state *state) {
    state->jump_active = false;
    if (!state->jump_buf[0] || !state->idx_loaded || state->idx_map.count == 0) { state->jump_buf[0] = '\0'; return; }
    unsigned long n = strtoul(state->jump_buf, NULL, 10);
    state->jump_buf[0] = '\0';
    if (n < 1) n = 1;
    if (n > state->idx_map.count) n = state->idx_map.count;
    if (state->follow && state->at_live_edge) viewer_enter_browsing_mode(state, false);
    state->scan_mode = VIEWER_SCAN_FORWARD;
    state->start_offset = state->idx_map.records[n - 1].offset;
    state->at_live_edge = state->at_oldest_edge = false;
    state->history_count = 0;
    state->selected = 0;
    viewer_clear_local_scan_limit(state);
    viewer_cache_invalidate(state);
}

void viewer_page_up(struct viewer_state *state) {
    viewer_clear_local_scan_limit(state);
    viewer_enter_browsing_mode(state, false);
    if (state->scan_mode == VIEWER_SCAN_BACKWARD) {
        state->at_live_edge = false;
        if (state->at_oldest_edge || state->visible_count == 0 ||
            state->prev_offset <= 0 || state->prev_offset >= state->start_offset) {
            viewer_pin_to_oldest_visible_page(state);
            return;
        }
        state->scan_mode = VIEWER_SCAN_BACKWARD;
        push_history(state, state->start_offset);
        state->start_offset = state->prev_offset;
        state->selected = 0;
        viewer_cache_invalidate(state);
        return;
    }
    if (state->history_count == 0) {
        if (state->start_offset != 0) { state->start_offset = 0; state->selected = 0; viewer_cache_invalidate(state); }
        return;
    }
    state->start_offset = state->history[--state->history_count];
    state->selected = 0;
    viewer_cache_invalidate(state);
}

/*
 * WO-3 (spec:192): an arrow at the screen edge scrolls the viewport one line
 * in that direction — never a page lurch. Both scrolls re-anchor the page one
 * record over and refill, so the ordinary refill/continuation machinery keeps
 * owning cache state. Only when the adjacent record is unknown (a sparse
 * filter whose next match sits beyond the probe budget) do they fall back to
 * the page operations, which already know how to hunt via idle-tick
 * continuation.
 */
static void scroll_line_down(struct viewer_state *state) {
    if (state->visible_count < 2) { viewer_page_down(state); return; }
    /* Rows below this page are still being discovered; let the ticks land. */
    if (viewer_continuation_pending(state)) return;
    if (state->cache_reached_eof) return; /* EOF is not a line */
    off_t end = state->follow ? state->tail_anchor : lseek(state->fd, 0, SEEK_END);
    if (end >= 0 && state->next_offset >= end) return;
    viewer_clear_local_scan_limit(state);
    state->scan_mode = VIEWER_SCAN_FORWARD;
    state->start_offset = state->visible[1].offset;
    state->at_live_edge = false;
    /* Past any refill count: cache_load_result clamps to the bottom row. */
    state->selected = viewer_body_rows(state);
    viewer_cache_invalidate(state);
}

static void scroll_line_up(struct viewer_state *state) {
    if (state->visible_count == 0) { viewer_page_up(state); return; }
    viewer_clear_local_scan_limit(state);
    viewer_enter_browsing_mode(state, false);
    if (state->at_oldest_edge || state->visible[0].offset <= 0) return;
    struct backmux_log_filter_options opts;
    viewer_configure_probe_opts(state, &opts);
    struct backmux_log_filter_result probe;
    if (backmux_log_filter_backward_fd(state->fd, &opts, state->visible[0].offset, viewer_scan_budget_floor(state), &probe) != 0) return;
    bool found = probe.line_count > 0, limited = probe.scan_limited;
    off_t prev_record = found ? probe.line_offsets[0] : 0;
    backmux_log_filter_result_free(&probe);
    if (!found) {
        if (limited) {
            viewer_page_up(state); /* sparse filter: the page refill + continuation own the hunt */
        } else {
            state->at_oldest_edge = true; /* whole span above scanned; nothing visible up there */
        }
        return;
    }
    state->scan_mode = VIEWER_SCAN_FORWARD;
    state->start_offset = prev_record;
    state->at_live_edge = false;
    state->selected = 0;
    viewer_cache_invalidate(state);
}

void viewer_handle_key_down(struct viewer_state *state) {
    if (state->follow && state->at_live_edge) return; /* nothing below the tail */
    if (state->selected + 1 < state->visible_count) {
        viewer_enter_browsing_mode(state, true);
        state->selected++;
    } else {
        scroll_line_down(state);
    }
}

void viewer_handle_key_up(struct viewer_state *state) {
    if (state->follow && state->at_live_edge && state->visible_count > 0) {
        /* Leaving the tail: the cursor appears on the bottom row, where the
         * operator was just looking. */
        viewer_enter_browsing_mode(state, true);
        state->selected = state->visible_count - 1;
    } else if (state->selected > 0) {
        viewer_enter_browsing_mode(state, true);
        state->selected--;
    } else {
        scroll_line_up(state);
    }
}
