/* console/floatwin.c - thin adapter over Rust-owned bm_float_mgr (app_float.h). */
#include "backmux/config.h"
#include "backmux/app.h"
#include "floatwin.h"

/* chat's title bar colors (chat.c): with the keyboard, and without it */
static const struct comp_style ST_TITLE = {BACKMUX_ATTR_BOLD, 231, 25};
static const struct comp_style ST_TITLE_IDLE = {0, 252, 240};

void float_bind(struct float_win *f, struct bm_float_mgr *mgr, int bm_id) {
    f->mgr = mgr;
    f->bm_id = bm_id;
}

void float_sync(struct float_win *f) {
    if (!f->mgr) return;
    int x = 0, y = 0, w = 0, h = 0;
    if (bm_float_rect(f->mgr, f->bm_id, &x, &y, &w, &h)) {
        f->open = true;
        f->x = x; f->y = y; f->w = w; f->h = h;
    } else {
        f->open = false;
    }
}

void float_open(struct float_win *f, int x, int y, int w, int h) {
    if (f->mgr) {
        bm_float_open(f->mgr, f->bm_id, x, y, w, h, f->min_w, f->min_h);
        if (!f->placed) f->ux = x, f->uy = y;
        f->grab = FW_NONE;
        float_sync(f);
        return;
    }
    if (!f->placed) f->ux = x, f->uy = y;
    f->open = true;
    f->grab = FW_NONE;
    f->x = f->ux, f->y = f->uy, f->w = w, f->h = h;
}

void float_close(struct float_win *f) {
    if (f->mgr) bm_float_close(f->mgr, f->bm_id);
    f->open = false;
    f->grab = FW_NONE;
}

void float_fit(struct float_win *f, int w, int h, int rows, int cols) {
    if (f->mgr) {
        bm_float_fit(f->mgr, f->bm_id, w, h, rows, cols);
        float_sync(f);
        return;
    }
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
    if (f->mgr) {
        switch (bm_float_part_at(f->mgr, f->bm_id, row, col)) {
        case BM_FP_TITLE:  return FP_TITLE;
        case BM_FP_PIN:    return FP_PIN;
        case BM_FP_SHELVE: return FP_SHELVE;
        case BM_FP_CLOSE:  return FP_CLOSE;
        case BM_FP_BODY:
        case BM_FP_RESIZE: return FP_BODY;
        default:           return FP_NONE;
        }
    }
    if (!f->open || row < f->y || row >= f->y + f->h || col < f->x || col >= f->x + f->w) return FP_NONE;
    if (row > f->y) return FP_BODY;
    return col >= f->x + f->w - 3 ? FP_CLOSE : FP_TITLE;
}

bool float_is_pinned(const struct float_win *f) {
    return f && f->mgr && bm_float_is_pinned(f->mgr, f->bm_id);
}

bool float_is_shelved(const struct float_win *f) {
    return f && f->mgr && bm_float_is_shelved(f->mgr, f->bm_id);
}

const struct comp_style *float_title_style(bool focused) {
    return focused ? &ST_TITLE : &ST_TITLE_IDLE;
}

void float_draw_title(const struct float_win *f, struct compositor *comp, const char *title, bool focused) {
    const struct comp_style *st = float_title_style(focused);
    bool wide = f->mgr && f->w >= 28;
    bool compact = f->mgr && !wide && f->w >= 16;
    comp_fill(comp, f->y, f->x, f->w, st);
    comp_text(comp, f->y, f->x + 1, f->w - (wide ? 11 : compact ? 8 : 5), title, strlen(title), st);
    if (wide) {
        comp_put(comp, f->y, f->x + f->w - 8, float_is_pinned(f) ? 0x25c8 : 0x25c7, st); /* ◈ pinned / ◇ unpinned */
        comp_put(comp, f->y, f->x + f->w - 5, 0x2212, st); /* − shelve */
    } else if (compact) {
        comp_put(comp, f->y, f->x + f->w - 6, float_is_pinned(f) ? 0x25c8 : 0x25c7, st); /* ◈/◇ */
        comp_put(comp, f->y, f->x + f->w - 4, 0x2212, st); /* − */
    }
    comp_put(comp, f->y, f->x + f->w - 2, 0xd7, st); /* × close */
}

enum float_event float_pointer(struct float_win *f, int b, int row, int col, bool release, int rows, int cols) {
    if (f->mgr) {
        int ev = bm_float_pointer(f->mgr, f->bm_id, b, row, col, release, rows, cols);
        float_sync(f);
        if (ev == BM_FE_NONE) { f->grab = FW_NONE; return FE_NONE; }
        f->grab = release ? FW_NONE : FW_MOVE;
        if (ev == BM_FE_CLOSED) { f->open = false; f->grab = FW_NONE; return FE_CLOSED; }
        if (ev == BM_FE_PINNED) return FE_PINNED;
        if (ev == BM_FE_SHELVED) { f->open = false; f->grab = FW_NONE; return FE_SHELVED; }
        return FE_TOOK;
    }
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
