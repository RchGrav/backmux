#pragma once
#include "th_search.h"
#include "overlay.h"
#include "backmux/platform.h"

struct play_search {
    th_search *worker;
    struct backmux_event_watch watch;
    bool watching, source_changed;
    char *path;
    th_scope scope;
    th_search_info page;
    th_hit hit;
    th_state *exact;
    th_hit *episodes;
    size_t episode_count, episode_cap, episode_idx;
    bool open, landed, want_auto_seek, pending_seek, pending_toggle;
    int pending_dir;
    int box_top, box_left, box_w, box_h;
    int btn_row, prev_x, prev_w, next_x, next_w, close_x, close_w;
    uint64_t generation, carry_ns;
    char query[512];
};

void play_search_watch(struct play_search *s);
void play_search_close(struct play_search *s);
void play_search_open(struct play_search *s, const char *path, th_scope scope);
bool play_search_key(struct play_search *s, const unsigned char *key, size_t n);
bool play_search_mouse(struct play_search *s, int b, int row, int col);
bool play_search_update(struct play_search *s);
bool play_search_take_seek(struct play_search *s);
bool play_search_take_toggle(struct play_search *s);
void play_search_sync_at(struct play_search *s, uint64_t at_ns);
bool play_search_filtering(const struct play_search *s);
size_t play_search_frames(const struct play_search *s, const uint64_t **out_times);
struct play_bar;
uint64_t play_search_snap_time(struct play_search *s, uint64_t target_ns);
uint64_t play_search_start_play(struct play_search *s, uint64_t cur_ns, int dir);
uint64_t play_search_step_play(struct play_search *s, uint64_t cur_ns, uint64_t delta_ns, int dir);
bool play_search_advance_play(struct play_search *s, uint64_t cur_ns, uint64_t delta_ns, int dir,
                              uint64_t lo_ns, uint64_t hi_ns, uint64_t *out_ns, bool *out_ended);
void play_search_fill_bar(const struct play_search *s, uint64_t origin_ns, struct play_bar *bar);
bool play_search_covers(const struct play_search *s, int rel_row, int rel_col);
void play_search_draw(struct play_search *s, struct compositor *c, int y, int x, int rows, int cols,
                      int r_off, int c_off, uint64_t at, uint64_t end);
bool play_search_frame(struct play_search *s, th_reader *reader, th_play *play,
                       struct backmux_snapshot *frame, th_cursor *out_cursor, int cols, int rows);
size_t play_search_fold(const char *src, size_t len, char *dst, size_t cap, int *col_map, int cell_col);
