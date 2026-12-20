/* console/mux_changes.c - thin C adapter for the floating ACP file changes
 * window (floatwin.h). Rust owns all state, live-disk diffing, similarity
 * filtering, and directory watching via struct bm_changes (include/backmux/app.h). */
#include "mux.h"

/* Diff and UI cell roles matching crates/backmux/src/changes_inbox/ui.rs. */
static const struct comp_style ST_CHG_ADD      = {0, 157, 22};
static const struct comp_style ST_CHG_DEL      = {0, 217, 52};
static const struct comp_style ST_CHG_HUNK     = {BACKMUX_ATTR_BOLD, 117, 236};
static const struct comp_style ST_CHG_UNREAD   = {BACKMUX_ATTR_BOLD, 214, 236};
static const struct comp_style ST_CHG_TAB_ON   = {BACKMUX_ATTR_BOLD, 16, 117};
static const struct comp_style ST_CHG_TAB_OFF  = {0, 250, 238};
static const struct comp_style ST_CHG_SEL_ADD  = {BACKMUX_ATTR_BOLD, 16, 114};
static const struct comp_style ST_CHG_SEL_DEL  = {BACKMUX_ATTR_BOLD, 231, 124};
static const struct comp_style ST_CHG_STAT_ADD = {BACKMUX_ATTR_BOLD, 114, 236};
static const struct comp_style ST_CHG_STAT_DEL = {0, 203, 236};
static const struct comp_style ST_CHG_SSEL_ADD = {BACKMUX_ATTR_BOLD, 22, 150};
static const struct comp_style ST_CHG_SSEL_DEL = {BACKMUX_ATTR_BOLD, 88, 150};

static const struct comp_style *style_for_role(uint8_t role) {
    switch (role) {
    case 1:  return &ST_BOX_DIM;
    case 2:  return &ST_HEAD;
    case 3:  return &ST_SEL;
    case 4:  return &ST_CHG_TAB_ON;
    case 5:  return &ST_CHG_TAB_OFF;
    case 6:  return &ST_CHG_ADD;
    case 7:  return &ST_CHG_DEL;
    case 8:  return &ST_CHG_HUNK;
    case 9:  return &ST_CHG_UNREAD;
    case 10: return &ST_KEY;
    case 11: return &ST_CHG_SEL_ADD;
    case 12: return &ST_CHG_SEL_DEL;
    case 13: return &ST_CHG_STAT_ADD;
    case 14: return &ST_CHG_STAT_DEL;
    case 15: return &ST_CHG_SSEL_ADD;
    case 16: return &ST_CHG_SSEL_DEL;
    default: return &ST_BOX;
    }
}

static void desired_box_size(const struct mux *m, int *w_out, int *h_out) {
    int max_w = m->tcols > 4 ? m->tcols - 4 : m->tcols;
    int max_h = m->arows > 2 ? m->arows - 2 : m->arows;
    int w = (m->tcols * 86) / 100;
    int h = (m->arows * 82) / 100;
    if (w < 74) w = 74;
    if (w > 132) w = 132;
    if (w > max_w) w = max_w;
    if (w < 24) w = m->tcols;
    if (h < 16) h = 16;
    if (h > 38) h = 38;
    if (h > max_h) h = max_h;
    if (h < 6) h = m->arows > 1 ? m->arows - 1 : 1;
    *w_out = w;
    *h_out = h;
}

bool mux_changes_open(const struct mux *m) {
    return m && m->changes && m->changes_win.open && bm_changes_bar(m->changes).open;
}

static void focus_changes(struct mux *m, bool focus) {
    if (focus) {
        m->pn.keys = PANEL_AGENTS;
        m->todo_top = false;
        m->pn.chat_top = false;
        if (m->chat && chat_has_keyboard(m->chat)) chat_toggle(m->chat);
    } else if (m->pn.keys == PANEL_AGENTS) {
        m->pn.keys = PANEL_NONE;
    } else return;
    m->dirty = true;
}

static void close_window(struct mux *m) {
    focus_changes(m, false);
    float_close(&m->changes_win);
    m->dirty = true;
}

void mux_changes_hide(struct mux *m) {
    if (!m) return;
    close_window(m);
    if (m->changes) bm_changes_hide(m->changes);
}

