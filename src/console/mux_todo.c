/* console/mux_todo.c - thin C adapter for the floating, movable, resizable
 * Backmux Todo window (floatwin.h). Rust owns all tracker state, zero-polling
 * DirWatcher fds, drafts, and rendering via struct bm_todo (app_todo.h). */
#include "mux.h"

static const struct comp_style ST_TD_ADD     = {0, 157, 22};
static const struct comp_style ST_TD_DEL     = {0, 217, 52};
static const struct comp_style ST_TD_HUNK    = {BACKMUX_ATTR_BOLD, 117, 236};
static const struct comp_style ST_TD_WARN    = {BACKMUX_ATTR_BOLD, 214, 236};
static const struct comp_style ST_TD_TAB_ON  = {BACKMUX_ATTR_BOLD, 16, 117};
static const struct comp_style ST_TD_TAB_OFF = {0, 250, 238};
static const struct comp_style ST_TD_OK      = {BACKMUX_ATTR_BOLD, 114, 236};
static const struct comp_style ST_TD_ERR     = {0, 203, 236};

static const struct comp_style *todo_style(uint8_t role) {
    switch (role) {
    case 1:  return &ST_BOX_DIM;
    case 2:  return &ST_HEAD;
    case 3:  return &ST_SEL;
    case 4:  return &ST_TD_TAB_ON;
    case 5:  return &ST_TD_TAB_OFF;
    case 6:  return &ST_TD_ADD;
    case 7:  return &ST_TD_DEL;
    case 8:  return &ST_TD_HUNK;
    case 9:  return &ST_TD_WARN;
    case 10: return &ST_KEY;
    case 13: return &ST_TD_OK;
    case 14: return &ST_TD_ERR;
    default: return &ST_BOX;
    }
}

static void desired_todo_size(const struct mux *m, int *w_out, int *h_out) {
    if (m->todo && bm_todo_is_expanded(m->todo)) {
        *w_out = m->tcols > 2 ? m->tcols - 2 : m->tcols;
        *h_out = m->arows > 1 ? m->arows : 1;
        return;
    }
    if (m->todo && bm_todo_is_compact(m->todo)) {
        int w = m->tcols < 50 ? m->tcols : 50;
        int h = m->arows < 4 ? m->arows : 4;
        *w_out = w;
        *h_out = h;
        return;
    }
    int max_w = m->tcols > 4 ? m->tcols - 4 : m->tcols;
    int max_h = m->arows > 2 ? m->arows - 2 : m->arows;
    int w = (m->tcols * 84) / 100;
    int h = (m->arows * 78) / 100;
    if (w < 68) w = 68;
    if (w > 112) w = 112;
    if (w > max_w) w = max_w;
    if (w < 24) w = m->tcols;
    if (h < 14) h = 14;
    if (h > 34) h = 34;
    if (h > max_h) h = max_h;
    if (h < 6) h = m->arows > 1 ? m->arows - 1 : 1;
    *w_out = w;
    *h_out = h;
}

bool mux_todo_open(const struct mux *m) {
    return m && m->todo && m->todo_win.open && bm_todo_bar(m->todo).open;
}

static void focus_todo(struct mux *m, bool focus) {
    if (focus) {
        m->pn.keys = PANEL_TODO;
        m->todo_top = true;
        m->pn.chat_top = false;
        if (m->chat && chat_has_keyboard(m->chat)) chat_toggle(m->chat);
    } else if (m->pn.keys == PANEL_TODO) {
        m->pn.keys = PANEL_NONE;
    } else {
        return;
    }
    m->dirty = true;
}

static void close_todo_win(struct mux *m) {
    focus_todo(m, false);
    float_close(&m->todo_win);
    m->dirty = true;
}

void mux_todo_hide(struct mux *m) {
    if (!m) return;
    close_todo_win(m);
    if (m->todo) bm_todo_hide(m->todo);
}

void mux_todo_toggle(struct mux *m) {
    if (!m || !m->todo) return;
    char cwd[BACKMUX_PATH_MAX] = "";
    mux_active_cwd(m, cwd, sizeof(cwd));
    const char *broker = (m->active && m->active->broker[0]) ? m->active->broker : NULL;
    m->fl = FL_NONE;
    m->help = false;
    bm_todo_toggle(m->todo, cwd[0] ? cwd : NULL, broker);
    if (!bm_todo_bar(m->todo).open) {
        close_todo_win(m);
        return;
    }
    int w = 78, h = 20;
    desired_todo_size(m, &w, &h);
    int x = (m->tcols - w) / 2;
    int y = (m->arows - h) / 2;
    if (x < 0) x = 0;
    if (y < 0) y = 0;
    m->todo_win.min_w = 44;
    m->todo_win.min_h = 11;
    float_open(&m->todo_win, x, y, w, h);
    float_fit(&m->todo_win, w, h, m->arows, m->tcols);
    focus_todo(m, true);
}

