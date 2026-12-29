/* console/mux_draw.c - drawing a frame: panes, split lines, name bars,
 * framed floating windows, then chat, help and the bar over them. */
#include "mux.h"
#include "backmux/app.h"
#include "mux_fx.h"
#include "mux_agent_color.h"
#include "mux_links.h"
#include "mux_approval.h"
#include "mux_field.h"
#include "mux_share.h"

int mux_put(struct mux *m, int row, int col, int max, const char *text, const struct comp_style *st) {
    return max > 0 ? comp_text(m->comp, row, col, max, text, strlen(text), st) : 0;
}

/* Display columns of UTF-8 text (every character here is one column). */
int mux_text_cols(const char *s) {
    int n = 0;
    for (; *s; s++) n += ((unsigned char)*s & 0xc0) != 0x80;
    return n;
}

/* A floating window: a filled panel in a rounded frame, its title set into
 * the top edge and a hint into the bottom one. */
void mux_draw_frame(struct mux *m, int y, int x, int h, int w, const char *title, const char *hint) {
    for (int r = y; r < y + h; r++) comp_fill(m->comp, r, x, w, &ST_BOX);
    for (int c = x + 1; c < x + w - 1; c++) {
        comp_put(m->comp, y, c, 0x2500, &ST_FRAME);
        comp_put(m->comp, y + h - 1, c, 0x2500, &ST_FRAME);
    }
    for (int r = y + 1; r < y + h - 1; r++) {
        comp_put(m->comp, r, x, 0x2502, &ST_FRAME);
        comp_put(m->comp, r, x + w - 1, 0x2502, &ST_FRAME);
    }
    comp_put(m->comp, y, x, 0x256d, &ST_FRAME);
    comp_put(m->comp, y, x + w - 1, 0x256e, &ST_FRAME);
    comp_put(m->comp, y + h - 1, x, 0x2570, &ST_FRAME);
    comp_put(m->comp, y + h - 1, x + w - 1, 0x256f, &ST_FRAME);
    if (title && *title) {
        int used = mux_put(m, y, x + 2, w - 4, " ", &ST_FRAME_TITLE);
        used += mux_put(m, y, x + 2 + used, w - 4 - used, title, &ST_FRAME_TITLE);
        mux_put(m, y, x + 2 + used, w - 4 - used, " ", &ST_FRAME_TITLE);
    }
    if (hint && *hint) {
        int hl = mux_text_cols(hint) + 2;
        if (hl < w - 4) {
            int hx = x + w - 2 - hl;
            mux_put(m, y + h - 1, hx, hl, " ", &ST_BOX_DIM);
            mux_put(m, y + h - 1, hx + 1, hl - 1, hint, &ST_BOX_DIM);
            mux_put(m, y + h - 1, hx + hl - 1, 1, " ", &ST_BOX_DIM);
        }
    }
}

/* Shared edges take the heavier weight. Resolve the complete junction
 * before drawing any labels, including the first row of name bars. */
static void draw_separators(struct mux *m, const struct mux_part *parts, int count) {
    int rows = m->arows, cols = m->tcols;
    if (rows < 1 || cols < 1) return;
    struct backmux_lines *grid = &m->borders;
    uint8_t *cells = grid->cell;
    if (grid->w != cols || grid->h != rows) {
        cells = realloc(grid->cell, (size_t)rows * cols);
        if (!cells) {
            grid->w = grid->h = 0;
            return;
        }
    }
    backmux_lines_init(grid, cells, cols, rows);
    for (int i = 0; i < count; i++) {
        const struct mux_part *p = &parts[i];
        if ((m->dry && !p->pane) || p->r1 <= p->r0 || p->c1 <= p->c0) continue;
        int weight = p->pane && p->pane == m->active ? BACKMUX_LINE_HEAVY : BACKMUX_LINE_LIGHT;
        int top = p->r0 - 1;
        bool field = (m->prompt == PROMPT_RENAME || m->prompt == PROMPT_SAVE) && m->prompt_pane == p->pane;
        if (!p->r0 && (mux_info_on(m) || field)) top = 0;
        backmux_lines_rect(grid, p->c0 - 1, top, p->c1 - p->c0 + 2, p->r1 - top + 1, weight);
    }
    for (int y = 0; y < rows; y++)
        for (int x = 0; x < cols; x++)
            if (cells[(size_t)y * cols + x])
                comp_put(m->comp, y, x, backmux_lines_piece(grid, x, y), &ST_SEP);
}

