/* Playback reconstructs the active pane's recording at the playhead.
 * The playback bar (play_bar.c) covers the pane's last row. */
#include "mux_th.h"
#include "backmux/app_fluitty.h"
#include "compose_internal.h"
#include "mux_play_async.h"
#include "play_search.h"
#include "play_bar.h"
#include "play_agent.h"
#include "backmux/recording.h"
#include "backmux/vcr.h"
#include "backmux/timecode.h"

struct mux_play {
    struct play_search search;
    struct play_jog jog;
    struct pane *pane; /* whose recording */
    struct mux_th_src src;
    th_reader *r;
    struct mux_play_async async;
    uint64_t first_ns, through_ns; /* what the recording covers */
    uint64_t at_ns;                /* the playhead */
    /* The progress bar's end: through_ns when playback opened, then the
     * playhead once it passes that. Why not through_ns: a pane still
     * printing makes the recording longer while it plays back, and the
     * bar jumped back at each refresh. */
    uint64_t bar_end_ns;
    vcr_transport vcr;
    int fraction; /* signed 1/128 ns carried between wall-clock intervals */
    int64_t wall_ms;      /* when the playhead last moved */
    bool big_clock, agent_view, remaining;
    bool have_frame, dragging, scroll_drag;
    struct play_bar_hit hit; /* the bar as last drawn */
    int frame_cols, frame_rows;
    struct backmux_snapshot frame; /* the screen at the playhead */
    th_cursor cursor;
    struct backmux_moves moves; /* the recording's screens */
    struct mux_history_pending pending;
    struct mux_th_wait wait;
    bool start_at_first, start_search;
    unsigned char initial_query[512];
    size_t initial_len;
    struct mux_behavior_player *behavior;
};

/* The pane's rows above the playback bar. */
static int content_rows(const struct pane *p) { return p->rows - 1; }

/* The run directory has no idle ticks. Read the screen at the actual
 * playhead, including the last published beat of a live run. */
static bool take_frame(struct mux_play *pl) {
    if (pl->moves.play) (void)th_play_set_shift(pl->moves.play, pl->vcr.mode == VCR_PLAYING ? ilogb(pl->vcr.v) : 0);
    int ask_rows = pl->pane->rows, ask_cols = pl->pane->cols;
    bool inset = pl->agent_view && play_agent_enabled(content_rows(pl->pane), pl->pane->cols);
    if (inset) play_agent_content_size(true, content_rows(pl->pane), pl->pane->cols, &ask_rows, &ask_cols);
    const th_state *s = backmux_moves_state(&pl->moves, pl->at_ns, pl->at_ns < pl->through_ns,
                                            ask_rows, ask_cols);
    if (!s) return false;
    if (!backmux_recording_snapshot(s, &pl->frame)) return false;
    pl->cursor = (th_cursor){0};
    (void)th_state_get_cursor(s, pl->frame.modes.alt_screen, &pl->cursor);
    /* The transport occupies one row. At native size keep the actual
     * recorded grid, including an input line on the final row. */
    if (!inset && !pl->moves.history_up && pl->frame.rows == pl->pane->rows && pl->frame.rows > 1 && pl->cursor.row > 0) {
        unsigned last = pl->frame.rows - 1, cols = pl->frame.cols;
        const struct backmux_cell *bottom = pl->frame.cells + last * cols;
        bool shift = pl->cursor.row >= last;
        for (unsigned x = 0; !shift && x < cols; x++)
            shift = bottom[x].ch > ' ' || !(bottom[x].flags & BACKMUX_CELL_BG_DEFAULT);
        if (shift) {
            memmove(pl->frame.cells, pl->frame.cells + cols, last * cols * sizeof(*bottom));
            pl->frame.rows--;
            pl->cursor.row--;
        }
    }
    /* The snapshot is a fresh presentation copy. Keep Pinot and scrollback clean. */
    struct mux_behavior_player *fx = pl->behavior;
    if (fx && !pl->moves.history_up && pl->at_ns >= pl->first_ns && pl->at_ns >= fx->origin_ns) {
        uint64_t target = pl->at_ns - (fx->origin_ns >= pl->first_ns ? fx->origin_ns : pl->first_ns);
        if (bm_behavior_player_seek(fx->engine, target, &fx->checkpoint_ns, &fx->suffix_count) && fx->checkpoint_ns <= target)
            (void)bm_behavior_player_render(fx->engine, pl->frame.cells, pl->frame.rows, pl->frame.cols, fx->digest, backmux_marks);
    }
    pl->frame_cols = pl->pane->cols;
    pl->frame_rows = pl->pane->rows;
    pl->have_frame = true;
    return true;
}

