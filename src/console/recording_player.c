#include "backmux/config.h"
#include "backmux/console.h"
#include "backmux/core.h"
#include "backmux/recording.h"
#include "backmux/term.h"
#include "backmux/timecode.h"
#include "backmux/vcr.h"
#include "recording_player.h"
#include "link_files.h"
#include "play_bar.h"
#include "th_rec.h"
#include "mux.h"

struct recording_player {
    struct backmux_recording recording;
    struct link_files *link; /* a linked machine's recording is read through it */
    struct backmux_snapshot frame;
    uint64_t run, run_count, start, end, at;
    vcr_transport transport;
    int64_t painted;
    bool remaining;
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

static bool select_run(struct recording_player *p, uint64_t run, int64_t now) {
    uint64_t start, end, later_start, later_end;
    if (!run || th_reader_run_range(p->recording.reader, run, &start, &end) != TH_OK || end < start) return false;
    if (run != UINT64_MAX && th_reader_run_range(p->recording.reader, run + 1, &later_start, &later_end) == TH_OK) {
        if (later_start > start && later_start <= end) end = later_start - 1;
    } else {
        uint64_t moves_end = backmux_moves_end(&p->recording.moves);
        if (moves_end > end) end = moves_end;
    }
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
    if (backmux_recording_open(&p->recording, path) != 0) { free(p); return NULL; }
    if (th_reader_run_count(p->recording.reader, &p->run_count) == TH_OK &&
        select_run(p, run ? run : p->run_count, now)) return p;
    recording_player_close(p);
    errno = ENOENT;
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
        if (th_reader_committed_end(p->recording.reader, &stable) == TH_OK) link_files_stable(link, BACKMUX_RECORDING_THST, stable);
        if (p->recording.moves.play && th_play_kept_end(p->recording.moves.play, &stable) == TH_OK)
            link_files_stable(link, BACKMUX_RECORDING_TH5, stable);
        if (th_reader_run_count(p->recording.reader, &p->run_count) == TH_OK &&
            select_run(p, run ? run : p->run_count, now)) return p;
    }
    recording_player_close(p);
    errno = ENOENT;
    return NULL;
}

void recording_player_close(struct recording_player *p) {
    if (!p) return;
    backmux_recording_close(&p->recording);
    link_files_close(p->link); /* after the readers that read through it */
    backmux_snapshot_free(&p->frame);
    free(p);
}

bool recording_player_moving(const struct recording_player *p) {
    return p && p->transport.mode == VCR_PLAYING;
}

uint64_t recording_player_run(const struct recording_player *p) { return p->run; }

void recording_player_range_begin(struct recording_player *p) {
    vcr_stop(&p->transport);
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
    vcr_stop(&p->transport);
    uint64_t span = p->end - p->start, block = p->hit.bar_w > 1 ? span / (uint64_t)(p->hit.bar_w - 1) : span / 100;
    if (!block) block = 1;
    if (dir < 0) p->at = p->at - low(p) > block ? p->at - block : low(p);
    else p->at = high(p) - p->at > block ? p->at + block : high(p);
    follow(p);
}

bool recording_player_range_part(const struct recording_player *p, uint64_t *from_ns, uint64_t *to_ns) {
    *from_ns = p->from - p->start;
    *to_ns = p->to - p->start;
    return p->ranging && (p->from != p->start || p->to != p->end);
}

