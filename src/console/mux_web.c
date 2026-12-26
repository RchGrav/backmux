/* console/mux_web.c - thin C adapter for the floating, movable, resizable
 * Backmux Web & ACME Server window (floatwin.h). Rust owns all config/status
 * state, zero-polling DirWatcher fd, and rendering via struct bm_web (app_web.h). */
#include "mux.h"
#include "backmux/app_web.h"

#if UINTPTR_MAX == UINT64_MAX
_Static_assert(sizeof(struct bm_web_span) == 24, "bm_web_span ABI size");
_Static_assert(sizeof(struct bm_web_frame) == 40, "bm_web_frame ABI size");
_Static_assert(sizeof(struct bm_web_outcome) == 16, "bm_web_outcome ABI size");
#else
_Static_assert(sizeof(struct bm_web_span) == 12, "bm_web_span ABI size");
_Static_assert(sizeof(struct bm_web_frame) == 24, "bm_web_frame ABI size");
_Static_assert(sizeof(struct bm_web_outcome) == 8, "bm_web_outcome ABI size");
#endif

static const struct comp_style ST_WB_OK   = {BACKMUX_ATTR_BOLD, 114, 236};
static const struct comp_style ST_WB_WARN = {BACKMUX_ATTR_BOLD, 214, 236};
static const struct comp_style ST_WB_ERR  = {0, 203, 236};

static const struct comp_style *web_style(uint8_t role) {
    switch (role) {
    case 1:  return &ST_BOX_DIM;
    case 2:  return &ST_HEAD;
    case 3:  return &ST_SEL;
    case 9:  return &ST_WB_WARN;
    case 10: return &ST_KEY;
    case 13: return &ST_WB_OK;
    case 14: return &ST_WB_ERR;
    default: return &ST_BOX;
    }
}

static void desired_web_size(const struct mux *m, int *w_out, int *h_out) {
    int max_w = m->tcols > 4 ? m->tcols - 4 : m->tcols;
    int max_h = m->arows > 2 ? m->arows - 2 : m->arows;
    int w = m->tcols < 76 ? max_w : 76;
    int h = m->arows < 20 ? max_h : 20;
    if (w < 40) w = m->tcols;
    if (h < 12) h = m->arows > 1 ? m->arows - 1 : 1;
    *w_out = w;
    *h_out = h;
}

bool mux_web_open(const struct mux *m) {
    return m && m->web && m->web_win.open && bm_web_is_open(m->web);
}

static void focus_web(struct mux *m, bool focus) {
    if (focus) {
        m->pn.keys = PANEL_WEB;
        m->pn.chat_top = false;
        if (m->chat && chat_has_keyboard(m->chat)) chat_toggle(m->chat);
    } else if (m->pn.keys == PANEL_WEB) {
        m->pn.keys = PANEL_NONE;
    } else {
        return;
    }
    m->dirty = true;
}

void mux_web_hide(struct mux *m) {
    if (!m) return;
    focus_web(m, false);
    float_close(&m->web_win);
    if (m->web) bm_web_hide(m->web);
    m->dirty = true;
}

static void open_web_win(struct mux *m) {
    int w = 76, h = 20;
    desired_web_size(m, &w, &h);
    int x = (m->tcols - w) / 2;
    int y = (m->arows - h) / 2;
    if (x < 0) x = 0;
    if (y < 0) y = 0;
    m->web_win.min_w = 40;
    m->web_win.min_h = 10;
    float_open(&m->web_win, x, y, w, h);
    float_fit(&m->web_win, w, h, m->arows, m->tcols);
    focus_web(m, true);
}

void mux_web_toggle(struct mux *m) {
    if (!m) return;
    if (!m->web) {
        mux_notice(m, "Server panel unavailable. Check backmux web status.");
        return;
    }
    char cwd[BACKMUX_PATH_MAX] = "";
    mux_active_cwd(m, cwd, sizeof(cwd));
    m->fl = FL_NONE;
    m->help = false;
    bm_web_toggle(m->web, cwd[0] ? cwd : NULL);
    if (!bm_web_is_open(m->web)) {
        mux_web_hide(m);
        return;
    }
    open_web_win(m);
}

