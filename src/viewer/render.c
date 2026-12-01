/* The log viewer: drawing: a line's prefix, the help for each mode, the chrome, the indicator.
 */
#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/log_viewer.h"
#include "viewer.h"

static size_t viewer_row_prefix(const struct viewer_state *state, off_t offset, char *out, size_t n);
static char *build_display_line(const struct viewer_state *state, size_t i, size_t *out_len);
static int emit_display_row(const char *seg, size_t seglen, size_t width, bool selected, const char *sgr);
static const char *viewer_row_sgr(const struct viewer_state *state, off_t offset);
static int render_help_overlay(const struct viewer_state *state, size_t body_rows);
static int render_body_polished(struct viewer_state *state, size_t body_rows);
static void viewer_status_text(const struct viewer_state *state, char *out, size_t n);
static int render_header_polished(const struct viewer_state *state);
static int render_footer_polished(const struct viewer_state *state);
static int render_polished(struct viewer_state *state);
static int render_legacy(struct viewer_state *state);
static int render_screen_frame(struct viewer_state *state);

/* Presentation-only prefix for one record: line number, timestamp, source
 * column. Bracketed fields mark record starts, which keeps wrapped
 * continuation rows visually distinct and filtered gaps visible in the
 * numbering. Emitted as printable ASCII so byte-width accounting stays exact. */
static size_t viewer_row_prefix(const struct viewer_state *state, off_t offset, char *out, size_t n) {
    if (n == 0) return 0;
    out[0] = '\0';
    size_t used = 0;
    const struct backmux_logidx_record *rec =
        state->idx_loaded ? backmux_logidx_map_find(&state->idx_map, offset) : NULL;
    if (state->line_numbers && rec && used + 12 < n) {
        size_t ordinal = (size_t)(rec - state->idx_map.records) + 1;
        int w = snprintf(out + used, n - used, "[%7zu] ", ordinal);
        if (w > 0 && (size_t)w < n - used) used += (size_t)w;
    }
    if (state->ts_mode != BACKMUX_TS_NONE && rec && used + 4 < n) {
        char ts[48];
        size_t tlen;
        if (state->ts_zone == 2) {
            /* Monotonic display: elapsed since the capture base, one Ctrl-U
             * family with local and UTC (playback spec). */
            uint64_t rel = rec->ts_us > state->idx_map.base_unix_us ? rec->ts_us - state->idx_map.base_unix_us : 0;
            int w = snprintf(ts, sizeof(ts), "+%02llu:%02llu:%02llu.%03llu",
                             (unsigned long long)(rel / 3600000000ULL),
                             (unsigned long long)(rel / 60000000ULL % 60ULL),
                             (unsigned long long)(rel / 1000000ULL % 60ULL),
                             (unsigned long long)(rel / 1000ULL % 1000ULL));
            tlen = w > 0 ? (size_t)w : 0;
        } else {
            tlen = backmux_logidx_format_time(rec->ts_us, state->ts_mode, state->ts_zone == 1, ts, sizeof(ts));
        }
        while (tlen > 0 && ts[tlen - 1] == ' ') ts[--tlen] = '\0';
        if (tlen > 0) {
            int w = snprintf(out + used, n - used, "[%s] ", ts);
            if (w > 0 && (size_t)w < n - used) used += (size_t)w;
        }
    }
    if (state->source_column && used + 6 < n) {
        const char *label = "OUT | ";
        if (rec) {
            switch (backmux_logidx_record_stream(rec->meta)) {
                case BACKMUX_LOG_STREAM_STDERR: label = "ERR | "; break;
                case BACKMUX_LOG_STREAM_STDIN:  label = "IN  | "; break;
                case BACKMUX_LOG_STREAM_PTY:    label = "PTY | "; break;
                default:                     label = "OUT | "; break;
            }
        }
        memcpy(out + used, label, 6);
        used += 6;
        out[used] = '\0';
    }
    return used;
}