/* A key as a person reads it: NUL is Ctrl-Space, a control byte Ctrl-X, a
 * printable byte itself. */
void mux_key_label(unsigned char k, char out[16]) {
    if (k == 0) snprintf(out, 16, "Ctrl-Space");
    else if (k < 0x20) snprintf(out, 16, "Ctrl-%c", k | 0x40);
    else snprintf(out, 16, "%c", k);
}

/* Jump: the panes of this terminal by name, with their labels (and their
 * zone, for a pane in another zone). */
static void draw_jump(struct mux *m) {
    int rows = mux_pane_total(m);
    int w = 52 < m->tcols - 4 ? 52 : m->tcols - 4, h = rows + 4 < m->arows - 2 ? rows + 4 : m->arows - 2;
    if (w < 16 || h < 5) return;
    int x = (m->tcols - w) / 2, y = (m->arows - h) / 2, k = 0;
    mux_draw_frame(m, y, x, h, w, "Go to pane", "Up/Down  Enter  Esc");
    for (int r = 0; r < MUX_SLOTS && k < h - 4; r++) { /* in the reading order of addresses */
        const struct pane *p = m->base[mux_rank_slot(r)];
        if (!p) continue;
        const struct comp_style *st = k == m->pick_sel ? &ST_SEL : &ST_BOX;
        char line[ALIAS_MAX_LEN + 128], at[16];
        mux_pane_where(m, p, at, sizeof(at));
        char harness[AGENT_NAME_MAX];
        bm_agent_display_name(mux_pane_harness(p), BM_SHORT_HARNESS_NAME, harness, sizeof(harness));
        snprintf(line, sizeof(line), " %-9s %-*s %-10s", at, w - 26 > 4 ? w - 26 : 4, p->name,
                 *harness ? harness : p->program);
        comp_fill(m->comp, y + 2 + k, x + 1, w - 2, st);
        mux_put(m, y + 2 + k, x + 1, w - 2, line, st);
        k++;
    }
}

/* Bytes as a person reads them: 512K, 3.1G. */
void mux_human_bytes(uint64_t b, char *out, size_t n) {
    if (b >= (uint64_t)10 << 30) snprintf(out, n, "%lluG", (unsigned long long)(b >> 30));
    else if (b >= (uint64_t)1 << 30) snprintf(out, n, "%.1fG", (double)b / (double)(1u << 30));
    else if (b >= (uint64_t)1 << 20) snprintf(out, n, "%lluM", (unsigned long long)(b >> 20));
    else snprintf(out, n, "%lluK", (unsigned long long)(b >> 10));
}

/* Whether p's name bar carries its window's [|] or [-]: of the panes on
 * screen from that window (as the view shows them), the one whose name bar
 * is highest, then leftmost. */
static bool marks_window(const struct mux *m, const struct pane *p) {
    int w = mux_slot_window(mux_base_slot(m, p));
    for (int c = 0; c < mux_view_w(m) * mux_view_h(m); c++) {
        const struct pane *q = m->cell[c];
        if (!q || q == p || !q->visible || mux_slot_window(mux_base_slot(m, q)) != w) continue;
        if (q->brow < p->brow || (q->brow == p->brow && q->col < p->col)) return false;
    }
    return true;
}