static bool refresh_range(struct mux_play *pl) {
    if (!pl->r) return false;
    if (pl->async.loader && !pl->src.link) {
        mux_play_async_refresh(&pl->async, pl->moves.play);
        if (th_reader_refresh(pl->r) != TH_OK) return false;
    } else if (!mux_th_refresh(&pl->src, pl->r, &pl->moves)) return false;
    uint64_t runs = 0;
    if (pl->moves.play && th_reader_run_count(pl->r, &runs) == TH_OK && runs > 0 &&
        th_play_select_run(pl->r, pl->moves.play, runs, &pl->first_ns, &pl->through_ns) == TH_OK) {
        /* Scoped to the latest run opened by Native::open. */
    } else if (th_reader_time_range(pl->r, &pl->first_ns, &pl->through_ns) != TH_OK) {
        return false;
    }
    if (pl->through_ns < pl->bar_end_ns) pl->through_ns = pl->bar_end_ns;
    uint64_t end = backmux_moves_end(&pl->moves);
    if (end > pl->through_ns) pl->through_ns = end;
    /* The local pane clock includes silence without periodic file writes. */
    struct timespec wall;
    if (!pl->src.link && !pl->bar_end_ns && th_reader_running(pl->r) && clock_gettime(CLOCK_REALTIME, &wall) == 0) {
        uint64_t now = (uint64_t)wall.tv_sec * TH_SECOND_NS + (uint64_t)wall.tv_nsec;
        if (now > pl->through_ns) pl->through_ns = now;
    }
    return true;
}

void mux_play_leave(struct mux *m) {
    struct mux_play *pl = m->play;
    if (!pl) return;
    mux_play_async_close(&pl->async);
    play_search_close(&pl->search);
    mux_th_wait_close(&pl->wait, NULL);
    if (pl->r) th_reader_close(pl->r);
    backmux_moves_close(&pl->moves);
    mux_th_close(&pl->src); /* after the readers that read through it */
    if (pl->behavior) mux_play_close_behavior(pl->behavior);
    free(pl->frame.cells);
    free(pl);
    m->play = NULL;
    m->dirty = true;
}

static void no_recording(struct mux *m) {
    mux_play_leave(m);
    mux_notice(m, "No recording is available for this pane.");
}

static void find(struct mux *m, int row, int col);

static void load_playback(struct mux *m) {
    struct mux_play *pl = m->play;
    bool ok = refresh_range(pl);
    pl->at_ns = pl->start_at_first ? pl->first_ns : pl->through_ns;
    pl->bar_end_ns = pl->through_ns;
    if (ok && !pl->src.link && !pl->behavior) pl->behavior = mux_play_open_behavior(m->store->log_dir, pl->pane->id);
    if (!ok || !take_frame(pl)) { no_recording(m); return; }
    pl->wall_ms = mux_mono_ms();
    if (pl->start_search) {
        find(m, -1, -1);
        if (pl->initial_len) play_search_key(&pl->search, pl->initial_query, pl->initial_len);
    }
    m->dirty = true;
}

