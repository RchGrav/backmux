/* The log viewer: the one page of matching lines the viewer holds, and how it is filled.
 */
#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/log_viewer.h"
#include "viewer.h"

static void cache_clear(struct viewer_state *state);
static int cache_ensure_capacity(struct viewer_state *state, size_t cap);
static int cache_append_rows(struct viewer_state *state, const struct backmux_log_filter_result *r, bool prepend);
static int cache_load_result(struct viewer_state *state, const struct backmux_log_filter_result *result, size_t cap);
static void select_record_after_refill(struct viewer_state *state, off_t offset);
static int appended_range_has_match(struct viewer_state *state, off_t start, off_t end, bool *has_match, off_t *scanned_to);
static void configure_filter_opts(const struct viewer_state *state, struct backmux_log_filter_options *opts);
static int refill_forward_from(struct viewer_state *state, struct backmux_log_filter_options *opts, size_t scan_budget, off_t off, struct backmux_log_filter_result *result);

void viewer_free_examples(struct viewer_state *state) {
    for (size_t i = 0; i < state->example_count; i++) free(state->examples[i]);
    memset(state->examples, 0, sizeof(state->examples));
    state->example_count = 0;
}

static void cache_clear(struct viewer_state *state) {
    if (state->visible) for (size_t i = 0; i < state->visible_count; i++) free(state->visible[i].line);
    state->visible_count = 0;
    state->prev_offset = state->next_offset = state->start_offset;
    state->cache_scan_limited = state->cache_reached_eof = state->cache_local_limited = false;
    state->cache_bytes_read = state->cache_lines_scanned = state->cache_match_count = 0;
    state->at_oldest_edge = false;
}

void viewer_cache_free(struct viewer_state *state) {
    cache_clear(state);
    free(state->visible);
    state->visible = NULL;
    state->visible_capacity = 0;
    state->cache_valid = false;
}

static int cache_ensure_capacity(struct viewer_state *state, size_t cap) {
    if (state->visible_capacity >= cap) return 0;
    struct viewer_row *grown = realloc(state->visible, cap * sizeof(*state->visible));
    if (!grown) return -1;
    memset(grown + state->visible_capacity, 0, (cap - state->visible_capacity) * sizeof(*grown));
    state->visible = grown;
    state->visible_capacity = cap;
    return 0;
}

/* Copy scanner rows into the page cache. prepend inserts them above row 0
 * (backward continuation: older rows arrive above) and unwinds fully on a
 * copy failure; appended rows are owned as they land. */
static int cache_append_rows(struct viewer_state *state, const struct backmux_log_filter_result *r, bool prepend) {
    size_t add = r->line_count;
    if (add == 0) return 0;
    if (cache_ensure_capacity(state, state->visible_count + add) != 0) return -1;
    if (prepend) memmove(state->visible + add, state->visible, state->visible_count * sizeof(*state->visible));
    for (size_t i = 0; i < add; i++) {
        char *copy = strdup(r->lines[i]);
        if (!copy) {
            if (!prepend) return -1;
            for (size_t j = 0; j < i; j++) free(state->visible[j].line);
            memmove(state->visible, state->visible + add, state->visible_count * sizeof(*state->visible));
            return -1;
        }
        size_t at = prepend ? i : state->visible_count++;
        state->visible[at].line = copy;
        state->visible[at].offset = r->line_offsets[i];
    }
    if (prepend) state->visible_count += add;
    return 0;
}

static int cache_load_result(struct viewer_state *state, const struct backmux_log_filter_result *result, size_t cap) {
    if (cache_ensure_capacity(state, cap ? cap : 1) != 0) return -1;
    cache_clear(state);
    if (cache_append_rows(state, result, false) != 0) {
        cache_clear(state);
        return -1;
    }
    state->prev_offset = result->prev_offset;
    state->next_offset = result->next_offset;
    state->cache_scan_limited = result->scan_limited;
    state->cache_reached_eof = result->reached_eof;
    state->cache_bytes_read = result->bytes_read;
    state->cache_lines_scanned = result->lines_scanned;
    state->cache_match_count = result->match_count;
    state->at_oldest_edge = state->scan_mode == VIEWER_SCAN_BACKWARD
        ? (!result->scan_limited && result->match_count <= result->line_count)
        : state->start_offset == 0;
    state->cache_valid = true;
    state->scan_generation++;
    if (state->selected >= state->visible_count && state->visible_count > 0) state->selected = state->visible_count - 1;
    if (state->visible_count == 0) state->selected = 0;
    /*
     * WO-3 (spec:177-190): selection is record identity, not a row number.
     * When an operation asked for a record by offset, resolve it against the
     * fresh page: the record itself if still visible, else the record
     * underneath it, else the nearest previous one.
     */
    if (state->select_resolve) {
        state->select_resolve = false;
        if (state->visible_count > 0) {
            size_t pick = state->visible_count - 1;
            for (size_t i = 0; i < state->visible_count; i++) {
                if (state->visible[i].offset >= state->select_offset) { pick = i; break; }
            }
            state->selected = pick;
        }
    }
    return 0;
}