/* Borders are already joined. Only draw the labels and controls here. */
static void draw_name_bar(struct mux *m, struct pane *p, struct comp_want *want, bool separate) {
    bool focus = p == m->active;
    int row = p->brow, col = p->col, w = p->cols;
    if (row < 0 || row >= m->arows || w < 4) return;
    const struct comp_style *line = &ST_SEP;
    bool editing = (m->prompt == PROMPT_RENAME || m->prompt == PROMPT_SAVE) && m->prompt_pane == p;
    char shown[2 * ALIAS_MAX_LEN + 16];
    snprintf(shown, sizeof(shown), "%s", editing ? m->in : p->name);
    bool other = !editing && p->machine[0];
    if (other) mux_links_label(p->name, p->machine, shown, sizeof(shown));
    int nl = mux_text_cols(shown), bw = nl + 4;
    if (editing && bw < 14) bw = 14; /* room to type */
    if (bw > w - 2) bw = w - 2;
    char at[BACKMUX_LABEL_MAX], chip[BACKMUX_LABEL_MAX + 2], flags[4][40];
    int nf = 0;
    mux_position_label(m, p, at);
    snprintf(chip, sizeof(chip), " %s ", at);
    if (editing) {
        const char *verb = m->prompt == PROMPT_SAVE ? "Save as" : "Rename";
        if (p->view_name[0]) verb = m->prompt == PROMPT_SAVE ? "Save view as" : "Rename view";
        snprintf(flags[nf++], 40, " %s ", verb);
    }
    if (mux_pane_locked(p)) snprintf(flags[nf++], 40, " LOCKED ");
    if (p->queued_msgs > 0 && nf < 4) snprintf(flags[nf++], 40, " MSG +%d ", p->queued_msgs);
    if (mux_is_zoomed(m) && p == m->active) snprintf(flags[nf++], 40, " ZOOM ");
    if (focus && !mux_bar_on(m)) {
        const char *mode = m->mode == MODE_NAV ? "NAVIGATE" : m->mode == MODE_MOVE ? "MOVE" : NULL;
        if (mode && nf < 4) snprintf(flags[nf++], 40, " %s ", mode);
        int unread = m->chat && !chat_visible(m->chat) ? chat_unread(m->chat) : 0;
        if (unread && nf < 4) snprintf(flags[nf++], 40, " chat %d ", unread);
    }
    int bx = col + (w - bw) / 2;
    if (p->id[0] && w >= 14 && bx + bw > col + w - 5) {
        bw = w - 10;
        bx = col + 5;
    }
    int win = mux_slot_window(mux_base_slot(m, p));
    bool has_hv = mux_info_on(m) && marks_window(m, p) && mux_window_hv_matters(m, win);
    p->box_col = bx;
    p->box_w = bw;
    struct comp_style title = {focus ? BACKMUX_ATTR_BOLD : 0, mux_agent_color(mux_pane_harness(p)), -1};
    const struct comp_style *nst = editing ? (m->in_fresh ? &ST_NB_FRESH : &ST_NB_EDIT) : &title;
    if (bw >= 4) {
        /* A label below the active pane can meet a heavy arm on only one side. */
        bool left = separate ? focus : backmux_lines_arm(&m->borders, bx, row, BACKMUX_LINE_LEFT) == BACKMUX_LINE_HEAVY;
        bool right = separate ? focus : backmux_lines_arm(&m->borders, bx + bw - 1, row, BACKMUX_LINE_RIGHT) == BACKMUX_LINE_HEAVY;
        comp_put(m->comp, row, bx, left ? 0x2525 : 0x2524, line);
        comp_fill(m->comp, row, bx + 1, bw - 2, editing ? &ST_NB_EDIT : nst);
        /* typing: a text field, its cursor allowed the cell before ├ */
        if (editing) mux_field_draw(m, want, row, bx + 2, bw - 3, shown, m->in_cur, nst);
        else mux_put(m, row, bx + 2, bw - 4, shown, nst);
        comp_put(m->comp, row, bx + bw - 1, right ? 0x251d : 0x251c, line);
    }
    int lx = col + 1, lend = bx - 1;
    p->mark_col = -1;
    if (has_hv && lx + 11 + (editing ? mux_text_cols(flags[0]) + 1 : 0) < lend) {
        p->mark_col = lx + 1;
        lx += mux_put(m, row, lx, lend - lx, m->wide[win] ? " [-] " : " [|] ", &ST_NB_STAT); /* on the line, not boxed as the label is */
        lx++; /* a piece of the line between: the control is not part of the label */
    }
    if (lx + 4 < lend) {
        lx += mux_put(m, row, lx, lend - lx, chip, &ST_NB_LETTER);
        lx++;
    }
    for (int i = 0; i < nf; i++) {
        int fl = mux_text_cols(flags[i]);
        if (lx + fl >= lend) break;
        lx += mux_put(m, row, lx, lend - lx, flags[i], &ST_NB_FLAG);
        lx++;
    }
    p->close_col = -1;
    int rstart = bx + bw + 1, rend = col + w - 1;
    if (mux_info_on(m) && p->id[0] && rend - 3 >= rstart) {
        p->close_col = rend - 2;
        mux_put(m, row, rend - 3, 3, "[x]", &ST_NB_STAT);
        rend -= 3;
    }
    if (p->machine[0] && mux_links_reconnecting(m, p->id)) {
        static const char state[] = " RECONNECTING · INPUT DROPPED ";
        int tl = mux_text_cols(state);
        mux_put(m, row, rend - tl < rstart ? rstart : rend - tl, rend - rstart, state, &ST_NB_FLAG);
        return;
    }
}