static void opened(struct mux *m) {
    struct mux_play *pl = m->play;
    if (!pl->r && pl->pending.deadline) return;
    if (!pl->r) { no_recording(m); return; }
    if (!pl->src.link) {
        if (!mux_play_async_start(&pl->async, m->store->log_dir, pl->pane->id)) no_recording(m);
        return;
    }
    mux_th_moves(m, pl->pane, &pl->src, &pl->moves);
    if (!pl->moves.play && mux_th_wait_begin(&pl->wait, &pl->pending, pl->pane->ended, pl->src.link != NULL, pl->moves.unsupported)) return;
    if (!pl->pending.deadline) { mux_th_wait_close(&pl->wait, &pl->pending); load_playback(m); }
}

void mux_play_enter(struct mux *m) {
    struct pane *p = m->active;
    if (!p || m->play) return;
    if (m->scroll) mux_scroll_leave(m); /* one look at the past at a time */
    m->pn.keys = PANEL_NONE;
    struct mux_play *pl = calloc(1, sizeof(*pl));
    if (!pl) return;
    pl->pane = p; pl->src.fd = -1; m->play = pl;
    pl->vcr = (vcr_transport){.mode = VCR_PLAYING, .dir = -1, .v = 8.0};
    mux_th_wait_arm(&pl->wait, m, p);
    pl->r = mux_th_open(m, p, &pl->src, &pl->pending);
    opened(m);
    m->dirty = true;
}

bool mux_play_on(const struct mux *m, const struct pane *p) { return m->play && m->play->pane == p; }

void mux_play_cursor(const struct mux *m, const struct pane *p, struct comp_want *want) {
    const struct mux_play *pl = m->play;
    const th_cursor *cursor = &pl->cursor;
    int body = content_rows(p), r_off = 0, c_off = 0, vis_r = body, vis_c = p->cols;
    if (pl->agent_view && play_agent_enabled(body, p->cols)) {
        r_off = 1;
        c_off = play_agent_left_w(body);
        vis_r = body - 2;
        vis_c = p->cols - c_off;
    }
    if (pl->moves.history_up || !pl->have_frame || !cursor->visible || vis_r <= 0 ||
        cursor->row >= (uint32_t)vis_r || cursor->column >= (uint32_t)vis_c) return;
    int rel_r = r_off + (int)cursor->row, rel_c = c_off + (int)cursor->column;
    if (play_search_covers(&pl->search, rel_r, rel_c)) return;
    if (pl->jog.open && rel_r >= p->rows - 4 - pl->jog.idle_visible && rel_c + p->col >= pl->jog.left) return;
    if (pl->big_clock) {
        char text[16];
        int top = (p->rows - 1 - BACKMUX_BIG_ROWS) / 2;
        if (r_off + (int)cursor->row >= top - 1 && r_off + (int)cursor->row <= top + BACKMUX_BIG_ROWS &&
            play_big_clock_font(p->rows, p->cols, pl->at_ns - pl->first_ns, text)) return;
    }
    want->cursor_row = p->row + r_off + (int)cursor->row;
    want->cursor_col = p->col + c_off + (int)cursor->column;
    mux_play_apply_cursor_style(cursor, pl->vcr.mode == VCR_PLAYING, pl->at_ns - pl->first_ns, want);
}

/* While the playhead moves, the next frame is due at the frame rate. */
bool mux_play_moving(const struct mux *m) {
    return m->play && ((m->play->pending.deadline && m->play->pending.connecting) ||
                       (!m->play->pending.deadline && !m->play->async.loading && m->play->vcr.mode == VCR_PLAYING));
}
int64_t mux_play_due(const struct mux *m) { return m->play ? mux_th_local_due(&m->play->pending, &m->play->wait.watch, m->now) : -1; }

static void reset_scroll(struct mux_play *pl) {
    if (pl->moves.history_up && pl->moves.play) {
        bool changed;
        (void)th_play_wheel(pl->moves.play, 0, 0, -INT32_MAX, &changed);
    }
}

static void set_playhead(struct mux_play *pl, uint64_t time_ns) {
    pl->search.landed = false;
    pl->at_ns = time_ns;
    if (pl->bar_end_ns < time_ns) pl->bar_end_ns = time_ns;
}