/* Builds the sanitized display text (prefix + record text) for one visible row. */
static char *build_display_line(const struct viewer_state *state, size_t i, size_t *out_len) {
    char prefix[96];
    size_t plen = viewer_row_prefix(state, state->visible[i].offset, prefix, sizeof(prefix));
    const char *line = state->visible[i].line;
    size_t linelen = 0;
    for (const unsigned char *p = (const unsigned char *)line; *p && *p != '\n'; p++) linelen++;
    char *buf = malloc(plen + linelen + 1);
    if (!buf) return NULL;
    memcpy(buf, prefix, plen);
    size_t k = plen;
    for (const unsigned char *p = (const unsigned char *)line; *p && *p != '\n'; p++) {
        buf[k++] = (isprint(*p) || *p == '\t') ? (char)*p : ' ';
    }
    buf[k] = '\0';
    *out_len = k;
    return buf;
}

static int emit_display_row(const char *seg, size_t seglen, size_t width, bool selected, const char *sgr) {
    if (sgr && viewer_puts(sgr) != 0) return -1;
    if (selected && viewer_puts("\033[7m") != 0) return -1;
    if (seglen > width) seglen = width;
    if (viewer_write_all(STDOUT_FILENO, seg, seglen) != 0) return -1;
    /* A row that reaches the last column needs no erase, and must not get
     * one: it would take the last character with it (viewer.h). */
    if (seglen < width && viewer_puts("\033[K") != 0) return -1;
    if ((selected || sgr) && viewer_puts("\033[0m") != 0) return -1;
    return viewer_puts("\r\n");
}

/* Row tint by recorded stream, when the sidecar knows it: stderr reads red. */
static const char *viewer_row_sgr(const struct viewer_state *state, off_t offset) {
    if (!state->colors || !state->idx_loaded) return NULL;
    const struct backmux_logidx_record *rec = backmux_logidx_map_find(&state->idx_map, offset);
    if (rec && backmux_logidx_record_stream(rec->meta) == BACKMUX_LOG_STREAM_STDERR) return "\033[31m";
    return NULL;
}

/*
 * Centered key reference, drawn in the body while help is open. Any key
 * dismisses it. A footer one-liner cannot hold the whole key map at 80
 * columns without truncating itself mid-word.
 */