/* The parts of the screen that no pane has (an empty window), each saying
 * so in its middle. */
static void draw_empty(struct mux *m) {
    static const char text[] = "No processes here";
    int tl = mux_text_cols(text);
    for (int i = 0; i < m->nparts; i++) {
        const struct mux_part *pt = &m->part[i];
        int r1 = pt->r1 > m->arows ? m->arows : pt->r1, c1 = pt->c1 > m->tcols ? m->tcols : pt->c1, w = c1 - pt->c0;
        if (pt->pane || r1 <= pt->r0 || w < 1) continue;
        mux_put(m, pt->r0 + (r1 - pt->r0) / 2, pt->c0 + (tl < w ? (w - tl) / 2 : 0), w, text, &ST_NB_STAT);
    }
}

static void draw_content(struct mux *m, struct pane *p) {
    struct backmux_snapshot snap;
    /* this pane shows its recording, or its scrollback (dry: its screen, since those follow the pane's real size) */
    if (!m->dry && (mux_play_blit(m, p) || mux_scroll_blit(m, p) || mux_copy_blit(m, p))) return;
    if (backmux_screen_snapshot(p->scr, &snap) == 0) {
        mux_viewport_blit(m, p, &snap);
        backmux_snapshot_free(&snap);
    }
}

/* Moving boxes overlap. Paint each outline with its contents so a pane
 * behind it cannot add junctions or write a label across its border. */
static void moving_outline(struct mux *m, const struct pane *p) {
    int w = p == m->active ? BACKMUX_LINE_HEAVY : BACKMUX_LINE_LIGHT;
    int left = p->col - 1, right = p->col + p->cols;
    int top = p->row - 1, bottom = p->row + p->rows;
    uint32_t h = backmux_line_piece(0, 0, w, w), v = backmux_line_piece(w, w, 0, 0);
    for (int x = left + 1; x < right; x++) {
        comp_put(m->comp, top, x, h, &ST_SEP);
        comp_put(m->comp, bottom, x, h, &ST_SEP);
    }
    for (int y = top + 1; y < bottom; y++) {
        comp_put(m->comp, y, left, v, &ST_SEP);
        comp_put(m->comp, y, right, v, &ST_SEP);
    }
    comp_put(m->comp, top, left, backmux_line_piece(0, w, 0, w), &ST_SEP);
    comp_put(m->comp, top, right, backmux_line_piece(0, w, w, 0), &ST_SEP);
    comp_put(m->comp, bottom, left, backmux_line_piece(w, 0, 0, w), &ST_SEP);
    comp_put(m->comp, bottom, right, backmux_line_piece(w, 0, w, 0), &ST_SEP);
}

