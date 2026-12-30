/* console/mux_viewport.c - C adapter for FluiTTY 1.0 RC2 §5 lower-left viewport
 * pinning, cropped wide-glyph guard, transient scrollbar drag, Hermite zoom
 * animation + KeepResolution/FitApplication policies, and §6 authoritative
 * pane_v2 broker SizeCommitted/SizeState framing. */
#include "mux.h"
#include "compose_internal.h"
#include "motion.h"
#include "backmux/app.h"

#define MUX_PAN_BAR_MS 1500

static const struct comp_style ST_BACKING = {0, -1, -1};
static const struct comp_style ST_SCROLL_TRACK = {0, 240, -1};
static const struct comp_style ST_SCROLL_THUMB = {BACKMUX_ATTR_BOLD, 250, -1};

static void feed_vt_chunk(struct mux *m, struct pane *p, const char *buf, size_t len) {
    if (!len) return;
    if (m) {
        mux_scroll_feed(m, p, buf, len);
        backmux_screen_discard_output(p->scr);
        (void)backmux_screen_take_bells(p->scr);
        mux_pane_take_clipboard(m, p);
    } else {
        mux_scroll_feed(NULL, p, buf, len);
        backmux_screen_discard_output(p->scr);
    }
}

static bool apply_size_frame(struct mux *m, struct pane *p, bool first_frame) {
    const unsigned char *b = p->rx_size_buf;
    uint16_t rows = console_load_be16(b);
    uint16_t cols = console_load_be16(b + 2);
    uint32_t epoch = console_load_be32(b + 4);
    uint32_t rev = console_load_be32(b + 8);
    uint8_t flags = b[12];
    bool ctrl = (flags & 1) != 0;
    bool fixed = (flags & 2) != 0;
    bool was_ctrl = p->size_controller;
    bool completed_inflight = (p->proposed_rows != 0 || p->proposed_cols != 0) &&
                              (p->proposed_epoch != epoch ||
                               (p->proposed_rows == rows && p->proposed_cols == cols));
    bool changed = p->committed_rows != rows || p->committed_cols != cols ||
                   p->size_epoch != epoch || p->size_controller != ctrl || p->size_fixed != fixed;
    p->committed_rows = rows;
    p->committed_cols = cols;
    p->size_epoch = epoch;
    p->size_rev = rev;
    p->size_controller = ctrl;
    p->size_fixed = fixed;
    if (completed_inflight) {
        p->proposed_rows = 0;
        p->proposed_cols = 0;
    }
    int r0 = 0, c0 = 0;
    backmux_screen_size(p->scr, &r0, &c0);
    if (rows > 0 && cols > 0 && (r0 != (int)rows || c0 != (int)cols)) {
        backmux_screen_resize(p->scr, (int)rows, (int)cols);
        changed = true;
    }
    if (p->cols > 0 && p->rows > 0) {
        struct bm_viewport_map vp = bm_viewport_compute(cols, rows, (uint16_t)p->cols, (uint16_t)p->rows,
                                                        p->pan_right, p->pan_up);
        p->pan_right = vp.src_x;
        p->pan_up = vp.max_y - vp.src_y;
    }
    if (m && ctrl && !fixed && p->visible && p->rows > 0 && p->cols > 0 &&
        (first_frame || !was_ctrl || completed_inflight) &&
        (p->committed_rows != (uint16_t)p->rows || p->committed_cols != (uint16_t)p->cols)) {
        mux_pane_fit_in(m, p, p->rows, p->cols);
    }
    if (changed && m) m->dirty = true;
    return changed;
}