static int render_help_overlay(const struct viewer_state *state, size_t body_rows) {
    static const char *browse_lines[] = {
        "Type        Filter as you type",
        "Backspace   Relax the filter",
        "Space       Exclude lines like the selected line",
        "Ctrl-R      Reset all filters",
        "Up/Down     Move the selection",
        "PgUp/PgDn   Page through matches",
        "Home/End    Oldest page / live tail",
        "Ctrl-G      Go to line number",
        "Ctrl-L      Line numbers",
        "Ctrl-T      Timestamps: off, time, date",
        "Ctrl-U      Local, UTC, or elapsed timestamps",
        "Ctrl-W      Wrap long lines",
        "Ctrl-Y      Source column",
        "Wheel       Scroll (spin faster, move faster)",
        "Esc         Quit",
    };
    /* At the live tail the transport keys are live too (playback spec:
     * transport during tail) — the help says so, and there is no zap line
     * because the tail has no selection to zap. */
    static const char *tail_lines[] = {
        "Space       Freeze the live edge (playback, paused)",
        ",           Rewind into the recorded history",
        "Type        Filter as you type",
        "Backspace   Relax the filter",
        "Ctrl-R      Reset all filters",
        "Up/PgUp     Browse back through matches",
        "Home/End    Oldest page / live tail",
        "Ctrl-G      Go to line number",
        "Ctrl-L      Line numbers",
        "Ctrl-T      Timestamps: off, time, date",
        "Ctrl-U      Local, UTC, or elapsed timestamps",
        "Ctrl-W      Wrap long lines",
        "Ctrl-Y      Source column",
        "Wheel       Scroll (spin faster, move faster)",
        "Esc         Quit",
    };
    /* Playback mode shows only the keys that exist in it: transport plus the
     * shared display toggles (one set of physics). */
    static const char *play_lines[] = {
        "Space       Pause playback",
        ".           Forward, faster each press; slower when going back",
        ",           Backward, faster each press; slower when going forward",
        "Home/End    Start / live edge",
        "Drag playhead  Seek and pause",
        "/           Large timecode on or off",
        "Ctrl-L      Line numbers",
        "Ctrl-T      Timestamps: off, time, date",
        "Ctrl-U      Local, UTC, or elapsed timestamps",
        "Ctrl-W      Wrap long lines",
        "Ctrl-Y      Source column",
        "Esc         Back to browsing",
    };
    /* A terminal recording is not lines (playback spec): its help shows only
     * transport, timestamps, and seek — line controls do not exist there. */
    static const char *screen_lines[] = {
        "Space       Pause playback",
        ".           Forward, faster each press; slower when going back",
        ",           Backward, faster each press; slower when going forward",
        "Home/End    Start of time / live edge",
        "Drag playhead  Seek and pause",
        "/           Large timecode on or off",
        "Ctrl-T      Timestamps: off, time, date",
        "Ctrl-U      UTC or local timestamps",
        "Esc         Leave",
    };
    bool tailing = state->follow && state->at_live_edge && !viewer_in_playback(state);
    const char *const *lines = state->screen_kind ? screen_lines
                               : viewer_in_playback(state) ? play_lines
                               : tailing          ? tail_lines : browse_lines;
    size_t n = state->screen_kind ? sizeof(screen_lines) / sizeof(screen_lines[0])
               : viewer_in_playback(state) ? sizeof(play_lines) / sizeof(play_lines[0])
               : tailing          ? sizeof(tail_lines) / sizeof(tail_lines[0])
                                  : sizeof(browse_lines) / sizeof(browse_lines[0]);
    size_t width = state->cols ? state->cols : 80;
    size_t blockw = 0;
    for (size_t i = 0; i < n; i++) if (strlen(lines[i]) > blockw) blockw = strlen(lines[i]);
    size_t left = width > blockw ? (width - blockw) / 2 : 0;
    size_t top = body_rows > n ? (body_rows - n) / 2 : 0;
    char pad[256];
    if (left >= sizeof(pad)) left = sizeof(pad) - 1;
    memset(pad, ' ', left);
    pad[left] = '\0';
    size_t used = 0;
    for (; used < top; used++) if (viewer_puts("\033[K\r\n") != 0) return -1;
    for (size_t i = 0; i < n && used < body_rows; i++, used++) {
        if (viewer_puts(pad) != 0) return -1;
        if (viewer_put_capped(lines[i], width > left ? width - left : 0) != 0) return -1;
        if (viewer_puts("\033[K\r\n") != 0) return -1;
    }
    for (; used < body_rows; used++) if (viewer_puts("\033[K\r\n") != 0) return -1;
    return 0;
}

static int render_body_polished(struct viewer_state *state, size_t body_rows) {
    if (state->help_open) return render_help_overlay(state, body_rows);
    size_t width = state->cols ? state->cols : 80;
    size_t used = 0;
    /* While pinned to the live tail there is no cursor: the operator is
     * watching the stream, not pointing at a line. The selection appears
     * when a key first pulls the view into browsing. Playback likewise: the
     * head is the point of attention, not a selected row. */
    bool show_cursor = !(state->follow && state->at_live_edge) && !viewer_in_playback(state);
    for (size_t i = 0; i < state->visible_count && used < body_rows; i++) {
        size_t dlen = 0;
        char *disp = build_display_line(state, i, &dlen);
        if (!disp) return -1;
        bool sel = show_cursor && (i == state->selected);
        const char *sgr = viewer_row_sgr(state, state->visible[i].offset);
        int rc = 0;
        if (!state->wrap || dlen <= width) {
            rc = emit_display_row(disp, dlen, width, sel, sgr);
            used++;
        } else {
            for (size_t off = 0; off < dlen && used < body_rows && rc == 0; used++) {
                size_t seg = dlen - off > width ? width : dlen - off;
                rc = emit_display_row(disp + off, seg, width, sel, sgr);
                off += seg;
            }
        }
        free(disp);
        if (rc != 0) return -1;
    }
    for (; used < body_rows; used++) {
        if (viewer_puts("~\033[K\r\n") != 0) return -1;
    }
    return 0;
}