static void jump_to(struct mux_play *pl, uint64_t time_ns) {
    vcr_stop(&pl->vcr);
    if (time_ns != pl->at_ns) reset_scroll(pl);
    set_playhead(pl, time_ns);
    (void)take_frame(pl);
}

static int play_page_key(const unsigned char *k, size_t n) {
    if (n < 4 || k[0] != 0x1b || k[1] != '[' || (k[2] != '5' && k[2] != '6') || k[n - 1] != '~') return 0;
    if (n != 4 && !(n == 6 && k[3] == ';')) return 0;
    return k[2] == '5' ? 1 : -1;
}

void mux_play_scroll(struct mux *m, int delta) {
    struct mux_play *pl = m->play;
    if (!pl || pl->pending.deadline || !pl->moves.play || !delta) return;
    bool changed = false;
    if (th_play_wheel(pl->moves.play, 0, 0, delta, &changed) == TH_OK && changed) {
        pl->search.landed = false;
        (void)take_frame(pl);
        m->dirty = true;
    }
}

static bool key_is(const unsigned char *k, size_t n, const char *key) {
    return strlen(key) == n && memcmp(k, key, n) == 0;
}

/* Space and the Play button: pause, or play forward at 1x. */
static void toggle_play(struct mux *m, struct mux_play *pl) {
    if (pl->vcr.mode == VCR_PLAYING) jump_to(pl, pl->at_ns);
    else {
        (void)refresh_range(pl);
        if (play_search_filtering(&pl->search) && play_search_frames(&pl->search, NULL) > 0)
            jump_to(pl, play_search_start_play(&pl->search, pl->at_ns, 1));
        else if (pl->at_ns >= pl->through_ns) jump_to(pl, pl->first_ns);
        pl->vcr = (vcr_transport){.mode = VCR_PLAYING, .dir = 1, .v = VCR_V0};
    }
    pl->wall_ms = m->now;
}

static void shuttle_play(struct mux *m, struct mux_play *pl, int dir) {
    if (pl->vcr.mode != VCR_PLAYING) {
        reset_scroll(pl);
        if (play_search_filtering(&pl->search) && play_search_frames(&pl->search, NULL) > 0)
            set_playhead(pl, play_search_start_play(&pl->search, pl->at_ns, dir));
        else if (dir < 0 && pl->at_ns == pl->first_ns) set_playhead(pl, pl->bar_end_ns);
        else if (dir > 0 && pl->at_ns == pl->through_ns) set_playhead(pl, pl->first_ns);
    }
    vcr_shuttle(&pl->vcr, dir);
    pl->wall_ms = m->now;
}

int mux_play_watch_fd(struct mux *m) {
    struct mux_play *p = m->play;
    if (!p) return -1;
    if (p->wait.watching && p->wait.watch.watch_fd >= 0) return p->wait.watch.watch_fd;
    if (!p->search.open) return -1;
    if (p->async.reloading) return mux_play_async_fd(&p->async);
    return p->search.watching ? p->search.watch.watch_fd : -1;
}

/* Polls background load/reload. Returns -1 if closed or initial load completed,
 * 2 if background reload swapped in a new play handle, 0 otherwise. */
static int poll_async(struct mux *m) {
    struct mux_play *pl = m->play;
    int loaded = mux_play_async_poll(&pl->async, &pl->moves);
    if (loaded == 1) { load_playback(m); return -1; }
    if (loaded < 0) { no_recording(m); return -1; }
    return loaded;
}

void mux_play_growth(struct mux *m) {
    struct mux_play *p = m->play;
    if (!p) return;
    if (p->pending.deadline && !p->pending.connecting) {
        mux_th_wait_rearm(&p->wait);
        if (!p->moves.play) mux_th_moves(m, p->pane, &p->src, &p->moves);
        if (p->moves.play) { mux_th_wait_close(&p->wait, &p->pending); load_playback(m); }
        return;
    }
    int loaded = poll_async(m);
    if (loaded < 0) return;
    play_search_watch(&p->search);
    if (!p->async.loading && p->moves.play) (void)refresh_range(p);
    if (loaded == 2 && p->moves.play) (void)take_frame(p);
    m->dirty = true;
}

