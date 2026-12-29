#pragma once
#ifndef BACKMUX_CONSOLE_MUX_SETTINGS_H
#define BACKMUX_CONSOLE_MUX_SETTINGS_H
/* console/mux_settings.h - non-modal draggable Settings window, Help/Actions
 * UI state, and floating tool declarations (kept separate to keep mux.h compact). */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

struct mux;
struct comp_want;

struct mux_help_ui {
    bool tall, focused, placed, drag, toggle_fits, latched;
    int x, y, w, h, dx, dy, close_x, toggle_x, latched_page;
};

struct mux_settings_ui {
    bool open, focused, placed, drag;
    int x, y, w, h, dx, dy, sel, first;
};

/* mux_settings.c */
void mux_settings_toggle(struct mux *m);
void mux_settings_close(struct mux *m);
void mux_settings_draw(struct mux *m, struct comp_want *want);
bool mux_settings_key(struct mux *m, const unsigned char *k, size_t n);
bool mux_settings_mouse(struct mux *m, int b, int row, int col, bool release);

/* mux_help.c */
void mux_draw_actions(struct mux *m);
void mux_help_open(struct mux *m);
void mux_help_close(struct mux *m);
void mux_help_toggle(struct mux *m);
bool mux_help_mouse(struct mux *m, int b, int row, int col, bool release);

/* mux_bar_menus.c */
bool mux_floats_step(struct mux *m);
void mux_floats_draw_shelve_anim(struct mux *m);

/* mux_changes.c */
bool mux_changes_open(const struct mux *m);
void mux_changes_hide(struct mux *m);
void mux_changes_toggle(struct mux *m);
void mux_agents_toggle(struct mux *m);
void mux_changes_key(struct mux *m, const unsigned char *k, size_t n);
bool mux_changes_mouse(struct mux *m, int b, int row, int col, bool release);
void mux_changes_draw(struct mux *m, struct comp_want *want);

/* mux_todo.c */
bool mux_todo_open(const struct mux *m);
void mux_todo_hide(struct mux *m);
void mux_todo_toggle(struct mux *m);
void mux_todo_open_review(struct mux *m);
void mux_todo_key(struct mux *m, const unsigned char *k, size_t n);
bool mux_todo_mouse(struct mux *m, int b, int row, int col, bool release);
void mux_todo_draw(struct mux *m, struct comp_want *want);

#endif /* BACKMUX_CONSOLE_MUX_SETTINGS_H */