static void draw_moving(struct mux *m, struct mux_part a, struct comp_want *want) {
    struct pane *p = a.pane;
    int rows, cols;
    backmux_screen_size(p->scr, &rows, &cols);
    int row = a.r0 + (!a.r0 && mux_info_on(m) && a.r1 > 1);
    if (a.c0 + cols < 0 || a.c0 > m->tcols || row + rows < 0 || row > m->arows) return;
    struct pane saved = *p;
    p->brow = row - 1;
    p->row = row;
    p->col = a.c0;
    p->cols = cols;
    p->rows = rows;
    draw_content(m, p);
    moving_outline(m, p);
    if (mux_info_on(m)) draw_name_bar(m, p, want, true);
    *p = saved;
}

void mux_draw_zoom_part(struct mux *m, struct pane *p, struct bm_zoom_rect zr, struct comp_want *want) {
    if (!p || zr.r1 <= zr.r0 || zr.c1 <= zr.c0) return;
    struct pane saved = *p;
    p->row = zr.r0;
    p->col = zr.c0;
    p->rows = zr.r1 - zr.r0;
    p->cols = zr.c1 - zr.c0;
    p->brow = zr.r0 > 0 ? zr.r0 - 1 : 0;
    draw_content(m, p);
    moving_outline(m, p);
    if (mux_info_on(m)) draw_name_bar(m, p, want, true);
    *p = saved;
}

void mux_draw_travel(struct mux *m, struct mux_part *parts, int count, struct comp_want *want) {
    const struct backmux_snapshot *base = m->zooming > 0 ? &m->slide_from : m->zooming < 0 ? &m->slide_to : NULL;
    comp_begin(m->comp, base);
    m->dry = true;
    *want = (struct comp_want){.mouse = BACKMUX_MOUSE_DRAG};
    int front = -1;
    for (int i = 0; i < count; i++) {
        if (!parts[i].pane) continue;
        if (parts[i].pane == m->active) front = i;
        else draw_moving(m, parts[i], want);
    }
    if (front >= 0) draw_moving(m, parts[front], want);
    m->dry = false;
    want->cursor_visible = false;
    mux_finish_frame(m, want);
    m->dirty = true;
}

/* The panes in view, their split lines and name bars, into the frame;
 * want gets the active pane's cursor and modes. What a slide moves. */