void mux_todo_open_review(struct mux *m) {
    if (!m || !m->todo) return;
    char cwd[BACKMUX_PATH_MAX] = "";
    mux_active_cwd(m, cwd, sizeof(cwd));
    const char *broker = (m->active && m->active->broker[0]) ? m->active->broker : NULL;
    m->fl = FL_NONE;
    m->help = false;
    bm_todo_open_review(m->todo, cwd[0] ? cwd : NULL, broker);
    int w = 78, h = 20;
    desired_todo_size(m, &w, &h);
    int x = (m->tcols - w) / 2;
    int y = (m->arows - h) / 2;
    if (x < 0) x = 0;
    if (y < 0) y = 0;
    m->todo_win.min_w = 44;
    m->todo_win.min_h = 11;
    float_open(&m->todo_win, x, y, w, h);
    float_fit(&m->todo_win, w, h, m->arows, m->tcols);
    focus_todo(m, true);
}

static void apply_todo_geom(struct mux *m, const struct bm_todo_outcome *out) {
    struct float_win *f = &m->todo_win;
    if (out->geom_op == BM_TODO_GEOM_EXPAND_TOGGLE) {
        bool next = !bm_todo_is_expanded(m->todo);
        if (next) {
            if (!m->todo_saved_valid) {
                m->todo_saved_x = f->ux; m->todo_saved_y = f->uy;
                m->todo_saved_w = f->user_w; m->todo_saved_h = f->user_h;
                m->todo_saved_valid = true;
            }
            bm_todo_set_expanded(m->todo, true);
            f->ux = 1; f->uy = 0;
            f->user_w = m->tcols > 2 ? m->tcols - 2 : m->tcols;
            f->user_h = m->arows > 1 ? m->arows : 1;
            f->min_w = 44; f->min_h = 11;
        } else {
            bm_todo_set_expanded(m->todo, false);
            if (m->todo_saved_valid) {
                f->ux = m->todo_saved_x; f->uy = m->todo_saved_y;
                f->user_w = m->todo_saved_w; f->user_h = m->todo_saved_h;
                m->todo_saved_valid = false;
            }
            f->min_w = 44; f->min_h = 11;
        }
    } else if (out->geom_op == BM_TODO_GEOM_COMPACT_TOGGLE) {
        bool next = !bm_todo_is_compact(m->todo);
        if (next) {
            if (!m->todo_saved_valid) {
                m->todo_saved_x = f->ux; m->todo_saved_y = f->uy;
                m->todo_saved_w = f->user_w; m->todo_saved_h = f->user_h;
                m->todo_saved_valid = true;
            }
            bm_todo_set_compact(m->todo, true);
            if (m->floats) bm_float_set_pinned(m->floats, BM_FLOAT_TODO, true);
            f->min_w = 28; f->min_h = 3;
            f->user_w = m->tcols < 50 ? m->tcols : 50;
            f->user_h = m->arows < 4 ? m->arows : 4;
            f->ux = m->tcols > f->user_w ? m->tcols - f->user_w - 1 : 0;
            f->uy = m->arows > f->user_h ? m->arows - f->user_h - 1 : 0;
        } else {
            bm_todo_set_compact(m->todo, false);
            if (m->floats) bm_float_set_pinned(m->floats, BM_FLOAT_TODO, false);
            f->min_w = 44; f->min_h = 11;
            if (m->todo_saved_valid) {
                f->ux = m->todo_saved_x; f->uy = m->todo_saved_y;
                f->user_w = m->todo_saved_w; f->user_h = m->todo_saved_h;
                m->todo_saved_valid = false;
            }
        }
    } else if (out->geom_op == BM_TODO_GEOM_NUDGE) {
        f->ux += out->dx;
        f->uy += out->dy;
        if (f->user_w + out->dw >= f->min_w) f->user_w += out->dw;
        if (f->user_h + out->dh >= f->min_h) f->user_h += out->dh;
    }
    int w = 78, h = 20;
    desired_todo_size(m, &w, &h);
    if (f->mgr) {
        bm_float_set_user_rect(f->mgr, f->bm_id, (int16_t)f->ux, (int16_t)f->uy,
                               (uint16_t)f->user_w, (uint16_t)f->user_h,
                               (uint16_t)f->min_w, (uint16_t)f->min_h);
    }
    float_fit(f, w, h, m->arows, m->tcols);
    m->dirty = true;
}

static void apply_todo_outcome(struct mux *m, struct bm_todo_outcome out) {
    if (out.kind == BM_TODO_CLOSE) {
        mux_todo_hide(m);
    } else if (out.kind == BM_TODO_NOTICE) {
        if (out.notice && out.notice[0]) mux_notice(m, "%s", out.notice);
        m->dirty = true;
    } else if (out.kind == BM_TODO_GEOM) {
        apply_todo_geom(m, &out);
    } else if (out.kind == BM_TODO_OPEN_WEB) {
        mux_web_open_focus(m);
    } else if (out.kind == BM_TODO_REDRAW) {
        m->dirty = true;
    }
}

