#pragma once
#ifndef BACKMUX_CONSOLE_MUX_BAR_MENUS_H
#define BACKMUX_CONSOLE_MUX_BAR_MENUS_H
/* console/mux_bar_menus.h - thin C adapters for Rust-owned bm_bar Menu
 * (' ☰ '), Button Manager, Shelf (N) popup, and floating-window syncing. */
#include <stdbool.h>
#include <stddef.h>

struct mux;
struct pane;

void mux_ui_managers_open(struct mux *m);
void mux_ui_managers_close(struct mux *m);
void mux_bar_save_layout(const struct mux *m);
void mux_floats_sync(struct mux *m);
void mux_floats_on_pane_focus(struct mux *m, const struct pane *p);
void mux_floats_unshelve(struct mux *m, int id, bool pin);
void mux_menu_toggle(struct mux *m, int anchor_x);
void mux_shelf_toggle(struct mux *m, int anchor_x);
void mux_menu_draw(struct mux *m);
void mux_menu_key(struct mux *m, const unsigned char *k, size_t n);
void mux_menu_mouse(struct mux *m, int b, int row, int col, bool release);
void mux_buttons_draw(struct mux *m);
void mux_buttons_key(struct mux *m, const unsigned char *k, size_t n);
void mux_buttons_mouse(struct mux *m, int b, int row, int col, bool release);
void mux_prefix_draw(struct mux *m);
void mux_prefix_key(struct mux *m, const unsigned char *k, size_t n);
void mux_prefix_mouse(struct mux *m, int b, int row, int col, bool release);
void mux_shelf_draw(struct mux *m);
void mux_shelf_key(struct mux *m, const unsigned char *k, size_t n);
void mux_shelf_mouse(struct mux *m, int b, int row, int col, bool release);

#include "mux_web.h"
#endif /* BACKMUX_CONSOLE_MUX_BAR_MENUS_H */