bool mux_pane_ingest(struct mux *m, struct pane *p, const char *buf, size_t len) {
    if (!len) return false;
    bool first_frame = false;
    if (!p->pane_v2_decided) {
        p->pane_v2_decided = true;
        p->pane_v2 = ((unsigned char)buf[0] == CONSOLE_OUTPUT_SIZE);
        first_frame = p->pane_v2;
    }
    if (!p->pane_v2) {
        feed_vt_chunk(m, p, buf, len);
        return false;
    }
    bool size_changed = false;
    while (len > 0) {
        if (p->rx_rem == 0) {
            size_t need = CONSOLE_FRAME_HEADER_LEN - p->rx_hdr_used;
            size_t take = len < need ? len : need;
            memcpy(p->rx_hdr + p->rx_hdr_used, buf, take);
            p->rx_hdr_used += (uint8_t)take;
            buf += take;
            len -= take;
            if (p->rx_hdr_used < CONSOLE_FRAME_HEADER_LEN) break;
            p->rx_hdr_used = 0;
            unsigned char ftype = p->rx_hdr[0];
            uint16_t flen = console_load_be16(p->rx_hdr + 1);
            p->rx_rem = flen;
            p->rx_is_size = (ftype == CONSOLE_OUTPUT_SIZE && flen == CONSOLE_SIZE_PAYLOAD_LEN);
            p->rx_size_used = 0;
            if (flen == 0) continue;
        }
        size_t take = len < p->rx_rem ? len : p->rx_rem;
        if (p->rx_is_size) {
            memcpy(p->rx_size_buf + p->rx_size_used, buf, take);
            p->rx_size_used += (uint8_t)take;
            if (p->rx_size_used == CONSOLE_SIZE_PAYLOAD_LEN) {
                size_changed |= apply_size_frame(m, p, first_frame);
                first_frame = false;
            }
        } else {
            feed_vt_chunk(m, p, buf, take);
        }
        buf += take;
        len -= take;
        p->rx_rem -= (uint16_t)take;
    }
    return size_changed;
}

void mux_pane_elect_fit(struct mux *m, struct pane *p) {
    if (!p || p->rfd < 0 || p->ended) return;
    p->pan_right = p->pan_up = 0;
    p->proposed_rows = p->proposed_cols = 0;
    if (p->pane_v2) {
        (void)mux_pane_frame(p, CONSOLE_FRAME_SET_FIT, NULL, 0);
        p->size_controller = true;
        p->size_fixed = false;
    }
    if (p->visible && p->rows > 0 && p->cols > 0) mux_pane_fit_in(m, p, p->rows, p->cols);
    if (m) m->dirty = true;
}

void mux_pane_fit_in(struct mux *m, struct pane *p, int rows, int cols) {
    if (!p || p->rfd < 0 || p->ended) return;
    if (rows < 1) rows = 1;
    if (cols < 1) cols = 1;
    if (m) {
        /* §6.1 / V08: temporary history or replay view suspends proposals. */
        if (mux_play_on(m, p) || mux_scroll_on(m, p)) return;
        const char *zmp = bm_zoom_motion_pane_id(m->zoom_motion);
        if (bm_zoom_motion_active(m->zoom_motion) && zmp[0] && !strcmp(zmp, p->id)) return;
        if (mux_is_zoomed(m) && !strcmp(bm_zoom_pane_id(m->zoom_peek), p->id) &&
            bm_zoom_motion_policy(m->zoom_motion) == BM_ZOOM_KEEP_RESOLUTION)
            return;
    }
    if (!p->pane_v2_decided) return;
    if (!p->pane_v2) {
        int r0 = 0, c0 = 0;
        backmux_screen_size(p->scr, &r0, &c0);
        if (r0 == rows && c0 == cols) return;
        backmux_screen_resize(p->scr, rows, cols);
        unsigned char payload[4];
        console_store_be16(payload, (uint16_t)rows);
        console_store_be16(payload + 2, (uint16_t)cols);
        (void)mux_pane_frame(p, CONSOLE_FRAME_RESIZE, payload, sizeof(payload));
        return;
    }
    if (!p->size_controller || p->size_fixed) return;
    if (p->committed_rows == (uint16_t)rows && p->committed_cols == (uint16_t)cols) return;
    if (p->proposed_rows == (uint16_t)rows && p->proposed_cols == (uint16_t)cols &&
        p->proposed_epoch == p->size_epoch)
        return;
    p->size_req_id++;
    p->proposed_rows = (uint16_t)rows;
    p->proposed_cols = (uint16_t)cols;
    p->proposed_epoch = p->size_epoch;
    unsigned char payload[12];
    console_store_be16(payload, (uint16_t)rows);
    console_store_be16(payload + 2, (uint16_t)cols);
    console_store_be32(payload + 4, p->size_epoch);
    console_store_be32(payload + 8, p->size_req_id);
    (void)mux_pane_frame(p, CONSOLE_FRAME_RESIZE, payload, sizeof(payload));
}