void mux_compose_panes(struct mux *m, struct comp_want *want) {
    comp_begin(m->comp, NULL);
    struct pane *f = m->active && m->active->visible ? m->active : NULL;
    bool full = mux_is_zoomed(m) && f != NULL;
    /* the panes in view, each once */
    struct pane *vis[MUX_VIEW_CELLS];
    int n = 0;
    for (int c = 0; c < m->nparts; c++) {
        struct pane *p = m->part[c].pane;
        bool seen = false;
        for (int k = 0; k < n; k++) seen = seen || vis[k] == p;
        if (p && !seen) vis[n++] = p;
    }
    /* The zoomed pane moves over this background. Draw it only once. */
    struct pane *moving = m->zooming < 0 ? m->glide : NULL;
    for (int k = 0; k < n; k++)
        if (vis[k] != moving) draw_content(m, vis[k]);
    if (!m->dry || n) draw_separators(m, m->part, m->nparts);
    if (n > 0 && !full && !m->dry && !m->edges.count) draw_empty(m);
    if (n == 0 && m->arows > 2 && !m->dry && !m->edges.count) { /* nothing in this part of the grid */
        char key[16];
        mux_key_label(m->prefix, key);
        int notice_row = m->arows / 2 + 1;
        if (mux_pane_here(m) == 0) {
            static const char empty[] = "No terminals are attached here";
            char hint[160];
            snprintf(hint, sizeof(hint), "%s Enter: shell · %s r: Records · %s x: leave", key, key, key);
            int el = mux_text_cols(empty), hl = mux_text_cols(hint);
            mux_put(m, m->arows / 2, el < m->tcols ? (m->tcols - el) / 2 : 0, m->tcols, empty, &ST_NB_STAT);
            if (m->arows > 3)
                mux_put(m, m->arows / 2 + 1, hl < m->tcols ? (m->tcols - hl) / 2 : 0, m->tcols, hint, &ST_BOX_DIM);
            notice_row = m->arows / 2 + 2;
        } else {
            char empty[128];
            snprintf(empty, sizeof(empty), "No processes here. %s r opens the Record Manager.", key);
            int el = mux_text_cols(empty);
            mux_put(m, m->arows / 2, el < m->tcols ? (m->tcols - el) / 2 : 0, m->tcols, empty, &ST_NB_STAT);
        }
        int nl = mux_text_cols(m->notice);
        if (m->now < m->notice_until && notice_row < m->arows)
            mux_put(m, notice_row, nl < m->tcols ? (m->tcols - nl) / 2 : 0, m->tcols, m->notice, &ST_BAD);
    }
    memset(want, 0, sizeof(*want));
    struct backmux_screen_modes modes = {0};
    if (f) backmux_screen_modes(f->scr, &modes);
    want->app_cursor_keys = modes.app_cursor_keys;
    want->app_keypad = modes.app_keypad;
    want->bracketed_paste = modes.bracketed_paste;
    want->focus_report = true;
    /* The process and the open menu can request unpressed pointer motion. */
    want->mouse = modes.mouse == BACKMUX_MOUSE_MOVE || mux_panels_want_motion(m) ? BACKMUX_MOUSE_MOVE : BACKMUX_MOUSE_DRAG;
    want->cursor_visible = false;
    if (f) {
        if (mux_play_on(m, f)) {
            mux_play_cursor(m, f, want);
        } else if (!mux_scroll_on(m, f)) {
            struct backmux_snapshot snap;
            if (backmux_screen_snapshot(f->scr, &snap) == 0) {
                mux_viewport_cursor(f, &snap, want);
                backmux_snapshot_free(&snap);
            }
            want->cursor_style = backmux_screen_cursor_style(f->scr);
        }
        want->title = backmux_screen_title(f->scr);
    }
    bool info = mux_info_on(m);
    for (int k = 0; k < n; k++) {
        struct pane *p = vis[k];
        bool editing = m->prompt_pane == p && (m->prompt == PROMPT_RENAME || m->prompt == PROMPT_SAVE);
        if (!info && !editing) continue;
        if (p != moving) draw_name_bar(m, p, want, false);
    }
}

/* The bar along the bottom, with a new chat name's cursor in it, or a
 * notice when no pane is on screen to say it in. */
static void draw_bar_line(struct mux *m, struct comp_want *want, bool effects) {
    if (mux_bar_on(m)) {
        mux_draw_bar(m, effects);
        for (int i = 0; m->prompt == PROMPT_CHAT && i < m->nhits; i++) /* a new chat name: its cursor */
            if (m->hits[i].act == BA_CHAT)
                mux_field_draw(m, want, m->trows - 1, m->hits[i].x0 + 1, m->hits[i].x1 - m->hits[i].x0 - 1, m->in, m->in_cur,
                               m->in_fresh ? &ST_NB_FRESH : &ST_NB_EDIT);
    } else if (!(m->active && m->active->visible) && m->now < m->notice_until)
        mux_put(m, m->trows - 1, 0, m->tcols, m->notice, &ST_BAD); /* no pane to say it in */
}

