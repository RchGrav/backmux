#include "backmux/config.h"
#include "backmux/console.h"
#include "backmux/core.h"
#include "backmux/recording.h"
#include "backmux/term.h"
#include "backmux/timecode.h"
#include "backmux/vcr.h"
#include "recording_player.h"
#include "link_files.h"
#include "mux_play_async.h"
#include "play_bar.h"
#include "play_agent.h"
#include "th_rec.h"
#include "mux.h"
#include "play_search.h"

struct recording_player {
    struct play_search search;
    struct play_jog jog;
    char path[BACKMUX_PATH_MAX];
    char pinot_path[BACKMUX_PATH_MAX];
    struct backmux_recording recording;
    struct link_files *link; /* a linked machine's recording is read through it */
    th_play_loader *loader;  /* cancellable background loader for local .pinot */
    uint64_t load_gen;
    bool loading, reloading, load_failed;
    bool has_pending_time;
    uint64_t pending_at;
    char pending_text[256];
    struct backmux_snapshot frame;
    uint64_t run, run_count, start, end, at;
    vcr_transport transport;
    int fraction;
    int64_t painted;
    bool remaining, agent_view;
    struct play_bar_hit hit; /* the bar as last drawn */
    /* Choosing a part to export: from and to are its ends; the one being
     * moved (to when end_moving) is always the playhead. resume: the
     * playhead when the choosing began. */
    bool ranging, end_moving;
    uint64_t from, to, resume;
};

/* Where the playhead may go: the run, or while a part is chosen, the run
 * up to the other end. */
static uint64_t low(const struct recording_player *p) { return p->ranging && p->end_moving ? p->from : p->start; }
static uint64_t high(const struct recording_player *p) { return p->ranging && !p->end_moving ? p->to : p->end; }

/* The end being moved follows the playhead. */
static void follow(struct recording_player *p) {
    if (!p->ranging) return;
    if (p->at < low(p)) p->at = low(p);
    if (p->at > high(p)) p->at = high(p);
    if (p->end_moving) p->to = p->at;
    else p->from = p->at;
}

static void reset_scroll(struct recording_player *p) {
    if (p->recording.moves.history_up && p->recording.moves.play) {
        bool changed;
        (void)th_play_wheel(p->recording.moves.play, 0, 0, -INT32_MAX, &changed);
    }
}

static int play_page_key(const unsigned char *k, size_t n) {
    if (n < 4 || k[0] != 0x1b || k[1] != '[' || (k[2] != '5' && k[2] != '6') || k[n - 1] != '~') return 0;
    if (n != 4 && !(n == 6 && k[3] == ';')) return 0;
    return k[2] == '5' ? 1 : -1;
}

static bool player_unavailable(const struct recording_player *p) {
    return !p || p->loading || p->load_failed || !p->recording.moves.play;
}

static void apply_pending_time(struct recording_player *p) {
    if (!p->has_pending_time || !p->recording.moves.play) return;
    p->has_pending_time = false;
    uint64_t at = p->pending_at;
    p->at = at < p->start ? p->start : at > p->end ? p->end : at;
    if (p->pending_text[0]) {
        th_scope scope = {p->start, p->end, p->at, -1, -1};
        if (th_search_log_line(p->path, scope, p->pending_text, &p->search.hit)) {
            p->search.landed = true;
            p->at = th_search_time(p->recording.reader, p->recording.moves.play, p->search.hit, p->start, p->end);
        }
    }
}

static void poll_loader(struct recording_player *p, int64_t now) {
    if (!p->loader || (!p->loading && !p->reloading)) return;
    th_play *play = NULL;
    th_status status = TH_OK;
    uint64_t gen = 0;
    if (th_play_loader_take(p->loader, &play, &status, &gen) != 1) return;
    if (gen != p->load_gen) {
        if (play) th_play_close(play);
        return;
    }
    bool was_initial = p->loading;
    p->loading = false;
    p->reloading = false;
    if (status != TH_OK || !play) {
        if (play) th_play_close(play);
        if (was_initial) {
            p->recording.moves.unsupported = (status == TH_ERR_UNSUPPORTED);
            p->load_failed = true;
        }
        return;
    }
    if (p->recording.moves.play) th_play_close(p->recording.moves.play);
    p->recording.moves.play = play;
    p->load_failed = false;
    uint64_t start = p->start, end = p->end;
    if (th_play_select_run(p->recording.reader, play, p->run, &start, &end) == TH_OK) {
        p->start = start;
        p->end = end;
        if (was_initial) {
            p->at = p->ranging && p->end_moving ? end : start;
            if (p->ranging) p->from = start, p->to = end;
        } else if (p->at < start) p->at = start;
        else if (p->at > end) p->at = end;
    }
    p->painted = now;
    apply_pending_time(p);
}

