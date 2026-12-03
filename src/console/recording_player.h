#pragma once
#include "overlay.h"

struct recording_player;
struct recording_player *recording_player_open(const char *path, uint64_t run, int64_t now);
void recording_player_close(struct recording_player *player);
bool recording_player_moving(const struct recording_player *player);
bool recording_player_key(struct recording_player *player, const unsigned char *key, size_t len, int64_t now);
bool recording_player_press(struct recording_player *player, int row, int col, int64_t now);
void recording_player_seek(struct recording_player *player, int col);
uint64_t recording_player_run(const struct recording_player *player);
int recording_player_draw(struct recording_player *player, struct compositor *comp, struct comp_want *want,
                          int rows, int cols, int64_t now);
