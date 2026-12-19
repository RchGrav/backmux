/* console/floatwin.c - a floating window's place, title bar, and moves
 * (floatwin.h). Why one piece: the map panels share it, and any later window
 * over the panes gets the same title bar, close control, and drag. */
#include "backmux/config.h"
#include "floatwin.h"

/* chat's title bar colors (chat.c): with the keyboard, and without it */
static const struct comp_style ST_TITLE = {BACKMUX_ATTR_BOLD, 231, 25};
static const struct comp_style ST_TITLE_IDLE = {0, 252, 240};

void float_open(struct float_win *f, int x, int y, int w, int h) {
    if (!f->placed) f->ux = x, f->uy = y;
    f->open = true;
    f->grab = FW_NONE;
    f->x = f->ux, f->y = f->uy, f->w = w, f->h = h;
}

void float_fit(struct float_win *f, int w, int h, int rows, int cols) {
    if (f->user_w) w = f->user_w < cols ? f->user_w : cols;
    if (f->user_h) h = f->user_h < rows ? f->user_h : rows;
    f->w = w, f->h = h;
    f->x = f->ux, f->y = f->uy;
    if (f->x > cols - w) f->x = cols - w;
    if (f->y > rows - h) f->y = rows - h;
    if (f->x < 0) f->x = 0;
    if (f->y < 0) f->y = 0;
}

enum float_part float_part_at(const struct float_win *f, int row, int col) {
    if (!f->open || row < f->y || row >= f->y + f->h || col < f->x || col >= f->x + f->w) return FP_NONE;
    if (row > f->y) return FP_BODY;
    return col >= f->x + f->w - 3 ? FP_CLOSE : FP_TITLE;
}

const struct comp_style *float_title_style(bool focused) {
    return focused ? &ST_TITLE : &ST_TITLE_IDLE;
}

void float_draw_title(const struct float_win *f, struct compositor *comp, const char *title, bool focused) {
    const struct comp_style *st = float_title_style(focused);
    comp_fill(comp, f->y, f->x, f->w, st);
    comp_text(comp, f->y, f->x + 1, f->w - 5, title, strlen(title), st);
    comp_put(comp, f->y, f->x + f->w - 2, 0xd7, st); /* x, the close control */
}

enum float_event float_pointer(struct float_win *f, int b, int row, int col, bool release, int rows, int cols) {
    bool motion = (b & 32) != 0, wheel = (b & 64) != 0;
    if (wheel) return FE_NONE;
    if (f->grab == FW_NONE) {
        if (motion || release) return FE_NONE;
        enum float_part part = float_part_at(f, row, col);
        if (part == FP_BODY && f->min_w && f->min_h && (b & 3) == 0 &&
            row == f->y + f->h - 1 && col >= f->x + f->w - 2) {
            f->grab = FW_RESIZE;
            f->grab_dx = f->x + f->w - 1 - col;
            return FE_TOOK;
        }
        if (part != FP_TITLE && part != FP_CLOSE) return FE_NONE;
        f->grab = part == FP_CLOSE ? FW_CLOSE : FW_MOVE;
        f->grab_dx = col - f->x, f->grab_dy = row - f->y;
        return FE_TOOK;
    }
    if (motion && f->grab == FW_RESIZE) {
        int w = col - f->x + 1 + f->grab_dx;
        int h = row - f->y + 1;
        if (w < f->min_w) w = f->min_w;
        if (h < f->min_h) h = f->min_h;
        f->user_w = w > cols - f->x ? cols - f->x : w;
        f->user_h = h > rows - f->y ? rows - f->y : h;
        f->ux = f->x, f->uy = f->y;
        f->placed = true;
        float_fit(f, f->user_w, f->user_h, rows, cols);
    } else if (motion && f->grab == FW_MOVE) {
        /* where it lands (kept on the terminal) is where it now belongs */
        f->ux = col - f->grab_dx, f->uy = row - f->grab_dy;
        float_fit(f, f->w, f->h, rows, cols);
        f->ux = f->x, f->uy = f->y;
        f->placed = true;
    } else if (release) {
        bool close = f->grab == FW_CLOSE && float_part_at(f, row, col) == FP_CLOSE;
        f->grab = FW_NONE;
        if (close) {
            f->open = false;
            return FE_CLOSED;
        }
    }
    return FE_TOOK;
}