static bool select_run(struct recording_player *p, uint64_t run, int64_t now) {
    uint64_t start, end;
    if (!run) return false;
    if (p->loader) {
        if (th_play_select_run(p->recording.reader, NULL, run, &start, &end) != TH_OK) return false;
        reset_scroll(p);
        play_search_close(&p->search);
        p->run = run;
        p->start = p->at = start;
        p->end = end;
        p->painted = now;
        vcr_stop(&p->transport);
        if (p->ranging) {
            p->from = start, p->to = end;
            p->at = p->end_moving ? end : start;
        }
        uint64_t cur_origin = 0, cur_end = 0;
        if (p->recording.moves.play && !p->loading &&
            th_play_range(p->recording.moves.play, &cur_origin, &cur_end) == TH_OK &&
            cur_origin == start &&
            th_play_select_run(p->recording.reader, p->recording.moves.play, run, &start, &end) == TH_OK) {
            p->end = end;
            return true;
        }
        uint64_t gen = th_play_loader_open(p->loader, p->pinot_path, start);
        if (gen == 0) {
            p->loading = false;
            p->reloading = false;
            p->load_failed = true;
            return false;
        }
        p->loading = true;
        p->reloading = false;
        p->load_failed = false;
        p->load_gen = gen;
        return true;
    }
    if (th_play_select_run(p->recording.reader, p->recording.moves.play, run, &start, &end) != TH_OK)
        return false;
    reset_scroll(p);
    play_search_close(&p->search);
    p->run = run;
    p->start = p->at = start;
    p->end = end;
    p->painted = now;
    vcr_stop(&p->transport);
    if (p->ranging) { /* a new run: all of it, the end being moved at the playhead */
        p->from = start, p->to = end;
        p->at = p->end_moving ? end : start;
    }
    return true;
}

struct recording_player *recording_player_open(const char *path, uint64_t run, int64_t now) {
    struct recording_player *p = calloc(1, sizeof(*p));
    if (!p) return NULL;
    p->recording.fd = -1;
    snprintf(p->path, sizeof(p->path), "%s", path);
    if (!mux_play_pinot_path(path, p->pinot_path, sizeof(p->pinot_path)) || !backmux_path_exists(p->pinot_path)) {
        free(p);
        errno = ENOENT;
        return NULL;
    }
    p->recording.reader = mux_play_open_runs_file(path, &p->recording.fd);
    if (!p->recording.reader) {
        int err = errno;
        free(p);
        errno = err == EPROTONOSUPPORT ? EPROTONOSUPPORT : ENOENT;
        return NULL;
    }
    p->loader = th_play_loader_new();
    if (p->loader && th_reader_run_count(p->recording.reader, &p->run_count) == TH_OK &&
        select_run(p, run ? run : p->run_count, now)) return p;
    bool unsup = p->recording.moves.unsupported;
    recording_player_close(p);
    errno = unsup ? EPROTONOSUPPORT : ENOENT;
    return NULL;
}

struct recording_player *recording_player_open_link(struct link_files *link, uint64_t run, int64_t now) {
    struct recording_player *p = calloc(1, sizeof(*p));
    struct backmux_recording_io io;
    if (!p) {
        link_files_close(link);
        return NULL;
    }
    p->link = link;
    link_files_io(link, &io);
    uint64_t stable;
    if (backmux_recording_open_io(&p->recording, &io) == 0) {
        if (th_reader_committed_end(p->recording.reader, &stable) == TH_OK) link_files_stable(link, BACKMUX_RECORDING_RUNS, stable);
        if (p->recording.moves.play && th_reader_run_count(p->recording.reader, &p->run_count) == TH_OK &&
            select_run(p, run ? run : p->run_count, now)) return p;
    }
    bool unsup = p->recording.moves.unsupported;
    recording_player_close(p);
    errno = unsup ? EPROTONOSUPPORT : ENOENT;
    return NULL;
}

void recording_player_close(struct recording_player *p) {
    if (!p) return;
    if (p->loader) th_play_loader_free(p->loader);
    play_search_close(&p->search);
    backmux_recording_close(&p->recording);
    link_files_close(p->link); /* after the readers that read through it */
    backmux_snapshot_free(&p->frame);
    free(p);
}

