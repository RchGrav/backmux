/* console/floatwin.c - thin adapter over Rust-owned bm_float_mgr (app_float.h). */
#include "backmux/config.h"
#include "backmux/app.h"
#include "floatwin.h"

/* chat's title bar colors (chat.c): with the keyboard, and without it */
static const struct comp_style ST_TITLE = {BACKMUX_ATTR_BOLD, 231, 25};
static const struct comp_style ST_TITLE_IDLE = {0, 252, 240};

static int16_t to_i16(int v) {
    if (v > INT16_MAX) {
        return INT16_MAX;
    }
    if (v < INT16_MIN) {
        return INT16_MIN;
    }
    return (int16_t)v;
}

static uint16_t to_u16(int v) {
    if (v < 0) {
        return 0;
    }
    if (v > UINT16_MAX) {
        return UINT16_MAX;
    }
    return (uint16_t)v;
}

void float_bind(struct float_win *f, struct bm_float_mgr *mgr, uint8_t bm_id) {
    f->mgr = mgr;
    f->bm_id = bm_id;
}

void float_sync(struct float_win *f) {
    if (!f || !f->mgr) {
        return;
    }
    int16_t x = 0, y = 0;
    uint16_t w = 0, h = 0;
    if (bm_float_rect(f->mgr, f->bm_id, &x, &y, &w, &h)) {
        f->open = true;
        f->x = x;
        f->y = y;
        f->w = w;
        f->h = h;
    } else {
        f->open = false;
    }
}

void float_open(struct float_win *f, int x, int y, int w, int h) {
    if (!f || !f->mgr) {
        return;
    }
    bm_float_open(f->mgr, f->bm_id, to_i16(x), to_i16(y), to_u16(w), to_u16(h),
                  to_u16(f->min_w), to_u16(f->min_h));
    if (!f->placed) {
        f->ux = x;
        f->uy = y;
    }
    f->grab = FW_NONE;
    float_sync(f);
}

void float_close(struct float_win *f) {
    if (!f) {
        return;
    }
    if (f->mgr) {
        bm_float_close(f->mgr, f->bm_id);
    }
    f->open = false;
    f->grab = FW_NONE;
}

void float_fit(struct float_win *f, int w, int h, int rows, int cols) {
    if (!f || !f->mgr) {
        return;
    }
    bm_float_fit(f->mgr, f->bm_id, to_u16(w), to_u16(h), to_u16(rows), to_u16(cols));
    float_sync(f);
}

enum float_part float_part_at(const struct float_win *f, int row, int col) {
    if (!f || !f->mgr) {
        return FP_NONE;
    }
    switch (bm_float_part_at(f->mgr, f->bm_id, to_i16(row), to_i16(col))) {
    case BM_FP_TITLE:  return FP_TITLE;
    case BM_FP_PIN:    return FP_PIN;
    case BM_FP_SHELVE: return FP_SHELVE;
    case BM_FP_CLOSE:  return FP_CLOSE;
    case BM_FP_BODY:
    case BM_FP_RESIZE: return FP_BODY;
    default:           return FP_NONE;
    }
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
    if (!f || !f->mgr) {
        return FE_NONE;
    }
    uint8_t ev = bm_float_pointer(f->mgr, f->bm_id, (uint8_t)(b & 0xFF), to_i16(row), to_i16(col),
                                  release, to_u16(rows), to_u16(cols));
    float_sync(f);
    if (ev == BM_FE_NONE) {
        f->grab = FW_NONE;
        return FE_NONE;
    }
    f->grab = release ? FW_NONE : FW_MOVE;
    if (ev == BM_FE_CLOSED) {
        f->open = false;
        f->grab = FW_NONE;
        return FE_CLOSED;
    }
    if (ev == BM_FE_PINNED) {
        return FE_PINNED;
    }
    if (ev == BM_FE_SHELVED) {
        f->open = false;
        f->grab = FW_NONE;
        return FE_SHELVED;
    }
    return FE_TOOK;
}