int mux_play_search_fd(struct mux *m) {
    struct mux_play *p = m->play;
    if (p && p->pane->visible) {
        if (p->search.open) return th_search_fd(p->search.worker);
        int fd = mux_play_async_fd(&p->async);
        if (fd >= 0) return fd;
    }
    return -1; /* Scrollback has its own watch slot. */
}

static void find(struct mux *m, int row, int col) {
    struct mux_play *p = m->play;
    char path[BACKMUX_PATH_MAX] = "";
    if (!p->src.link && backmux_checked_snprintf(path, sizeof(path), "%s/%s.runs", m->store->log_dir, p->pane->id) != 0)
        return;
    p->jog = (struct play_jog){.idle_beats = p->jog.idle_beats};
    play_search_open(&p->search, path, (th_scope){p->first_ns, p->through_ns, p->at_ns, row, col});
    m->dirty = true;
}

void mux_play_find(struct mux *m) {
    if (!m->play) mux_play_enter(m);
    struct mux_play *p = m->play;
    if (!p) return;
    if (p->pending.deadline || p->async.loading) {
        p->start_search = true;
        return;
    }
    vcr_stop(&p->vcr);
    find(m, -1, -1);
}

static void show_search_hit(struct mux_play *pl) {
    int ask_r = content_rows(pl->pane), ask_c = pl->pane->cols;
    play_agent_content_size(pl->agent_view, ask_r, ask_c, &ask_r, &ask_c);
    if (play_search_frame(&pl->search, pl->r, pl->moves.play, &pl->frame, &pl->cursor, ask_c, ask_r)) {
        pl->frame_cols = pl->pane->cols;
        pl->frame_rows = pl->pane->rows;
        pl->have_frame = true;
        if (pl->moves.play)
            (void)th_play_scrollbar(pl->moves.play, &pl->moves.history_rows, &pl->moves.history_up);
    }
}

static void seek_search_hit(struct mux_play *pl) {
    vcr_stop(&pl->vcr);
    pl->at_ns = th_search_time(pl->r, pl->moves.play, pl->search.hit, pl->first_ns, pl->through_ns);
    if (pl->bar_end_ns < pl->at_ns) pl->bar_end_ns = pl->at_ns;
    show_search_hit(pl);
}

