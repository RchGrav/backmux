/* console/mux_draw.c - drawing a frame: panes, split lines, name bars,
 * framed floating windows, then chat, help and the bar over them. */
#include "mux.h"
#include "mux_fx.h"
#include "mux_agent_color.h"
#include "mux_links.h"
#include "mux_approval.h"
#include "mux_field.h"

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

/* The split lines: every cell of the screen that no part covers
 * (mux_band.c). Each line cell's glyph comes from which of its neighbors
 * are lines, so every junction draws itself. */
static void draw_separators(struct mux *m) {
    int R = m->arows, C = m->tcols;
    if (C < 3 || R < 3) return;
    unsigned char *line = malloc((size_t)R * (size_t)C);
    if (!line) return;
    memset(line, 1, (size_t)R * (size_t)C);
#define LN(r, c) line[(size_t)(r) * (size_t)C + (size_t)(c)]
    for (int i = 0; i < m->nparts; i++) {
        const struct mux_part *pt = &m->part[i];
        if (m->dry && !pt->pane) continue;
        for (int r = pt->r0; r < pt->r1 && r < R; r++)
            for (int c = pt->c0; c < pt->c1 && c < C; c++) LN(r, c) = 0;
    }
    /* Draw only the perimeter of gaps between panes. */
    if (m->edges.count || m->dry) {
        for (int r = 0; r < R; r++)
            for (int c = 0; c < C; c++)
                if (LN(r, c) && (!r || LN(r - 1, c)) && (r + 1 == R || LN(r + 1, c)) &&
                    (!c || LN(r, c - 1)) && (c + 1 == C || LN(r, c + 1))) LN(r, c) = 2;
        for (int i = 0; i < R * C; i++) if (line[i] == 2) line[i] = 0;
    }
    static const uint32_t glyph[16] = {
        /* u d l r */
        0x2502, 0x2500, 0x2500, 0x2500, 0x2502, 0x250c, 0x2510, 0x252c,
        0x2502, 0x2514, 0x2518, 0x2534, 0x2502, 0x251c, 0x2524, 0x253c,
    };
    const struct pane *f = m->active;
    for (int r = 0; r < R; r++)
        for (int c = 0; c < C; c++) {
            if (!LN(r, c)) continue;
            unsigned mask = (r > 0 && LN(r - 1, c) ? 8u : 0) | (r + 1 < R && LN(r + 1, c) ? 4u : 0) |
                            (c > 0 && LN(r, c - 1) ? 2u : 0) | (c + 1 < C && LN(r, c + 1) ? 1u : 0);
            bool near = f && f->visible && r >= f->row - 1 && r <= f->row + f->rows && c >= f->col - 1 &&
                        c <= f->col + f->cols;
            uint32_t g = glyph[mask];
            if (r == 0 && mux_info_on(m) && (mask & 4u)) g = 0x252c; /* ┬: the line meets the name bars */
            comp_put(m->comp, r, c, g, near ? &ST_SEP_FOCUS : &ST_SEP);
        }
#undef LN
    free(line);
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
        snprintf(line, sizeof(line), " %-9s %-*s %-10s", at, w - 26 > 4 ? w - 26 : 4, p->name,
                 p->agent[0] ? p->agent : p->program);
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

/* A pane's name bar: its letter and flags at the left, its name boxed in the
 * middle (click it, or the prefix then n, to type a new one over it), and at
 * the right what it runs and its load. An agent harness's name is in its
 * color, on the focused pane in its selected style (mux_agent_color.h). The
 * line is green beside the focused pane, as the split lines are. */
static void draw_name_bar(struct mux *m, struct pane *p, struct comp_want *want) {
    bool focus = p == m->active;
    int row = p->brow, col = p->col, w = p->cols;
    if (row < 0 || row >= m->arows || w < 4) return;
    const struct comp_style *line = focus ? &ST_SEP_FOCUS : &ST_NB_LINE;
    for (int c = col; c < col + w; c++) comp_put(m->comp, row, c, 0x2500, line);
    bool asking = m->prompt == PROMPT_END && m->prompt_pane == p; /* "End NAME? y/n" */
    bool editing = m->prompt != PROMPT_NONE && !asking && m->prompt_pane == p;
    /* the box: ┤ name ├, centered; asked to end, the question in its place,
     * which shows however narrow the pane is */
    char shown[2 * ALIAS_MAX_LEN + 16];
    snprintf(shown, sizeof(shown), "%s", editing ? m->in : p->name);
    bool other = !editing && !asking && p->machine[0]; /* name@machine, the machine in its color */
    if (other) mux_links_label(p->name, p->machine, shown, sizeof(shown));
    if (asking) {
        snprintf(shown, sizeof(shown), "End %s? y/n", p->name);
        if (mux_text_cols(shown) + 4 > w - 2) snprintf(shown, sizeof(shown), "End? y/n");
    }
    int nl = mux_text_cols(shown), bw = nl + 4;
    if (editing && bw < 14) bw = 14; /* room to type */
    if (bw > w - 2) bw = w - 2;
    char at[BACKMUX_LABEL_MAX], chip[BACKMUX_LABEL_MAX + 2], flags[4][40];
    int nf = 0;
    mux_position_label(m, p, at);
    snprintf(chip, sizeof(chip), " %s ", at);
    if (editing) snprintf(flags[nf++], 40, " %s ", m->prompt == PROMPT_SAVE ? "Save as" : "Rename");
    if (mux_pane_locked(p)) snprintf(flags[nf++], 40, " LOCKED ");
    if (m->zoom && p == m->active) snprintf(flags[nf++], 40, " ZOOM ");
    if (focus && !mux_bar_on(m)) {
        const char *mode = m->mode == MODE_NAV ? "NAVIGATE" : m->mode == MODE_MOVE ? "MOVE" : NULL;
        if (mode && nf < 4) snprintf(flags[nf++], 40, " %s ", mode);
        int unread = m->chat && !chat_visible(m->chat) ? chat_unread(m->chat) : 0;
        if (unread && nf < 4) snprintf(flags[nf++], 40, " chat %d ", unread);
    }
    bool notice = focus && m->now < m->notice_until;
    int need = mux_text_cols(chip) + 1 + (notice ? mux_text_cols(m->notice) + 2 : 0);
    for (int i = 0; i < nf; i++) need += mux_text_cols(flags[i]) + 1;
    int bx = col + (w - bw) / 2;
    /* A notice that does not fit left of the box moves the box right for
     * the seconds it shows, as far as the box and the x still fit; in a
     * pane narrower still, the box and the right end give way to it, and
     * then the label. Not while the box asks or is typed in. */
    if (notice && col + 2 + need > bx) {
        int most = col + w - 6 - bw;
        if (most > bx) bx = col + 2 + need < most ? col + 2 + need : most;
    }
    bool give_way = notice && !asking && !editing && col + 2 + need > bx;
    /* First-start hint: shown only when no notice is up and only if it fits
     * alongside the pane's [|]/[-], chip, flags, name box, and right-end
     * state/stats (never triggers give_way or hides pane names or flags). */
    char hint_buf[64] = "";
    bool show_hint = false;
    int win = mux_slot_window(mux_base_slot(m, p));
    bool has_hv = mux_info_on(m) && marks_window(m, p) && mux_window_hv_matters(m, win);
    if (!notice && focus && m->first_run_hint && !asking && !editing) {
        char key[16];
        mux_key_label(m->prefix, key);
        snprintf(hint_buf, sizeof(hint_buf), "%s /: agents and setup", key);
        int hint_need = need + (has_hv ? 6 : 0) + mux_text_cols(hint_buf) + 2;
        if (col + 2 + hint_need + bw + 18 <= col + w) {
            show_hint = true;
            if (col + 2 + hint_need > bx) bx = col + 2 + hint_need;
        }
    }
    p->box_col = bx;
    p->box_w = give_way ? 0 : bw; /* 0: nothing there to click */
    const struct comp_style *nst = asking    ? &ST_NOTE
                                   : editing ? (m->in_fresh ? &ST_NB_FRESH : &ST_NB_EDIT)
                                   : focus   ? &ST_NB_NAME_F
                                             : &ST_NB_NAME;
    if (!give_way) {
        comp_put(m->comp, row, bx, 0x2524, line); /* ┤ */
        comp_fill(m->comp, row, bx + 1, bw - 2, editing ? &ST_NB_EDIT : nst);
        /* typing: a text field, its cursor allowed the cell before ├ */
        if (editing) mux_field_draw(m, want, row, bx + 2, bw - 3, shown, m->in_cur, nst);
        else if (other) {
            int used = mux_put(m, row, bx + 2, bw - 4, p->name, nst);
            struct comp_style ms = mux_links_style(p->machine);
            mux_put(m, row, bx + 2 + used, bw - 4 - used, shown + strlen(p->name), &ms);
        } else mux_put(m, row, bx + 2, bw - 4, shown, nst);
        comp_put(m->comp, row, bx + bw - 1, 0x251c, line); /* ├ */
    }
    /* left: its window's [|] (V) or [-] (H) when Info is on, it is the
     * window's first pane on screen, and a click on it changes the screen
     * (mux_window_hv_matters), then its label
     * ("1A" - the same in every view, the label swap and every command
     * take), then what is true of it
     * now, then a notice. The [|] or [-] gives way to a notice that would
     * not fit beside it, for the seconds the notice shows: a notice cut
     * short says nothing. */
    int lx = col + 1, lend = give_way ? col + w - 1 : bx - 1;
    p->mark_col = -1;
    if (has_hv && lx + 11 < lend && !(notice && lx + 6 + need > lend)) {
        p->mark_col = lx + 1;
        lx += mux_put(m, row, lx, lend - lx, m->wide[win] ? " [-] " : " [|] ", &ST_NB_STAT); /* on the line, not boxed as the label is */
        lx++; /* a piece of the line between: the control is not part of the label */
    }
    if (lx + 4 < lend && !(give_way && lx + need > lend)) {
        lx += mux_put(m, row, lx, lend - lx, chip, &ST_NB_LETTER);
        lx++;
    }
    for (int i = 0; i < nf; i++) {
        int fl = mux_text_cols(flags[i]);
        if (lx + fl >= lend) break;
        lx += mux_put(m, row, lx, lend - lx, flags[i], &ST_NB_FLAG);
        lx++;
    }
    if (notice && lx + 4 < lend) { /* a notice: in the name bar's blank space */
        int room = lend - lx - 2, nw = mux_text_cols(m->notice);
        lx += mux_put(m, row, lx, lend - lx, " ", &ST_NOTE);
        lx += mux_put(m, row, lx, nw > room ? room - 1 : room, m->notice, &ST_NOTE);
        if (nw > room) lx += mux_put(m, row, lx, 1, "\xe2\x80\xa6", &ST_NOTE); /* cut, and shown to be */
        mux_put(m, row, lx, lend - lx, " ", &ST_NOTE);
    } else if (show_hint && lx + 4 < lend) {
        int room = lend - lx - 2, nw = mux_text_cols(hint_buf);
        if (nw <= room) {
            lx += mux_put(m, row, lx, lend - lx, " ", &ST_NOTE);
            lx += mux_put(m, row, lx, nw, hint_buf, &ST_NOTE);
            mux_put(m, row, lx, lend - lx, " ", &ST_NOTE);
        }
    }
    p->close_col = -1;
    if (give_way) return;
    /* right end: an x that ends its process (mux_end.c), when it has one;
     * then what it runs, its CPU and memory - the least needed go first */
    int rstart = bx + bw + 1, rend = col + w - 1;
    if (p->id[0] && rend - 3 > rstart) {
        p->close_col = rend - 2;
        mux_put(m, row, rend - 3, 3, " \u00d7 ", asking ? &ST_NOTE : &ST_NB_STAT);
        rend -= 3;
    }
    /* another machine's process whose stream is down: that, in place of
     * what it runs and its load */
    if (p->machine[0] && mux_links_reconnecting(m, p->id)) {
        static const char state[] = " RECONNECTING ";
        int tl = mux_text_cols(state);
        mux_put(m, row, rend - tl < rstart ? rstart : rend - tl, rend - rstart, state, &ST_NB_FLAG);
        return;
    }
    char cpu[16] = "", mem[16] = "";
    if (p->cpu_pct >= 0) snprintf(cpu, sizeof(cpu), "%d%%", p->cpu_pct);
    if (p->rss) mux_human_bytes(p->rss, mem, sizeof(mem));
    const char *what = p->agent[0] ? p->agent : p->program;
    for (int drop = 0; drop <= 3; drop++) {
        char text[96] = "";
        size_t k = 0;
        bool has_what = what[0] && drop < 3, has_cpu = cpu[0] && drop < 2, has_mem = mem[0] && drop < 1;
        if (!has_what && !has_cpu && !has_mem) break;
        k += (size_t)snprintf(text + k, sizeof(text) - k, " ");
        if (has_what) k += (size_t)snprintf(text + k, sizeof(text) - k, "%s", what);
        if (has_cpu) k += (size_t)snprintf(text + k, sizeof(text) - k, "%s%s", has_what ? "  " : "", cpu);
        if (has_mem) k += (size_t)snprintf(text + k, sizeof(text) - k, "%s%s", has_what || has_cpu ? "  " : "", mem);
        snprintf(text + k, sizeof(text) - k, " ");
        int tl = mux_text_cols(text);
        if (rend - tl < rstart) continue;
        int tx = rend - tl;
        int wl = has_what ? mux_text_cols(what) : 0;
        mux_put(m, row, tx, tl, text, &ST_NB_STAT);
        if (has_what && p->agent[0] && focus) { /* " what ": the text after it starts with a space */
            struct comp_style chip = mux_agent_style(p->agent, true);
            mux_put(m, row, tx, wl + 2, text, &chip);
        } else if (has_what && p->agent[0]) {
            struct comp_style agent_st = {0, mux_agent_color(p->agent), -1};
            mux_put(m, row, tx + 1, wl, what, &agent_st);
        }
        break;
    }
}

/* The parts of the screen that no pane has (an empty window), each saying
 * so in its middle. */
static void draw_empty(struct mux *m) {
    static const char text[] = "No panes here";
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
    if (!m->dry && (mux_play_blit(m, p) || mux_scroll_blit(m, p))) return;
    if (backmux_screen_snapshot(p->scr, &snap) == 0) {
        mux_copy_highlight(m, p, &snap);
        comp_blit(m->comp, &snap, p->row, p->col, p->rows, p->cols);
        backmux_snapshot_free(&snap);
    }
}

/* The panes in view, their split lines and name bars, into the frame;
 * want gets the active pane's cursor and modes. What a slide moves. */
void mux_compose_panes(struct mux *m, struct comp_want *want) {
    comp_begin(m->comp, NULL);
    struct pane *f = m->active && m->active->visible ? m->active : NULL;
    bool full = m->zoom && f != NULL;
    /* the panes in view, each once */
    struct pane *vis[MUX_VIEW_CELLS];
    int n = 0;
    for (int c = 0; c < m->nparts; c++) {
        struct pane *p = m->part[c].pane;
        bool seen = false;
        for (int k = 0; k < n; k++) seen = seen || vis[k] == p;
        if (p && !seen) vis[n++] = p;
    }
    /* The active pane crosses above the other panes and their name bars. */
    bool front = m->edges.count && m->edges.kind == LAYOUT_MOVE && f && !m->dry;
    for (int k = 0; k < n; k++)
        if (!front || vis[k] != f) draw_content(m, vis[k]);
    if (!full && (!m->dry || n)) draw_separators(m);
    if (n > 0 && !full && !m->dry) draw_empty(m);
    if (n == 0 && m->arows > 2 && !m->dry) { /* nothing in this part of the grid */
        static const char empty[] = "No panes here. Ctrl-Space r opens the Record Manager.";
        int el = mux_text_cols(empty);
        mux_put(m, m->arows / 2, el < m->tcols ? (m->tcols - el) / 2 : 0, m->tcols, empty, &ST_NB_STAT);
        /* a notice has no name bar to show in here: under that line */
        int nl = mux_text_cols(m->notice);
        if (m->now < m->notice_until && m->arows > 3)
            mux_put(m, m->arows / 2 + 1, nl < m->tcols ? (m->tcols - nl) / 2 : 0, m->tcols, m->notice, &ST_BAD);
    }
    memset(want, 0, sizeof(*want));
    struct backmux_screen_modes modes = {0};
    if (f) backmux_screen_modes(f->scr, &modes);
    want->app_cursor_keys = modes.app_cursor_keys;
    want->app_keypad = modes.app_keypad;
    want->bracketed_paste = modes.bracketed_paste;
    /* clicks and drags come here (click to move between panes, chat's
     * window dragged); plain movement only when the focused program asked
     * for it, which it then gets, or while the terminal panel's magnifier is
     * out, which goes away when the pointer leaves it */
    want->mouse = modes.mouse == BACKMUX_MOUSE_MOVE || mux_panels_want_motion(m) ? BACKMUX_MOUSE_MOVE : BACKMUX_MOUSE_DRAG;
    want->cursor_visible = false;
    if (f) {
        if (mux_play_on(m, f)) {
            mux_play_cursor(m, f, want);
        } else if (!mux_scroll_on(m, f)) {
            struct backmux_snapshot snap;
            if (backmux_screen_snapshot(f->scr, &snap) == 0) {
                want->cursor_row = f->row + snap.cursor_row;
                want->cursor_col = f->col + snap.cursor_col;
                want->cursor_visible = snap.modes.cursor_visible;
                backmux_snapshot_free(&snap);
            }
            want->cursor_style = backmux_screen_cursor_style(f->scr);
        }
        want->title = backmux_screen_title(f->scr);
    }
    /* name bars: every pane's while Info is on; else only a pane with
     * something to show right now (swap's places, a name being typed, a
     * notice with no bar to say it in) */
    bool info = mux_info_on(m);
    for (int k = 0; k < n; k++) {
        struct pane *p = vis[k];
        bool needed = (m->prompt != PROMPT_NONE && m->prompt_pane == p) ||
                      (p == f && m->now < m->notice_until && !mux_bar_on(m));
        if (front && p == f) continue;
        if (info || needed) draw_name_bar(m, p, want);
    }
    if (front) {
        /* Keep a visible boundary where the active pane covers another. */
        int top = info ? f->brow : f->row, bottom = f->row + f->rows;
        int left = f->col - 1, right = f->col + f->cols;
        for (int r = top; r < bottom; r++) {
            if (left >= 0) comp_put(m->comp, r, left, 0x2502, &ST_SEP_FOCUS);
            if (right < m->tcols) comp_put(m->comp, r, right, 0x2502, &ST_SEP_FOCUS);
        }
        if (bottom < m->arows)
            for (int c = left + 1; c < right; c++) comp_put(m->comp, bottom, c, 0x2500, &ST_SEP_FOCUS);
        draw_content(m, f);
        if (info || (m->prompt != PROMPT_NONE && m->prompt_pane == f) ||
            (m->now < m->notice_until && !mux_bar_on(m))) draw_name_bar(m, f, want);
    }
}

/* The bar along the bottom, with a new chat name's cursor in it, or a
 * notice when no pane is on screen to say it in. */
static void draw_bar_line(struct mux *m, struct comp_want *want) {
    if (mux_bar_on(m)) {
        mux_draw_bar(m);
        for (int i = 0; m->prompt == PROMPT_CHAT && i < m->nhits; i++) /* a new chat name: its cursor */
            if (m->hits[i].act == BA_CHAT)
                mux_field_draw(m, want, m->trows - 1, m->hits[i].x0 + 1, m->hits[i].x1 - m->hits[i].x0 - 1, m->in, m->in_cur,
                               m->in_fresh ? &ST_NB_FRESH : &ST_NB_EDIT);
    } else if (!(m->active && m->active->visible) && m->now < m->notice_until)
        mux_put(m, m->trows - 1, 0, m->tcols, m->notice, &ST_BAD); /* no pane to say it in */
}

/* Over the panes: chat and the map panels, the one pressed last on top;
 * the pane list or the Record Manager, which are up alone; the keys, the
 * bar; then the frame goes out. The attach effect is the terminal coming
 * on: it plays over the panes and the bar, under what floats over them.
 * Why: chat and the panels float over the terminal, not in it. */
void mux_finish_frame(struct mux *m, struct comp_want *want) {
    mux_fx_apply_pane(m, want);
    if (m->chat) chat_set_can_quick_focus(m->chat, mux_chat_quick_keys(m));
    bool coming_on = mux_fx_attaching(m);
    if (coming_on) {
        draw_bar_line(m, want);
        mux_fx_apply_screen(m, want);
    }
    if (m->chat && !m->pn.chat_top) chat_draw(m->chat, m->comp, m->now, want);
    mux_panels_draw(m, want);
    if (m->chat && m->pn.chat_top) chat_draw(m->chat, m->comp, m->now, want);
    if (m->fl == FL_NONE) mux_pane_menu_draw(m); /* the windows panel's menu, over all of them */
    if (m->fl == FL_JUMP) {
        draw_jump(m);
        want->cursor_visible = false;
    } else if (m->fl == FL_MANAGER) {
        mux_manager_look(m);
        mux_manager_draw(m, want);
    } else if (m->fl == FL_FX) {
        mux_fx_menu_draw(m);
        want->cursor_visible = false;
    }
    if (m->help) {
        mux_draw_help(m);
        want->cursor_visible = false;
    }
    mux_approval_draw(m);
    mux_fx_osd_draw(m);
    if (!coming_on) {
        draw_bar_line(m, want);
        mux_fx_apply_screen(m, want);
    }
    char *buf = NULL;
    size_t len = 0, cap = 0;
    if (m->pointer_on) comp_pointer(m->comp, m->pointer_x, m->pointer_y);
    if (comp_flush(m->comp, want, &buf, &len, &cap) == 0 && len) (void)backmux_write_all(STDOUT_FILENO, buf, len);
    free(buf);
}

void mux_render(struct mux *m) {
    mux_advertise(m);
    if (m->fl != FL_MANAGER && m->manager) mux_manager_close(m);
    if (mux_manager_moving(m) || mux_fx_needs_frame(m)) m->dirty = true;
    if (!m->dirty) return;
    m->dirty = false;
    struct comp_want want;
    mux_depart_tick(m);
    if (mux_slide_frame(m, &want)) return; /* sliding: that drew the frame */
    mux_panes_fit(m);
    mux_compose_panes(m, &want);
    mux_finish_frame(m, &want);
}