static void draw_gui_chrome(struct mux *m, struct comp_want *want) {
    if (m->records_background && m->records_win.open && m->manager && m->fl == FL_NONE) {
        struct comp_want background = *want;
        mux_manager_draw(m, &background);
    }
    if (m->chat && !m->pn.chat_top) chat_draw(m->chat, m->comp, m->now, want);
    mux_panels_draw(m, want);
    if (m->fl == FL_NONE) {
        if (m->todo_top) {
            mux_changes_draw(m, want);
            mux_todo_draw(m, want);
        } else {
            mux_todo_draw(m, want);
            mux_changes_draw(m, want);
        }
        mux_web_draw(m, want);
        mux_launcher_draw(m, want);
    }
    if (m->chat && m->pn.chat_top) chat_draw(m->chat, m->comp, m->now, want);
    if (m->fl == FL_NONE) mux_pane_menu_draw(m); /* the Window Panel's menu, over all of them */
    if (m->active && m->active->visible && m->now < m->notice_until && m->fl == FL_NONE && !m->help && m->prompt == PROMPT_NONE) {
        struct pane *p = m->active;
        int width = mux_text_cols(m->notice);
        if (width > p->cols) width = p->cols;
        mux_put(m, p->row + p->rows - 1, p->col + (p->cols - width) / 2, width, m->notice, &ST_NOTE);
    }
    if (m->fl == FL_JUMP) {
        draw_jump(m);
        want->cursor_visible = false;
    } else if (m->fl == FL_MANAGER) {
        mux_manager_look(m);
        mux_manager_draw(m, want);
    } else if (m->fl == FL_WEATHER) {
        mux_weather_draw(m, want);
    } else if (m->fl == FL_FX) {
        mux_fx_menu_draw(m);
        want->cursor_visible = false;
    } else if (m->fl == FL_MENU) {
        mux_menu_draw(m);
        want->cursor_visible = false;
    } else if (m->fl == FL_BUTTONS) {
        mux_buttons_draw(m);
        want->cursor_visible = false;
    } else if (m->fl == FL_SHELF) {
        mux_shelf_draw(m);
        want->cursor_visible = false;
    }
    mux_settings_draw(m, want);
    if (!m->help) m->help_ui.latched = false;
    if (m->help) {
        mux_draw_help(m);
        if (m->help_ui.focused || m->lead) want->cursor_visible = false;
    } else if (m->lead && m->actions_popup) {
        mux_draw_actions(m);
        want->cursor_visible = false;
    }
    mux_floats_draw_shelve_anim(m);
    mux_approval_draw(m);
}

/* Give Rust the visible live panes. Effects have already painted their
 * backgrounds, and the panels and dialogs will cover the result. */
static size_t logo_panes(struct mux *m, struct bm_logo_pane *panes) {
    if (!m->fx || mux_sliding(m)) return 0;
    size_t count = 0;
    for (int i = 0; i < m->nparts; i++) {
        const struct pane *p = m->part[i].pane;
        if (!p || !p->visible || p->ended || mux_play_on(m, p) || mux_scroll_on(m, p)) continue;
        const char *id = mux_pane_harness(p);
        if (!*id) continue;
        size_t j = 0;
        while (j < count && panes[j].harness != id) j++;
        if (j == count) panes[count++] = (struct bm_logo_pane){id, p->col, p->row, p->cols, p->rows};
    }
    return count;
}

/* Over the panes: chat and the map panels, the one pressed last on top;
 * the pane list or the Record Manager, which are up alone; the keys, the
 * bar; then the frame goes out. The attach effect is the terminal coming
 * on: it plays over the panes and the bar, under what floats over them.
 * Why: chat and the panels float over the terminal, not in it. */
