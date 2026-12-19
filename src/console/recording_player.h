#pragma once
#include "overlay.h"

struct recording_player;
int recording_player_watch_fd(struct recording_player *p);
void recording_player_growth(struct recording_player *p);
int recording_player_search_fd(struct recording_player *p);
bool recording_player_time(struct recording_player *p, uint64_t at, const char *text);
bool recording_player_searching(struct recording_player *p);
void recording_player_find(struct recording_player *p, int row, int col);
struct recording_player *recording_player_open(const char *path, uint64_t run, int64_t now);
/* A linked machine's recording, read through link (link_files.h), which
 * the player owns from then on, and closes. */
struct link_files;
struct recording_player *recording_player_open_link(struct link_files *link, uint64_t run, int64_t now);
void recording_player_close(struct recording_player *player);
bool recording_player_moving(const struct recording_player *player);
bool recording_player_key(struct recording_player *player, const unsigned char *key, size_t len, int64_t now);
bool recording_player_jog(struct recording_player *p, int b, int row, int col, bool release, int64_t now);
void recording_player_wheel(struct recording_player *player, int row, int col, bool up);
bool recording_player_press(struct recording_player *player, int row, int col, int64_t now);
void recording_player_seek(struct recording_player *player, int col);
uint64_t recording_player_run(const struct recording_player *player);
/* Choosing the clip to export (the user's design): the bar shows the clip
 * between its start and end, and the playhead is the end being moved. A
 * press on the bar takes the nearer end; toggle switches to the other end;
 * the playback keys move it, Left and Right finely; block moves it one
 * column of the bar back (dir < 0) or forward. The two never cross. begin
 * selects the whole run with the start moving; end puts the playhead back
 * where begin found it. part gives the start and end from the run's start,
 * and is false for the whole run. */
void recording_player_range_begin(struct recording_player *player);
void recording_player_range_end(struct recording_player *player);
void recording_player_range_pick(struct recording_player *player, bool end);
void recording_player_range_toggle(struct recording_player *player);
void recording_player_range_block(struct recording_player *player, int dir);
bool recording_player_range_part(const struct recording_player *player, uint64_t *from_ns, uint64_t *to_ns);
int recording_player_draw(struct recording_player *player, struct compositor *comp, struct comp_want *want,
                          int rows, int cols, int64_t now);
