/* console/mux_fx_draw.c - pane-scoped and full-screen effect compositing.
 *
 * Applies per-pane effects before overlays (skipped during view slides) and
 * full-screen attach/detach/exit effects before comp_flush. Clears any slot
 * on allocation/draw error so mux_fx_due_in never spins. */
#include "mux.h"
#include "mux_fx.h"

static bool crop_snap(const struct backmux_snapshot *src, int r0, int c0, int rows, int cols,
                      struct backmux_snapshot *dst) {
    memset(dst, 0, sizeof(*dst));
    if (!src || !src->cells || rows <= 0 || cols <= 0) return false;
    if (r0 < 0 || c0 < 0 || r0 + rows > src->rows || c0 + cols > src->cols) return false;
    size_t n = (size_t)rows * (size_t)cols;
    dst->cells = malloc(n * sizeof(*dst->cells));
    if (!dst->cells) return false;
    dst->rows = (uint16_t)rows;
    dst->cols = (uint16_t)cols;
    for (int r = 0; r < rows; r++)
        memcpy(&dst->cells[(size_t)r * (size_t)cols],
               &src->cells[(size_t)(r0 + r) * (size_t)src->cols + (size_t)c0],
               (size_t)cols * sizeof(*dst->cells));
    return true;
}

static struct pane *find_pane_by_id(const struct mux *m, const char *pane_id) {
    if (!pane_id || !pane_id[0]) return NULL;
    for (int i = 0; i < MUX_SLOTS; i++) {
        struct pane *p = m->base[i];
        if (p && !p->ended && !strcmp(p->id, pane_id)) return p->visible ? p : NULL;
    }
    return NULL;
}

bool mux_fx_capture_rect(struct mux *m, bool scoped, int r0, int c0, int rows, int cols,
                         struct backmux_snapshot *out) {
    struct comp_want want;
    struct backmux_snapshot full;
    mux_compose_panes(m, &want);
    if (!scoped && mux_bar_on(m)) mux_draw_bar(m, true);
    if (comp_take_frame(m->comp, &full) != 0) return false;
    if (!scoped) {
        *out = full;
        return true;
    }
    bool ok = crop_snap(&full, r0, c0, rows, cols, out);
    free(full.cells);
    return ok;
}

/* frame is the frame as composed before any effect of this pass drew:
 * panes do not overlap, so one copy serves every pane's effect. */
static void apply_slot(struct mux *m, struct mux_fx_slot *s, bool scoped, struct comp_want *want,
                       const struct backmux_snapshot *frame, const struct backmux_snapshot *terminal) {
    struct mux_fx *f = m->fx;
    if (!s->fx) return;
    struct backmux_snapshot sub_live = {0}, out;
    struct backmux_snapshot full_live = *frame;
    int r0 = 0, c0 = 0, rows = full_live.rows, cols = full_live.cols;
    bool world = s == f->world || s == f->scene;
    struct bm_divider lines[MUX_VIEW_CELLS];
    if (scoped) {
        if (world) {
            if (m->arows <= 0 || m->arows > rows) {
                mux_fx_slot_clear(s);
                return;
            }
            rows = full_live.rows = m->arows;
            struct bm_sky sky = f->sky;
            if (s == f->world && s->role == MUX_FX_SCENE) sky.thunder = 1;
            size_t count = 0;
            for (int i = 0; !m->zoom && i < m->ndiv && count < MUX_VIEW_CELLS; i++) {
                const struct mux_divider *d = &m->div[i];
                lines[count++] = (struct bm_divider){d->at, d->from, d->to, d->across};
            }
            fx_world(s->fx, m->borders.w == cols && m->borders.h == rows ? m->borders.cell : NULL,
                     s->role == MUX_FX_WEATHER);
            fx_set_sky(s->fx, sky, lines, count);
        } else if (s->fixed_rect) {
            r0 = s->rect_row, c0 = s->rect_col, rows = s->rect_rows, cols = s->rect_cols;
        } else {
            struct pane *p = find_pane_by_id(m, s->pane_id);
            if (!p) {
                mux_fx_slot_clear(s);
                return;
            }
            r0 = p->row, c0 = p->col, rows = p->rows, cols = p->cols;
        }
        if (!world && !crop_snap(&full_live, r0, c0, rows, cols, &sub_live)) {
            mux_fx_slot_clear(s);
            return;
        }
    }
    if (scoped && s->snap_from.cells && (s->snap_from.rows != rows || s->snap_from.cols != cols)) {
        /* The captured image can extend into an adjacent pane after a split. */
        mux_fx_slot_clear(s);
        free(sub_live.cells);
        return;
    }
    const struct backmux_snapshot *live = scoped && !world ? &sub_live : &full_live;
    fx_set_water_prefs(s->fx, f->fx_flow, f->fx_drain, f->fx_life && !terminal);
    int64_t vnow = mux_fx_virt_now(s, m->now);
    enum fx_phase before = fx_phase(s->fx);
    const struct backmux_snapshot *in = live, *under = NULL;
    if (s->role == MUX_FX_DETACH) {
        in = s->snap_from.cells ? &s->snap_from : live;
    } else if (s->role == MUX_FX_CLOSE || s->role == MUX_FX_TUI || (s->role == MUX_FX_PREVIEW && s->snap_from.cells)) {
        if (before != FX_ENDING) {
            in = s->snap_from.cells ? &s->snap_from : live;
            under = (!scoped && f->close_hold) || s->kind == FX_CRT_OFF ? NULL : live;
        }
    }
    int rc = terminal ? fx_draw_layer(s->fx, in, terminal, f->world->fx, &out, vnow)
                      : fx_draw(s->fx, in, under, &out, vnow);
    if (rc != 0) {
        bool was_detach = !scoped && s->role == MUX_FX_DETACH;
        mux_fx_slot_clear(s);
        if (!scoped) f->close_hold = false;
        if (was_detach) f->detach_ready = true;
        free(sub_live.cells);
        return;
    }
    enum fx_phase after = fx_phase(s->fx);
    if (after == FX_OFF) {
        bool was_detach = !scoped && s->role == MUX_FX_DETACH;
        mux_fx_slot_clear(s);
        if (!scoped) f->close_hold = false;
        if (was_detach) f->detach_ready = true;
        free(out.cells);
        free(sub_live.cells);
        return;
    }
    /* Keep pane names, controls and split handles legible above the scene. */
    if (world) {
        bool selecting = mux_selecting(m);
        const uint8_t *border = m->borders.w == cols && m->borders.h == rows ? m->borders.cell : NULL;
        if (selecting || border)
            for (size_t i = 0; i < (size_t)rows * cols; i++)
                if ((border && border[i]) || (selecting && (live->cells[i].attrs & BACKMUX_ATTR_REVERSE)))
                    out.cells[i] = live->cells[i];
        if (want->cursor_visible && (unsigned)want->cursor_row < (unsigned)rows &&
            (unsigned)want->cursor_col < (unsigned)cols) {
            size_t i = (size_t)want->cursor_row * cols + want->cursor_col;
            out.cells[i] = live->cells[i];
        }
    }
    if (scoped) comp_blit(m->comp, &out, r0, c0, out.rows, out.cols);
    else comp_begin(m->comp, &out);

    if (after == FX_COVERED) {
        if (!scoped && s->role == MUX_FX_DETACH) {
            f->detach_ready = true;
        } else if (!scoped && f->close_hold) {
            mux_fx_slot_clear(s);
            f->close_hold = false;
            m->dirty = true;
        } else {
            fx_stop(s->fx, vnow);
            if (fx_phase(s->fx) == FX_OFF) mux_fx_slot_clear(s);
            m->dirty = true;
        }
    }
    free(out.cells);
    free(sub_live.cells);
}