/* A key while a pane plays back. True when playback took it. */
bool mux_play_key(struct mux *m, const unsigned char *k, size_t n) {
    struct mux_play *pl = m->play;
    if (!pl) return false;
    m->dirty = true;
    if (play_search_key(&pl->search, k, n)) {
        if (play_search_take_toggle(&pl->search)) {
            pl->search.landed = false;
            toggle_play(m, pl);
        } else if (play_search_take_seek(&pl->search)) {
            seek_search_hit(pl);
        }
        return true;
    }
    bool waiting = pl->pending.deadline != 0 || pl->async.loading;
    if (waiting && pl->start_search) {
        if (n == 1 && (k[0] == 27 || k[0] == 3)) pl->start_search = false;
        else if (n == 1 && k[0] == 18) pl->initial_len = 0;
        else if (n == 1 && (k[0] == 127 || k[0] == 8) && pl->initial_len) {
            do { --pl->initial_len; } while (pl->initial_len && (pl->initial_query[pl->initial_len] & 0xc0) == 0x80);
        } else if (n && k[0] >= 32 && k[0] != 127 && pl->initial_len + n < sizeof(pl->initial_query)) {
            memcpy(pl->initial_query + pl->initial_len, k, n);
            pl->initial_len += n;
        }
        return true;
    }
    if (n == 1 && k[0] == 'f' && waiting) { pl->start_search = true; return true; }
    if (n == 1 && k[0] == 'f') { find(m, -1, -1); return true; }
    if (n == 1 && play_jog_key(&pl->jog, k[0])) return true;
    if (n == 1 && k[0] == '?') {
        if (waiting) pl->start_at_first = false;
        else {
            if (pl->vcr.mode != VCR_PLAYING) reset_scroll(pl);
            if (pl->at_ns == pl->first_ns) jump_to(pl, pl->bar_end_ns);
        }
        pl->vcr = (vcr_transport){VCR_PLAYING, -1, 8};
        pl->wall_ms = m->now;
        return true;
    }
    if (n != 1) {
        int mod, pdir = play_page_key(k, n);
        char arrow = mux_arrow_of(k, n, &mod, false);
        if (pdir && !waiting) {
            mux_play_scroll(m, pdir * (content_rows(pl->pane) > 1 ? content_rows(pl->pane) - 1 : 1));
            return true;
        }
        if (arrow && mod == 1) {
            if (arrow == 'C' || arrow == 'D') vcr_step_direction(&pl->vcr, arrow == 'C' ? 1 : -1);
            else if (!waiting) {
                uint64_t step = play_bar_block(&pl->hit, pl->bar_end_ns - pl->first_ns);
                jump_to(pl, arrow == 'A' ? (pl->at_ns - pl->first_ns > step ? pl->at_ns - step : pl->first_ns)
                                         : (pl->bar_end_ns - pl->at_ns > step ? pl->at_ns + step : pl->bar_end_ns));
            }
            pl->wall_ms = m->now;
        } else if (key_is(k, n, "\x1b[H") || key_is(k, n, "\x1bOH") || key_is(k, n, "\x1b[1~")) {
            if (waiting) { pl->start_at_first = true; vcr_stop(&pl->vcr); }
            else jump_to(pl, pl->first_ns);
        } else if (key_is(k, n, "\x1b[F") || key_is(k, n, "\x1bOF") || key_is(k, n, "\x1b[4~")) {
            if (waiting) { pl->start_at_first = false; vcr_stop(&pl->vcr); }
            else { (void)refresh_range(pl); jump_to(pl, pl->through_ns); }
        }
        return true;
    }
    if (waiting && k[0] != 0x1b && k[0] != 'q' && k[0] != '\r' && k[0] != '\n') return true;
    switch (k[0]) {
    case ',': case '.': shuttle_play(m, pl, k[0] == '.' ? 1 : -1); break;
    case ' ': toggle_play(m, pl); break;
    case '/': pl->big_clock = !pl->big_clock; break;
    case 'v': pl->agent_view = !pl->agent_view; (void)take_frame(pl); break;
    case 't': pl->remaining = !pl->remaining; break;
    case 'h': m->help = true; m->help_ui.focused = true; break;
    case 0x1b: case '\r': case '\n': case 'q': mux_play_leave(m); break;
    default: break;
    }
    return true;
}

/* A press on the playback bar: a transport button does what its key
 * does, the timecode changes between elapsed and remaining time, and the
 * progress bar seeks and pauses, for as long as the button is held. */
