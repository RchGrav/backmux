#pragma once
#ifndef BACKMUX_CONSOLE_FLOATWIN_H
#define BACKMUX_CONSOLE_FLOATWIN_H
/* console/floatwin.h - thin adapter over Rust-owned bm_float_mgr (app_float.h)
 * for floating windows over the panes: title bar with Pin (◈/◇), Shelve (−),
 * and Close (×) controls, drag/resize, obstruction dodging, and Shelf (N). */
#include "overlay.h"

struct bm_float_mgr;

struct float_win {
    struct bm_float_mgr *mgr;
    int bm_id;
    bool open;
    bool placed;    /* the person moved it: (ux, uy) is where it belongs, kept after closing */
    int ux, uy;     /* where it belongs: where the person put it, or where it opened */
    int x, y, w, h; /* as last fitted to the terminal: the whole window, the title bar its top row */
    int min_w, min_h; /* positive dimensions enable the bottom right resize handle */
    int user_w, user_h; /* preferred dimensions survive a temporarily smaller terminal */
    enum { FW_NONE, FW_MOVE, FW_CLOSE, FW_RESIZE } grab;
    int grab_dx, grab_dy;                     /* FW_MOVE: the press, from the window's top left */
};

/* What a cell of the window is. */
enum float_part { FP_NONE, FP_TITLE, FP_PIN, FP_SHELVE, FP_CLOSE, FP_BODY };

/* What float_pointer did with a pointer report. */
enum float_event { FE_NONE, FE_TOOK, FE_CLOSED, FE_PINNED, FE_SHELVED };

void float_bind(struct float_win *f, struct bm_float_mgr *mgr, int bm_id);
void float_sync(struct float_win *f);
/* Open it, w by h, at (x, y); if the person moved it before, where they put it. */
void float_open(struct float_win *f, int x, int y, int w, int h);
void float_close(struct float_win *f);
/* Size w by h, kept whole within rows 0 to rows - 1 and columns 0 to cols - 1. */
void float_fit(struct float_win *f, int w, int h, int rows, int cols);
enum float_part float_part_at(const struct float_win *f, int row, int col);
bool float_is_pinned(const struct float_win *f);
bool float_is_shelved(const struct float_win *f);
/* The title bar: title, plus Pin (◈/◇), Shelve (−), and Close (×) controls. */
void float_draw_title(const struct float_win *f, struct compositor *comp, const char *title, bool focused);
const struct comp_style *float_title_style(bool focused);
/* Handle title bar, Pin, Shelve, Close, or resize drag through release. */
enum float_event float_pointer(struct float_win *f, int b, int row, int col, bool release, int rows, int cols);

#endif /* BACKMUX_CONSOLE_FLOATWIN_H */