bool recording_player_moving(const struct recording_player *p) {
    return p && !player_unavailable(p) && p->transport.mode == VCR_PLAYING;
}

uint64_t recording_player_run(const struct recording_player *p) { return p->run; }

void recording_player_range_begin(struct recording_player *p) {
    if (player_unavailable(p)) return;
    vcr_stop(&p->transport);
    p->jog = (struct play_jog){.idle_beats = p->jog.idle_beats};
    p->ranging = true;
    p->end_moving = false;
    p->resume = p->at;
    p->from = p->at = p->start;
    p->to = p->end;
}

void recording_player_range_end(struct recording_player *p) {
    if (!p->ranging) return;
    vcr_stop(&p->transport);
    p->ranging = false;
    p->at = p->resume >= p->start && p->resume <= p->end ? p->resume : p->start;
}

void recording_player_range_pick(struct recording_player *p, bool end) {
    vcr_stop(&p->transport);
    p->end_moving = end;
    p->at = end ? p->to : p->from;
}

void recording_player_range_toggle(struct recording_player *p) { recording_player_range_pick(p, !p->end_moving); }

/* One block is a column of the bar: the step a press on the bar can make. */
void recording_player_range_block(struct recording_player *p, int dir) {
    if (player_unavailable(p)) return;
    vcr_stop(&p->transport);
    reset_scroll(p);
    uint64_t block = play_bar_block(&p->hit, p->end - p->start);
    if (dir < 0) p->at = p->at - low(p) > block ? p->at - block : low(p);
    else p->at = high(p) - p->at > block ? p->at + block : high(p);
    follow(p);
}

bool recording_player_range_part(const struct recording_player *p, uint64_t *from_ns, uint64_t *to_ns) {
    *from_ns = p->from - p->start;
    *to_ns = p->to - p->start;
    return p->ranging && (p->from != p->start || p->to != p->end);
}

bool recording_player_time(struct recording_player *p, uint64_t at, const char *text) {
    if (!p || !at) return false;
    p->at = at < p->start ? p->start : at > p->end ? p->end : at;
    if (p->loading || !p->recording.moves.play) {
        p->has_pending_time = true;
        p->pending_at = at;
        snprintf(p->pending_text, sizeof(p->pending_text), "%s", text ? text : "");
        return true;
    }
    th_scope scope = {p->start, p->end, p->at, -1, -1};
    if (text && *text && th_search_log_line(p->path, scope, text, &p->search.hit)) {
        p->search.landed = true;
        p->at = th_search_time(p->recording.reader, p->recording.moves.play, p->search.hit, p->start, p->end);
    }
    return true;
}

bool recording_player_searching(struct recording_player *p) { return p && p->search.open; }

int recording_player_watch_fd(struct recording_player *p) {
    if (!p) return -1;
    if (recording_player_searching(p)) {
        if (p->loader && p->reloading) return th_play_loader_fd(p->loader);
        return p->search.watching ? p->search.watch.watch_fd : -1;
    }
    return -1;
}

void recording_player_growth(struct recording_player *p) {
    if (!p) return;
    poll_loader(p, p->painted);
    play_search_watch(&p->search);
    uint64_t start, end, runs;
    if (th_reader_refresh(p->recording.reader) != TH_OK ||
        th_reader_run_count(p->recording.reader, &runs) != TH_OK || p->run != runs) return;
    if (p->loader) {
        if (p->loading || !p->recording.moves.play) return;
        bool needs_reload = false;
        if (th_play_refresh_incremental(p->recording.moves.play, &needs_reload) != TH_OK || needs_reload) {
            if (!p->reloading) {
                uint64_t gen = th_play_loader_open(p->loader, p->pinot_path, p->start);
                if (gen != 0) {
                    p->reloading = true;
                    p->load_gen = gen;
                }
            }
            return;
        }
        if (th_play_select_run(p->recording.reader, p->recording.moves.play, p->run, &start, &end) == TH_OK)
            p->end = end;
        return;
    }
    backmux_moves_refresh(&p->recording.moves);
    if (th_play_select_run(p->recording.reader, p->recording.moves.play, p->run, &start, &end) == TH_OK)
        p->end = end;
}

int recording_player_search_fd(struct recording_player *p) {
    if (recording_player_searching(p)) return th_search_fd(p->search.worker);
    if (p && p->loader && (p->loading || p->reloading)) return th_play_loader_fd(p->loader);
    return -1;
}

