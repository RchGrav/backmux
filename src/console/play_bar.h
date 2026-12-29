#pragma once
/* console/play_bar.h - the playback bar: one row with the transport
 * buttons, the direction and speed, the timecode, and the progress bar.
 * Pane playback (mux_play.c) and the Record Manager's player
 * (recording_player.c) draw the same bar and read clicks on it the same way. */
#include "overlay.h"
#include "backmux/vcr.h"

enum play_bar_part {
    PLAY_BAR_NONE, PLAY_BAR_REWIND, PLAY_BAR_TOGGLE, PLAY_BAR_FORWARD, PLAY_BAR_TIME, PLAY_BAR_SEEK,
    PLAY_BAR_JOG, PLAY_BAR_SEARCH,
};

struct play_bar {
    bool pane; /* Esc returns to the live pane. */
    bool playing;
    int dir;      /* -1 backward, +1 forward, while playing */
    double speed; /* a multiple of real time, while playing */
    uint64_t done_ns, total_ns;
    bool remaining;          /* the timecode counts down to the end */
    uint64_t run, run_count; /* run_count 0 or 1: no run label */
    /* Choosing the clip to export: the bar filled from_ns to to_ns (from
     * the start, as done_ns is) in place of up to the playhead. */
    bool range;
    uint64_t from_ns, to_ns;
    /* Active frame search: render 1/8-block marks ONLY at matching frame spans. */
    bool search_active;
    uint64_t origin_ns;
    const uint64_t *match_ns;
    size_t match_count;
};

/* Where the parts were drawn, for clicks. A part not drawn has width 0. */
struct play_bar_hit {
    int row, buttons_x, buttons_w, time_x, time_w, bar_x, bar_w, tools_x, tools_w;
};

uint64_t play_bar_block(const struct play_bar_hit *hit, uint64_t span);
void play_scrollbar(struct compositor *comp, int row, int col, int height, uint64_t count, uint64_t up);
void play_bar_draw(struct compositor *comp, int row, int col, int width, const struct play_bar *bar, struct play_bar_hit *hit);
/* The part at a column of the bar's row. */
enum play_bar_part play_bar_part_at(const struct play_bar_hit *hit, int col);
/* The position in the recording, 0 to 1, for a column on or beside the
 * progress bar; a column past either end is that end. */
double play_bar_fraction(const struct play_bar_hit *hit, int col);

struct play_jog {
    bool open, sliding, visible;
    int left, right, top;
    bool idle_visible, idle_drag;
    uint16_t idle_beats;
};

void play_jog_draw(struct play_jog *j, struct compositor *comp, int bottom, int col, int rows, int cols, const vcr_transport *t);
bool play_jog_mouse(struct play_jog *j, vcr_transport *t, int b, int row, int col, bool release);
bool play_jog_key(struct play_jog *j, unsigned char key);