void mux_viewport_blit(struct mux *m, struct pane *p, const struct backmux_snapshot *snap) {
    if (!m || !m->comp || !p || !snap || !snap->cells || p->rows <= 0 || p->cols <= 0) return;
    int c_rows = 0, c_cols = 0;
    comp_size(m->comp, &c_rows, &c_cols);
    struct backmux_cell *frame = comp_frame_cells(m->comp);
    if (!frame || c_rows <= 0 || c_cols <= 0) return;

    struct bm_viewport_map vp = bm_viewport_compute(snap->cols, snap->rows, (uint16_t)p->cols, (uint16_t)p->rows,
                                                    p->pan_right, p->pan_up);
    /* Fill slack above (0..dst_y) and right (dst_x + visible_cols .. p->cols) with workspace backing. */
    struct compositor *comp = m->comp;
    for (int r = 0; r < (int)vp.dst_y; r++) comp_fill(comp, p->row + r, p->col, p->cols, &ST_BACKING);
    if ((int)vp.visible_cols < p->cols) {
        int pad_w = p->cols - (int)vp.visible_cols;
        for (int r = (int)vp.dst_y; r < p->rows; r++)
            comp_fill(comp, p->row + r, p->col + (int)vp.visible_cols, pad_w, &ST_BACKING);
    }
    bool reuse = comp->reuse && !comp->transient && comp->view_count < 72 &&
                 p->rows == snap->rows && p->cols == snap->cols;
    uint64_t base = 0;
    const struct backmux_row_damage *delta = backmux_screen_delta(p->scr, &base);
    uint64_t prev = reuse ? comp->sources[comp->view_count].generation : 0;
    if (!reuse) {
        int lo = p->col < 0 ? 0 : p->col;
        int hi = p->col + p->cols < c_cols ? p->col + p->cols : c_cols;
        for (int r = 0; r < p->rows && hi > lo; r++) {
            int fr = p->row + r;
            if (fr < 0 || fr >= c_rows) continue;
            size_t offset = (size_t)fr * c_cols + lo;
            memset(comp->roles + offset, 0, hi - lo);
            memset(comp->chrome + offset, comp->overlay, (hi - lo) * sizeof(bool));
        }
        /* Only earlier paint commands can be covered by a full viewport
         * blit. Reconcile those indices without scanning the cleared rows. */
        if (!comp->overlay && comp->protection_slots) {
            for (size_t k = 0; k < comp->paint.count; ++k) {
                size_t i = comp->paint.indices[k];
                int y = i / c_cols, x = i % c_cols;
                if (x >= lo && x < hi && y >= p->row && y < p->row + p->rows)
                    comp_protection_change(comp, i);
                if (!comp->protection_slots) break;
            }
        }
    }
    for (int r = 0; r < (int)vp.visible_rows; r++) {
        int fr = p->row + (int)vp.dst_y + r;
        int sr = (int)vp.src_y + r;
        if (fr < 0 || fr >= c_rows || sr < 0 || sr >= snap->rows) continue;
        int offset = p->col + vp.dst_x;
        int left = offset < 0 ? 0 : offset, right = offset + vp.visible_cols;
        if (right > c_cols) right = c_cols;
        if (reuse && (prev == backmux_screen_pub_gen(p->scr) || (delta && prev == base))) {
            struct backmux_row_damage d = comp->exposed[fr];
            if (prev != backmux_screen_pub_gen(p->scr) && delta && delta[sr].end) {
                int x = offset + delta[sr].first;
                if (!d.end || x < d.first) d.first = x;
                if (offset + delta[sr].end > d.end) d.end = offset + delta[sr].end;
            }
            if (!d.end) continue;
            if (left < d.first - 1) left = d.first - 1;
            if (right > d.end + 1) right = d.end + 1;
        }
        if (left >= right) continue;
        struct backmux_cell *dst = frame + (size_t)fr * c_cols;
        const struct backmux_cell *src = snap->cells + (size_t)sr * snap->cols + vp.src_x + (left - offset);
        memcpy(dst + left, src, (right - left) * sizeof(*dst));
        for (int x = left; x < right; x++)
            if (!dst[x].ch && dst[x].width) dst[x].ch = ' ';
        if (dst[left].width == 0 && (left == 0 || left == offset)) {
            dst[left].ch = ' '; dst[left].marks = 0; dst[left].width = 1;
        }
        if (dst[right-1].width == 2 && (right == c_cols || right == offset + vp.visible_cols)) {
            dst[right-1].ch = ' '; dst[right-1].marks = 0; dst[right-1].width = 1;
        }
    }

    if (!m->dry && (m->now < p->pan_bar_until || p->pan_drag_v || p->pan_drag_h)) {
        bool v_over = snap->rows > p->rows && p->cols >= 2;
        bool h_over = snap->cols > p->cols && p->rows >= 2;
        if (v_over) {
            struct bm_scrollbar_thumb vt = bm_viewport_scrollbar((uint16_t)p->rows, vp.visible_rows, snap->rows, vp.src_y);
            if (vt.visible) {
                int sc_col = p->col + p->cols - 1;
                for (int r = 0; r < p->rows; r++) {
                    bool on = r >= (int)vt.offset && r < (int)(vt.offset + vt.thumb);
                    comp_put(m->comp, p->row + r, sc_col, on ? 0x2503 : 0x2502, on ? &ST_SCROLL_THUMB : &ST_SCROLL_TRACK);
                }
            }
        }
        if (h_over) {
            uint16_t h_track = (uint16_t)(p->cols - (v_over ? 1 : 0));
            struct bm_scrollbar_thumb ht = bm_viewport_scrollbar(h_track, vp.visible_cols, snap->cols, vp.src_x);
            if (ht.visible) {
                int sc_row = p->row + p->rows - 1;
                for (int c = 0; c < (int)h_track; c++) {
                    bool on = c >= (int)ht.offset && c < (int)(ht.offset + ht.thumb);
                    comp_put(m->comp, sc_row, p->col + c, on ? 0x2501 : 0x2500, on ? &ST_SCROLL_THUMB : &ST_SCROLL_TRACK);
                }
            }
        }
    }
}

