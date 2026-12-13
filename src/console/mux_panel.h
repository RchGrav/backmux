#pragma once
#ifndef BACKMUX_CONSOLE_MUX_PANEL_H
#define BACKMUX_CONSOLE_MUX_PANEL_H
/* console/mux_panel.h - the panels (docs/map-spec.md, section 10): the
 * windows panel and Terminal zones, opened and closed from the two braille
 * maps on the bar, and the zoom bar (the prefix then Z), floating windows
 * (floatwin.h) over the panes. All can be open at once, beside chat.
 * Included by mux.h; the functions are in mux_panels.c (opening, keys, the
 * pointer, drawing order), mux_map_panel.c (the windows panel),
 * mux_pane_menu.c (its menu for a pane), mux_zone_panel.c (Terminal zones
 * and its magnifier) and mux_zoom_panel.c (the zoom bar). */
#include "floatwin.h"

struct mux;
struct pane;
struct comp_want;
struct comp_style;

/* Zero is none, so a terminal starts with no panel open, pressed, or
 * holding the keyboard. */
enum { PANEL_NONE, PANEL_WINDOWS, PANEL_ZONES, PANEL_ZOOM, PANELS };

/* The bodies, under the title bar. The windows panel: 3 by 3 windows, each
 * 2 by 2 quads of 2 rows by 7 columns, with a line between and around. The
 * Terminal zones: 3 by 3 zones, each a column per quad across and a row per
 * window down, with a line between and around. */
#define WINDOWS_PANEL_W (3 * 2 * (7 + 1) + 1)
#define WINDOWS_PANEL_H (3 * 2 * (2 + 1) + 1)
#define ZONE_PANEL_W (3 * (6 + 1) + 1)
#define ZONE_PANEL_H (3 * (3 + 1) + 1)
#define ZOOM_PANEL_W 30 /* the size box and the hint for the arrows */
#define ZOOM_PANEL_H 1

struct mux_panels {
    struct float_win f[PANELS]; /* by panel; f[PANEL_NONE] is never open */
    int top;                    /* the panel drawn over the other: the one pressed last */
    int keys;                   /* the panel with the keyboard (1-9 and Esc), or PANEL_NONE */
    int held;                   /* the panel a held button was pressed on, or PANEL_NONE */
    bool chat_top; /* chat is drawn over the panels: it was pressed last */
    /* a drag from the windows panel: a pane, or a whole window (zone * 9 + window) */
    struct { bool on, moved; struct pane *pane; int win, row, col; } drag;
    /* The magnifier in Terminal zones (mux_zone_panel.c), while it carries a
     * terminal dragged from the windows panel: shown or not; the pointer
     * cell it is drawn around, inside Terminal zones, and the window it
     * shows (zone * 9 + window); the button held since the drag or a press
     * on it, which box that press was on and whether the pointer has left
     * that box since; the pointer's cell; and the terminal it moves: a pane,
     * or a window (zone * 9 + window, -1 for none) */
    struct {
        bool on, held, moved;
        int row, col, at, button, pbox, prow, pcol, win;
        struct pane *pane;
    } mag;
    /* The last left press in Terminal zones on a window (zone * 9 + window) and
     * when, for a double click */
    struct { int win; int64_t ms; } zclick;
    /* the windows panel's menu for a pane (mux_pane_menu.c): open or not,
     * the pane, the pointer cell it opened at, and the item selected */
    struct { bool on; struct pane *pane; int row, col, sel; } menu;
    /* the windows panel's cursor, a quad of the zone in view (mux_map_keys.c);
     * the ID of the pane cut, "" for none; the view's corner handle held */
    int cx, cy;
    char cut[ID_STR_LEN];
    bool handle, moving_view;
    /* opened by a key on the other panel (mux_panel_switch): unlit on the
     * bar, and closed when the keys go back; a click pins it */
    bool temp[PANELS];
};

/* mux_panels.c */
bool mux_panel_is_open(const struct mux *m, int which);
bool mux_panels_shown(const struct mux *m); /* any panel open */
void mux_panel_open(struct mux *m, int which); /* opens it, or brings it up with the keyboard */
void mux_panel_close(struct mux *m, int which);
void mux_panel_switch(struct mux *m, int from, int to); /* the keys from one panel to the other */
bool mux_panel_lit(const struct mux *m, int which);    /* open and pinned: its map on the bar lit */
void mux_panel_toggle(struct mux *m, int which);
void mux_panels_stop(struct mux *m); /* a drag, a held button, the magnifier: all dropped */
int mux_panel_body_row(const struct mux *m, int which);
int mux_panel_body_col(const struct mux *m, int which);
bool mux_panel_key(struct mux *m, const unsigned char *k, size_t n);
bool mux_panels_first(struct mux *m, int b, int row, int col, bool release);
bool mux_panels_mouse(struct mux *m, int b, int row, int col, bool release);
void mux_panels_draw(struct mux *m, struct comp_want *want);
bool mux_panels_want_motion(const struct mux *m);
/* mux_map_panel.c: the windows panel */
void mux_windows_panel_draw(struct mux *m);
bool mux_windows_panel_key(struct mux *m, const unsigned char *k, size_t n);
int mux_panel_selection(const struct mux *m);
void mux_windows_panel_opened(struct mux *m);
bool mux_windows_panel_uncut(struct mux *m); /* Esc with a cut held: the cut cancelled */
struct pane *mux_windows_panel_cut(const struct mux *m);
void mux_windows_panel_mouse(struct mux *m, int b, int row, int col, bool release);
/* mux_zoom_panel.c: the zoom bar, and the size box on the bar */
void mux_zoom_size_label(const struct mux *m, char *out, size_t size);
void mux_zoom_panel_draw(struct mux *m);
bool mux_zoom_panel_key(struct mux *m, const unsigned char *k, size_t n);
/* mux_pane_menu.c: the windows panel's menu for a pane, over everything */
void mux_pane_menu_open(struct mux *m, struct pane *p, int row, int col);
void mux_pane_menu_close(struct mux *m);
bool mux_pane_menu_key(struct mux *m, const unsigned char *k, size_t n);
bool mux_pane_menu_mouse(struct mux *m, int b, int row, int col, bool release);
void mux_pane_menu_draw(struct mux *m);
/* mux_zone_panel.c: Terminal zones */
void mux_zone_panel_draw(struct mux *m);
bool mux_zone_panel_key(struct mux *m, const unsigned char *k, size_t n);
void mux_zone_panel_mouse(struct mux *m, int b, int row, int col, bool release);
void mux_magnifier_carry(struct mux *m, struct pane *pane, int win); /* a drag goes on in Terminal zones */
void mux_magnifier_cancel(struct mux *m);
bool mux_magnifier_covers(const struct mux *m, int row, int col);
int64_t mux_zone_panel_due(const struct mux *m);

#endif /* BACKMUX_CONSOLE_MUX_PANEL_H */
