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
    bool open, landed, pending_enter, numbers, source, wrap, going, quote, help;
    int stamp, zone, top, left, width, height;
    uint64_t generation;
    char query[512], number[24];
    size_t *map;
};
void play_search_watch(struct play_search *s);
void play_search_close(struct play_search *s);
void play_search_open(struct play_search *s, const char *path, th_scope scope);
bool play_search_key(struct play_search *s, const unsigned char *key, size_t n);
bool play_search_mouse(struct play_search *s, int b, int row, int col);
/* Returns true when the latest page finishes a deferred seek. */
bool play_search_update(struct play_search *s);
void play_search_draw(struct play_search *s, struct compositor *c, int y, int x, int rows, int cols,
                      uint64_t at, uint64_t end);
bool play_search_frame(struct play_search *s, th_reader *reader, th_play *play, struct backmux_snapshot *frame,
                       int cols, int rows);
