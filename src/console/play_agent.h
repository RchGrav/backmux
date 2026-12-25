#pragma once
/* console/play_agent.h - optional Agent View framing (top/left rulers,
 * cursor/mouse markers, cyan mouse highlight, CURSOR/SIZE/MOUSE footer)
 * and large timecode overlay shared by mux_play.c and recording_player.c. */
#include "overlay.h"
#include "backmux/timecode.h"
#include "th_rec.h"

const struct backmux_big_font *play_big_clock_font(int rows, int cols, uint64_t elapsed_ns, char text[16]);
void play_big_clock_draw(struct compositor *comp, int row, int col, int rows, int cols, uint64_t elapsed_ns);

bool play_agent_enabled(int body_rows, int cols);
int play_agent_left_w(int body_rows);
void play_agent_content_size(bool agent_view, int body_rows, int cols, int *out_rows, int *out_cols);
void play_agent_mouse_overlay(struct compositor *comp, th_play *play, uint64_t at_ns,
                              int row, int col, int rows, int cols);
/* Blits frame inside Agent View rulers and footer when enabled and the pane
 * is large enough; otherwise performs a plain blit + mouse accent. Returns
 * true when inset (sets *row_off = 1 and *col_off = left_w). */
bool play_agent_blit(struct compositor *comp, const struct backmux_snapshot *frame, const th_cursor *cursor,
                     th_play *play, uint64_t at_ns, int row, int col, int body_rows, int cols,
                     bool agent_view, int *row_off, int *col_off);
