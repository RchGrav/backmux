#pragma once
#include "overlay.h"

struct recording_player;
struct recording_player *recording_player_open(const char *path, uint64_t run, int64_t now);
/* A linked machine's recording, read through link (link_files.h), which
 * the player owns from then on, and closes. */
struct link_files;
struct recording_player *recording_player_open_link(struct link_files *link, uint64_t run, int64_t now);
void recording_player_close(struct recording_player *player);
bool recording_player_moving(const struct recording_player *player);
bool recording_player_key(struct recording_player *player, const unsigned char *key, size_t len, int64_t now);
bool recording_player_press(struct recording_player *player, int row, int col, int64_t now);
void recording_player_seek(struct recording_player *player, int col);
uint64_t recording_player_run(const struct recording_player *player);
/* Choosing the part of the run to export (the user's design): the bar
 * shows the part between Start and End. S or a click on (S)tart moves the
 * playhead to Start, E or (E)nd to End, and the playback keys then move
 * that end; the two never cross. begin selects the whole run with Start
 * moving; end puts the playhead back where begin found it. part gives
 * Start and End from the run's start, and is false for the whole run. */
void recording_player_range_begin(struct recording_player *player);
void recording_player_range_end(struct recording_player *player);
void recording_player_range_pick(struct recording_player *player, bool end);
bool recording_player_range_part(const struct recording_player *player, uint64_t *from_ns, uint64_t *to_ns);
int recording_player_draw(struct recording_player *player, struct compositor *comp, struct comp_want *want,
                          int rows, int cols, int64_t now);