static void viewer_status_text(const struct viewer_state *state, char *out, size_t n) {
    /* Honesty rule (playback spec): synthetic/recovered timing is labeled in
     * the chrome, never presented as recorded truth. A pty-tagged log is
     * announced as a terminal recording, and its head timestamp is the
     * screen kind's Ctrl-T display (a screen has no per-line prefix rows). */
    const char *rebuilt = state->idx_loaded && (state->idx_map.synthetic || state->idx_map.recovered)
                              ? "timing reconstructed | "
                              : "";
    char screen[80];
    screen[0] = '\0';
    if (state->screen_kind) {
        char ts[48];
        ts[0] = '\0';
        if (state->ts_mode != BACKMUX_TS_NONE && state->idx_loaded && state->idx_map.count > 0) {
            size_t head = viewer_in_playback(state)
                              ? (state->play_pos > 0 ? state->play_pos : 1)
                              : state->idx_map.count;
            if (head > state->idx_map.count) head = state->idx_map.count;
            backmux_logidx_format_time(state->idx_map.records[head - 1].ts_us, state->ts_mode,
                                    state->ts_zone == 1, ts, sizeof(ts));
        }
        snprintf(screen, sizeof(screen), "%sterminal recording | ", ts);
    }
    if (viewer_in_playback(state)) snprintf(out, n, "%s%s%s", screen, rebuilt, viewer_stopped(state) ? "REPLAY PAUSED" : "REPLAY");
    else if (state->follow && state->at_live_edge && state->proc_active) snprintf(out, n, "%s%sFOLLOWING ACTIVE", screen, rebuilt);
    else if (state->proc_active) snprintf(out, n, "%s%sVIEWING ACTIVE", screen, rebuilt);
    else if (state->has_exit_code) snprintf(out, n, "%s%sVIEWING EXITED (%d)", screen, rebuilt, state->exit_code);
    else snprintf(out, n, "%s%sVIEWING EXITED", screen, rebuilt);
}

static int render_header_polished(const struct viewer_state *state) {
    size_t width = state->cols ? state->cols : 80;
    char idbuf[ID_DISPLAY_HEX_LEN + 1];
    /* Names are the human handle; the short id already lives in the footer. */
    const char *name = state->context.name && *state->context.name
                           ? state->context.name
                           : (state->context.run_id && *state->context.run_id
                                  ? backmux_run_id_display(state->context.run_id, idbuf)
                                  : viewer_run_label(state));
    char left[128];
    snprintf(left, sizeof(left), "backmux logs: %s", name);
    char status[144];
    viewer_status_text(state, status, sizeof(status));
    size_t slen = strlen(status);
    char *bar = viewer_make_bar(width, left, status);
    if (!bar) return -1;
    int rc = viewer_puts("\033[?25l\033[H");
    if (rc == 0 && state->colors) rc = viewer_puts("\033[1m");
    if (rc == 0) rc = viewer_write_all(STDOUT_FILENO, bar, width);
    if (rc == 0 && state->colors) rc = viewer_puts("\033[0m");
    free(bar);
    if (rc != 0) return -1;
    /* Recolor the status word in place: green while following the live
     * tail, yellow for a nonzero exit. The bar text stays byte-identical. */
    if (state->colors && slen < width) {
        const char *sgr = NULL;
        if (state->follow && state->at_live_edge && state->proc_active) sgr = "\033[1;32m";
        else if (state->has_exit_code && state->exit_code != 0) sgr = "\033[1;33m";
        if (sgr) {
            char move[32];
            snprintf(move, sizeof(move), "\033[1;%zuH", width - slen + 1);
            if (viewer_puts(move) != 0 || viewer_puts(sgr) != 0) return -1;
            if (viewer_puts(status) != 0 || viewer_puts("\033[0m") != 0) return -1;
        }
    }
    if (viewer_puts("\r\n") != 0) return -1; /* the bar is the whole row: no erase */
    /* The filter/jump row exists only while one is active; an empty chrome
     * line teaches nothing and costs a row of log. */
    if (state->jump_active) {
        if (viewer_puts("\033[7mgo to line: ") != 0) return -1;
        if (viewer_put_capped(state->jump_buf, width > 13 ? width - 13 : 0) != 0) return -1;
        if (viewer_puts("\033[0m\033[K\r\n") != 0) return -1;
    } else if (state->filter[0]) {
        if (viewer_puts("\033[7mfilter: ") != 0) return -1;
        if (viewer_put_capped(state->filter, width > 8 ? width - 8 : 0) != 0) return -1;
        if (viewer_puts("\033[0m\033[K\r\n") != 0) return -1;
    }
    return 0;
}