void viewer_cache_invalidate(struct viewer_state *state) {
    state->cache_valid = false;
}

/* Ask the next refill to keep the cursor on this record (see the resolution
 * rules in cache_load_result). */
static void select_record_after_refill(struct viewer_state *state, off_t offset) {
    state->select_resolve = true;
    state->select_offset = offset;
}

bool viewer_refresh_terminal_size(struct viewer_state *state) {
    size_t old_rows = state->rows, old_cols = state->cols;
    struct winsize ws;
    if (ioctl(STDOUT_FILENO, TIOCGWINSZ, &ws) == 0 && ws.ws_row > 0 && ws.ws_col > 0) {
        state->rows = ws.ws_row;
        state->cols = ws.ws_col;
    } else { state->rows = 24; state->cols = 80; }
    if (old_rows && (old_rows != state->rows || old_cols != state->cols)) {
        /* A relayout must not move the cursor off its record (spec:177). */
        if (state->selected < state->visible_count) {
            select_record_after_refill(state, state->visible[state->selected].offset);
        }
        viewer_cache_invalidate(state);
        return true;
    }
    return false;
}

off_t viewer_current_page_anchor(const struct viewer_state *state) {
    if (state->visible_count > 0) return state->visible[0].offset;
    return state->start_offset;
}

void viewer_reset_filter_navigation(struct viewer_state *state) {
    bool preserve_browsed_page = state->follow && !state->at_live_edge;
    off_t browsed_anchor = preserve_browsed_page ? viewer_current_page_anchor(state) : 0;
    state->scan_mode = VIEWER_SCAN_FORWARD;
    state->at_live_edge = false;
    state->newer_available = false;
    viewer_clear_local_scan_limit(state);
    if (state->follow) {
        off_t end = lseek(state->fd, 0, SEEK_END);
        if (end >= 0) state->tail_anchor = end;
        state->newer_scan_offset = state->newer_floor_offset = state->tail_anchor;
        if (preserve_browsed_page) {
            state->start_offset = browsed_anchor < 0 ? 0 : browsed_anchor;
            if (state->next_offset > state->start_offset) {
                state->local_scan_limit_active = true;
                state->local_scan_limit_end = state->next_offset;
            }
        } else {
            if (end >= 0) state->start_offset = end;
            state->scan_mode = VIEWER_SCAN_BACKWARD;
            state->at_live_edge = true;
        }
    } else {
        state->start_offset = state->tail_anchor = 0;
        state->newer_scan_offset = state->newer_floor_offset = 0;
    }
    state->history_count = 0;
    /* The page anchor survives the filter edit, so the selection does too:
     * the same record stays selected, or resolves per spec:179-185. */
    if (preserve_browsed_page && state->selected < state->visible_count) {
        select_record_after_refill(state, state->visible[state->selected].offset);
    }
    state->selected = 0;
    viewer_cache_invalidate(state);
}

/*
 * Rows available for log content. The polished chrome pins a one-line header
 * plus a one-line footer; a filter row appears between them only while a
 * filter is typed. The --debug-stats harness keeps the legacy single header
 * line so its frozen navigation assertions stay byte-stable.
 */
size_t viewer_body_rows(const struct viewer_state *state) {
    size_t chrome = state->debug_stats ? 2 : ((state->filter[0] || state->jump_active) ? 3 : 2);
    if (viewer_in_playback(state) && !state->debug_stats) chrome++; /* the transport row (clock.c) */
    return state->rows > chrome ? state->rows - chrome : 1;
}

/* Single-hit probe options: find one match, keep the ring honest. */
void viewer_configure_probe_opts(const struct viewer_state *state, struct backmux_log_filter_options *opts) {
    configure_filter_opts(state, opts);
    opts->visible_capacity = 1;
    opts->max_results = 1;
    opts->match_ring_capacity = 1;
}