void mux_viewport_cursor(const struct pane *f, const struct backmux_snapshot *snap, struct comp_want *want) {
    struct bm_viewport_map vp = bm_viewport_compute(snap->cols, snap->rows, (uint16_t)f->cols, (uint16_t)f->rows,
                                                    f->pan_right, f->pan_up);
    uint16_t pc = 0, pr = 0;
    if (bm_viewport_source_to_pane(vp, snap->cursor_col, snap->cursor_row, &pc, &pr)) {
        want->cursor_row = f->row + (int)pr;
        want->cursor_col = f->col + (int)pc;
        want->cursor_visible = snap->modes.cursor_visible;
    } else {
        want->cursor_visible = false;
    }
}

bool mux_viewport_mouse(struct mux *m, struct pane *p, int b, int row, int col, bool release, bool changed_focus, const struct bm_pick *pick) {
    bool motion = (b & 32) != 0, wheel = (b & 64) != 0;
    int button = b & 3;
    bool press = !motion && !release && !wheel;
    int srows = 0, scols = 0;
    backmux_screen_size(p->scr, &srows, &scols);
    struct bm_viewport_map vp = bm_viewport_compute((uint16_t)scols, (uint16_t)srows,
                                                    (uint16_t)p->cols, (uint16_t)p->rows,
                                                    p->pan_right, p->pan_up);
    int pcol = col - p->col, prow = row - p->row;
    bool bar_shown = m->now < p->pan_bar_until || p->pan_drag_v || p->pan_drag_h;

    if (p->pan_drag_v || p->pan_drag_h) {
        if (p->pan_drag_v && srows > p->rows) {
            struct bm_scrollbar_thumb vt = bm_viewport_scrollbar((uint16_t)p->rows, vp.visible_rows, (uint16_t)srows, vp.src_y);
            uint16_t orig = 0;
            if (vt.visible && bm_viewport_scrollbar_drag((uint16_t)p->rows, vp.visible_rows, (uint16_t)srows,
                                                         prow - (int)vt.thumb / 2, &orig))
                p->pan_up = vp.max_y - (orig < vp.max_y ? orig : vp.max_y);
        }
        if (p->pan_drag_h && scols > p->cols) {
            uint16_t h_track = (uint16_t)(p->cols - (srows > p->rows ? 1 : 0));
            struct bm_scrollbar_thumb ht = bm_viewport_scrollbar(h_track, vp.visible_cols, (uint16_t)scols, vp.src_x);
            uint16_t orig = 0;
            if (ht.visible && bm_viewport_scrollbar_drag(h_track, vp.visible_cols, (uint16_t)scols,
                                                         pcol - (int)ht.thumb / 2, &orig))
                p->pan_right = orig < vp.max_x ? orig : vp.max_x;
        }
        p->pan_bar_until = m->now + MUX_PAN_BAR_MS;
        if (release || button == 3) p->pan_drag_v = p->pan_drag_h = false;
        m->dirty = true;
        return true;
    }

    if (press && button == 0 && bar_shown) {
        if (srows > p->rows && p->cols >= 2 && pcol == p->cols - 1) {
            p->pan_drag_v = true;
            return mux_viewport_mouse(m, p, b | 32, row, col, false, false, pick);
        }
        if (scols > p->cols && p->rows >= 2 && prow == p->rows - 1) {
            p->pan_drag_h = true;
            return mux_viewport_mouse(m, p, b | 32, row, col, false, false, pick);
        }
    }

    uint16_t src_col = 0, src_row = 0;
    bool hit = bm_viewport_pane_to_mouse(vp, pcol, prow, &src_col, &src_row);
    if (pick && pick->source) {
        hit = pick->row >= 0 && pick->col >= 0 && pick->row < srows && pick->col < scols;
        if (hit) {
            src_row = (uint16_t)pick->row;
            src_col = (uint16_t)pick->col;
        }
    }
    /* Blank padding above and right has no application coordinate (§5 / V05). */
    if (!hit && !m->copying.pane) return true;

    if (press && !wheel && !motion && button == 0 && (b & 16) && !mux_scroll_on(m, p) &&
        hit && mux_open_link(m, p, (int)src_row, (int)src_col)) {
        m->link_click = true;
        return true;
    }

    struct backmux_screen_modes modes;
    backmux_screen_modes(p->scr, &modes);
    bool scrolled = mux_scroll_on(m, p);
    if (changed_focus && scrolled && mux_scroll_mouse(m, b, row, col, release)) return true;
    bool selecting = m->copying.pane == p;
    bool lock_wheel = mux_pane_locked(p) && !(b & 4) && !scrolled && !selecting;
    /* §5: Pan within an overflowing live grid first on wheel before history scrollback. */
    if (wheel && !scrolled && !selecting && modes.mouse == BACKMUX_MOUSE_NONE && srows > p->rows && !(b & 4)) {
        int next = (int)p->pan_up + (button == 0 ? 3 : -3);
        if (next < 0) next = 0;
        if (next > (int)vp.max_y) next = (int)vp.max_y;
        if ((uint16_t)next != p->pan_up) {
            p->pan_up = (uint16_t)next;
            p->pan_bar_until = m->now + MUX_PAN_BAR_MS;
            m->dirty = true;
            return true;
        }
    }
    if (wheel && !lock_wheel && (modes.mouse == BACKMUX_MOUSE_NONE || (b & 4) || scrolled || selecting) &&
        mux_scroll_wheel(m, p, button == 0))
        return true;
    if (!scrolled && (modes.mouse == BACKMUX_MOUSE_NONE || (b & 12)) && mux_copy_mouse(m, p, b, row, col, release))
        return true;
    if (changed_focus || !hit || scrolled || modes.mouse == BACKMUX_MOUSE_NONE) return true;
    if (motion && modes.mouse == BACKMUX_MOUSE_CLICK) return true;
    if (motion && modes.mouse == BACKMUX_MOUSE_DRAG && button == 3) return true;

    enum backmux_mouse_event ev = wheel ? (button == 0 ? BACKMUX_MOUSE_WHEEL_UP : BACKMUX_MOUSE_WHEEL_DOWN)
                               : motion ? BACKMUX_MOUSE_MOTION : release ? BACKMUX_MOUSE_RELEASE : BACKMUX_MOUSE_PRESS;
    int mods = ((b & 4) ? BACKMUX_MOD_SHIFT : 0) | ((b & 8) ? BACKMUX_MOD_ALT : 0) | ((b & 16) ? BACKMUX_MOD_CTRL : 0);
    backmux_screen_discard_output(p->scr);
    backmux_screen_mouse_event(p->scr, ev, button == 3 ? 0 : button + 1, (int)src_row, (int)src_col, mods);
    char enc[64];
    size_t k = backmux_screen_take_output(p->scr, enc, sizeof(enc));
    if (k) {
        mux_pane_send(p, enc, k);
        if (press && pick && pick->source)
            bm_display_program_grab(m->presenter, button, pick);
    }
    return true;
}

