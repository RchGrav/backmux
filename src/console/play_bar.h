#pragma once
/* console/play_bar.h - the playback bar: one row with the transport
 * buttons, the direction and speed, the timecode, and the progress bar.
 * Pane playback (mux_play.c) and the Record Manager's player
 * (recording_player.c) draw the same bar and read clicks on it the same way. */
#include "overlay.h"

enum play_bar_part {
    PLAY_BAR_NONE, PLAY_BAR_REWIND, PLAY_BAR_TOGGLE, PLAY_BAR_FORWARD, PLAY_BAR_TIME, PLAY_BAR_SEEK,
    PLAY_BAR_START, PLAY_BAR_END, /* (S)tart and (E)nd, while a part to export is chosen */
};

struct play_bar {
    bool playing;
    int dir;      /* -1 backward, +1 forward, while playing */
    double speed; /* a multiple of real time, while playing */
    uint64_t done_ns, total_ns;
    bool remaining;          /* the timecode counts down to the end */
    uint64_t run, run_count; /* run_count 0 or 1: no run label */
    /* Choosing a part to export: (S)tart and (E)nd at the progress bar's
     * ends, the one being moved highlighted, and the bar filled from_ns to
     * to_ns (from the start, as done_ns is) in place of up to the playhead. */
    bool range, end_moving;
    uint64_t from_ns, to_ns;
};

/* Where the parts were drawn, for clicks. A part not drawn has width 0. */
struct play_bar_hit {
    int row, buttons_x, buttons_w, time_x, time_w, bar_x, bar_w, start_x, start_w, end_x, end_w;
};

void play_bar_draw(struct compositor *comp, int row, int col, int width, const struct play_bar *bar, struct play_bar_hit *hit);
/* The part at a column of the bar's row. */
enum play_bar_part play_bar_part_at(const struct play_bar_hit *hit, int col);
/* The position in the recording, 0 to 1, for a column on or beside the
 * progress bar; a column past either end is that end. */
double play_bar_fraction(const struct play_bar_hit *hit, int col);