bool recording_player_key(struct recording_player *p, const unsigned char *key, size_t len, int64_t now) {
    if (len >= 3 && key[0] == 27 && (key[1] == '[' || key[1] == 'O')) {
        unsigned char last = key[len - 1];
        if (last == 'D' || last == 'C') vcr_step_direction(&p->transport, last == 'C' ? 1 : -1);
        else if (last == 'A' || last == 'B') vcr_scale_speed(&p->transport, last == 'A' ? 1.10 : 0.90);
        else if (last == 'H' || last == 'F') {
            p->at = last == 'H' ? low(p) : high(p);
            vcr_stop(&p->transport);
        }
    } else if (len == 1) {
        if (key[0] == 27 || key[0] == '\r' || key[0] == '\n' || key[0] == 'q' || key[0] == 3) return false;
        if (key[0] == ',' || key[0] == '.') vcr_shuttle(&p->transport, key[0] == '.' ? 1 : -1);
        else if (key[0] == '[' && p->run > 1) (void)select_run(p, p->run - 1, now);
        else if (key[0] == ']' && p->run < p->run_count) (void)select_run(p, p->run + 1, now);
        else if (key[0] == 't') p->remaining = !p->remaining;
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

void recording_player_wheel(struct recording_player *p, int row, int col, bool up) {
    if (row < p->hit.row) (void)backmux_moves_wheel(&p->recording.moves, p->recording.reader, row, col, up);
}

/* A press at a column of the playback bar's row. True when it began a
 * seek, which goes on (recording_player_seek) until the button is let go. */
bool recording_player_press(struct recording_player *p, int row, int col, int64_t now) {
    if (row != p->hit.row) return false;
    switch (play_bar_part_at(&p->hit, col)) {
    case PLAY_BAR_REWIND: (void)recording_player_key(p, (const unsigned char *)",", 1, now); break;
    case PLAY_BAR_FORWARD: (void)recording_player_key(p, (const unsigned char *)".", 1, now); break;
    case PLAY_BAR_TOGGLE: (void)recording_player_key(p, (const unsigned char *)" ", 1, now); break;
    case PLAY_BAR_TIME: p->remaining = !p->remaining; break;
    case PLAY_BAR_SEEK:
        if (p->ranging) { /* the end nearer the press, which the drag then moves */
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
    p->at = p->start + (uint64_t)((double)(p->end - p->start) * play_bar_fraction(&p->hit, col));
    vcr_stop(&p->transport);
    follow(p);
}

int recording_player_draw(struct recording_player *p, struct compositor *comp, struct comp_want *want,
                          int rows, int cols, int64_t now) {
    memset(want, 0, sizeof(*want));
    want->mouse = BACKMUX_MOUSE_DRAG;
    if (rows < 2 || cols < 3) return 0;
    if (recording_player_moving(p) && now > p->painted) {
        double step = (double)(now - p->painted) * 1000000 * p->transport.v;
        uint64_t left = p->transport.dir > 0 ? high(p) - p->at : p->at - low(p);
        uint64_t move = step < (double)left ? (uint64_t)step : left;
        p->at = p->transport.dir > 0 ? p->at + move : p->at - move;
        if (move == left) vcr_stop(&p->transport);
        follow(p);
    }
    p->painted = now;
    th_cursor cursor;
    if (backmux_recording_frame(&p->recording, p->at, p->at < p->end, cols, rows - 1, &p->frame, &cursor) != 0)
        return -1;
    comp_begin(comp, NULL);
    comp_blit(comp, &p->frame, 0, 0, rows - 1, cols);
    play_scrollbar(comp, 0, cols - 1, rows - 1, p->recording.moves.history_rows, p->recording.moves.history_up);
    want->cursor_style = (cursor.shape + 1) * 2;
    want->cursor_row = cursor.row;
    want->cursor_col = cursor.column;
    uint64_t done = p->at - p->start;
    want->cursor_visible = cursor.visible && cursor.row < (unsigned)(rows - 1) && cursor.column < (unsigned)cols &&
                           (!cursor.blink || done % TH_SECOND_NS < TH_SECOND_NS / 2);
    struct play_bar bar = {.playing = recording_player_moving(p), .dir = p->transport.dir, .speed = p->transport.v,
                           .done_ns = done, .total_ns = p->end - p->start, .remaining = p->remaining,
                           .run = p->run, .run_count = p->run_count, .range = p->ranging,
                           .from_ns = p->from - p->start, .to_ns = p->to - p->start};
    play_bar_draw(comp, rows - 1, 0, cols, &bar, &p->hit);
    return 0;
}