void mux_zoom_motion_start(struct mux *m, struct pane *p, struct bm_zoom_rect from, struct bm_zoom_rect to) {
    if (!m || !m->zoom_motion || !p || !p->id[0]) return;
    if (mux_sliding(m)) mux_slide_stop(m);
    double dur = 0.0;
    if (g_slide && mux_pane_total(m) > 1 && m->tcols >= 20 && m->arows >= 6) {
        int dx = to.c0 - from.c0;
        int dy = to.r0 - from.r0;
        if (!dx && !dy) {
            dx = to.c1 - from.c1;
            dy = to.r1 - from.r1;
        }
        dur = fmax(1.0, motion_travel_ms(dx, dy, m->trows, true));
    }
    bm_zoom_motion_begin(m->zoom_motion, p->id, from, to, m->now, dur);
    m->dirty = true;
}

bool mux_zoom_frame(struct mux *m, struct comp_want *want) {
    if (!m || !m->zoom_motion || !bm_zoom_motion_active(m->zoom_motion)) return false;
    struct bm_zoom_rect zr;
    if (!bm_zoom_motion_sample(m->zoom_motion, m->now, &zr)) {
        /* Just settled at target pose: emit final fit proposal if FitApplication. */
        mux_panes_fit(m);
        return false;
    }
    const char *zid = bm_zoom_motion_pane_id(m->zoom_motion);
    struct pane *zp = NULL;
    for (int i = 0; i < MUX_SLOTS && !zp; i++)
        if (m->base[i] && zid[0] && !strcmp(m->base[i]->id, zid)) zp = m->base[i];
    if (!zp || !zp->visible || mux_base_slot(m, zp) < 0) {
        bm_zoom_motion_cancel(m->zoom_motion);
        return false;
    }

    /* Render underlying non-zoomed split panes LIVE (no snapshot freeze, V06). */
    struct saved_pane_geom {
        bool visible;
        int row, col, rows, cols, brow, box_col, box_w, mark_col, close_col;
    } saved_geom[MUX_SLOTS];
    struct pane *saved_cell[MUX_VIEW_CELLS];
    struct mux_part saved_part[MUX_VIEW_CELLS];
    struct mux_divider saved_div[MUX_VIEW_CELLS];
    int saved_nparts = m->nparts, saved_ndiv = m->ndiv;
    memcpy(saved_cell, m->cell, sizeof(saved_cell));
    memcpy(saved_part, m->part, sizeof(saved_part));
    memcpy(saved_div, m->div, sizeof(saved_div));
    for (int i = 0; i < MUX_SLOTS; i++) {
        const struct pane *p = m->base[i];
        if (p) saved_geom[i] = (struct saved_pane_geom){
            p->visible, p->row, p->col, p->rows, p->cols, p->brow,
            p->box_col, p->box_w, p->mark_col, p->close_col};
    }

    m->dry = true;
    for (int i = 0; i < MUX_SLOTS; i++) if (m->base[i]) m->base[i]->visible = false;
    mux_base_cells(m, m->cell);
    mux_band_lay_out(m, m->arows, m->tcols);
    mux_place_parts(m);
    mux_compose_panes(m, want);
    m->dry = false;

    m->nparts = saved_nparts;
    m->ndiv = saved_ndiv;
    memcpy(m->cell, saved_cell, sizeof(saved_cell));
    memcpy(m->part, saved_part, sizeof(saved_part));
    memcpy(m->div, saved_div, sizeof(saved_div));
    for (int i = 0; i < MUX_SLOTS; i++) {
        struct pane *p = m->base[i];
        if (!p) continue;
        p->visible = saved_geom[i].visible;
        p->row = saved_geom[i].row;
        p->col = saved_geom[i].col;
        p->rows = saved_geom[i].rows;
        p->cols = saved_geom[i].cols;
        p->brow = saved_geom[i].brow;
        p->box_col = saved_geom[i].box_col;
        p->box_w = saved_geom[i].box_w;
        p->mark_col = saved_geom[i].mark_col;
        p->close_col = saved_geom[i].close_col;
    }

    mux_draw_zoom_part(m, zp, zr, want);
    want->cursor_visible = false;
    mux_finish_frame(m, want);
    m->dirty = true;
    return true;
}

