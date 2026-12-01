/* The log viewer: playback: the timing index, a screen recording's repaint, and the transport.
 */
#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/log_viewer.h"
#include "viewer.h"

static int screen_marker_at(const unsigned char *buf, size_t n, size_t i);
static int screen_emit_span(int log_fd, off_t start, off_t end, int out_fd);

/*
 * Load (or reload) the timing index so timestamp and source metadata track a
 * growing followed log. The caller supplies it through
 * backmux_log_viewer_context.load_index. With no index the viewer renders without
 * timestamps, line numbers, source and playback, and says nothing false.
 */
void viewer_reload_idx(struct viewer_state *state) {
    if (!state->context.load_index) return;
    off_t size = lseek(state->fd, 0, SEEK_END);
    if (state->idx_loaded && size >= 0 && size == state->idx_loaded_raw_size) return;
    struct backmux_logidx_map fresh;
    if (state->context.load_index(state->context.index_userdata, &fresh) != 0) return;
    if (state->idx_loaded) backmux_logidx_map_free(&state->idx_map);
    state->idx_map = fresh;
    state->idx_loaded = true;
    state->idx_loaded_raw_size = size;
    /* The stream tag decides what the viewer is looking at (playback spec):
     * any pty-tagged record makes the log a terminal recording. Sticky —
     * a session that goes TUI mid-capture switches to screen physics. */
    if (!state->screen_kind) {
        for (size_t i = state->idx_map.count; i > 0; i--) {
            if (backmux_logidx_record_stream(state->idx_map.records[i - 1].meta) == BACKMUX_LOG_STREAM_PTY) {
                state->screen_kind = true;
                break;
            }
        }
    }
}

/* ---- screen-recording repaint (docs/future/playback.md, decision 5) ------ */

#define SCREEN_CLEAR_SCAN_WINDOW (256u * 1024u)

/* The screen-clearing markers a repaint can anchor on. Alt-screen switches
 * and RIS are also the sequences that must never reach the live terminal
 * raw (they would yank it out of the caller's alt screen), so the same
 * table drives both the anchor search and the emit-time rewrite. `safe`
 * marks sequences that may be emitted as-is. */
static const struct { const char *seq; size_t len; bool safe; } screen_markers[] = {
    {"\033[2J", 4, true},
    {"\033[?1049h", 8, false}, {"\033[?1049l", 8, false},
    {"\033[?1047h", 8, false}, {"\033[?1047l", 8, false},
    {"\033[?47h", 6, false},   {"\033[?47l", 6, false},
    {"\033c", 2, false},
};
#define SCREEN_MARKER_MAX_LEN 8

static int screen_marker_at(const unsigned char *buf, size_t n, size_t i) {
    if (buf[i] != 0x1b) return -1;
    for (size_t m = 0; m < sizeof(screen_markers) / sizeof(screen_markers[0]); m++) {
        size_t len = screen_markers[m].len;
        if (i + len <= n && memcmp(buf + i, screen_markers[m].seq, len) == 0) return (int)m;
    }
    return -1;
}

/* Emits log bytes [start, end) raw, rewriting unsafe screen switches to
 * plain clears. Chunked with a small carry so markers straddling chunk
 * boundaries are still seen. */
static int screen_emit_span(int log_fd, off_t start, off_t end, int out_fd) {
    unsigned char buf[16384];
    size_t have = 0;
    off_t off = start;
    for (;;) {
        while (have < sizeof(buf) && off < end) {
            ssize_t nr = pread(log_fd, buf + have, sizeof(buf) - have, off);
            if (nr < 0 && errno == EINTR) continue;
            if (nr < 0) return -1;
            if (nr == 0) { end = off; break; } /* index past a torn tail */
            have += (size_t)nr;
            off += nr;
        }
        if (have == 0) return 0;
        bool final = off >= end;
        /* Hold back a tail that could hide a split marker, unless final. */
        size_t scan_limit = final ? have : have - (SCREEN_MARKER_MAX_LEN - 1);
        size_t i = 0, emitted = 0;
        while (i < scan_limit) {
            if (buf[i] != 0x1b) { i++; continue; }
            int m = screen_marker_at(buf, have, i);
            if (m < 0 || screen_markers[m].safe) { i++; continue; }
            if (i > emitted && viewer_write_all(out_fd, (const char *)buf + emitted, i - emitted) != 0) return -1;
            if (viewer_write_all(out_fd, "\033[2J\033[H", 7) != 0) return -1;
            i += screen_markers[m].len;
            emitted = i;
        }
        if (i > emitted && viewer_write_all(out_fd, (const char *)buf + emitted, i - emitted) != 0) return -1;
        memmove(buf, buf + i, have - i);
        have -= i;
        if (final) {
            if (have > 0 && viewer_write_all(out_fd, (const char *)buf, have) != 0) return -1;
            return 0;
        }
    }
}

