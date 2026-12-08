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
#define MUX_QUAD_MIN_COLS 4 /* the least a column of quads in view is drawn with, whatever its weight */
#define MUX_QUAD_MIN_ROWS 2
#define MUX_MAX_WINDOWS 9             /* windows in a zone, numbered 1-9 in reading order */
#define MUX_ZONES 9                   /* zones on the map, numbered 1-9 in reading order */
#define MUX_WINDOWS (MUX_ZONES * MUX_MAX_WINDOWS) /* windows on the map: zone * 9 + window */
#define MUX_CAM_TILES 12              /* windows kept drawn while the view travels */
/* The most panes one workspace holds, and the notice at that limit. The map
 * has room for MUX_SLOTS; 96 is the person's choice of the most one
 * workspace should hold. More panes need another workspace. */
#define MUX_MAX_PANES 96
#define MUX_PANES_FULL "all 96 panes are open: detach one (Ctrl-Space ]) to open another"
_Static_assert(MUX_MAX_PANES <= MUX_SLOTS, "every pane needs a quad");

struct mux;
struct pane;

/* mux_shape.c */
struct pane *mux_place_owner(const struct mux *m, struct pane *const *g, int x, int y);
int mux_slot_rank(int s);
int mux_rank_slot(int r);
int mux_slot_window(int s);                 /* the window (zone * 9 + window) a place is in */
int mux_window_residents(struct pane *const *g, int w); /* panes whose home is in window w */
void mux_place_address(int s, char out[4]); /* "32C": zone, window, quad; layout files and chat/mux.<pid> */
int mux_parse_address(const char *w);       /* "32C" as a place, -1 if not one */
void mux_quad_label(int s, char out[BACKMUX_LABEL_MAX]); /* "1B": a quad of its zone, by window and letter */
int mux_window_count(const struct mux *m, int w);
int mux_base_slot(const struct mux *m, const struct pane *p);
int mux_shown_slot(const struct mux *m, const struct pane *p);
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
void mux_view_compute(struct mux *m);
int mux_pane_total(const struct mux *m);
/* mux_layout.c & mux_nav.c */
int mux_view_window(const struct mux *m);
int mux_view_zone(const struct mux *m);
int mux_window_key(int w);
struct pane *mux_view_place(const struct mux *m, int qx, int qy);
bool mux_window_hv_matters(const struct mux *m, int w);
/* mux_view.c: the view's size, its quads, and the screen's grid */
int mux_view_n(const struct mux *m);       /* quads across the view, and down: 2 to 6 */
int mux_view_fit(const struct mux *m);     /* the most the terminal has room for */
int mux_view_wanted(const struct mux *m);  /* the size chosen */
void mux_view_size_fit(struct mux *m);     /* the size shown: the chosen one where it fits */
void mux_view_size_set(struct mux *m, int n);
int mux_base_cells(const struct mux *m, struct pane **cell); /* MUX_VIEW_CELLS of them */
bool mux_cells_have(const struct mux *m, struct pane *const *cell, const struct pane *p);
void mux_view_grid(struct mux *m, int rows, int cols);
/* A view past 2x2 filled by its panes (mux_view_fill.c): the columns and
 * rows of quads that hold a pane; free quads given to panes, H or V by
 * view_wide; and whether H or V changes the screen. */
void mux_view_live(const struct mux *m, bool *col, bool *row);
int mux_view_fill(const struct mux *m, struct pane **cell);
bool mux_view_hv_matters(const struct mux *m);
/* Whether a name bar's [|] or [-] is the view's, not its window's: past 2x2. */
bool mux_view_hv_view(const struct mux *m);
/* Column (or row) k's segment in seg, each segment's weight in sw, from
 * the weights w; returns how many. Past 2x2 a segment runs between two
 * lines a pane ends on; else each column is its own. */
int mux_view_segments(const struct mux *m, bool cols, const int *w, int *seg, long *sw);
bool mux_cells_span(const struct mux *m, const struct pane *p, int *c0, int *c1, int *r0, int *r1);
/* mux_adjust.c: each zone's weights for its columns and rows of quads */
void mux_adjust_weights(const struct mux *m, int *cw, int *rw);
bool mux_adjust_any(const struct mux *m, int z);
bool mux_adjust_on(const struct mux *m);
void mux_adjust_toggle(struct mux *m);
bool mux_adjust_mouse(struct mux *m, int b, int row, int col, bool release);
void mux_adjust_write(const struct mux *m, int z, FILE *file);
bool mux_adjust_read(const char *line, short w[2][MUX_ZONE]);
void mux_adjust_even_window(struct mux *m, int w, bool cols, bool rows); /* window w's two columns, its two rows */
/* mux_zoom_panel.c: the zoom level, 1 (the active pane alone) to 6 (the view's size) */
int mux_zoom_level(const struct mux *m);
void mux_zoom_set(struct mux *m, int level);
void mux_zoom_toggle(struct mux *m); /* the prefix then z: 2 by 2 and the level set last, and back */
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
void mux_zoom_end_temporary(struct mux *m);
void mux_settle(struct mux *m);
void mux_focus_in_view(struct mux *m);
int mux_add_pane(struct mux *m, struct pane *p);
int mux_add_pane_at(struct mux *m, struct pane *p, int slot);
struct pane *mux_pane_at(const struct mux *m, int row, int col);
struct pane *mux_neighbor(const struct mux *m, char dir);
bool mux_shift(struct mux *m, char dir);
bool mux_move_allowed(struct mux *m);
bool mux_move_pane(struct mux *m, char dir);
void mux_split(struct mux *m, int dx, int dy);
/* mux_take.c: a pane attached or launched in the workspace takes the
 * active pane's place, or with no pane on screen goes into the window on
 * screen. np is opened and not placed; known is the pane that shows the
 * same process already, NULL when none. 0, or -1 with a notice. */
int mux_take_place(struct mux *m, struct pane *np, struct pane *known);
/* Whether mux_take_place adds a pane rather than taking one's place. */
bool mux_take_adds(const struct mux *m);
/* mux_end.c: ending a pane's process (the prefix then k, its name bar's x). */
bool mux_pane_idle_shell(struct mux *m, struct pane *p);
void mux_pane_let_go(struct mux *m, struct pane *p);    /* it leaves; its process runs on */
void mux_end_pane(struct mux *m, struct pane *p);       /* it leaves; backmux end, not waited for */
void mux_end_ask(struct mux *m, struct pane *p);        /* an idle shell ends; else "End NAME? y/n" */
void mux_end_answer(struct mux *m, bool yes);
void mux_kill_pane(struct mux *m, struct pane *p);      /* it leaves; backmux kill, not waited for */
void mux_pane_detach(struct mux *m, struct pane *p);    /* mux_keys.c: it lets go, as the prefix then ] */

#endif