size_t viewer_scan_budget_floor(const struct viewer_state *state) {
    size_t budget = viewer_body_rows(state) * VIEWER_SCAN_BYTES_PER_ROW;
    return budget < VIEWER_SCAN_BUDGET_FLOOR ? VIEWER_SCAN_BUDGET_FLOOR : budget;
}

static int appended_range_has_match(struct viewer_state *state, off_t start, off_t end, bool *has_match, off_t *scanned_to) {
    *has_match = false;
    *scanned_to = start;
    if (end <= start) return 0;
    if (lseek(state->fd, start, SEEK_SET) < 0) return -1;

    struct backmux_log_filter_options opts;
    viewer_configure_probe_opts(state, &opts);
    opts.scan_byte_budget = viewer_scan_budget_floor(state);
    off_t appended_bytes = end - start;
    if (appended_bytes > 0 && (uintmax_t)appended_bytes < (uintmax_t)opts.scan_byte_budget) opts.scan_byte_budget = (size_t)appended_bytes;

    struct backmux_log_filter_result result;
    if (backmux_log_filter_fd(state->fd, &opts, &result) != 0) return -1;
    *has_match = result.match_count > 0;
    *scanned_to = result.next_offset > start ? result.next_offset : start;
    if (*scanned_to > end) *scanned_to = end;
    backmux_log_filter_result_free(&result);
    return 0;
}

int viewer_handle_follow_tick(struct viewer_state *state) {
    bool changed = false;
    off_t end = lseek(state->fd, 0, SEEK_END);
    if (end >= 0 && end > state->tail_anchor) {
        state->tail_anchor = end;
        if (state->at_live_edge) {
            state->start_offset = state->newer_scan_offset = state->newer_floor_offset = end;
            state->newer_available = false;
            viewer_cache_invalidate(state);
            changed = true;
        }
    }
    if (end >= 0 && !state->at_live_edge && !state->newer_available && state->newer_scan_offset < state->tail_anchor) {
        off_t scanned_to = state->newer_scan_offset;
        bool has_match = false;
        if (appended_range_has_match(state, state->newer_scan_offset, state->tail_anchor, &has_match, &scanned_to) != 0) {
            return -1;
        }
        if (scanned_to > state->newer_scan_offset) state->newer_scan_offset = scanned_to;
        if (has_match) {
            state->newer_available = true;
            changed = true;
        }
    }
    if (state->follow && state->cache_reached_eof && state->is_running && !state->is_running(state->running_userdata)) {
        state->follow = false;
        state->follow_exited = true;
        state->proc_active = false;
        int code = 0;
        if (state->get_exit_code && state->get_exit_code(state->running_userdata, &code)) {
            state->exit_code = code;
            state->has_exit_code = true;
        }
        viewer_cache_invalidate(state);
        changed = true;
    }
    return changed ? 1 : 0;
}

/* The exit message must never lie: before quitting, do one final check for
 * matches that appeared below while the operator was browsed away. */
int viewer_mark_newer_before_quit(struct viewer_state *state) {
    if (!state->follow || state->at_live_edge || state->newer_available) return 0;
    off_t end = lseek(state->fd, 0, SEEK_END);
    if (end < 0) return -1;
    if (end > state->tail_anchor) state->tail_anchor = end;
    if (state->newer_scan_offset >= state->tail_anchor) {
        struct backmux_log_filter_options opts;
        viewer_configure_probe_opts(state, &opts);
        struct backmux_log_filter_result tail_result;
        if (backmux_log_filter_backward_fd(state->fd, &opts, state->tail_anchor, VIEWER_SCAN_BUDGET_FLOOR, &tail_result) != 0) return -1;
        bool has_tail_match = tail_result.line_count > 0 && tail_result.line_offsets[0] >= state->newer_floor_offset;
        backmux_log_filter_result_free(&tail_result);
        if (!has_tail_match) return 0;
        state->newer_available = true;
        return 1;
    }
    off_t scanned_to = state->newer_scan_offset;
    bool has_match = false;
    if (appended_range_has_match(state, state->newer_scan_offset, state->tail_anchor, &has_match, &scanned_to) != 0) return -1;
    if (scanned_to > state->newer_scan_offset) state->newer_scan_offset = scanned_to;
    if (!has_match) return 0;
    state->newer_available = true;
    return 1;
}

