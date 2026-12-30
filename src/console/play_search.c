#include "mux.h"
#include "mux_th.h"
#include "play_bar.h"
#include "play_search.h"
#include "backmux/recording.h"

#define SEARCH_BEAT_NS 62500000ULL

void play_search_close(struct play_search *s) {
    if (s->watching) backmux_event_watch_close(&s->watch);
    th_search_close(s->worker);
    th_state_destroy(s->exact);
    free(s->episodes);
    free(s->path);
    *s = (struct play_search){0};
}

void play_search_watch(struct play_search *s) {
    if (!s->path) return;
    if (s->watching) {
        backmux_event_watch_close(&s->watch);
        s->source_changed = true;
    }
    mux_th_watch(&s->watch, s->path);
    s->watching = true;
}

static void request_query(struct play_search *s) {
    if (s->worker) th_search_edit(s->worker, s->query, 0, NULL, 20, ++s->generation);
}

void play_search_open(struct play_search *s, const char *path, th_scope scope) {
    scope.row = -1;
    scope.col = -1;
    if (s->worker && s->path && path && strcmp(s->path, path) == 0) {
        s->open = true;
        s->scope = scope;
        th_search_source(s->worker, s->scope);
        request_query(s);
        return;
    }
    play_search_close(s);
    s->open = true;
    s->scope = scope;
    if (path && *path) {
        s->path = strdup(path);
        play_search_watch(s);
        s->worker = th_search_open(path, scope);
    }
    request_query(s);
}

static uint64_t abs_diff_u64(uint64_t a, uint64_t b) { return a > b ? a - b : b - a; }

static void rebuild_episodes(struct play_search *s) {
    s->episode_count = 0;
    if (!s->worker || !s->query[0]) return;
    const th_hit *hits = NULL;
    size_t nhits = th_search_hits(s->worker, &hits);
    if (!nhits || !hits) return;

    /* Count distinct gap-separated episodes first; if all hits sit in a single
     * contiguous run across multiple distinct beats, expose each beat so
     * Next/Prev still steps every distinct matching frame. */
    size_t gap_eps = 0, distinct_beats = 0;
    for (size_t i = 0; i < nhits; i++) {
        if (i == 0 || hits[i].at > hits[i - 1].at) distinct_beats++;
        if (i == 0 || hits[i].at > hits[i - 1].at + SEARCH_BEAT_NS) gap_eps++;
    }
    bool by_gap = gap_eps > 1;
    size_t need = by_gap ? gap_eps : distinct_beats;
    if (need > s->episode_cap) {
        size_t cap = need < 32 ? 32 : need * 2;
        th_hit *buf = realloc(s->episodes, cap * sizeof(*buf));
        if (!buf) return;
        s->episodes = buf;
        s->episode_cap = cap;
    }
    for (size_t i = 0; i < nhits; i++) {
        bool take = i == 0 || (by_gap ? hits[i].at > hits[i - 1].at + SEARCH_BEAT_NS
                                      : hits[i].at > hits[i - 1].at);
        if (take) s->episodes[s->episode_count++] = hits[i];
    }
    if (s->landed && s->episode_count > 0) play_search_sync_at(s, s->hit.at);
    else if (s->episode_idx >= s->episode_count) s->episode_idx = 0;
}

void play_search_sync_at(struct play_search *s, uint64_t at_ns) {
    if (!s || !s->episode_count || !s->episodes) return;
    size_t best = 0;
    uint64_t best_d = UINT64_MAX;
    for (size_t i = 0; i < s->episode_count; i++) {
        uint64_t d = abs_diff_u64(s->episodes[i].at, at_ns);
        if (d < best_d) {
            best_d = d;
            best = i;
        }
    }
    s->episode_idx = best;
}

static void step_episode(struct play_search *s, int dir) {
    if (!s->episode_count || !s->episodes) return;
    if (dir == 0) {
        s->episode_idx = 0;
    } else if (dir < -1) {
        s->episode_idx = 0;
    } else if (dir > 1) {
        s->episode_idx = s->episode_count - 1;
    } else {
        size_t n = s->episode_count;
        s->episode_idx = (s->episode_idx + (dir > 0 ? 1 : n - 1)) % n;
    }
    s->hit = s->episodes[s->episode_idx];
    s->landed = true;
    s->pending_seek = true;
    s->carry_ns = 0;
}

