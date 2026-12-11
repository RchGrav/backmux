#pragma once
#ifndef BACKMUX_CONSOLE_MUX_MAP_H
#define BACKMUX_CONSOLE_MUX_MAP_H
/* console/mux_map.h - the map of zones, windows and quads, and the view
 * over it (docs/map-spec.md). Included by mux.h; the functions are in
 * mux_shape.c (the base and placement), mux_layout.c (the view), mux_nav.c
 * (selection and moves) and mux_take.c (attach into the active pane's
 * place). */

/* The map: 3 by 3 zones, each 3 by 3 windows, each 2 by 2 quads (A B over
 * C D). A quad is a place; a place's index is y * MUX_MAP + x, counted from
 * the top left (as screenshot rulers and mouse clicks count). */
#define MUX_MAP 18
#define MUX_ZONE 6                    /* places across a zone */
#define MUX_SLOTS (MUX_MAP * MUX_MAP) /* places */
#define MUX_VIEW_CELLS (MUX_ZONE * MUX_ZONE) /* quads in the largest view: a whole zone */
#define MUX_QUAD_MIN_COLS 4 /* the least a pane is drawn with across, whatever the ratios */
#define MUX_QUAD_MIN_ROWS 2 /* and down */
#define MUX_MAX_WINDOWS 9             /* windows in a zone, numbered 1-9 in reading order */
#define MUX_ZONES 9                   /* zones on the map, numbered 1-9 in reading order */
#define MUX_WINDOWS (MUX_ZONES * MUX_MAX_WINDOWS) /* windows on the map: zone * 9 + window */
#define MUX_CAM_TILES 12              /* windows kept drawn while the view travels */
/* The most panes one terminal holds, and the notice at that limit. The map
 * has room for MUX_SLOTS; 96 is the person's choice of the most one
 * terminal should hold. More panes need another terminal. */
#define MUX_MAX_PANES 96
#define MUX_PANES_FULL "all 96 panes are open: detach one (Ctrl-Space ]) to open another"
#define MUX_ZONES_FULL "this zone and every zone no other terminal shows are full"
_Static_assert(MUX_MAX_PANES <= MUX_SLOTS, "every pane needs a quad");

struct mux;
struct pane;

/* mux_shape.c */
struct pane *mux_place_owner(const bool *wide, struct pane *const *g, int x, int y);
int mux_slot_rank(int s);
int mux_rank_slot(int r);
int mux_slot_window(int s);                 /* the window (zone * 9 + window) a place is in */
int mux_window_residents(struct pane *const *g, int w); /* panes whose home is in window w */
void mux_place_address(int s, char out[4]); /* "32C": zone, window, quad; layout files and chat/mux.<pid> */
int mux_parse_address(const char *w);       /* "32C" as a place, -1 if not one */
void mux_quad_label(int s, char out[BACKMUX_LABEL_MAX]); /* "1B": a quad of its zone, by window and letter */
int mux_window_count(const struct mux *m, int w);
int mux_base_slot(const struct mux *m, const struct pane *p);
void mux_position_label(const struct mux *m, const struct pane *p, char out[BACKMUX_LABEL_MAX]);
void mux_pane_where(const struct mux *m, const struct pane *p, char *out, size_t n);
int mux_parse_position(const struct mux *m, const char *w);
int mux_new_place(const struct mux *m, int zone);
bool mux_base_add(struct mux *m, struct pane *p);
void mux_base_put(struct mux *m, struct pane *p, int slot);
void mux_base_remove(struct mux *m, struct pane *p);
const char *mux_base_send(struct mux *m, struct pane *p, int to);
const char *mux_base_step(struct mux *m, struct pane *p, int dx, int dy);
const char *mux_base_to_window(struct mux *m, struct pane *p, int w);
void mux_windows_swap(struct mux *m, int a, int b);
const char *mux_window_send(struct mux *m, int w, int to);
void mux_base_refresh(struct mux *m);
int mux_pane_total(const struct mux *m);
/* mux_layout.c & mux_nav.c */
int mux_view_window(const struct mux *m);
int mux_view_zone(const struct mux *m);
int mux_window_key(int w);
struct pane *mux_view_place(const struct mux *m, int qx, int qy);
/* mux_view.c: the view's size, its quads, and the screen's grid */
int mux_view_w(const struct mux *m);                   /* quads across the view: 1 to 6 */
int mux_view_h(const struct mux *m);                   /* quads down the view: 1 to 6 */
void mux_view_fit(const struct mux *m, int *w, int *h); /* the most the terminal has room for */
void mux_view_wanted(const struct mux *m, int *w, int *h); /* the size chosen */
void mux_view_size_fit(struct mux *m);                  /* the size shown: the chosen one where it fits */
void mux_view_size_set(struct mux *m, int w, int h);
void mux_view_to(struct mux *m, int x, int y); /* mux_layout.c: the view's top-left place, clamped */
int mux_base_cells(const struct mux *m, struct pane **cell); /* MUX_VIEW_CELLS of them */
bool mux_cells_have(const struct mux *m, struct pane *const *cell, const struct pane *p);
/* A view other than 2x2 filled by its panes (mux_view_fill.c): the view's
 * quads, and whether window w's H or V changes the screen. */