static void open_panel_tab(struct mux *m, bool open_agents) {
    if (!m || !m->changes) return;
    for (int s = 0; s < MUX_SLOTS; s++)
        if (m->base[s]) mux_pane_identify(m, m->base[s]);
    const char *active_broker = (m->active && m->active->broker[0]) ? m->active->broker : NULL;
    m->fl = FL_NONE;
    m->help = false;
    bm_changes_toggle_tab(m->changes, active_broker, open_agents ? 1 : 0);
    if (!bm_changes_bar(m->changes).open) {
        close_window(m);
        return;
    }
    int w = 80, h = 22;
    desired_box_size(m, &w, &h);
    int x = (m->tcols - w) / 2;
    int y = (m->arows - h) / 2;
    if (x < 0) x = 0;
    if (y < 0) y = 0;
    m->changes_win.min_w = 48;
    m->changes_win.min_h = 12;
    float_open(&m->changes_win, x, y, w, h);
    float_fit(&m->changes_win, w, h, m->arows, m->tcols);
    focus_changes(m, true);
}

void mux_changes_toggle(struct mux *m) {
    open_panel_tab(m, false);
}

void mux_agents_toggle(struct mux *m) {
    open_panel_tab(m, true);
}

static void launch_editor_pane(struct mux *m, const struct bm_changes_outcome *out) {
    if (!out->argv || !out->argv[0]) return;
    if (mux_pane_total(m) >= MUX_MAX_PANES) {
        mux_notice(m, MUX_PANES_FULL);
        return;
    }
    size_t argc = 0;
    while (out->argv[argc]) argc++;
    char **args = calloc(argc + 8, sizeof(*args));
    if (!args) return;
    size_t n = 0;
    args[n++] = "-dt";
    args[n++] = "--rm";
    if (m->store->kind == STORE_SYSTEM_MANAGED) args[n++] = "--system";
    if (out->name && backmux_valid_alias(out->name)) {
        args[n++] = "--name";
        args[n++] = (char *)out->name;
    }
    args[n++] = "--";
    for (size_t i = 0; i < argc; i++) args[n++] = (char *)out->argv[i];
    args[n] = NULL;

    char err[200] = "", id[ID_STR_LEN + 8] = "";
    int rc = mux_run_self_in((out->cwd && out->cwd[0]) ? out->cwd : NULL, args, err, sizeof(err), id, sizeof(id));
    if (rc != 0 || !id[0]) {
        /* Retry without --name in case the alias is already taken by an open editor pane. */
        n = 0;
        args[n++] = "-dt";
        args[n++] = "--rm";
        if (m->store->kind == STORE_SYSTEM_MANAGED) args[n++] = "--system";
        args[n++] = "--";
        for (size_t i = 0; i < argc; i++) args[n++] = (char *)out->argv[i];
        args[n] = NULL;
        rc = mux_run_self_in((out->cwd && out->cwd[0]) ? out->cwd : NULL, args, err, sizeof(err), id, sizeof(id));
    }
    free(args);
    if (rc != 0 || !id[0]) {
        mux_notice(m, "Cannot open pane: %s", err[0] ? err : "launch failed");
        return;
    }
    const char *label = (out->name && out->name[0]) ? out->name : "agent";
    struct pane *np = mux_open_id(m, id, label);
    if (!np) return;
    if (argc >= 2 && out->argv[1] && !strcmp(out->argv[1], "interface")) {
        np->interface = true;
    }
    if (mux_take_place(m, np, NULL) != 0) {
        mux_pane_free(np);
        return;
    }
    mux_pane_identify(m, np);
}

static void apply_outcome(struct mux *m, struct bm_changes_outcome out) {
    if (out.kind == BM_CHANGES_CLOSE) {
        mux_changes_hide(m);
    } else if (out.kind == BM_CHANGES_NOTICE) {
        if (out.notice && out.notice[0]) mux_notice(m, "%s", out.notice);
        m->dirty = true;
    } else if (out.kind == BM_CHANGES_EDIT) {
        close_window(m);
        launch_editor_pane(m, &out);
        m->dirty = true;
    } else if (out.kind == BM_CHANGES_REDRAW) {
        m->dirty = true;
    }
}