void recording_player_find(struct recording_player *p, int row, int col) {
    if (player_unavailable(p)) return;
    p->jog = (struct play_jog){.idle_beats = p->jog.idle_beats};
    play_search_open(&p->search, p->path, (th_scope){p->start, p->end, p->at, row, col});
}

static void seek_search_hit(struct recording_player *p) {
    vcr_stop(&p->transport);
    p->at = th_search_time(p->recording.reader, p->recording.moves.play, p->search.hit, p->start, p->end);
}

bool recording_player_key(struct recording_player *p, const unsigned char *key, size_t len, int64_t now) {
    if (player_unavailable(p)) {
        if (len == 1) {
            if (key[0] == 27 || key[0] == '\r' || key[0] == '\n' || key[0] == 'q' || key[0] == 3) return false;
            if (key[0] == '[' && p->run > 1) (void)select_run(p, p->run - 1, now);
            else if (key[0] == ']' && p->run < p->run_count) (void)select_run(p, p->run + 1, now);
        }
        p->painted = now;
        return true;
    }
    if (!p->ranging && play_search_key(&p->search, key, len)) {
        if (play_search_take_toggle(&p->search)) {
            if (recording_player_moving(p)) vcr_stop(&p->transport);
            else {
                if (play_search_filtering(&p->search) && play_search_frames(&p->search, NULL) > 0)
                    p->at = play_search_start_play(&p->search, p->at, 1);
                else if (p->at == high(p)) p->at = low(p);
                else p->search.landed = false;
                p->transport = (vcr_transport){.mode = VCR_PLAYING, .dir = 1, .v = 1};
            }
            follow(p);
        } else if (play_search_take_seek(&p->search)) {
            seek_search_hit(p);
        }
        p->painted = now;
        return true;
    }
    if (!p->ranging && len == 1 && play_jog_key(&p->jog, key[0])) return true;
    if (!p->ranging && len == 1 && key[0] == 'f') {
        recording_player_find(p, -1, -1);
        return true;
    }
    p->search.landed = false;
    int pdir = play_page_key(key, len);
    if (pdir && p->recording.moves.play) {
        int page = p->frame.rows > 1 ? (int)p->frame.rows - 1 : 20;
        bool changed = false;
        (void)th_play_wheel(p->recording.moves.play, 0, 0, pdir > 0 ? page : -page, &changed);
        p->painted = now;
        return true;
    }
    if (len >= 3 && key[0] == 27 && (key[1] == '[' || key[1] == 'O')) {
        unsigned char last = key[len - 1];
        if (last == 'D' || last == 'C') vcr_step_direction(&p->transport, last == 'C' ? 1 : -1);
        else if (last == 'A' || last == 'B') recording_player_range_block(p, last == 'A' ? -1 : 1);
        else if (last == 'H' || last == 'F') {
            reset_scroll(p);
            p->at = last == 'H' ? low(p) : high(p);
            vcr_stop(&p->transport);
        }
    } else if (len == 1) {
        if (key[0] == 27 || key[0] == '\r' || key[0] == '\n' || key[0] == 'q' || key[0] == 3) return false;
        if (key[0] == ',' || key[0] == '.') {
            int dir = key[0] == '.' ? 1 : -1;
            if (!recording_player_moving(p)) {
                reset_scroll(p);
                if (dir < 0 && p->at == low(p)) p->at = high(p);
                else if (dir > 0 && p->at == high(p)) p->at = low(p);
            }
            vcr_shuttle(&p->transport, dir);
        } else if (!p->ranging && key[0] == '?') {
            if (!recording_player_moving(p)) reset_scroll(p);
            if (p->at == p->start) p->at = p->end;
            p->transport = (vcr_transport){VCR_PLAYING, -1, 8};
        }
        else if (key[0] == '[' && p->run > 1) (void)select_run(p, p->run - 1, now);
        else if (key[0] == ']' && p->run < p->run_count) (void)select_run(p, p->run + 1, now);
        else if (key[0] == 't') p->remaining = !p->remaining;
        else if (!p->ranging && key[0] == 'v') p->agent_view = !p->agent_view;
        else if (key[0] == ' ') {
            if (recording_player_moving(p)) vcr_stop(&p->transport);
            else {
                if (p->at == high(p)) p->at = low(p);
                p->transport = (vcr_transport){.mode = VCR_PLAYING, .dir = 1, .v = 1};
            }
        }
    }
    follow(p);
    p->painted = now;
    return true;
}