/* The frame so far, or false (and every slot given cleared) when it cannot
 * be copied, so mux_fx_due_in never asks for frames that cannot be drawn. */
static bool take_or_clear(struct mux *m, struct mux_fx_slot *slots, int n, bool scoped,
                          struct backmux_snapshot *frame) {
    if (comp_take_frame(m->comp, frame) == 0) return true;
    for (int i = 0; i < n; i++) {
        bool was_detach = !scoped && slots[i].role == MUX_FX_DETACH;
        mux_fx_slot_clear(&slots[i]);
        if (was_detach) m->fx->detach_ready = true;
    }
    if (!scoped) m->fx->close_hold = false;
    return false;
}

void mux_fx_apply_pane(struct mux *m, struct comp_want *want) {
    if (!m || !m->fx) return;
    struct mux_fx *f = m->fx;
    struct backmux_snapshot frame;
    /* Each persistent layer sees the entire workspace, including during
     * a selection. Copying still reads the pane's unmodified snapshot. */
    struct backmux_snapshot terminal = {0};
    if (f->world->fx && take_or_clear(m, f->world, 1, true, &terminal))
        apply_slot(m, f->world, true, want, &terminal, NULL);
    if (f->scene->fx && !mux_fx_shared_sun(f) && take_or_clear(m, f->scene, 1, true, &frame)) {
        apply_slot(m, f->scene, true, want, &frame, terminal.cells ? &terminal : NULL);
        free(frame.cells);
    }
    free(terminal.cells);
    if (mux_sliding(m) || mux_selecting(m)) return;
    bool any = false;
    for (int i = 0; i < MUX_FX_WORLD_SLOT; i++) any |= f->slots[i].fx != NULL;
    if (!any || !take_or_clear(m, f->slots, MUX_FX_WORLD_SLOT, true, &frame)) return;
    for (int i = 0; i < MUX_FX_WORLD_SLOT; i++)
        if (f->slots[i].fx) apply_slot(m, &f->slots[i], true, want, &frame, NULL);
    free(frame.cells);
}

void mux_fx_apply_screen(struct mux *m, struct comp_want *want) {
    if (!m || !m->fx || !m->fx->screen.fx) return;
    struct backmux_snapshot frame;
    if (!take_or_clear(m, &m->fx->screen, 1, false, &frame)) return;
    apply_slot(m, &m->fx->screen, false, want, &frame, NULL);
    free(frame.cells);
}
