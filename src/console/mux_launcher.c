/* console/mux_launcher.c - thin C adapter for the floating, movable, resizable
 * Native Agent Launcher window (floatwin.h). Rust owns harness discovery,
 * target machine selection, auto-MCP injection, and rendering via
 * struct bm_launcher (app_launcher.h). */
#include "mux.h"
#include "mux_links.h"
#include "backmux/app_launcher.h"

static const struct comp_style ST_LN_OK  = {BACKMUX_ATTR_BOLD, 114, 236};
static const struct comp_style ST_LN_ERR = {0, 203, 236};

static const struct comp_style *launcher_style(uint8_t role) {
    switch (role) {
    case 1:
        return &ST_BOX_DIM;
    case 2:
        return &ST_HEAD;
    case 3:
        return &ST_SEL;
    case 10:
        return &ST_KEY;
    case 13:
        return &ST_LN_OK;
    case 14:
        return &ST_LN_ERR;
    default:
        return &ST_BOX;
    }
}

static void desired_launcher_size(const struct mux *m, int *w_out, int *h_out) {
    int max_w = m->tcols > 4 ? m->tcols - 4 : m->tcols;
    int max_h = m->arows > 2 ? m->arows - 2 : m->arows;
    int w = m->tcols < 68 ? max_w : 68;
    int h = m->arows < 16 ? max_h : 16;
    if (w < 36) {
        w = m->tcols;
    }
    if (h < 10) {
        h = m->arows > 1 ? m->arows - 1 : 1;
    }
    *w_out = w;
    *h_out = h;
}

bool mux_launcher_open(const struct mux *m) {
    return m && m->launcher && m->launcher_win.open && bm_launcher_is_open(m->launcher);
}

static void focus_launcher(struct mux *m, bool focus) {
    if (focus) {
        m->pn.keys = PANEL_LAUNCHER;
        m->pn.chat_top = false;
        if (m->chat && chat_has_keyboard(m->chat)) {
            chat_toggle(m->chat);
        }
    } else if (m->pn.keys == PANEL_LAUNCHER) {
        m->pn.keys = PANEL_NONE;
    } else {
        return;
    }
    m->dirty = true;
}

void mux_launcher_hide(struct mux *m) {
    if (!m) {
        return;
    }
    focus_launcher(m, false);
    float_close(&m->launcher_win);
    if (m->launcher) {
        bm_launcher_hide(m->launcher);
    }
    m->dirty = true;
}

static void open_launcher_win(struct mux *m) {
    int w = 68;
    int h = 16;
    desired_launcher_size(m, &w, &h);
    int x = (m->tcols - w) / 2;
    int y = (m->arows - h) / 2;
    if (x < 0) {
        x = 0;
    }
    if (y < 0) {
        y = 0;
    }
    m->launcher_win.min_w = 36;
    m->launcher_win.min_h = 8;
    float_open(&m->launcher_win, x, y, w, h);
    float_fit(&m->launcher_win, w, h, m->arows, m->tcols);
    focus_launcher(m, true);
}

void mux_launcher_toggle(struct mux *m) {
    if (!m || !m->launcher) {
        return;
    }
    char cwd[BACKMUX_PATH_MAX] = "";
    mux_active_cwd(m, cwd, sizeof(cwd));
    m->fl = FL_NONE;
    m->help = false;
    bm_launcher_toggle(m->launcher, cwd[0] ? cwd : NULL);
    if (!bm_launcher_is_open(m->launcher)) {
        mux_launcher_hide(m);
        return;
    }
    open_launcher_win(m);
}

static void handle_launcher_outcome(struct mux *m, const struct bm_launcher_outcome *out) {
    if (out->kind == BM_LAUNCHER_CLOSE) {
        mux_launcher_hide(m);
    } else if (out->kind == BM_LAUNCHER_INTERFACE) {
        mux_launcher_hide(m);
        mux_new_interface(m, -1);
    } else if (out->kind == BM_LAUNCHER_OPEN_PANE) {
        char id[ID_STR_LEN + 8] = "";
        char name[ALIAS_MAX_LEN + 1] = "";
        char machine[ALIAS_MAX_LEN + 1] = "";
        if (out->proc_id) {
            snprintf(id, sizeof(id), "%s", out->proc_id);
        }
        if (out->name) {
            snprintf(name, sizeof(name), "%s", out->name);
        }
        if (out->machine) {
            snprintf(machine, sizeof(machine), "%s", out->machine);
        }
        mux_launcher_hide(m);
        if (machine[0]) {
            (void)mux_links_attach_at(m, machine, id, name[0] ? name : "agent", false, NULL, -1);
        } else if (id[0]) {
            if (mux_open_pane_id(m, id, name[0] ? name : "agent", -1)) {
                mux_chat_avoid(m, m->active, false);
            }
        }
    } else if (out->kind == BM_LAUNCHER_NOTICE && out->notice && out->notice[0]) {
        mux_notice(m, "%s", out->notice);
        m->dirty = true;
    } else if (out->kind == BM_LAUNCHER_REDRAW) {
        m->dirty = true;
    }
}

