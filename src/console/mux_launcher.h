#pragma once
#ifndef BACKMUX_CONSOLE_MUX_LAUNCHER_H
#define BACKMUX_CONSOLE_MUX_LAUNCHER_H
/* console/mux_launcher.h - thin C adapter for the floating Native Agent Launcher
 * opened by Ctrl-Space / (crates/backmux/src/launcher_panel/). */
#include <stdbool.h>
#include <stddef.h>

struct mux;
struct comp_want;

bool mux_launcher_open(const struct mux *m);
void mux_launcher_hide(struct mux *m);
void mux_launcher_toggle(struct mux *m);
void mux_launcher_key(struct mux *m, const unsigned char *k, size_t n);
bool mux_launcher_mouse(struct mux *m, int b, int row, int col, bool release);
void mux_launcher_draw(struct mux *m, struct comp_want *want);

#endif /* BACKMUX_CONSOLE_MUX_LAUNCHER_H */