void mux_todo_key(struct mux *m, const unsigned char *k, size_t n) {
    if (!mux_todo_open(m)) return;
    int body_rows = m->todo_win.h > 1 ? m->todo_win.h - 1 : 1;
    struct bm_todo_outcome out =
        bm_todo_key(m->todo, k, n, body_rows, m->todo_win.w, backmux_console_home());
    apply_todo_outcome(m, out);
}

bool mux_todo_mouse(struct mux *m, int b, int row, int col, bool release) {
    if (m->fl != FL_NONE || !mux_todo_open(m)) return false;
    if (m->todo_win.grab == FW_NONE &&
        (m->pn.held != PANEL_NONE || m->changes_win.grab != FW_NONE ||
         (m->chat && chat_dragging(m->chat)) ||
         (mux_selecting(m) && (release || (b & 32))))) return false;
    if (m->todo_win.grab == FW_NONE && mux_bar_on(m) && row == m->trows - 1) return false;

    if (!release && (b & 99) == 0)
        focus_todo(m, float_part_at(&m->todo_win, row, col) != FP_NONE);

    enum float_event fe = float_pointer(&m->todo_win, b, row, col, release, m->arows, m->tcols);
    if (fe == FE_CLOSED) {
        mux_todo_hide(m);
        return true;
    }
    if (fe == FE_SHELVED) {
        focus_todo(m, false);
        m->dirty = true;
        return true;
    }
    if (fe == FE_PINNED) {
        mux_notice(m, float_is_pinned(&m->todo_win) ? "Pinned" : "Unpinned");
        m->dirty = true;
        return true;
    }
    if (fe == FE_TOOK) {
        m->dirty = true;
        return true;
    }
    if (float_part_at(&m->todo_win, row, col) != FP_BODY) return false;
    int body_rows = m->todo_win.h > 1 ? m->todo_win.h - 1 : 1;
    int brow = row - (m->todo_win.y + 1);
    int bcol = col - m->todo_win.x;
    struct bm_todo_outcome out =
        bm_todo_mouse(m->todo, b, brow, bcol, release, body_rows, m->todo_win.w);
    apply_todo_outcome(m, out);
    return true;
}

void mux_todo_draw(struct mux *m, struct comp_want *want) {
    if (!mux_todo_open(m)) return;
    if (m->assumed) mux_go_alt(m);
    int w = 78, h = 20;
    desired_todo_size(m, &w, &h);
    float_fit(&m->todo_win, w, h, m->arows, m->tcols);
    const struct float_win *f = &m->todo_win;
    int body_rows = f->h > 1 ? f->h - 1 : 1;
    struct bm_todo_frame frame = bm_todo_render(m->todo, body_rows, f->w);

    bool focused = m->pn.keys == PANEL_TODO;
    float_draw_title(f, m->comp, frame.title ? frame.title : "Todo", focused);
    if (frame.title_right && frame.title_right[0] && f->w > 32) {
        size_t rlen = strlen(frame.title_right);
        int max_r = f->w - 22;
        if ((int)rlen <= max_r) {
            int pad = f->mgr && f->w >= 12 ? 10 : 4;
            int rx = f->x + f->w - pad - (int)rlen;
            if (rx > f->x + 16)
                comp_text(m->comp, f->y, rx, (int)rlen, frame.title_right, rlen, float_title_style(focused));
        }
    }
    for (int r = 0; r < body_rows; r++)
        comp_fill(m->comp, f->y + 1 + r, f->x, f->w, &ST_BOX);

    int cur_row = -1, col_off = 0;
    for (size_t i = 0; i < frame.span_count; i++) {
        const struct bm_todo_span *sp = &frame.spans[i];
        int r = (int)sp->row;
        if (r < 0 || r >= body_rows) continue;
        if (r != cur_row) {
            cur_row = r;
            col_off = 0;
        }
        if (col_off >= f->w || !sp->text || sp->len == 0) continue;
        const struct comp_style *st = todo_style(sp->role);
        int put = comp_text(m->comp, f->y + 1 + r, f->x + col_off, f->w - col_off, sp->text, sp->len, st);
        col_off += put;
    }
    if (f->h > 1 && f->w > 1)
        comp_put(m->comp, f->y + f->h - 1, f->x + f->w - 1, 0x25e2, &ST_BOX_DIM);
    if (focused) {
        want->bracketed_paste = true;
        if (frame.cursor_visible) {
            want->cursor_visible = true;
            want->cursor_row = f->y + 1 + frame.cursor_row;
            want->cursor_col = f->x + frame.cursor_col;
        } else {
            want->cursor_visible = false;
        }
    } else if (float_part_at(f, want->cursor_row, want->cursor_col) != FP_NONE) {
        want->cursor_visible = false;
    }
}