void mux_web_open_focus(struct mux *m) {
    if (!m || !m->web) return;
    char cwd[BACKMUX_PATH_MAX] = "";
    mux_active_cwd(m, cwd, sizeof(cwd));
    m->fl = FL_NONE;
    m->help = false;
    bm_web_show(m->web, cwd[0] ? cwd : NULL);
    open_web_win(m);
}

static void handle_web_outcome(struct mux *m, const struct bm_web_outcome *out) {
    if (out->kind == BM_WEB_CLOSE) {
        mux_web_hide(m);
    } else if (out->kind == BM_WEB_NOTICE && out->notice && out->notice[0]) {
        mux_notice(m, "%s", out->notice);
        m->dirty = true;
    } else if (out->kind == BM_WEB_REDRAW) {
        m->dirty = true;
    }
}

void mux_web_key(struct mux *m, const unsigned char *k, size_t n) {
    if (!mux_web_open(m)) return;
    struct bm_web_outcome out = bm_web_key(m->web, k, n);
    handle_web_outcome(m, &out);
    m->dirty = true;
}

static void help_card_rect(const struct mux *m, int *x, int *y, int *w, int *h, int span_count) {
    int cw = m->tcols < 78 ? m->tcols - 4 : 78;
    if (cw < 32) cw = m->tcols;
    int ch = span_count + 2;
    if (ch > m->arows - 2) ch = m->arows - 2;
    if (ch < 6) ch = m->arows;
    int cx = m->web_win.x + 6;
    int cy = m->web_win.y + 2;
    if (cx + cw > m->tcols) cx = m->tcols - cw;
    if (cy + ch > m->arows) cy = m->arows - ch;
    if (cx < 0) cx = 0;
    if (cy < 0) cy = 0;
    *x = cx; *y = cy; *w = cw; *h = ch;
}

bool mux_web_mouse(struct mux *m, int b, int row, int col, bool release) {
    if (m->fl != FL_NONE || !mux_web_open(m)) return false;
    bool press = !release && (b & 32) == 0 && (b & 64) == 0;
    if (press) {
        struct bm_web_frame hc = bm_web_help_card(m->web, (uint16_t)(m->arows > 2 ? m->arows - 2 : 4),
                                                  (uint16_t)(m->tcols > 4 ? m->tcols - 4 : 4));
        if (hc.title && hc.title[0]) {
            int hx, hy, hw, hh;
            help_card_rect(m, &hx, &hy, &hw, &hh, (int)hc.span_count);
            if (row >= hy && row < hy + hh && col >= hx && col < hx + hw) {
                if (row == hy && col >= hx + hw - 4 && col <= hx + hw - 2) {
                    bm_web_close_help_card(m->web);
                    m->dirty = true;
                }
                return true;
            }
        }
    }
    if (m->web_win.grab == FW_NONE &&
        (m->pn.held != PANEL_NONE || m->todo_win.grab != FW_NONE || m->changes_win.grab != FW_NONE ||
         (m->chat && chat_dragging(m->chat)) ||
         (mux_selecting(m) && (release || (b & 32))))) return false;
    if (m->web_win.grab == FW_NONE && mux_bar_on(m) && row == m->trows - 1) return false;

    if (!release && (b & 99) == 0)
        focus_web(m, float_part_at(&m->web_win, row, col) != FP_NONE);

    enum float_event fe = float_pointer(&m->web_win, b, row, col, release, m->arows, m->tcols);
    if (fe == FE_CLOSED) {
        mux_web_hide(m);
        return true;
    }
    if (fe == FE_SHELVED) {
        focus_web(m, false);
        m->dirty = true;
        return true;
    }
    if (fe == FE_PINNED) {
        mux_notice(m, float_is_pinned(&m->web_win) ? "Pinned" : "Unpinned");
        m->dirty = true;
        return true;
    }
    if (fe == FE_TOOK) {
        m->dirty = true;
        return true;
    }
    if (float_part_at(&m->web_win, row, col) != FP_BODY) return false;
    int brow = row - (m->web_win.y + 1);
    int bcol = col - m->web_win.x;
    struct bm_web_outcome out = bm_web_mouse(m->web, (uint8_t)(b & 0xFF),
                                             (int16_t)brow, (int16_t)bcol, release);
    handle_web_outcome(m, &out);
    m->dirty = true;
    return true;
}