void mux_changes_key(struct mux *m, const unsigned char *k, size_t n) {
    if (!mux_changes_open(m)) return;
    if (n == 1 && k[0] == 0x10) { /* Ctrl-P: pin/unpin */
        bool pinned = bm_float_toggle_pin(m->floats, BM_FLOAT_AGENTS);
        mux_notice(m, pinned ? "Pinned" : "Unpinned");
        m->dirty = true;
        return;
    }
    int body_rows = m->changes_win.h > 1 ? m->changes_win.h - 1 : 1;
    struct bm_changes_outcome out = bm_changes_key(m->changes, k, n, body_rows, backmux_console_home());
    apply_outcome(m, out);
}

bool mux_changes_mouse(struct mux *m, int b, int row, int col, bool release) {
    if (m->fl != FL_NONE || !mux_changes_open(m)) return false;
    if (m->changes_win.grab == FW_NONE &&
        (m->pn.held != PANEL_NONE || (m->chat && chat_dragging(m->chat)) ||
         (mux_selecting(m) && (release || (b & 32))))) return false;
    /* Let bottom-bar clicks pass through unless dragging the window. */
    if (m->changes_win.grab == FW_NONE && mux_bar_on(m) && row == m->trows - 1) return false;

    if (!release && (b & 99) == 0)
        focus_changes(m, float_part_at(&m->changes_win, row, col) != FP_NONE);

    enum float_event fe = float_pointer(&m->changes_win, b, row, col, release, m->arows, m->tcols);
    if (fe == FE_CLOSED) {
        mux_changes_hide(m);
        return true;
    }
    if (fe == FE_SHELVED) {
        focus_changes(m, false);
        m->dirty = true;
        return true;
    }
    if (fe == FE_PINNED) {
        mux_notice(m, float_is_pinned(&m->changes_win) ? "Pinned" : "Unpinned");
        m->dirty = true;
        return true;
    }
    if (fe == FE_TOOK) {
        m->dirty = true;
        return true;
    }
    if (float_part_at(&m->changes_win, row, col) != FP_BODY) return false;
    int body_rows = m->changes_win.h > 1 ? m->changes_win.h - 1 : 1;
    int brow = row - (m->changes_win.y + 1);
    int bcol = col - m->changes_win.x;
    struct bm_changes_outcome out =
        bm_changes_mouse(m->changes, b, brow, bcol, release, body_rows, backmux_console_home());
    apply_outcome(m, out);
    return true;
}

void mux_changes_draw(struct mux *m, struct comp_want *want) {
    if (!mux_changes_open(m)) return;
    if (m->assumed) mux_go_alt(m);
    int w = 80, h = 22;
    desired_box_size(m, &w, &h);
    float_fit(&m->changes_win, w, h, m->arows, m->tcols);
    const struct float_win *f = &m->changes_win;
    int body_rows = f->h > 1 ? f->h - 1 : 1;
    struct bm_changes_frame frame = bm_changes_render(m->changes, body_rows, f->w);

    bool focused = m->pn.keys == PANEL_AGENTS;
    float_draw_title(f, m->comp, frame.title ? frame.title : "Agents", focused);
    for (int r = 0; r < body_rows; r++) {
        comp_fill(m->comp, f->y + 1 + r, f->x, f->w, &ST_BOX);
    }

    int cur_row = -1, col_off = 0;
    for (size_t i = 0; i < frame.span_count; i++) {
        const struct bm_changes_span *sp = &frame.spans[i];
        int r = (int)sp->row;
        if (r < 0 || r >= body_rows) continue;
        if (r != cur_row) {
            cur_row = r;
            col_off = 0;
        }
        if (col_off >= f->w || !sp->text || sp->len == 0) continue;
        const struct comp_style *st = style_for_role(sp->role);
        if ((sp->role == 3 || sp->role == 6 || sp->role == 7 || sp->role == 11 || sp->role == 12) && col_off == 0) {
            /* Highlight full row background on selected or diff +/- lines. */
            comp_fill(m->comp, f->y + 1 + r, f->x, f->w, st);
        }
        int put = comp_text(m->comp, f->y + 1 + r, f->x + col_off, f->w - col_off, sp->text, sp->len, st);
        col_off += put;
    }
    if (f->h > 1 && f->w > 1)
        comp_put(m->comp, f->y + f->h - 1, f->x + f->w - 1, 0x25e2, &ST_BOX_DIM);
    if (focused || float_part_at(f, want->cursor_row, want->cursor_col) != FP_NONE)
        want->cursor_visible = false;
}