bool play_search_update(struct play_search *s) {
    if (!s->open || !s->worker) return false;
    uint64_t prev_gen = s->page.generation;
    size_t prev_count = s->page.count;
    bool prev_done = s->page.done;
    s->page = th_search_page(s->worker);
    if (s->page.generation != prev_gen || s->page.count != prev_count || s->page.done != prev_done)
        rebuild_episodes(s);
    if ((!s->want_auto_seek && !s->pending_dir) || s->page.generation != s->generation) return false;
    if (s->episode_count > 0) {
        if (s->pending_dir) {
            int dir = s->pending_dir;
            s->pending_dir = 0;
            s->want_auto_seek = false;
            step_episode(s, dir);
            return true;
        }
        play_search_sync_at(s, s->scope.center);
        th_hit best = s->episodes[s->episode_idx];
        bool closer = !s->landed ||
                      abs_diff_u64(best.at, s->scope.center) < abs_diff_u64(s->hit.at, s->scope.center);
        if (s->page.done) s->want_auto_seek = false;
        if (closer) {
            s->hit = best;
            s->landed = true;
            s->pending_seek = true;
            s->carry_ns = 0;
            return true;
        }
        return false;
    }
    if (s->page.done) {
        s->want_auto_seek = false;
        s->pending_dir = 0;
    }
    return false;
}

bool play_search_take_seek(struct play_search *s) {
    if (!s || !s->pending_seek) return false;
    s->pending_seek = false;
    return true;
}

bool play_search_take_toggle(struct play_search *s) {
    if (!s || !s->pending_toggle) return false;
    s->pending_toggle = false;
    return true;
}

static void on_query_edited(struct play_search *s) {
    s->carry_ns = 0;
    s->pending_dir = 0;
    if (s->query[0]) {
        s->want_auto_seek = true;
    } else {
        s->want_auto_seek = false;
        s->pending_seek = false;
        s->landed = false;
        s->episode_count = 0;
        s->episode_idx = 0;
    }
    request_query(s);
}

static void nav_episode(struct play_search *s, int dir, bool is_enter) {
    if (s->page.generation != s->generation) {
        if (is_enter && s->want_auto_seek) return;
        s->pending_dir = dir;
        s->want_auto_seek = false;
        return;
    }
    s->want_auto_seek = false;
    s->pending_dir = 0;
    step_episode(s, dir);
}

bool play_search_key(struct play_search *s, const unsigned char *key, size_t n) {
    if (!s->open || !n) return false;
    /* Toggle playback while keeping the floating search box open:
     * Ctrl-Space (0 / CSI 32;5u), Ctrl-G (7), or Alt-Space (ESC SP). */
    if ((n == 1 && (key[0] == 0 || key[0] == 7)) ||
        (n == 2 && key[0] == 27 && key[1] == ' ') ||
        (n == 7 && !memcmp(key, "\033[32;5u", 7))) {
        s->pending_toggle = true;
        return true;
    }
    if (key[0] == 27 && n > 1) {
        if (n >= 3 && (key[1] == '[' || key[1] == 'O')) {
            if (n == 3 && key[2] == 'Z') { nav_episode(s, -1, false); return true; } /* Shift-Tab */
            switch (key[n - 1]) {
            case 'A': nav_episode(s, -1, false); return true; /* Up -> Prev */
            case 'B': nav_episode(s, 1, false); return true;  /* Down -> Next */
            case 'H': nav_episode(s, -2, false); return true; /* Home -> First */
            case 'F': nav_episode(s, 2, false); return true;  /* End -> Last */
            case '~':
                if (key[2] == '1' || key[2] == '5') nav_episode(s, -2, false);
                else if (key[2] == '4' || key[2] == '6') nav_episode(s, 2, false);
                else if (key[2] == '3') { s->query[0] = 0; on_query_edited(s); }
                return true;
            default: break;
            }
        }
        return true;
    }

    size_t len = strlen(s->query);
    switch (key[0]) {
    case 27:
    case 3: /* Esc / Ctrl-C: close floating search box, stay in Play screen */
        s->open = false;
        s->landed = false;
        s->want_auto_seek = false;
        s->pending_dir = 0;
        s->pending_seek = false;
        return true;
    case 10:
    case 13:
        nav_episode(s, 1, true);
        return true;
    case 14:
    case 9: /* Ctrl-N / Tab -> Next matching frame */
        nav_episode(s, 1, false);
        return true;
    case 16: /* Ctrl-P -> Prev matching frame */
        nav_episode(s, -1, false);
        return true;
    case 18:
    case 21: /* Ctrl-R / Ctrl-U -> Clear query */
        if (len) {
            s->query[0] = 0;
            on_query_edited(s);
        }
        return true;
    case 8:
    case 127: /* Backspace */
        if (len) {
            do { --len; } while (len && (s->query[len] & 0xc0) == 0x80);
            s->query[len] = 0;
            on_query_edited(s);
        }
        return true;
    default:
        if (key[0] < 32 || len + n >= sizeof(s->query)) return true;
        memcpy(s->query + len, key, n);
        s->query[len + n] = 0;
        on_query_edited(s);
        return true;
    }
}