void mux_finish_frame(struct mux *m, struct comp_want *want) {
    int cap_mode = m->comp_cap ? bm_comp_capture_mode(m->comp_cap) : 0;
    struct bm_logo_pane logos[MUX_VIEW_CELLS];
    size_t nlogos = logo_panes(m, logos);
    bool fx_active = cap_mode == 1 && (nlogos || mux_fx_keeps_mux(m));
    if (m->chat) chat_set_can_quick_focus(m->chat, mux_chat_quick_keys(m));
    if (cap_mode == 1 && fx_active) {
        struct backmux_snapshot panes_snap = {0};
        if (comp_take_frame(m->comp, &panes_snap) == 0) {
            struct comp_want clean = *want;
            mux_copy_draw(m);
            draw_gui_chrome(m, &clean);
            draw_bar_line(m, &clean, false);
            if (m->prompt == PROMPT_END) mux_end_draw(m, &clean);
            bm_comp_capture_frame(m->comp_cap, false, m->trows, m->tcols, comp_frame_cells(m->comp),
                                  clean.cursor_row, clean.cursor_col, clean.cursor_visible, clean.cursor_style, clean.title);
            comp_begin(m->comp, &panes_snap);
            backmux_snapshot_free(&panes_snap);
        }
    }
    if (nlogos) {
        struct bm_logo_theme theme;
        memcpy(theme.fg, m->fx->term_fg, sizeof(theme.fg));
        memcpy(theme.bg, m->fx->term_bg, sizeof(theme.bg));
        int rows, cols;
        comp_size(m->comp, &rows, &cols);
        bm_watermarks_draw(m->watermarks, comp_frame_cells(m->comp), rows, cols, logos, nlogos, &theme);
    }
    mux_fx_apply_pane(m, want);
    mux_copy_draw(m);
    bool coming_on = mux_fx_attaching(m);
    if (coming_on) {
        draw_bar_line(m, want, true);
        mux_fx_apply_screen(m, want);
    }
    draw_gui_chrome(m, want);
    if (!coming_on) {
        draw_bar_line(m, want, true);
        mux_fx_apply_screen(m, want);
    }
    if (m->prompt == PROMPT_END) mux_end_draw(m, want);
    if (cap_mode == 1 && !fx_active)
        bm_comp_capture_frame(m->comp_cap, false, m->trows, m->tcols, comp_frame_cells(m->comp),
                              want->cursor_row, want->cursor_col, want->cursor_visible, want->cursor_style, want->title);
    char *buf = NULL;
    size_t len = 0, cap = 0;
    if (m->feedback) {
        struct bm_feedback_pane panes[MUX_VIEW_CELLS];
        size_t count = 0;
        for (int i = 0; i < m->nparts; i++) {
            const struct pane *p = m->part[i].pane;
            if (p && p->visible)
                panes[count++] = (struct bm_feedback_pane){p->id, p->col, p->row, p->cols, p->rows};
        }
        int rows, cols;
        comp_size(m->comp, &rows, &cols);
        bm_feedback_draw(m->feedback, comp_frame_cells(m->comp), rows, cols, m->arows,
                         panes, count, m->now, g_slide);
    }
    if (mux_fx_attaching(m) || mux_fx_exiting(m) || (m->fx && m->fx->slots[MUX_FX_PREVIEW_SLOT].fx)) {
        want->cursor_visible = false;
    }
    if (cap_mode == 2)
        bm_comp_capture_frame(m->comp_cap, true, m->trows, m->tcols, comp_frame_cells(m->comp),
                              want->cursor_row, want->cursor_col, want->cursor_visible, want->cursor_style, want->title);
    if (mux_fx_exiting(m)) {
        /* Reports would otherwise be queued as keystrokes for the caller. */
        want->mouse = BACKMUX_MOUSE_NONE;
        want->focus_report = false;
    } else if (cap_mode || mux_fx_snow(m)) {
        want->mouse = BACKMUX_MOUSE_MOVE;
    }
    if (comp_flush(m->comp, want, &buf, &len, &cap) == 0 && len) (void)backmux_write_all(STDOUT_FILENO, buf, len);
    free(buf);
}

void mux_render(struct mux *m) {
    if (!m->sync_probed && isatty(STDOUT_FILENO) && (m->resident || mux_pane_here(m) > 1)) {
        m->sync_probed = true;
        (void)backmux_write_all(STDOUT_FILENO, "\033[?2026$p", 9);
    }
    mux_advertise(m);
    if (m->fl != FL_MANAGER && !m->records_background && m->manager) mux_manager_close(m);
    if (mux_manager_moving(m) || mux_fx_needs_frame(m)) m->dirty = true;
    if (!m->dirty) return;
    m->dirty = false;
    m->output_only_dirty = false;
    m->last_render_ms = m->now;
    struct comp_want want;
    /* Only the destination layout sets program sizes. Motion clips the result. */
    mux_panes_fit(m);
    if (mux_zoom_frame(m, &want) || mux_slide_frame(m, &want)) return;
    mux_compose_panes(m, &want);
    mux_finish_frame(m, &want);
}
