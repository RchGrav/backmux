#pragma once
#ifndef BACKMUX_CONSOLE_MUX_PANEL_H
#define BACKMUX_CONSOLE_MUX_PANEL_H
/* console/mux_panel.h - the panels (docs/map-spec.md, section 10): the
 * windows panel and the zone panel, opened and closed from the two braille
 * maps on the bar, and the zoom panel (the prefix then Z), floating windows
 * (floatwin.h) over the panes. All can be open at once, beside chat.
 * Included by mux.h; the functions are in mux_panels.c (opening, keys, the
 * pointer, drawing order), mux_map_panel.c (the windows panel),
 * mux_pane_menu.c (its menu for a pane), mux_zone_panel.c (the zone panel
 * and its magnifier) and mux_zoom_panel.c (the zoom panel and the slider). */
#include "floatwin.h"

struct mux;
struct pane;
struct comp_want;
struct comp_style;

/* Zero is none, so a workspace starts with no panel open, pressed, or
 * holding the keyboard. */
enum { PANEL_NONE, PANEL_WINDOWS, PANEL_ZONES, PANEL_ZOOM, PANELS };

/* The bodies, under the title bar. The windows panel: 3 by 3 windows, each
 * 2 by 2 quads of 2 rows by 7 columns, with a line between and around. The
 * zone panel: 3 by 3 zones, each a column per quad across and a row per
 * window down, with a line between and around. */
#define WINDOWS_PANEL_W (3 * 2 * (7 + 1) + 1)
#define WINDOWS_PANEL_H (3 * 2 * (2 + 1) + 1)
#define ZONE_PANEL_W (3 * (6 + 1) + 1)
#define ZONE_PANEL_H (3 * (3 + 1) + 1)
#define ZOOM_SLIDER_W (3 + 1 + 3 * (6 - 1) + 1) /* "3x3", a space, the track: levels 1 to 6 */
#define ZOOM_PANEL_W (ZOOM_SLIDER_W + 2)
#define ZOOM_PANEL_H 1

struct mux_panels {
    struct float_win f[PANELS]; /* by panel; f[PANEL_NONE] is never open */
    int top;                    /* the panel drawn over the other: the one pressed last */
    int keys;                   /* the panel with the keyboard (1-9 and Esc), or PANEL_NONE */
    int held;                   /* the panel a held button was pressed on, or PANEL_NONE */
    bool chat_top; /* chat is drawn over the panels: it was pressed last */
    /* a drag from the windows panel: a pane, or a whole window (zone * 9 + window) */
    struct { bool on, moved; struct pane *pane; int win, row, col; } drag;
    /* the zone panel's magnifier (mux_zone_panel.c), while it carries a
     * terminal dragged from the windows panel: shown or not; the pointer
     * cell it is drawn around, from the zone panel's body, and the window it
     * shows (zone * 9 + window); the button held since the drag or a press
     * on it, which box that press was on and whether the pointer has left
     * that box since; the pointer's cell; and the terminal it moves: a pane,
     * or a window (zone * 9 + window, -1 for none) */
    struct {
        bool on, held, moved;
        int row, col, at, button, pbox, prow, pcol, win;
        struct pane *pane;
    } mag;
    /* the zone panel's last left press on a window (zone * 9 + window) and
     * when, for a double click */
    struct { int win; int64_t ms; } zclick;
    /* the windows panel's menu for a pane (mux_pane_menu.c): open or not,
     * the pane, the pointer cell it opened at, and the item selected */
    struct { bool on; struct pane *pane; int row, col, sel; } menu;
    bool slider; /* a slider is held: the windows panel's or the zoom panel's (mux_zoom_panel.c) */
};

/* mux_panels.c */
bool mux_panel_is_open(const struct mux *m, int which);
void mux_panel_open(struct mux *m, int which); /* opens it, or brings it up with the keyboard */
void mux_panel_close(struct mux *m, int which);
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
void mux_windows_panel_mouse(struct mux *m, int b, int row, int col, bool release);
bool mux_windows_slider(struct mux *m, int b, int row, int col, bool release);
/* mux_zoom_panel.c: the zoom panel, and the slider it shares with the windows panel */
void mux_zoom_slider_draw(struct mux *m, int row, int col, const struct comp_style *st);
bool mux_zoom_slider_mouse(struct mux *m, int b, int row, int col, bool release, int srow, int scol);
void mux_zoom_panel_draw(struct mux *m);
bool mux_zoom_panel_key(struct mux *m, const unsigned char *k, size_t n);
bool mux_zoom_panel_mouse(struct mux *m, int b, int row, int col, bool release);
/* mux_pane_menu.c: the windows panel's menu for a pane, over everything */
void mux_pane_menu_open(struct mux *m, struct pane *p, int row, int col);
void mux_pane_menu_close(struct mux *m);
bool mux_pane_menu_key(struct mux *m, const unsigned char *k, size_t n);
bool mux_pane_menu_mouse(struct mux *m, int b, int row, int col, bool release);
void mux_pane_menu_draw(struct mux *m);
/* mux_zone_panel.c: the zone panel */
void mux_zone_panel_draw(struct mux *m);
bool mux_zone_panel_key(struct mux *m, const unsigned char *k, size_t n);
void mux_zone_panel_mouse(struct mux *m, int b, int row, int col, bool release);
void mux_magnifier_carry(struct mux *m, struct pane *pane, int win); /* a drag goes on in the zone panel */
void mux_magnifier_cancel(struct mux *m);
bool mux_magnifier_covers(const struct mux *m, int row, int col);
int64_t mux_zone_panel_due(const struct mux *m);

#endif /* BACKMUX_CONSOLE_MUX_PANEL_H */