int viewer_toggle_example(struct viewer_state *state, const char *line) {
    if (!line) return 0;
    /* Space edits the line the operator is looking at: pin the rendered page
     * first so the exclusion does not re-anchor at EOF ("looping" back down). */
    viewer_enter_browsing_mode(state, true);
    /* spec:179-185 — after the exclusion lands, the selection resolves to
     * this record, else the record underneath it, else nearest previous. */
    off_t selected_record = state->selected < state->visible_count
                                ? state->visible[state->selected].offset
                                : (off_t)-1;
    for (size_t i = 0; i < state->example_count; i++) {
        if (state->examples[i] && strcmp(state->examples[i], line) == 0) {
            free(state->examples[i]);
            for (size_t j = i + 1; j < state->example_count; j++) state->examples[j - 1] = state->examples[j];
            state->examples[--state->example_count] = NULL;
            viewer_reset_filter_navigation(state);
            if (selected_record >= 0) select_record_after_refill(state, selected_record);
            return 0;
        }
    }
    if (state->example_count >= BACKMUX_LOG_VIEWER_MAX_EXAMPLES) return 0;
    char *copy = strdup(line);
    if (!copy) return -1;
    state->examples[state->example_count++] = copy;
    viewer_reset_filter_navigation(state);
    if (selected_record >= 0) select_record_after_refill(state, selected_record);
    return 0;
}

static void configure_filter_opts(const struct viewer_state *state, struct backmux_log_filter_options *opts) {
    *opts = state->base_opts;
    opts->literal = state->filter[0] ? state->filter : NULL;
    opts->similar_example_count = 0;
    opts->exclude_example_count = state->example_count;
    for (size_t i = 0; i < opts->exclude_example_count; i++) opts->exclude_examples[i] = state->examples[i];
    size_t visible_rows = viewer_body_rows(state);
    opts->visible_capacity = visible_rows;
    opts->max_results = visible_rows;
    if (opts->match_ring_capacity < visible_rows * 4) opts->match_ring_capacity = visible_rows * 4;
    opts->idx_map = state->idx_loaded ? &state->idx_map : NULL;
    opts->source_mask = state->source_mask;
}

/* Re-anchor forward at `off` and rescan; the shared tail of both backward
 * refill restarts (empty backward page, oldest backward page). */
static int refill_forward_from(struct viewer_state *state, struct backmux_log_filter_options *opts,
                               size_t scan_budget, off_t off, struct backmux_log_filter_result *result) {
    state->start_offset = off;
    state->scan_mode = VIEWER_SCAN_FORWARD;
    state->history_count = 0;
    state->at_live_edge = false;
    backmux_log_filter_result_free(result);
    opts->scan_byte_budget = scan_budget;
    /* A pinned byte range (browsed-page preserve, playback head) caps forward
     * scans on every refill path, not only the plain forward branch. */
    if (state->local_scan_limit_active && state->local_scan_limit_end > off) {
        off_t cap = state->local_scan_limit_end - off;
        if ((uintmax_t)cap < (uintmax_t)opts->scan_byte_budget) opts->scan_byte_budget = (size_t)cap;
    }
    if (lseek(state->fd, off, SEEK_SET) < 0) return -1;
    return backmux_log_filter_fd(state->fd, opts, result);
}

int viewer_refill_cache(struct viewer_state *state) {
    viewer_reload_idx(state);
    if (viewer_in_playback(state)) {
        /* The playback head is the visible end of time: no scan on any refill
         * path may reveal bytes past it. */
        state->local_scan_limit_active = true;
        state->local_scan_limit_end = viewer_playback_edge_offset(state);
    }
    struct backmux_log_filter_options opts;
    configure_filter_opts(state, &opts);
    size_t visible_rows = viewer_body_rows(state);
    size_t scan_budget = visible_rows * VIEWER_SCAN_BYTES_PER_ROW;
    bool local_capped = false;
    struct backmux_log_filter_result result;
    if (state->scan_mode == VIEWER_SCAN_BACKWARD) {
        if (state->follow && state->at_live_edge) {
            off_t end = lseek(state->fd, 0, SEEK_END);
            if (end >= 0) {
                state->start_offset = state->tail_anchor = end;
                state->newer_scan_offset = state->newer_floor_offset = end;
            }
        }
        if (backmux_log_filter_backward_fd(state->fd, &opts, state->start_offset, scan_budget, &result) != 0) return -1;
        bool oldest_backward_page = !result.scan_limited && result.match_count <= result.line_count;
        if (state->start_offset > 0 && !result.scan_limited && result.line_count == 0) {
            /* Nothing above the anchor matched: the page lives at the top. */
            if (refill_forward_from(state, &opts, scan_budget, 0, &result) != 0) return -1;
        } else if (!state->at_live_edge && oldest_backward_page && result.line_count > 0) {
            /* The backward window hit the oldest match: pin the page under it
             * so repeated PageUp is idempotent. */
            if (refill_forward_from(state, &opts, scan_budget, result.line_offsets[0], &result) != 0) return -1;
        }
    } else {
        opts.scan_byte_budget = scan_budget;
        if (state->local_scan_limit_active && state->local_scan_limit_end > state->start_offset) {
            off_t local_budget = state->local_scan_limit_end - state->start_offset;
            if (local_budget > 0 && (uintmax_t)local_budget < (uintmax_t)opts.scan_byte_budget) {
                opts.scan_byte_budget = (size_t)local_budget;
                local_capped = true;
            }
        }
        if (lseek(state->fd, state->start_offset, SEEK_SET) < 0) return -1;
        if (backmux_log_filter_fd(state->fd, &opts, &result) != 0) return -1;
    }
    viewer_clear_local_scan_limit(state);
    int rc = cache_load_result(state, &result, visible_rows);
    backmux_log_filter_result_free(&result);
    /* Playback pages are deliberately truncated at the head: continuation
     * ticks must never scan past it. */
    if (rc == 0) state->cache_local_limited = local_capped || viewer_in_playback(state);
    return rc;
}