bool play_search_covers(const struct play_search *s, int rel_row, int rel_col) {
    return s && s->open && s->box_w > 0 && s->box_h > 0 &&
           rel_row >= s->box_top && rel_row < s->box_top + s->box_h &&
           rel_col >= s->box_left && rel_col < s->box_left + s->box_w;
}

bool play_search_mouse(struct play_search *s, int b, int row, int col) {
    if (!play_search_covers(s, row, col)) return false;
    if (b & 64) {
        step_episode(s, (b & 1) ? 1 : -1);
        return true;
    }
    if (b & 35) return true;
    if (row == s->btn_row) {
        if (s->prev_w > 0 && col >= s->prev_x && col < s->prev_x + s->prev_w) {
            step_episode(s, -1);
            return true;
        }
        if (s->next_w > 0 && col >= s->next_x && col < s->next_x + s->next_w) {
            step_episode(s, 1);
            return true;
        }
        if (s->close_w > 0 && col >= s->close_x && col < s->close_x + s->close_w) {
            s->open = false;
            s->landed = false;
            s->want_auto_seek = false;
            s->pending_seek = false;
            return true;
        }
    }
    return true;
}

size_t play_search_frames(const struct play_search *s, const uint64_t **out_times) {
    if (!s || !s->open || !s->query[0] || !s->worker) {
        if (out_times) *out_times = NULL;
        return 0;
    }
    return th_search_frames(s->worker, out_times);
}

bool play_search_filtering(const struct play_search *s) {
    return s && s->open && s->query[0] != '\0';
}

uint64_t play_search_snap_time(struct play_search *s, uint64_t target_ns) {
    const uint64_t *times = NULL;
    size_t n = play_search_frames(s, &times);
    if (!n || !times) return target_ns;
    size_t lo = 0, hi = n;
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        if (times[mid] < target_ns) lo = mid + 1;
        else hi = mid;
    }
    size_t idx = lo < n ? lo : n - 1;
    if (idx > 0 && abs_diff_u64(times[idx - 1], target_ns) <= abs_diff_u64(times[idx], target_ns))
        idx--;
    s->scope.center = times[idx];
    play_search_sync_at(s, times[idx]);
    return times[idx];
}

uint64_t play_search_start_play(struct play_search *s, uint64_t cur_ns, int dir) {
    const uint64_t *times = NULL;
    size_t n = play_search_frames(s, &times);
    if (!s) return cur_ns;
    s->carry_ns = 0;
    s->landed = false;
    if (!n || !times) return cur_ns;
    if (dir >= 0 && cur_ns >= times[n - 1]) {
        play_search_sync_at(s, times[0]);
        return times[0];
    }
    if (dir < 0 && cur_ns <= times[0]) {
        play_search_sync_at(s, times[n - 1]);
        return times[n - 1];
    }
    return play_search_snap_time(s, cur_ns);
}

