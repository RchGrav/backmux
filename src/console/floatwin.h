#pragma once
#ifndef BACKMUX_CONSOLE_FLOATWIN_H
#define BACKMUX_CONSOLE_FLOATWIN_H
/* console/floatwin.h - a floating window: a box drawn over the panes, with a
 * title bar on its top row, as chat's window has. A press on the title bar
 * and a drag move the window; a click on the close control (x at the right
 * end of the title bar) closes it. The window stays whole on the terminal.
 * Its owner draws the body (the rows under the title bar) and decides what a
 * press there does. The functions are in floatwin.c. */
#include "overlay.h"

struct float_win {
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
enum float_part { FP_NONE, FP_TITLE, FP_CLOSE, FP_BODY };

/* What float_pointer did with a pointer report. */
enum float_event { FE_NONE, FE_TOOK, FE_CLOSED };

/* Open it, w by h, at (x, y); if the person moved it before, where they put it. */
void float_open(struct float_win *f, int x, int y, int w, int h);
/* Size w by h, kept whole within rows 0 to rows - 1 and columns 0 to cols - 1. */
void float_fit(struct float_win *f, int w, int h, int rows, int cols);
enum float_part float_part_at(const struct float_win *f, int row, int col);
/* The title bar: the title, then the close control. focused: the window has
 * the keyboard (chat's colors for a window with and without it). */
void float_draw_title(const struct float_win *f, struct compositor *comp, const char *title, bool focused);
const struct comp_style *float_title_style(bool focused); /* the title bar's colors, for what is drawn on it */
/* Handle a title bar or resize drag through release. Rows and columns
 * bound the window. The owner handles FE_NONE in the body. */
enum float_event float_pointer(struct float_win *f, int b, int row, int col, bool release, int rows, int cols);

#endif /* BACKMUX_CONSOLE_FLOATWIN_H */