static int render_footer_polished(const struct viewer_state *state) {
    size_t width = state->cols ? state->cols : 80;
    /* Left: the short id. Right: the one discoverability hint. The screen
     * already shows whether timestamps, wrap, or the source column are on;
     * the footer does not narrate the visible. */
    char id[ID_DISPLAY_HEX_LEN + 1];
    const char *idtext = state->context.run_id && *state->context.run_id
                             ? backmux_run_id_display(state->context.run_id, id)
                             : viewer_run_label(state);
    char leftbuf[ID_DISPLAY_HEX_LEN + 4];
    snprintf(leftbuf, sizeof(leftbuf), " %s", idtext);
    /* In playback Esc goes back to browsing; it does not leave the viewer. */
    const char *hint = state->help_open ? "any key returns "
                       : viewer_in_playback(state) && !state->screen_kind ? "Ctrl-H Help   Esc Back " : "Ctrl-H Help   Esc Quit ";
    char *bar = viewer_make_bar(width, leftbuf, hint);
    if (!bar) return -1;
    int rc = viewer_puts("\033[7m");
    if (rc == 0) rc = viewer_write_all(STDOUT_FILENO, bar, width);
    if (rc == 0) rc = viewer_puts("\033[0m");
    free(bar);
    return rc;
}

static int render_polished(struct viewer_state *state) {
    if (render_header_polished(state) != 0) return -1;
    if (render_body_polished(state, viewer_body_rows(state)) != 0) return -1;
    if (viewer_in_playback(state)) {
        /* the transport row, between the page and the footer (clock.c) */
        if (viewer_render_transport(state) != 0 || viewer_puts("\r\n") != 0) return -1;
    }
    if (render_footer_polished(state) != 0) return -1; /* the last row, whole: no erase */
    return viewer_render_big_clock(state, true);
}

/*
 * Legacy chrome for the --debug-stats regression harness. Its header string and
 * footer field layout are a frozen test contract; the product path is
 * render_polished. Keep this byte-stable.
 */