bool mux_play_mouse(struct mux *m, int b, int row, int col, bool release) {
    struct mux_play *pl = m->play;
    if (!pl || pl->pane != m->active) return false;
    const struct pane *p = pl->pane;
    bool inside = p->visible && row >= p->row && row < p->row + p->rows &&
                  col >= p->col && col < p->col + p->cols;
    if (pl->pending.deadline || pl->async.loading) return inside;
    if (!pl->dragging && play_jog_mouse(&pl->jog, &pl->vcr, b, row, col, release)) {
        pl->wall_ms = m->now;
        pl->search.landed = false;
        m->dirty = true;
        return true;
    }
    if (inside && !release && (b & 99) == 2 && row < pl->hit.row) {
        find(m, row - p->row, col - p->col);
        return true;
    }
    if (inside && !release && play_search_mouse(&pl->search, b, row - p->row, col - p->col)) {
        if (play_search_take_seek(&pl->search)) seek_search_hit(pl);
        m->dirty = true;
        return true;
    }
    if ((b & 64) != 0) {
        if (!inside || release) return inside;
        if (row < p->row + content_rows(p) &&
            backmux_moves_wheel(&pl->moves, pl->r, row - p->row, col - p->col, !(b & 1))) {
            pl->search.landed = false;
            (void)take_frame(pl);
            m->dirty = true;
        }
        return true;
    }
    if (!pl->dragging && !pl->search.open && pl->moves.history_rows > 0 &&
        (pl->scroll_drag || (!release && (b & 35) == 0 && col == p->col + p->cols - 1 &&
                             row >= p->row && row < p->row + content_rows(p)))) {
        int h = content_rows(p) - 1, y = row - p->row;
        y = y < 0 ? 0 : y > h ? h : y;
        uint64_t span = pl->moves.history_rows;
        uint64_t off = h ? span / (uint64_t)h * (uint64_t)y + span % (uint64_t)h * (uint64_t)y / (uint64_t)h : 0;
        int64_t diff = (int64_t)(span - off) - (int64_t)pl->moves.history_up;
        int delta = diff > INT32_MAX ? INT32_MAX : diff < -INT32_MAX ? -INT32_MAX : (int)diff;
        mux_play_scroll(m, delta);
        pl->scroll_drag = !release;
        return true;
    }
    if (!pl->dragging) {
        if (!inside) return false;
        if (release || (b & 35) != 0 || row != pl->hit.row) return true;
        m->dirty = true;
        switch (play_bar_part_at(&pl->hit, col)) {
        case PLAY_BAR_JOG: return play_jog_key(&pl->jog, 'j');
        case PLAY_BAR_SEARCH:
            if (pl->search.open) pl->search.open = pl->search.landed = false;
            else find(m, -1, -1);
            return true;
        case PLAY_BAR_REWIND: shuttle_play(m, pl, -1); return true;
        case PLAY_BAR_FORWARD: shuttle_play(m, pl, 1); return true;
        case PLAY_BAR_TOGGLE: toggle_play(m, pl); return true;
        case PLAY_BAR_TIME: pl->remaining = !pl->remaining; return true;
        case PLAY_BAR_SEEK: break;
        default: return true;
        }
        (void)refresh_range(pl);
        pl->dragging = true;
    }
    double fraction = play_bar_fraction(&pl->hit, col);
    uint64_t raw = pl->first_ns + (uint64_t)((double)(pl->bar_end_ns - pl->first_ns) * fraction);
    if (play_search_filtering(&pl->search)) raw = play_search_snap_time(&pl->search, raw);
    jump_to(pl, raw);
    m->dirty = true;
    if (release) pl->dragging = false;
    return true;
}