int mux_view_fill(const struct mux *m, struct pane **cell);
bool mux_window_hv_matters(const struct mux *m, int w);
/* The screen as laid out (mux_band.c): its parts, each a pane's or an
 * empty one, a line between two; and the dividers between the parts of
 * each cut, which a drag moves. Screen cells; each end one past. */
struct mux_part { int r0, c0, r1, c1; struct pane *pane; };
struct mux_divider {
    bool across;            /* a column line, between parts side by side */
    int at, from, to;       /* its column (or row), and the rows (columns) it runs */
    int x0, y0, x1, y1;     /* the region cut, in quads in view */
    int cut;                /* the quad boundary it is on */
    int s0, s1;             /* the region's columns (or rows) on the screen */
};
void mux_band_lay_out(struct mux *m, int rows, int cols);
void mux_band_drag(struct mux *m, int d, int to); /* to -1: its two sides even */
int mux_band_divider_at(const struct mux *m, bool across, int row, int col);
/* mux_split.c: the divider ratios kept for each view, in thousandths */
struct mux_split { signed char x, y, w, h; short col[MUX_ZONE], row[MUX_ZONE]; };
struct mux_splits { struct mux_split *v; int n, cap; }; /* a zone's adjusted views */
const struct mux_split *mux_split_find(const struct mux_splits *s, int x, int y, int w, int h);
void mux_split_ratios(const struct mux *m, int *cw, int *rw);
bool mux_split_kept(const struct mux *m); /* the view in sight keeps ratios */
bool mux_split_put(struct mux_splits *s, const struct mux_split *in);
void mux_split_set(struct mux *m, bool cols, const long *v);
void mux_split_even_window(struct mux *m, int w, bool cols, bool rows); /* window w's two columns, its two rows */
void mux_split_clear(struct mux_splits *s);
bool mux_split_copy(struct mux_splits *to, const struct mux_splits *from);
bool mux_split_same(const struct mux_split *a, const struct mux_split *b);
int mux_split_format(const struct mux_split *s, char *out, size_t size);
bool mux_split_parse(const char *text, struct mux_split *s);
void mux_split_write(const struct mux *m, int z, FILE *file);
bool mux_split_read(const char *line, struct mux_splits *s);
/* mux_adjust.c: the grid (the prefix then =) and dragging a divider */
bool mux_adjust_on(const struct mux *m);
void mux_adjust_toggle(struct mux *m);
bool mux_adjust_mouse(struct mux *m, int b, int row, int col, bool release);
/* mux_zoom_panel.c: zoom, and the zoom bar that sets the view's size */
void mux_zoom_toggle(struct mux *m); /* the prefix then z: the active pane fills the screen, and back */
/* mux_preset.c: tmux's preset layouts for the active pane's window */
#define MUX_PRESETS 5 /* even-horizontal, even-vertical, main-horizontal, main-vertical, tiled */
int mux_preset_key(const unsigned char *s, size_t n); /* Alt-1 to Alt-5: 0 to 4; else -1 */
void mux_preset(struct mux *m, int which);
/* mux_layout.c */
void mux_relayout(struct mux *m);
void mux_set_focus(struct mux *m, struct pane *p);
void mux_align(struct mux *m, int w);
void mux_align_window(struct mux *m, int w); /* the view onto window w (zone * 9 + window), empty or not */
void mux_go_zone(struct mux *m, int zone);
void mux_view_show(struct mux *m, int slot);
void mux_view_clamp(const struct mux *m, int *vx, int *vy);
void mux_settle(struct mux *m);
void mux_focus_in_view(struct mux *m);
int mux_add_pane(struct mux *m, struct pane *p);
int mux_add_pane_at(struct mux *m, struct pane *p, int slot);
struct pane *mux_pane_at(const struct mux *m, int row, int col);
struct pane *mux_neighbor(const struct mux *m, char dir);
bool mux_shift(struct mux *m, char dir);
bool mux_move_pane(struct mux *m, char dir);
/* mux_take.c: a pane attached or launched in the terminal takes the
 * active pane's place, or with no pane on screen goes into the window on
 * screen. np is opened and not placed; known is the pane that shows the
 * same process already, NULL when none. 0, or -1 with a notice. */
int mux_take_place(struct mux *m, struct pane *np, struct pane *known);
/* Whether mux_take_place adds a pane rather than taking one's place. */
bool mux_take_adds(const struct mux *m);
/* mux_end.c: ending a pane's process (the prefix then k, its name bar's x). */
bool mux_pane_idle_shell(struct mux *m, struct pane *p);
void mux_pane_let_go(struct mux *m, struct pane *p);    /* it leaves; its process runs on */
void mux_end_pane(struct mux *m, struct pane *p);       /* direct end (mux_take_place); backmux end, not waited for */
void mux_end_ask(struct mux *m, struct pane *p);        /* idle shell ends (with vortex if fx and fx-kill are on); else asks */
void mux_end_answer(struct mux *m, bool yes);
void mux_kill_pane(struct mux *m, struct pane *p);      /* leaves (with vortex if fx and fx-kill are on); backmux kill */
void mux_pane_detach(struct mux *m, struct pane *p);    /* mux_keys.c: it lets go, as the prefix then ] */

#endif