static uint64_t step_play_impl(struct play_search *s, uint64_t cur_ns, uint64_t delta_ns, int dir, bool *out_ended) {
    if (out_ended) *out_ended = false;
    const uint64_t *times = NULL;
    size_t n = play_search_frames(s, &times);
    if (!n || !times) return cur_ns;
    size_t lo = 0, hi = n;
    while (lo < hi) {
        size_t mid = lo + (hi - lo) / 2;
        if (times[mid] < cur_ns) lo = mid + 1;
        else hi = mid;
    }
    size_t idx = lo < n ? lo : n - 1;
    if (idx > 0 && abs_diff_u64(times[idx - 1], cur_ns) <= abs_diff_u64(times[idx], cur_ns))
        idx--;

    bool has_adj = dir >= 0 ? (idx + 1 < n) : (idx > 0);
    size_t adj_idx = has_adj ? (dir >= 0 ? idx + 1 : idx - 1) : idx;
    bool contiguous = has_adj && (dir >= 0
        ? (times[adj_idx] - times[idx] <= SEARCH_BEAT_NS)
        : (times[idx] - times[adj_idx] <= SEARCH_BEAT_NS));
    if (contiguous) {
        uint64_t moved = dir >= 0 ? cur_ns + delta_ns : (cur_ns > delta_ns ? cur_ns - delta_ns : 0);
        if ((dir >= 0 && moved < times[adj_idx]) || (dir < 0 && moved > times[adj_idx])) {
            s->carry_ns = 0;
            play_search_sync_at(s, moved);
            return moved;
        }
        uint64_t span = abs_diff_u64(moved, times[idx]);
        size_t steps = (size_t)(span / SEARCH_BEAT_NS);
        if (steps < 1) steps = 1;
        size_t target_idx = dir >= 0 ? (idx + steps < n ? idx + steps : n - 1)
                                     : (idx > steps ? idx - steps : 0);
        s->carry_ns = 0;
        play_search_sync_at(s, times[target_idx]);
        return times[target_idx];
    }
    s->carry_ns += delta_ns;
    if (s->carry_ns < SEARCH_BEAT_NS) return times[idx];
    size_t steps = (size_t)(s->carry_ns / SEARCH_BEAT_NS);
    s->carry_ns %= SEARCH_BEAT_NS;
    if (!has_adj || (dir >= 0 && idx + steps >= n) || (dir < 0 && steps > idx)) {
        size_t edge = dir >= 0 ? n - 1 : 0;
        s->carry_ns = 0;
        if (out_ended) *out_ended = true;
        play_search_sync_at(s, times[edge]);
        return times[edge];
    }
    size_t target_idx = dir >= 0 ? idx + steps : idx - steps;
    play_search_sync_at(s, times[target_idx]);
    return times[target_idx];
}

uint64_t play_search_step_play(struct play_search *s, uint64_t cur_ns, uint64_t delta_ns, int dir) {
    return step_play_impl(s, cur_ns, delta_ns, dir, NULL);
}

bool play_search_advance_play(struct play_search *s, uint64_t cur_ns, uint64_t delta_ns, int dir,
                              uint64_t lo_ns, uint64_t hi_ns, uint64_t *out_ns, bool *out_ended) {
    if (!play_search_filtering(s) || play_search_frames(s, NULL) == 0) return false;
    uint64_t target = step_play_impl(s, cur_ns, delta_ns, dir, out_ended);
    if (target < lo_ns) target = lo_ns;
    if (target > hi_ns) target = hi_ns;
    *out_ns = target;
    return true;
}

void play_search_fill_bar(const struct play_search *s, uint64_t origin_ns, struct play_bar *bar) {
    const uint64_t *match_ns = NULL;
    size_t match_count = play_search_frames(s, &match_ns);
    bar->search_active = !bar->range && play_search_filtering(s);
    bar->origin_ns = origin_ns;
    bar->match_ns = match_ns;
    bar->match_count = match_count;
}

bool play_search_frame(struct play_search *s, th_reader *reader, th_play *play,
                       struct backmux_snapshot *frame, th_cursor *out_cursor, int cols, int rows) {
    if (!s->landed) return false;
    if (!s->exact && th_state_create(&s->exact, 1, 1) != TH_OK) return false;
    if (th_search_frame(s->hit, reader, play, s->exact, (uint32_t)cols, (uint32_t)rows) != TH_OK ||
        !backmux_recording_snapshot(s->exact, frame))
        return false;
    if (out_cursor) {
        *out_cursor = (th_cursor){0};
        (void)th_state_get_cursor(s->exact, frame->modes.alt_screen, out_cursor);
    }
    return true;
}