/*
 * WO-2: the engine must never pretend a match does not exist because a budget
 * expired. A page whose scan was budget-limited keeps scanning in idle-tick
 * slices until the viewport is satisfied or the page's file boundary is
 * exhausted. Pages deliberately pinned to a byte range (cache_local_limited)
 * stay as scanned: their truncation is intent, not a budget accident.
 */
bool viewer_continuation_pending(const struct viewer_state *state) {
    /* A budget-limited page keeps scanning; an unfilled forward page that
     * reached EOF keeps watching, because EOF is not a permanent fact on a
     * live log (the re-probe is a zero-byte read until the file grows). */
    return state->cache_valid && !state->cache_local_limited &&
           state->visible_count < viewer_body_rows(state) &&
           (state->cache_scan_limited ||
            (state->scan_mode == VIEWER_SCAN_FORWARD && state->cache_reached_eof));
}

int viewer_continue_scan_tick(struct viewer_state *state) {
    size_t room = viewer_body_rows(state) - state->visible_count;
    struct backmux_log_filter_options opts;
    configure_filter_opts(state, &opts);
    opts.visible_capacity = room;
    opts.max_results = room;
    size_t budget = viewer_scan_budget_floor(state);
    bool was_limited = state->cache_scan_limited;
    bool changed = false;
    struct backmux_log_filter_result result;
    if (state->scan_mode == VIEWER_SCAN_BACKWARD) {
        off_t anchor = state->prev_offset;
        if (anchor <= 0) { state->cache_scan_limited = false; return 1; }
        if (backmux_log_filter_backward_fd(state->fd, &opts, anchor, budget, &result) != 0) return -1;
        size_t add = result.line_count;
        if (cache_append_rows(state, &result, true) != 0) { backmux_log_filter_result_free(&result); return -1; }
        if (add > 0) {
            /* Older rows arrive above: the cursor stays on the same record. */
            if (state->visible_count > add && !(state->follow && state->at_live_edge)) state->selected += add;
            changed = true;
        }
        state->prev_offset = result.prev_offset;
        state->cache_scan_limited = result.scan_limited;
        if (!result.scan_limited && result.match_count <= result.line_count) state->at_oldest_edge = true;
    } else {
        if (lseek(state->fd, state->next_offset, SEEK_SET) < 0) return -1;
        opts.scan_byte_budget = budget;
        if (backmux_log_filter_fd(state->fd, &opts, &result) != 0) return -1;
        if (cache_append_rows(state, &result, false) != 0) { backmux_log_filter_result_free(&result); return -1; }
        if (result.line_count > 0) changed = true;
        if (result.next_offset > state->next_offset) state->next_offset = result.next_offset;
        state->cache_scan_limited = result.scan_limited;
        state->cache_reached_eof = result.reached_eof;
    }
    state->cache_bytes_read += result.bytes_read;
    state->cache_lines_scanned += result.lines_scanned;
    state->cache_match_count += result.match_count;
    backmux_log_filter_result_free(&result);
    if (was_limited && !state->cache_scan_limited) changed = true;
    return changed ? 1 : 0;
}