int mux_viewport_control(struct mux *m, const char *cmd, char *why, size_t cap) {
    struct pane *p = m->active;
    if (!strcmp(cmd, "zoom,keep")) {
        bm_zoom_motion_set_policy(m->zoom_motion, BM_ZOOM_KEEP_RESOLUTION);
        m->dirty = true;
        mux_render(m);
        return 0;
    }
    if (!strcmp(cmd, "zoom,fit")) {
        bm_zoom_motion_set_policy(m->zoom_motion, BM_ZOOM_FIT_APPLICATION);
        m->dirty = true;
        mux_render(m);
        return 0;
    }
    if (!p) {
        snprintf(why, cap, "No active pane.");
        return -1;
    }
    int dx = 0, dy = 0;
    char extra = 0;
    if (sscanf(cmd, "pan,%9d,%9d%c", &dx, &dy, &extra) == 2) {
        int sr = 0, sc = 0;
        backmux_screen_size(p->scr, &sr, &sc);
        struct bm_viewport_map vp = bm_viewport_compute((uint16_t)sc, (uint16_t)sr,
                                                        (uint16_t)p->cols, (uint16_t)p->rows,
                                                        p->pan_right, p->pan_up);
        int nr = (int)p->pan_right + dx, nu = (int)p->pan_up + dy;
        p->pan_right = (uint16_t)(nr < 0 ? 0 : nr > (int)vp.max_x ? (int)vp.max_x : nr);
        p->pan_up = (uint16_t)(nu < 0 ? 0 : nu > (int)vp.max_y ? (int)vp.max_y : nu);
        p->pan_bar_until = m->now + MUX_PAN_BAR_MS;
        m->dirty = true;
        mux_render(m);
        return 0;
    }
    if (!strcmp(cmd, "corner") || !strcmp(cmd, "reset")) {
        p->pan_right = p->pan_up = 0;
        p->pan_bar_until = 0;
        m->dirty = true;
        mux_render(m);
        return 0;
    }
    if (!strcmp(cmd, "reveal")) {
        uint64_t rid;
        const struct backmux_snapshot *snap = backmux_screen_view(p->scr, &rid);
        if (snap) {
            bm_viewport_reveal_cursor(snap->cols, snap->rows, (uint16_t)p->cols, (uint16_t)p->rows,
                                      (uint16_t)snap->cursor_col, (uint16_t)snap->cursor_row,
                                      &p->pan_right, &p->pan_up);
        }
        m->dirty = true;
        mux_render(m);
        return 0;
    }
    if (!strcmp(cmd, "fit")) {
        mux_pane_elect_fit(m, p);
        mux_render(m);
        return 0;
    }
    snprintf(why, cap, "Unknown viewport action.");
    return -1;
}

int64_t mux_viewport_due(const struct mux *m) {
    int64_t best = -1;
    for (int i = 0; i < MUX_SLOTS; i++) {
        const struct pane *p = m->base[i];
        if (!p || !p->visible || p->pan_bar_until <= 0) continue;
        int64_t d = p->pan_bar_until > m->now ? p->pan_bar_until - m->now : 0;
        if (best < 0 || d < best) best = d;
    }
    return best;
}