int backmux_log_screen_repaint(int log_fd, off_t end, bool from_start, int out_fd) {
    if (end < 0) return -1;
    off_t win_start = end > (off_t)SCREEN_CLEAR_SCAN_WINDOW ? end - (off_t)SCREEN_CLEAR_SCAN_WINDOW : 0;
    off_t anchor = -1;
    size_t win_len = (size_t)(end - win_start);
    if (win_len > 0) {
        unsigned char *win = malloc(win_len);
        if (!win) return -1;
        size_t got = 0;
        while (got < win_len) {
            ssize_t nr = pread(log_fd, win + got, win_len - got, win_start + (off_t)got);
            if (nr < 0 && errno == EINTR) continue;
            if (nr <= 0) break;
            got += (size_t)nr;
        }
        for (size_t i = 0; i < got; i++) {
            int m = screen_marker_at(win, got, i);
            if (m >= 0) anchor = win_start + (off_t)(i + screen_markers[m].len);
        }
        free(win);
    }
    if (anchor < 0) {
        if (!from_start) return 1;
        anchor = 0; /* no clear within bounded distance: re-emit from start */
    }
    if (viewer_write_all(out_fd, "\033[2J\033[H", 7) != 0) return -1;
    return screen_emit_span(log_fd, anchor, end, out_fd);
}

/* ---- playback transport (docs/future/playback.md) ----------------------- */

uint64_t viewer_now_ms(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return 0;
    return (uint64_t)ts.tv_sec * 1000ULL + (uint64_t)ts.tv_nsec / 1000000ULL;
}

/* Byte offset of the playback head: everything before it has been revealed. */
off_t viewer_playback_edge_offset(const struct viewer_state *state) {
    if (!state->idx_loaded || state->play_pos == 0) return 0;
    size_t i = state->play_pos <= state->idx_map.count ? state->play_pos : state->idx_map.count;
    const struct backmux_logidx_record *rec = &state->idx_map.records[i - 1];
    return rec->offset + (off_t)rec->len;
}

/* Re-anchor the rendered page at the playback head, like a live tail whose
 * edge is the head instead of EOF. */
void viewer_playback_anchor(struct viewer_state *state) {
    state->scan_mode = VIEWER_SCAN_BACKWARD;
    state->start_offset = viewer_playback_edge_offset(state);
    state->at_live_edge = false;
    state->at_oldest_edge = false;
    state->history_count = 0;
    state->selected = 0;
    viewer_clear_local_scan_limit(state);
    viewer_cache_invalidate(state);
}

uint64_t viewer_now_us(void) {
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) return 0;
    return (uint64_t)ts.tv_sec * 1000000ULL + (uint64_t)ts.tv_nsec / 1000ULL;
}

/* The first and the last moment the index holds. Playback lies between. */
static uint64_t first_us(const struct viewer_state *state) {
    return state->idx_map.count ? state->idx_map.records[0].ts_us : 0;
}

static uint64_t last_us(const struct viewer_state *state) {
    return state->idx_map.count ? state->idx_map.records[state->idx_map.count - 1].ts_us : 0;
}

/* How many records lie at or before a moment: what the page shows when the
 * playhead is there. */
static size_t revealed_at(const struct viewer_state *state, uint64_t us) {
    size_t lo = 0, hi = state->idx_map.count;
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        if (state->idx_map.records[mid].ts_us <= us) lo = mid + 1;
        else hi = mid;
    }
    return lo;
}

/* Zero on the timecode: the start of the capture, or the first record when
 * the index does not say when the capture began. */
static uint64_t zero_us(const struct viewer_state *state) {
    uint64_t base = state->idx_map.base_unix_us, first = first_us(state);
    return base != 0 && base <= first ? base : first;
}

uint64_t viewer_playback_elapsed_us(const struct viewer_state *state) {
    uint64_t zero = zero_us(state);
    return state->play_us > zero ? state->play_us - zero : 0;
}

uint64_t viewer_playback_total_us(const struct viewer_state *state) {
    return last_us(state) - zero_us(state);
}

/* Where the playhead is between the first record and the last, 0 to 1. */
double viewer_playback_fraction(const struct viewer_state *state) {
    uint64_t first = first_us(state), last = last_us(state);
    if (last <= first || state->play_us <= first) return 0.0;
    if (state->play_us >= last) return 1.0;
    return (double)(state->play_us - first) / (double)(last - first);
}

/* Puts the playhead at a moment and shows the page as it was then. */
static void set_playhead(struct viewer_state *state, uint64_t us) {
    uint64_t first = first_us(state), last = last_us(state);
    state->play_us = us < first ? first : (us > last ? last : us);
    state->play_pos = revealed_at(state, state->play_us);
    state->play_wall_us = viewer_now_us();
    state->play_carry = 0.0;
    viewer_playback_anchor(state);
}