void mux_web_draw(struct mux *m, struct comp_want *want) {
    if (!mux_web_open(m)) return;
    if (m->assumed) mux_go_alt(m);
    struct float_win *f = &m->web_win;
    int w = 76, h = 20;
    desired_web_size(m, &w, &h);
    float_fit(f, w, h, m->arows, m->tcols);
    if (f->w < 12 || f->h < 4) return;
    int body_rows = f->h > 1 ? f->h - 1 : 1;
    struct bm_web_frame fr = bm_web_render(m->web, (uint16_t)body_rows, (uint16_t)f->w);
    bool focused = m->pn.keys == PANEL_WEB;
    float_draw_title(f, m->comp, fr.title ? fr.title : "Server", focused);
    if (fr.title_right && fr.title_right[0] && f->w > 32) {
        size_t rlen = strlen(fr.title_right);
        int max_r = f->w - 24;
        if ((int)rlen <= max_r) {
            int pad = f->mgr && f->w >= 12 ? 10 : 4;
            int rx = f->x + f->w - pad - (int)rlen;
            if (rx > f->x + 18)
                comp_text(m->comp, f->y, rx, (int)rlen, fr.title_right, rlen, float_title_style(focused));
        }
    }
    for (int r = 0; r < body_rows; r++)
        comp_fill(m->comp, f->y + 1 + r, f->x, f->w, &ST_BOX);
    for (size_t i = 0; i < fr.span_count; i++) {
        const struct bm_web_span *sp = &fr.spans[i];
        int r = (int)sp->row;
        if (!sp->text || !sp->len || r < 0 || r >= body_rows) continue;
        const struct comp_style *st = web_style(sp->role);
        comp_fill(m->comp, f->y + 1 + r, f->x, f->w, st);
        comp_text(m->comp, f->y + 1 + r, f->x, f->w, sp->text, sp->len, st);
    }
    if (f->h > 1 && f->w > 1)
        comp_put(m->comp, f->y + f->h - 1, f->x + f->w - 1, 0x25e2, &ST_BOX_DIM);
    if (focused) {
        if (fr.cursor_visible && fr.cursor_row >= 0 && fr.cursor_col >= 0
            && fr.cursor_row < body_rows && fr.cursor_col < f->w) {
            want->cursor_visible = true;
            want->cursor_row = f->y + 1 + fr.cursor_row;
            want->cursor_col = f->x + fr.cursor_col;
        } else {
            want->cursor_visible = false;
        }
    } else if (float_part_at(f, want->cursor_row, want->cursor_col) != FP_NONE) {
        want->cursor_visible = false;
    }
    struct bm_web_frame hc = bm_web_help_card(m->web, (uint16_t)(m->arows > 2 ? m->arows - 2 : 4),
                                              (uint16_t)(m->tcols > 4 ? m->tcols - 4 : 4));
    if (hc.title && hc.title[0]) {
        int hx, hy, hw, hh;
        help_card_rect(m, &hx, &hy, &hw, &hh, (int)hc.span_count);
        mux_draw_frame(m, hy, hx, hh, hw, hc.title, NULL);
        const struct comp_style *tst = float_title_style(true);
        comp_fill(m->comp, hy, hx, hw, tst);
        mux_put(m, hy, hx + 1, hw - 6, hc.title, tst);
        mux_put(m, hy, hx + hw - 4, 3, "[\xc3\x97]", tst);
        for (size_t i = 0; i < hc.span_count; i++) {
            const struct bm_web_span *sp = &hc.spans[i];
            int r = (int)sp->row;
            if (r < 0 || r >= hh - 2 || !sp->text || !sp->len) continue;
            comp_text(m->comp, hy + 1 + r, hx + 1, hw - 2, sp->text, sp->len, web_style(sp->role));
        }
    }
}