static int render_legacy(struct viewer_state *state) {
    char header[512];
    bool has_filters = state->filter[0] || state->example_count > 0;
    const char *partial = state->cache_scan_limited ? " | partial" : (state->cache_reached_eof ? " | EOF" : "");
    const char *newer = state->newer_available ? " | newer below" : "";
    const char *reset = has_filters ? " | Ctrl-R reset" : "";
    if (state->filter[0]) {
        snprintf(header, sizeof(header), "\033[?25l\033[Hfilter: %s%s%s%s%s\033[K\r\n", state->filter,
                 state->example_count ? " | excluding similar" : "", partial, newer, reset);
    } else {
        snprintf(header, sizeof(header), "\033[?25l\033[Hbackmux logs %s%s%s%s%s%s\033[K\r\n", viewer_run_label(state),
                 state->follow ? (state->at_live_edge ? "  ● live" : "  browsing") : (state->follow_exited ? "  exited" : ""),
                 state->example_count ? "  excluding similar" : "", partial, newer, reset);
    }
    if (viewer_puts(header) != 0) return -1;

    size_t body_rows = viewer_body_rows(state);
    for (size_t i = 0; i < body_rows; i++) {
        if (i < state->visible_count) {
            if (i == state->selected) viewer_puts("\033[7m");
            viewer_put_capped(state->visible[i].line, state->cols);
            viewer_puts("\033[K");
            if (i == state->selected) viewer_puts("\033[0m");
        } else {
            viewer_puts("~\033[K");
        }
        viewer_puts("\r\n");
    }

    char footer[512];
    snprintf(footer, sizeof(footer),
             "scan_gen=%zu offset=%lld prev=%lld next=%lld scanned=%zu bytes=%zu matches=%zu excludes=%zu%s%s | Ctrl-H help Ctrl-R reset\033[K",
             state->scan_generation, (long long)state->start_offset, (long long)state->prev_offset,
             (long long)state->next_offset, state->cache_lines_scanned, state->cache_bytes_read,
             state->cache_match_count, state->example_count,
             state->follow ? (state->at_live_edge ? " follow=tail" : " follow=browsing") : (state->follow_exited ? " follow=exited" : ""),
             state->newer_available ? " newer=yes" : "");
    if (viewer_puts(footer) != 0) return -1;
    return viewer_puts("\033[K\033[J");
}

/* One frame of a terminal recording: the reconstructed screen (replay from
 * the nearest clear up to the playback head, or to EOF at the live edge),
 * with the viewer's chrome drawn over the top and bottom rows. */
static int render_screen_frame(struct viewer_state *state) {
    off_t end;
    if (viewer_in_playback(state)) {
        end = viewer_playback_edge_offset(state);
    } else {
        end = lseek(state->fd, 0, SEEK_END);
        if (end < 0) end = 0;
    }
    if (viewer_puts("\033[?25l\033[0m") != 0) return -1;
    if (backmux_log_screen_repaint(state->fd, end, true, STDOUT_FILENO) < 0) return -1;
    if (viewer_puts("\033[0m") != 0) return -1;
    if (render_header_polished(state) != 0) return -1;
    char move[32];
    size_t rows = state->rows ? state->rows : 24;
    if (viewer_in_playback(state) && rows > 2) {
        snprintf(move, sizeof(move), "\033[%zu;1H", rows - 1);
        if (viewer_puts(move) != 0 || viewer_render_transport(state) != 0) return -1;
    }
    snprintf(move, sizeof(move), "\033[%zu;1H", rows);
    if (viewer_puts(move) != 0) return -1;
    if (render_footer_polished(state) != 0) return -1;
    if (viewer_puts("\033[?25l") != 0) return -1;
    return viewer_render_big_clock(state, true);
}

static int render_frame(struct viewer_state *state);

/* One whole frame, written to the terminal in one write (term.c). */
int viewer_render(struct viewer_state *state) {
    viewer_frame_begin();
    int rc = render_frame(state);
    if (viewer_frame_end() != 0) rc = -1;
    return rc;
}

static int render_frame(struct viewer_state *state) {
    viewer_refresh_terminal_size(state);
    if (state->screen_kind) {
        /* Screen physics: no line cache, no filter machinery — the raw
         * bytes themselves repaint the frame. */
        viewer_reload_idx(state);
        if (!state->help_open) return render_screen_frame(state);
        if (render_header_polished(state) != 0) return -1;
        if (render_help_overlay(state, viewer_body_rows(state)) != 0) return -1;
        return render_footer_polished(state);
    }
    if (!state->cache_valid && viewer_refill_cache(state) != 0) return -1;
    if (state->debug_stats) return render_legacy(state);
    return render_polished(state);
}