/* To the start of the recording, or to its end. */
void viewer_playback_seek(struct viewer_state *state, bool to_end) {
    set_playhead(state, to_end ? last_us(state) : first_us(state));
}

void viewer_playback_scrub(struct viewer_state *state, size_t column, size_t last) {
    uint64_t first = first_us(state), span = last_us(state) - first;
    uint64_t offset = span / last * column + span % last * column / last;
    vcr_stop(&state->vcr);
    set_playhead(state, first + offset);
}

void viewer_playback_enter(struct viewer_state *state, bool at_end, int dir, bool paused) {
    state->vcr.mode = paused ? VCR_PAUSED : VCR_PLAYING;
    state->vcr.dir = paused ? 0 : dir;
    state->vcr.v = paused ? 0.0 : VCR_V0;
    state->newer_available = false;
    state->newer_scan_offset = state->newer_floor_offset = state->tail_anchor;
    viewer_playback_seek(state, at_end);
}

/* Esc/q leave playback into browsing; reaching the live edge of a followed
 * log resumes the tail (spec: scrub-to-live-edge resumes the tail). */
void viewer_playback_leave(struct viewer_state *state, bool to_tail) {
    state->vcr = (vcr_transport){VCR_LIVE, 0, 0.0};
    state->dragging_playhead = false;
    memset(state->clock_drawn, 0, sizeof(state->clock_drawn));
    if (to_tail && state->follow) {
        viewer_jump_to_newest_page(state);
        return;
    }
    viewer_cache_invalidate(state); /* repaint as a browse page: the cursor appears */
}

/* Moves the playhead by the time that has passed since it last moved, at
 * the transport's rate, and says what must be redrawn: the page, when a
 * record came into view or went out of it, or only the clock. Called on
 * every idle tick, so the playhead never stands still while playback runs:
 * that is what makes the timecode roll. */
int viewer_playback_tick(struct viewer_state *state) {
    if (state->vcr.mode != VCR_PLAYING || !state->idx_loaded || state->idx_map.count == 0) return VIEWER_TICK_NONE;
    uint64_t now = viewer_now_us();
    double move = (double)(now - state->play_wall_us) * state->vcr.v + state->play_carry;
    state->play_wall_us = now;
    uint64_t whole = (uint64_t)move;
    state->play_carry = move - (double)whole;
    if (state->vcr.dir > 0) {
        if (state->play_us >= last_us(state)) {
            viewer_reload_idx(state); /* a live log may have grown */
            if (state->play_us >= last_us(state)) {
                if (state->follow) {
                    viewer_playback_leave(state, true);
                    return VIEWER_TICK_PAGE;
                }
                vcr_stop(&state->vcr); /* end of a finished log */
                return VIEWER_TICK_PAGE;
            }
        }
        uint64_t room = last_us(state) - state->play_us;
        state->play_us += whole < room ? whole : room;
    } else {
        if (state->play_us <= first_us(state)) {
            vcr_stop(&state->vcr); /* rewound to the start of time */
            return VIEWER_TICK_PAGE;
        }
        uint64_t room = state->play_us - first_us(state);
        state->play_us -= whole < room ? whole : room;
    }
    size_t pos = revealed_at(state, state->play_us);
    if (pos == state->play_pos) return VIEWER_TICK_CLOCK;
    state->play_pos = pos;
    viewer_playback_anchor(state);
    return VIEWER_TICK_PAGE;
}

/* The playhead starts moving from now: time spent stopped is not played. */
static void start_moving(struct viewer_state *state) {
    state->play_wall_us = viewer_now_us();
    state->play_carry = 0.0;
}

/* Space pauses playback. From the live tail it freezes the recorded edge. */
void viewer_transport_space(struct viewer_state *state) {
    if (!viewer_in_playback(state)) {
        viewer_reload_idx(state);
        if (!state->idx_loaded || state->idx_map.count == 0) return;
        viewer_playback_enter(state, true, +1, true);
        return;
    }
    vcr_on_space(&state->vcr);
}

/* `.` / `,`: the direction keys (vcr.h). The key of the way playback is
 * going increases the speed and the other decreases it. Either starts at
 * real time after a pause. From the live tail `,` starts rewinding at real
 * time; `.` has nothing ahead of real time. */
void viewer_transport_rate(struct viewer_state *state, int dir) {
    if (!viewer_in_playback(state)) {
        if (dir > 0) return;
        viewer_reload_idx(state);
        if (!state->idx_loaded || state->idx_map.count == 0) return;
        viewer_playback_enter(state, true, -1, false);
        return;
    }
    bool was_playing = state->vcr.mode == VCR_PLAYING;
    vcr_on_dir_key(&state->vcr, dir);
    if (!was_playing) start_moving(state);
}
