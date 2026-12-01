/* The log viewer: the viewer's loop: one key or one idle tick at a time.
 */
#include "backmux/config.h"
#include "backmux/core.h"
#include "backmux/log_viewer.h"
#include "viewer.h"

int backmux_log_viewer_tty_fd(int fd, const char *title, const struct backmux_log_filter_options *opts,
                             const struct backmux_log_viewer_follow *follow,
                             const struct backmux_log_viewer_context *context, bool debug_stats) {
    if (fd < 0 || !opts || !isatty(STDIN_FILENO) || !isatty(STDOUT_FILENO)) { errno = ENOTTY; return -1; }
    struct viewer_state state;
    memset(&state, 0, sizeof(state));
    state.fd = fd;
    state.title = title;
    state.debug_stats = debug_stats;
    state.follow = follow && follow->enabled;
    state.is_running = follow ? follow->is_running : NULL;
    state.get_exit_code = follow ? follow->exit_code : NULL;
    state.running_userdata = follow ? follow->userdata : NULL;
    state.drain_enabled = follow && follow->drain_enabled;
    state.drain_fd = state.drain_enabled ? follow->drain_fd : -1;
    if (context) {
        state.context = *context;
        state.proc_active = context->active;
        state.has_exit_code = context->has_exit_code;
        state.exit_code = context->exit_code;
    }
    state.base_opts = *opts;
    off_t current = lseek(fd, 0, SEEK_CUR);
    state.start_offset = current >= 0 ? current : 0;
    state.tail_anchor = state.start_offset;
    state.at_live_edge = state.follow;
    if (state.follow) {
        off_t end = lseek(fd, 0, SEEK_END);
        if (end >= 0) {
            state.start_offset = state.tail_anchor = end;
            state.newer_scan_offset = state.newer_floor_offset = end;
        }
        state.scan_mode = VIEWER_SCAN_BACKWARD;
    }
    if (opts->literal) snprintf(state.filter, sizeof(state.filter), "%s", opts->literal);
    const char *term = getenv("TERM");
    state.colors = !state.debug_stats && !getenv("NO_COLOR") && term && strcmp(term, "dumb") != 0;
    /* The sidecar decides the content kind before the first frame renders
     * (playback spec: the stream tag decides what the viewer is looking at). */
    viewer_reload_idx(&state);
    if (state.context.replay) {
        /* --replay: play from the start of recorded time. An empty or
         * unindexable log just opens the ordinary viewer. */
        if (state.idx_loaded && state.idx_map.count > 0) viewer_playback_enter(&state, false, +1, false);
    }

    struct raw_terminal raw;
    if (viewer_raw_terminal_enter(&raw) != 0) return -1;
    int rc = 0;
    bool need_render = true;
    enum viewer_key pending = VIEWER_KEY_NONE;
    unsigned char pending_printable = 0;
    while (1) {
        if (need_render && viewer_render(&state) != 0) { rc = -1; break; }
        need_render = false;
        unsigned char printable = 0;
        struct viewer_pointer pointer;
        enum viewer_key key;
        if (pending != VIEWER_KEY_NONE) {
            key = pending;
            printable = pending_printable;
            pending = VIEWER_KEY_NONE;
        } else {
            /* A pending continuation shortens the idle tick: scanning keeps
             * its throughput while any keypress still lands instantly.
             * Playback that is moving ticks once a frame, so the timecode
             * rolls. An attached console being drained keeps the tick short
             * so its fan-out buffer never backs the broker up. */
            int timeout = viewer_continuation_pending(&state) ? 10 : (state.drain_enabled ? 50 : 250);
            if (viewer_in_playback(&state) && !viewer_stopped(&state) && timeout > VIEWER_FRAME_MS) timeout = VIEWER_FRAME_MS;
            key = viewer_read_key(&printable, timeout, &pointer);
        }
        if (key == VIEWER_KEY_NONE) {
            if (viewer_refresh_terminal_size(&state)) need_render = true;
            if (viewer_drain_console(&state)) need_render = true;
            if (viewer_in_playback(&state)) {
                int moved = viewer_playback_tick(&state);
                if (moved == VIEWER_TICK_PAGE) need_render = true;
                /* The playhead moved inside one record: only the clock changes. */
                else if (moved == VIEWER_TICK_CLOCK && !need_render && !state.help_open && viewer_render_clock(&state) != 0) { rc = -1; break; }
            } else if (state.follow) {
                if (state.screen_kind) {
                    if (viewer_screen_follow_tick(&state)) need_render = true;
                } else {
                    int tick = viewer_handle_follow_tick(&state);
                    if (tick < 0) { rc = -1; break; }
                    if (tick > 0) need_render = true;
                }
            }
            if (viewer_continuation_pending(&state)) {
                int cont = viewer_continue_scan_tick(&state);
                if (cont < 0) { rc = -1; break; }
                if (cont > 0) need_render = true;
            }
            continue;
        }
        if (key == VIEWER_KEY_POINTER) {
            if (viewer_in_playback(&state) && !state.help_open) need_render = viewer_transport_pointer(&state, &pointer);
            continue;
        }
        if (state.help_open) { state.help_open = false; need_render = true; continue; }
        if (state.jump_active) {
            /* Modal line-number entry: digits build the target, Enter jumps,
             * Esc or Ctrl-G cancels. Anything else cancels and falls through. */
            bool consumed = true;
            size_t n = strlen(state.jump_buf);
            if (key == VIEWER_KEY_PRINTABLE && printable >= '0' && printable <= '9') {
                if (n + 1 < sizeof(state.jump_buf)) { state.jump_buf[n] = (char)printable; state.jump_buf[n + 1] = '\0'; }
            } else if (key == VIEWER_KEY_BACKSPACE) {
                if (n > 0) state.jump_buf[n - 1] = '\0';
            } else if (key == VIEWER_KEY_DOWN) { /* Enter */
                viewer_perform_jump(&state);
            } else {
                state.jump_active = false;
                state.jump_buf[0] = '\0';
                consumed = key == VIEWER_KEY_QUIT || key == VIEWER_KEY_JUMP;
            }
            if (consumed) { need_render = true; continue; }
        }
        if (key == VIEWER_KEY_CTRL_P) {
            /* Entered from an attached console: a second Ctrl-P double-tap
             * returns to it (the transparent jump, both directions). A lone
             * Ctrl-P is nothing — the key is otherwise unassigned. */
            uint64_t now = viewer_now_ms();
            bool doubled = state.context.attached && state.ctrl_p_last_ms != 0 &&
                           now - state.ctrl_p_last_ms <= 500;
            state.ctrl_p_last_ms = now;
            if (doubled) break;
            continue;
        }
        state.ctrl_p_last_ms = 0;
        if (state.screen_kind) {
            /* Screen physics only (playback spec: two content kinds, two
             * control sets) — transport, timestamps, seek, help, quit. Line
             * controls do not exist on a screen. */
            if (key == VIEWER_KEY_PRINTABLE && printable == 'q') key = VIEWER_KEY_QUIT;
            if (key != VIEWER_KEY_QUIT && key != VIEWER_KEY_SUSPEND) {
                switch (key) {
                case VIEWER_KEY_TOGGLE: viewer_transport_space(&state); need_render = true; break;
                case VIEWER_KEY_PRINTABLE:
                    if (printable == '.') { viewer_transport_rate(&state, +1); need_render = true; }
                    else if (printable == ',') { viewer_transport_rate(&state, -1); need_render = true; }
                    else if (printable == '/') { state.big_clock = !state.big_clock; need_render = true; }
                    break;
                case VIEWER_KEY_TOP:
                    /* Seek to the start of time, paused at the first frame. */
                    viewer_reload_idx(&state);
                    if (state.idx_loaded && state.idx_map.count > 0) {
                        if (!viewer_in_playback(&state)) {
                            viewer_playback_enter(&state, false, +1, true);
                        } else {
                            vcr_stop(&state.vcr);
                            viewer_playback_seek(&state, false);
                        }
                        need_render = true;
                    }
                    break;
                case VIEWER_KEY_BOTTOM:
                    /* Scrub to the live edge; a followed console resumes. */
                    if (viewer_in_playback(&state)) {
                        if (state.follow) {
                            viewer_playback_leave(&state, true);
                        } else {
                            viewer_reload_idx(&state);
                            vcr_stop(&state.vcr);
                            viewer_playback_seek(&state, true);
                        }
                        need_render = true;
                    }
                    break;
                case VIEWER_KEY_TS_CYCLE:
                    state.ts_mode = state.ts_mode == BACKMUX_TS_NONE ? BACKMUX_TS_TIME
                                  : state.ts_mode == BACKMUX_TS_TIME ? BACKMUX_TS_DATE
                                  : BACKMUX_TS_NONE;
                    need_render = true;
                    break;
                case VIEWER_KEY_TZ_TOGGLE: state.ts_zone = (state.ts_zone + 1) % 3; need_render = true; break;
                case VIEWER_KEY_HELP: state.help_open = true; need_render = true; break;
                default:
                    break;
                }
                continue;
            }
        }
        if (viewer_in_playback(&state) && !state.screen_kind) {
            /* Playback-mode keys: transport plus the shared display toggles.
             * Filtering and browse navigation are browse-mode keys; Esc/q
             * leave playback into browsing (playback spec key scoping). */
            switch (key) {
            case VIEWER_KEY_QUIT: viewer_playback_leave(&state, false); need_render = true; continue;
            case VIEWER_KEY_TOGGLE: viewer_transport_space(&state); need_render = true; continue;
            case VIEWER_KEY_PRINTABLE:
                if (printable == '.') { viewer_transport_rate(&state, +1); need_render = true; }
                else if (printable == ',') { viewer_transport_rate(&state, -1); need_render = true; }
                else if (printable == 'q') { viewer_playback_leave(&state, false); need_render = true; }
                else if (printable == '/') { state.big_clock = !state.big_clock; need_render = true; }
                continue;
            case VIEWER_KEY_TOP:
                viewer_playback_seek(&state, false);
                need_render = true;
                continue;
            case VIEWER_KEY_BOTTOM:
                /* Scrub to the live edge: a followed log resumes the tail. */
                if (state.follow) {
                    viewer_playback_leave(&state, true);
                } else {
                    viewer_reload_idx(&state);
                    vcr_stop(&state.vcr);
                    viewer_playback_seek(&state, true);
                }
                need_render = true;
                continue;
            case VIEWER_KEY_UP: case VIEWER_KEY_DOWN:
            case VIEWER_KEY_PAGE_UP: case VIEWER_KEY_PAGE_DOWN:
            case VIEWER_KEY_WHEEL_UP: case VIEWER_KEY_WHEEL_DOWN:
            case VIEWER_KEY_BACKSPACE: case VIEWER_KEY_RESET: case VIEWER_KEY_JUMP:
                continue;
            default:
                break;
            }
        } else if (state.follow && state.at_live_edge &&
                   (key == VIEWER_KEY_TOGGLE ||
                    (key == VIEWER_KEY_PRINTABLE && (printable == '.' || printable == ',')))) {
            /* Transport is live while tailing (playback spec): Space freezes
             * the recorded edge, `,` starts rewinding through the history. */
            if (key == VIEWER_KEY_TOGGLE) viewer_transport_space(&state);
            else viewer_transport_rate(&state, printable == '.' ? +1 : -1);
            need_render = true;
            continue;
        }
        if (key == VIEWER_KEY_QUIT) {
            int quit_tick = viewer_mark_newer_before_quit(&state);
            if (quit_tick < 0) { rc = -1; break; }
            if (quit_tick > 0 && viewer_render(&state) != 0) rc = -1;
            break;
        }
        switch (key) {
        case VIEWER_KEY_DOWN: viewer_handle_key_down(&state); need_render = true; break;
        case VIEWER_KEY_UP: viewer_handle_key_up(&state); need_render = true; break;
        case VIEWER_KEY_WHEEL_UP:
        case VIEWER_KEY_WHEEL_DOWN: {
            /* Wheel scrolling is naturally speed-sensitive: a fast spin
             * queues many notches, so drain the identical ones and apply
             * them in one repaint (three rows per notch). */
            int steps = 3;
            while (viewer_byte_ready(0)) {
                unsigned char p2 = 0;
                enum viewer_key k2 = viewer_read_key(&p2, 0, NULL);
                if (k2 == key) { steps += 3; continue; }
                if (k2 != VIEWER_KEY_NONE) { pending = k2; pending_printable = p2; }
                break;
            }
            for (int s = 0; s < steps; s++) {
                if (key == VIEWER_KEY_WHEEL_UP) viewer_handle_key_up(&state);
                else viewer_handle_key_down(&state);
            }
            need_render = true;
            break;
        }
        case VIEWER_KEY_PAGE_DOWN: viewer_page_down(&state); need_render = true; break;
        case VIEWER_KEY_PAGE_UP: viewer_page_up(&state); need_render = true; break;
        case VIEWER_KEY_TOP: viewer_pin_to_oldest_visible_page(&state); need_render = true; break;
        case VIEWER_KEY_BOTTOM: viewer_jump_to_newest_page(&state); need_render = true; break;
        case VIEWER_KEY_BACKSPACE: {
            size_t n = strlen(state.filter);
            if (n > 0) { state.filter[n - 1] = '\0'; viewer_reset_filter_navigation(&state); need_render = true; }
            break;
        }
        case VIEWER_KEY_PRINTABLE: {
            size_t n = strlen(state.filter);
            if (n < VIEWER_FILTER_MAX) {
                state.filter[n] = (char)printable;
                state.filter[n + 1] = '\0';
                viewer_reset_filter_navigation(&state);
                need_render = true;
            }
            break;
        }
        case VIEWER_KEY_TOGGLE: {
            /* Browse-mode Space stays zap-exclude (playback spec key scoping;
             * at the live edge Space is transport, handled above). */
            const char *line = state.selected < state.visible_count ? state.visible[state.selected].line : NULL;
            if (viewer_toggle_example(&state, line) != 0) rc = -1;
            need_render = true;
            break;
        }
        case VIEWER_KEY_SUSPEND:
            /* Honest Ctrl-Z: restore the terminal, stop like any job, and
             * repaint when the shell resumes us. */
            viewer_raw_terminal_leave(&raw);
            kill(0, SIGTSTP);
            if (viewer_raw_terminal_enter(&raw) != 0) { rc = -1; break; }
            viewer_cache_invalidate(&state);
            need_render = true;
            break;
        case VIEWER_KEY_HELP: state.help_open = true; need_render = true; break;
        case VIEWER_KEY_TS_CYCLE:
            state.ts_mode = state.ts_mode == BACKMUX_TS_NONE ? BACKMUX_TS_TIME
                          : state.ts_mode == BACKMUX_TS_TIME ? BACKMUX_TS_DATE
                          : BACKMUX_TS_NONE;
            need_render = true;
            break;
        case VIEWER_KEY_TZ_TOGGLE: state.ts_zone = (state.ts_zone + 1) % 3; need_render = true; break;
        case VIEWER_KEY_WRAP_TOGGLE: state.wrap = !state.wrap; need_render = true; break;
        case VIEWER_KEY_SOURCE_COL: state.source_column = !state.source_column; need_render = true; break;
        case VIEWER_KEY_LINE_NUMBERS: state.line_numbers = !state.line_numbers; need_render = true; break;
        case VIEWER_KEY_JUMP:
            if (state.idx_loaded && state.idx_map.count > 0) { state.jump_active = true; state.jump_buf[0] = '\0'; need_render = true; }
            break;
        case VIEWER_KEY_RESET:
            if (state.filter[0] || state.example_count > 0) {
                state.filter[0] = '\0';
                viewer_free_examples(&state);
                viewer_reset_filter_navigation(&state);
                need_render = true;
            }
            break;
        default:
            break;
        }
        if (rc != 0) break;
    }
    if (rc == 0) {
        int final_tick = viewer_mark_newer_before_quit(&state);
        if (final_tick < 0) rc = -1;
        else if (final_tick > 0 && viewer_render(&state) != 0) rc = -1;
    }
    viewer_raw_terminal_leave(&raw);
    viewer_free_examples(&state);
    viewer_cache_free(&state);
    if (state.idx_loaded) backmux_logidx_map_free(&state.idx_map);
    return rc;
}