bool recording_player_jog(struct recording_player *p, int b, int row, int col, bool release, int64_t now) {
    if (player_unavailable(p)) return false;
    if (!play_jog_mouse(&p->jog, &p->transport, b, row, col, release)) return false;
    p->painted = now;
    p->search.landed = false;
    return true;
}

void recording_player_wheel(struct recording_player *p, int row, int col, bool up) {
    if (player_unavailable(p)) return;
    if (play_search_mouse(&p->search, up ? 64 : 65, row, col)) {
        if (play_search_take_seek(&p->search)) seek_search_hit(p);
        return;
    }
    p->search.landed = false;
    if (row < p->hit.row) (void)backmux_moves_wheel(&p->recording.moves, p->recording.reader, row, col, up);
}

/* A press at a column of the playback bar's row. True when it began a
 * seek, which goes on (recording_player_seek) until the button is let go. */
bool recording_player_press(struct recording_player *p, int row, int col, int64_t now) {
    if (player_unavailable(p)) return false;
    if (play_search_mouse(&p->search, 0, row, col)) {
        if (play_search_take_seek(&p->search)) seek_search_hit(p);
        return false;
    }
    p->search.landed = false;
    if (row != p->hit.row) return false;
    switch (play_bar_part_at(&p->hit, col)) {
    case PLAY_BAR_JOG: play_jog_key(&p->jog, 'j'); break;
    case PLAY_BAR_SEARCH:
        if (p->search.open) p->search.open = p->search.landed = false;
        else recording_player_find(p, -1, -1);
        break;
    case PLAY_BAR_REWIND:
    case PLAY_BAR_FORWARD: {
        int dir = play_bar_part_at(&p->hit, col) == PLAY_BAR_FORWARD ? 1 : -1;
        if (!recording_player_moving(p)) {
            reset_scroll(p);
            if (!p->ranging && play_search_filtering(&p->search) && play_search_frames(&p->search, NULL) > 0)
                p->at = play_search_start_play(&p->search, p->at, dir);
            else if (dir < 0 && p->at == low(p)) p->at = high(p);
            else if (dir > 0 && p->at == high(p)) p->at = low(p);
        }
        vcr_shuttle(&p->transport, dir);
        follow(p);
        p->painted = now;
        break;
    }
    case PLAY_BAR_TOGGLE:
        if (recording_player_moving(p)) vcr_stop(&p->transport);
        else {
            if (!p->ranging && play_search_filtering(&p->search) && play_search_frames(&p->search, NULL) > 0)
                p->at = play_search_start_play(&p->search, p->at, 1);
            else if (p->at == high(p)) p->at = low(p);
            p->transport = (vcr_transport){.mode = VCR_PLAYING, .dir = 1, .v = 1};
            follow(p);
        }
        p->painted = now;
        break;
    case PLAY_BAR_TIME: p->remaining = !p->remaining; break;
    case PLAY_BAR_SEEK:
        if (p->ranging) {
            uint64_t t = p->start + (uint64_t)((double)(p->end - p->start) * play_bar_fraction(&p->hit, col));
            uint64_t to_from = t > p->from ? t - p->from : p->from - t, to_to = t > p->to ? t - p->to : p->to - t;
            recording_player_range_pick(p, to_to < to_from || (to_to == to_from && t >= p->to));
        }
        recording_player_seek(p, col);
        return true;
    default: break;
    }
    return false;
}

void recording_player_seek(struct recording_player *p, int col) {
    if (player_unavailable(p)) return;
    reset_scroll(p);
    uint64_t raw = p->start + (uint64_t)((double)(p->end - p->start) * play_bar_fraction(&p->hit, col));
    if (!p->ranging && play_search_filtering(&p->search)) raw = play_search_snap_time(&p->search, raw);
    p->at = raw;
    vcr_stop(&p->transport);
    follow(p);
}

