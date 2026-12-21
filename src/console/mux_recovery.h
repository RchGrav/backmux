#pragma once
#ifndef BACKMUX_CONSOLE_MUX_RECOVERY_H
#define BACKMUX_CONSOLE_MUX_RECOVERY_H
/* console/mux_recovery.h - thin C adapter for Rust-owned post-crash Lost
 * session discovery, crash_map.json placement persistence, and batch recall. */
#include <stdbool.h>
#include <stddef.h>

struct mux;

void mux_recovery_open(struct mux *m);
void mux_recovery_close(struct mux *m);
void mux_recovery_persist_map(struct mux *m);
void mux_recovery_startup(struct mux *m);
void mux_recovery_open_menu(struct mux *m);
void mux_recovery_draw(struct mux *m);
void mux_recovery_key(struct mux *m, const unsigned char *k, size_t n);
void mux_recovery_mouse(struct mux *m, int b, int row, int col, bool release);

#endif /* BACKMUX_CONSOLE_MUX_RECOVERY_H */
