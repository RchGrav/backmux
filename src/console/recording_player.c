#include "backmux/config.h"
#include "backmux/console.h"
#include "backmux/core.h"
#include "backmux/recording.h"
#include "backmux/term.h"
#include "backmux/timecode.h"
#include "backmux/vcr.h"
#include "recording_player.h"
#include "mux.h"

struct recording_player {
    struct backmux_recording recording;
    struct backmux_snapshot frame;
    uint64_t run, run_count, start, end, at;
    vcr_transport transport;
    int64_t painted;
};

static bool select_run(struct recording_player *p, uint64_t run, int64_t now) {
    uint64_t start, end, later_start, later_end;
    if (!run || th_reader_run_range(p->recording.reader, run, &start, &end) != TH_OK || end < start) return false;
    if (run != UINT64_MAX && th_reader_run_range(p->recording.reader, run + 1, &later_start, &later_end) == TH_OK &&
        later_start > start && later_start <= end) end = later_start - 1;
    p->run = run;
    p->start = p->at = start;
    p->end = end;
    p->painted = now;
    vcr_stop(&p->transport);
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

void recording_player_close(struct recording_player *p) {
    if (!p) return;
    backmux_recording_close(&p->recording);
    backmux_snapshot_free(&p->frame);
    free(p);
}

bool recording_player_moving(const struct recording_player *p) {
    return p && p->transport.mode == VCR_PLAYING;
}

uint64_t recording_player_run(const struct recording_player *p) { return p->run; }

bool recording_player_key(struct recording_player *p, const unsigned char *key, size_t len, int64_t now) {
    if (len >= 3 && key[0] == 27 && (key[1] == '[' || key[1] == 'O')) {
        unsigned char last = key[len - 1];
        if (last == 'D' || last == 'C') vcr_step_direction(&p->transport, last == 'C' ? 1 : -1, VCR_EXPONENTIAL);
        else if (last == 'A' || last == 'B') vcr_scale_speed(&p->transport, last == 'A' ? 1.10 : 0.90);
        else if (last == 'H' || last == 'F') {
            p->at = last == 'H' ? p->start : p->end;
            vcr_stop(&p->transport);
        }
    } else if (len == 1) {
        if (key[0] == 27 || key[0] == 'q' || key[0] == 3) return false;
        if (key[0] == ',' || key[0] == '.') vcr_step_direction(&p->transport, key[0] == '.' ? 1 : -1, VCR_HYPERBOLIC);
        else if (key[0] == '[' && p->run > 1) (void)select_run(p, p->run - 1, now);
        else if (key[0] == ']' && p->run < p->run_count) (void)select_run(p, p->run + 1, now);
        else if (key[0] == ' ') {
            if (recording_player_moving(p)) vcr_stop(&p->transport);
            else {
                if (p->at == p->end) p->at = p->start;
                p->transport = (vcr_transport){.mode = VCR_PLAYING, .dir = 1, .v = 1};
            }
        }
    }
    p->painted = now;
    return true;
}

void recording_player_seek(struct recording_player *p, int col, int width) {
    if (width < 2) return;
    int last = width - 1;
    if (col < 0) col = 0;
    if (col > last) col = last;
    uint64_t span = p->end - p->start;
    p->at = p->start + span / (uint64_t)last * (uint64_t)col + span % (uint64_t)last * (uint64_t)col / (uint64_t)last;
    vcr_stop(&p->transport);
}

int recording_player_draw(struct recording_player *p, struct compositor *comp, struct comp_want *want,
                          int rows, int cols, int64_t now, bool can_export) {
    memset(want, 0, sizeof(*want));
    want->mouse = BACKMUX_MOUSE_DRAG;
    if (rows < 3 || cols < 3) return 0;
    if (recording_player_moving(p) && now > p->painted) {
        double step = (double)(now - p->painted) * 1000000 * p->transport.v;
        uint64_t left = p->transport.dir > 0 ? p->end - p->at : p->at - p->start;
        uint64_t move = step < (double)left ? (uint64_t)step : left;
        p->at = p->transport.dir > 0 ? p->at + move : p->at - move;
        if (move == left) vcr_stop(&p->transport);
    }
    p->painted = now;
    th_cursor cursor;
    if (backmux_recording_frame(&p->recording, p->at, cols, rows - 2, &p->frame, &cursor) != 0) return -1;
    comp_begin(comp, NULL);
    comp_blit(comp, &p->frame, 0, 0, rows - 2, cols);
    want->cursor_style = (cursor.shape + 1) * 2;
    want->cursor_row = cursor.row;
    want->cursor_col = cursor.column;
    uint64_t done = p->at - p->start, total = p->end - p->start;
    want->cursor_visible = cursor.visible && cursor.row < (unsigned)(rows - 2) && cursor.column < (unsigned)cols &&
                           (!cursor.blink || done % TH_SECOND_NS < TH_SECOND_NS / 2);
    const struct comp_style bar = {0, 252, 236}, selected = {BACKMUX_ATTR_BOLD, 221, 236};
    char time[16], duration[16], text[160];
    backmux_timecode(done / 1000, time);
    backmux_timecode(total / 1000, duration);
    snprintf(text, sizeof(text), "Run %" PRIu64 " of %" PRIu64 "  %s%s  %s/%s%s  Esc Close",
             p->run, p->run_count, recording_player_moving(p) ? "Space Pause" : "Space Play",
             p->run_count > 1 ? "  [ ] Switch runs" : "", time, duration, can_export ? "  x Export" : "");
    comp_fill(comp, rows - 2, 0, cols, &bar);
    comp_text(comp, rows - 2, 0, cols, text, strlen(text), &bar);
    int head = total ? (int)lround((double)done / (double)total * (cols - 1)) : 0;
    for (int x = 0; x < cols; x++)
        comp_put(comp, rows - 1, x, x == head ? 0x25cf : x < head ? 0x2501 : 0x2500, x <= head ? &selected : &bar);
    return 0;
}