int recording_player_draw(struct recording_player *p, struct compositor *comp, struct comp_want *want,
                          int rows, int cols, int64_t now) {
    memset(want, 0, sizeof(*want));
    want->mouse = BACKMUX_MOUSE_DRAG;
    if (rows < 2 || cols < 3) return 0;
    poll_loader(p, now);
    if (player_unavailable(p)) {
        int body = rows - 1;
        comp_begin(comp, NULL);
        const char *msg = p->loading ? "Loading recording..."
                        : p->recording.moves.unsupported ? "Unsupported recording format."
                        : "Recording unavailable";
        mux_play_draw_loading(comp, 0, 0, body, cols, msg);
        struct play_bar bar = {.done_ns = p->at - p->start, .total_ns = p->end - p->start,
                               .remaining = p->remaining, .run = p->run, .run_count = p->run_count,
                               .range = p->ranging, .from_ns = p->from - p->start, .to_ns = p->to - p->start};
        play_bar_draw(comp, rows - 1, 0, cols, &bar, &p->hit);
        p->painted = now;
        return 0;
    }
    if (play_search_update(&p->search) && play_search_take_seek(&p->search)) seek_search_hit(p);
    if (recording_player_moving(p) && now > p->painted) {
        uint64_t step = vcr_elapsed(&p->transport, (uint64_t)(now - p->painted) * 1000000, &p->fraction);
        bool ended = false;
        if (p->ranging || !play_search_advance_play(&p->search, p->at, step, p->transport.dir, p->start, p->end, &p->at, &ended)) {
            uint64_t left = p->transport.dir > 0 ? high(p) - p->at : p->at - low(p);
            uint64_t move = step < left ? step : left;
            uint64_t target = p->transport.dir > 0 ? p->at + move : p->at - move;
            if (p->jog.idle_beats)
                target = th_play_idle_target(p->recording.moves.play, p->at, target, low(p), high(p), p->jog.idle_beats);
            p->at = target;
            if (p->at == (p->transport.dir > 0 ? high(p) : low(p))) vcr_stop(&p->transport);
        } else if (ended) {
            vcr_stop(&p->transport);
        }
        follow(p);
    }
    p->painted = now;
    th_cursor cursor = {0};
    int body = rows - 1, ask_r = body, ask_c = cols;
    play_agent_content_size(p->agent_view, body, cols, &ask_r, &ask_c);
    if (p->recording.moves.play) (void)th_play_set_shift(p->recording.moves.play, p->transport.mode == VCR_PLAYING ? ilogb(p->transport.v) : 0);
    if (!play_search_frame(&p->search, p->recording.reader, p->recording.moves.play, &p->frame, &cursor, ask_c, ask_r) &&
        backmux_recording_frame(&p->recording, p->at, p->at < p->end, ask_c, ask_r, &p->frame, &cursor) != 0)
        return -1;
    comp_begin(comp, NULL);
    int r_off = 0, c_off = 0;
    play_agent_blit(comp, &p->frame, &cursor, p->recording.moves.play, p->at,
                    0, 0, body, cols, p->agent_view, &r_off, &c_off);
    play_scrollbar(comp, 0, cols - 1, body, p->recording.moves.history_rows, p->recording.moves.history_up);
    want->cursor_row = r_off + cursor.row;
    want->cursor_col = c_off + cursor.column;
    uint64_t done = p->at - p->start;
    bool shown = !p->recording.moves.history_up && cursor.visible && cursor.row < (unsigned)ask_r && cursor.column < (unsigned)ask_c;
    if (p->transport.mode == VCR_PLAYING) {
        want->cursor_style = (cursor.shape + 1) * 2;
        want->cursor_visible = shown && (!cursor.blink || done % TH_SECOND_NS < TH_SECOND_NS / 2);
    } else {
        want->cursor_style = cursor.shape * 2 + (cursor.blink ? 1 : 2);
        want->cursor_visible = shown;
    }
    struct play_bar bar = {.playing = recording_player_moving(p), .dir = p->transport.dir, .speed = p->transport.v,
                           .done_ns = done, .total_ns = p->end - p->start, .remaining = p->remaining,
                           .run = p->run, .run_count = p->run_count, .range = p->ranging,
                           .from_ns = p->from - p->start, .to_ns = p->to - p->start};
    play_search_fill_bar(&p->search, p->start, &bar);
    play_bar_draw(comp, rows - 1, 0, cols, &bar, &p->hit);
    play_jog_draw(&p->jog, comp, rows - 1, 0, rows, cols, &p->transport);
    if (p->jog.open && want->cursor_row >= rows - 4 - p->jog.idle_visible && want->cursor_col >= p->jog.left)
        want->cursor_visible = false;
    play_search_draw(&p->search, comp, 0, 0, rows, cols, r_off, c_off, p->at, p->end);
    if (play_search_covers(&p->search, want->cursor_row, want->cursor_col)) want->cursor_visible = false;
    return 0;
}