void mux_launcher_key(struct mux *m, const unsigned char *k, size_t n) {
    if (!mux_launcher_open(m)) {
        return;
    }
    struct bm_launcher_outcome out = bm_launcher_key(m->launcher, k, n);
    handle_launcher_outcome(m, &out);
    m->dirty = true;
}

static int16_t clamp_i16(int v) {
    if (v > INT16_MAX) {
        return INT16_MAX;
    }
    if (v < INT16_MIN) {
        return INT16_MIN;
    }
    return (int16_t)v;
}

static uint16_t clamp_u16(int v) {
    if (v < 0) {
        return 0;
    }
    if (v > UINT16_MAX) {
        return UINT16_MAX;
    }
    return (uint16_t)v;
}

bool mux_launcher_mouse(struct mux *m, int b, int row, int col, bool release) {
    if (m->fl != FL_NONE || !mux_launcher_open(m)) {
        return false;
    }
    if (m->launcher_win.grab == FW_NONE &&
        (m->pn.held != PANEL_NONE || m->todo_win.grab != FW_NONE || m->changes_win.grab != FW_NONE ||
         m->web_win.grab != FW_NONE || (m->chat && chat_dragging(m->chat)) ||
         (mux_selecting(m) && (release || (b & 32))))) {
        return false;
    }
    if (m->launcher_win.grab == FW_NONE && mux_bar_on(m) && row == m->trows - 1) {
        return false;
    }

    if (!release && (b & 99) == 0) {
        focus_launcher(m, float_part_at(&m->launcher_win, row, col) != FP_NONE);
    }

    enum float_event fe = float_pointer(&m->launcher_win, b, row, col, release, m->arows, m->tcols);
    if (fe == FE_CLOSED) {
        mux_launcher_hide(m);
        return true;
    }
    if (fe == FE_SHELVED) {
        focus_launcher(m, false);
        m->dirty = true;
        return true;
    }
    if (fe == FE_PINNED) {
        mux_notice(m, float_is_pinned(&m->launcher_win) ? "Pinned" : "Unpinned");
        m->dirty = true;
        return true;
    }
    if (fe == FE_TOOK) {
        m->dirty = true;
        return true;
    }
    if (float_part_at(&m->launcher_win, row, col) != FP_BODY) {
        return false;
    }
    int16_t brow = clamp_i16(row - (m->launcher_win.y + 1));
    int16_t bcol = clamp_i16(col - m->launcher_win.x);
    uint8_t btn = (uint8_t)(b & 0xff);
    struct bm_launcher_outcome out = bm_launcher_mouse(m->launcher, btn, brow, bcol, release);
    handle_launcher_outcome(m, &out);
    m->dirty = true;
    return true;
}

void mux_launcher_draw(struct mux *m, struct comp_want *want) {
    if (!mux_launcher_open(m)) {
        return;
    }
    if (m->assumed) {
        mux_go_alt(m);
    }
    struct float_win *f = &m->launcher_win;
    int w = 68;
    int h = 16;
    desired_launcher_size(m, &w, &h);
    float_fit(f, w, h, m->arows, m->tcols);
    if (f->w < 12 || f->h < 4) {
        return;
    }
    int body_rows = f->h > 1 ? f->h - 1 : 1;
    struct bm_launcher_frame fr = bm_launcher_render(m->launcher, clamp_u16(body_rows), clamp_u16(f->w));
    bool focused = m->pn.keys == PANEL_LAUNCHER;
    float_draw_title(f, m->comp, fr.title ? fr.title : "Launch Agent", focused);
    if (fr.title_right && fr.title_right[0] && f->w > 34) {
        size_t rlen = strlen(fr.title_right);
        int max_r = f->w - 24;
        if ((int)rlen <= max_r) {
            int pad = f->mgr && f->w >= 12 ? 10 : 4;
            int rx = f->x + f->w - pad - (int)rlen;
            if (rx > f->x + 18) {
                comp_text(m->comp, f->y, rx, (int)rlen, fr.title_right, rlen, float_title_style(focused));
            }
        }
    }
    for (int r = 0; r < body_rows; r++) {
        comp_fill(m->comp, f->y + 1 + r, f->x, f->w, &ST_BOX);
    }
    for (size_t i = 0; i < fr.span_count; i++) {
        const struct bm_launcher_span *sp = &fr.spans[i];
        int r = (int)sp->row;
        if (!sp->text || !sp->len || r < 0 || r >= body_rows) {
            continue;
        }
        const struct comp_style *st = launcher_style(sp->role);
        comp_fill(m->comp, f->y + 1 + r, f->x, f->w, st);
        comp_text(m->comp, f->y + 1 + r, f->x, f->w, sp->text, sp->len, st);
    }
    if (f->h > 1 && f->w > 1) {
        comp_put(m->comp, f->y + f->h - 1, f->x + f->w - 1, 0x25e2, &ST_BOX_DIM);
    }
    if (focused) {
        want->cursor_visible = false;
    } else if (float_part_at(f, want->cursor_row, want->cursor_col) != FP_NONE) {
        want->cursor_visible = false;
    }
}