/* Advance the playhead by elapsed wall time at the selected rate. */
void mux_play_tick(struct mux *m) {
    struct mux_play *pl = m->play;
    if (!pl) return;
    bool there = false;
    for (int i = 0; i < MUX_SLOTS; i++) there = there || m->base[i] == pl->pane;
    if (!there) { mux_play_leave(m); return; }
    int loaded = poll_async(m);
    if (loaded < 0 || pl->async.loading) return;
    if (loaded == 2) { (void)refresh_range(pl); (void)take_frame(pl); m->dirty = true; }
    if (pl->pending.deadline) {
        if (!pl->pending.connecting) {
            if (!pl->moves.play) mux_th_moves(m, pl->pane, &pl->src, &pl->moves);
            if (pl->moves.play || m->now >= pl->pending.deadline || pl->pane->ended) { mux_th_wait_close(&pl->wait, &pl->pending); load_playback(m); }
            return;
        }
        if (mux_th_waiting(&pl->pending, &pl->src, pl->r, m->now)) return;
        if (pl->r) load_playback(m);
        else { pl->r = mux_th_open(m, pl->pane, &pl->src, &pl->pending); opened(m); }
        return;
    }
    if (m->adj_drag > 0) { pl->wall_ms = m->now; return; }
    bool resized = pl->frame_cols != pl->pane->cols || pl->frame_rows != pl->pane->rows;
    if (pl->search.landed && pl->vcr.mode != VCR_PLAYING) {
        if (resized) { show_search_hit(pl); m->dirty = true; }
        return;
    }
    if (resized) (void)take_frame(pl);
    if (pl->vcr.mode != VCR_PLAYING) { pl->wall_ms = m->now; return; }
    uint64_t elapsed = m->now > pl->wall_ms ? (uint64_t)(m->now - pl->wall_ms) * 1000000 : 0;
    pl->wall_ms = m->now;
    uint64_t delta = vcr_elapsed(&pl->vcr, elapsed, &pl->fraction), target = pl->at_ns;
    bool ended = false;
    bool search_loop = play_search_advance_play(&pl->search, pl->at_ns, delta, pl->vcr.dir, pl->first_ns, pl->through_ns, &target, &ended);
    if (!search_loop) {
        if (pl->vcr.dir < 0) target -= delta >= target - pl->first_ns ? target - pl->first_ns : delta;
        else {
            if (delta >= (pl->through_ns - target)) (void)refresh_range(pl);
            target += delta >= (pl->through_ns - target) ? pl->through_ns - target : delta;
        }
        if (pl->jog.idle_beats)
            target = th_play_idle_target(pl->moves.play, pl->at_ns, target, pl->first_ns, pl->through_ns, pl->jog.idle_beats);
    }
    bool moved = pl->at_ns != target;
    set_playhead(pl, target);
    if (ended || (!search_loop && ((pl->vcr.dir < 0 && pl->at_ns == pl->first_ns) || (pl->vcr.dir > 0 && pl->at_ns == pl->through_ns))))
        vcr_stop(&pl->vcr);
    if (moved) (void)take_frame(pl);
    m->dirty = true;
}

/* Draws p as its recording when it is the pane playing back. False for a
 * live pane, which the caller draws. */
bool mux_play_blit(struct mux *m, const struct pane *p) {
    struct mux_play *pl = m->play;
    if (!pl || pl->pane != p) return false;
    if (pl->async.loading) {
        mux_play_draw_loading(m->comp, p->row, p->col, p->rows, p->cols, "Loading recording...");
        return true;
    }
    if (!pl->have_frame) return false;
    if (play_search_update(&pl->search) && play_search_take_seek(&pl->search)) seek_search_hit(pl);
    int body = content_rows(p), r_off = 0, c_off = 0;
    play_agent_blit(m->comp, &pl->frame, &pl->cursor, pl->moves.play, pl->at_ns,
                    p->row, p->col, body, p->cols, pl->agent_view, &r_off, &c_off);
    play_scrollbar(m->comp, p->row, p->col + p->cols - 1, body, pl->moves.history_rows, pl->moves.history_up);
    if (pl->big_clock) play_big_clock_draw(m->comp, p->row, p->col, p->rows, p->cols, pl->at_ns - pl->first_ns);
    struct play_bar bar = {.pane = true, .playing = pl->vcr.mode == VCR_PLAYING, .dir = pl->vcr.dir, .speed = pl->vcr.v,
                           .done_ns = pl->at_ns - pl->first_ns, .total_ns = pl->bar_end_ns - pl->first_ns,
                           .remaining = pl->remaining};
    play_search_fill_bar(&pl->search, pl->first_ns, &bar);
    play_bar_draw(m->comp, p->row + p->rows - 1, p->col, p->cols, &bar, &pl->hit);
    play_jog_draw(&pl->jog, m->comp, pl->hit.row, p->col, p->rows, p->cols, &pl->vcr);
    m->comp->layer = BM_SEARCH;
    play_search_draw(&pl->search, m->comp, p->row, p->col, p->rows, p->cols, r_off, c_off, pl->at_ns, pl->through_ns);
    m->comp->layer = BM_LABEL;
    return true;
}
