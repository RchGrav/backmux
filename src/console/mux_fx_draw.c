/* console/mux_fx_draw.c - pane-scoped and full-screen effect compositing.
 *
 * Applies per-pane effects before overlays (skipped during view slides) and
 * full-screen attach/detach/exit effects before comp_flush. Clears any slot
 * on allocation/draw error so mux_fx_due_in never spins. */
#include "mux.h"
#include "mux_fx.h"

static struct backmux_cell *scratch_buf(struct mux_fx *f, int idx, size_t n) {
    size_t need = n ? n : 1;
    if (need > f->scratch_cap[idx]) {
        struct backmux_cell *next = realloc(f->scratch[idx], need * sizeof(*next));
        if (!next) return NULL;
        f->scratch[idx] = next;
        f->scratch_cap[idx] = need;
    }
    return f->scratch[idx];
}

static bool crop_snap(struct mux_fx *f, int idx, const struct backmux_snapshot *src, int r0, int c0,
                      int rows, int cols, struct backmux_snapshot *dst) {
    memset(dst, 0, sizeof(*dst));
    if (!src || !src->cells || rows <= 0 || cols <= 0) return false;
    if (r0 < 0 || c0 < 0 || r0 + rows > src->rows || c0 + cols > src->cols) return false;
    size_t n = (size_t)rows * (size_t)cols;
    dst->cells = scratch_buf(f, idx, n);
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
        if (p && !p->ended && !strcmp(p->id, pane_id)) return p;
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
    bool ok = crop_snap(m->fx, 2, &full, r0, c0, rows, cols, out);
    if (ok) {
        size_t n = (size_t)rows * (size_t)cols;
        struct backmux_cell *own = malloc((n ? n : 1) * sizeof(*own));
        if (own) {
            memcpy(own, out->cells, n * sizeof(*own));
            out->cells = own;
        } else {
            ok = false;
        }
    }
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
    bool world = s == f->world || s == f->scene || s->role == MUX_FX_PREVIEW;
    struct bm_divider lines[MUX_VIEW_CELLS];
    if (scoped) {
        if (world) {
            if (m->arows <= 0 || m->arows > rows) {
                mux_fx_slot_clear(s);
                return;
            }
            rows = full_live.rows = m->arows;
            struct bm_sky sky = f->sky;
            if (s->role == MUX_FX_POOL) sky = (struct bm_sky){.daylight = 1};
            if (!f->fx_weather) sky.thaw_f = 0;
            if (s->kind == FX_SNOW || (s == f->world && s->role == MUX_FX_WEATHER &&
                                       f->scene->fx && f->scene->kind == FX_SNOW)) {
                if (!sky.snow) sky.snow = 2;
                /* Automatic weather keeps its reported severity. Explicit
                 * Snow uses the same zone intensity control as Storm. */
                switch (f->fx_rain) {
                case BM_RAIN_DRIZZLE:  sky.snow_strength = 4; break;
                case BM_RAIN_LIGHT:    sky.snow_strength = 1; break;
                case BM_RAIN_MODERATE: sky.snow_strength = 0; break;
                case BM_RAIN_HEAVY:    sky.snow_strength = 2; break;
                case BM_RAIN_TORRENT:  sky.snow_strength = 3; break;
                }
            }
            if (s == f->world && s->role == MUX_FX_SCENE && f->fx_rain != BM_RAIN_REPORT) sky.thunder = 1;
            size_t count = 0;
            for (int i = 0; !mux_is_zoomed(m) && i < m->ndiv && count < MUX_VIEW_CELLS; i++) {
                const struct mux_divider *d = &m->div[i];
                lines[count++] = (struct bm_divider){d->at, d->from, d->to, d->across};
            }
            fx_world(s->fx, m->borders.w == cols && m->borders.h == rows ? m->borders.cell : NULL,
                     s->role == MUX_FX_WEATHER ||
                     (s == f->world && f->fx_rain == BM_RAIN_REPORT && f->fx_weather));
            fx_set_sky(s->fx, sky, lines, count);
        } else if (s->fixed_rect) {
            r0 = s->rect_row, c0 = s->rect_col, rows = s->rect_rows, cols = s->rect_cols;
        } else {
            struct pane *p = find_pane_by_id(m, s->pane_id);
            if (!p || !p->visible) {
                mux_fx_slot_clear(s);
                return;
            }
            r0 = p->row, c0 = p->col, rows = p->rows, cols = p->cols;
        }
        if (!world && !crop_snap(f, 2, &full_live, r0, c0, rows, cols, &sub_live)) {
            mux_fx_slot_clear(s);
            return;
        }
    }
    if (scoped && s->snap_from.cells && (s->snap_from.rows != rows || s->snap_from.cols != cols)) {
        /* The captured image can extend into an adjacent pane after a split. */
        mux_fx_slot_clear(s);
        return;
    }
    const struct backmux_snapshot *live = scoped && !world ? &sub_live : &full_live;
    if (s->kind == FX_STORM)
        fx_set_rain(s->fx, (s->role == MUX_FX_POOL || s->role == MUX_FX_WEATHER) ? BM_RAIN_REPORT : f->fx_rain);
    fx_set_water_prefs(s->fx, f->fx_flow, f->fx_drain,
                       f->fx_life && (!f->world->fx || !terminal || fx_is_water(s->kind)));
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
    const float *depth = terminal && !fx_is_water(s->kind) ? fx_storm_depth(f->world->fx, rows, cols) : NULL;
    int rc = terminal ? fx_draw_layer(s->fx, in, terminal, depth, &out, vnow)
                      : fx_draw(s->fx, in, under, &out, vnow);
    if (rc != 0) {
        bool was_detach = !scoped && s->role == MUX_FX_DETACH;
        mux_fx_slot_clear(s);
        if (!scoped) f->close_hold = false;
        if (was_detach) f->detach_ready = true;
        return;
    }
    enum fx_phase after = fx_phase(s->fx);
    if (after == FX_OFF || (s->role == MUX_FX_POOL && !fx_storm_has_water(s->fx))) {
        bool was_detach = !scoped && s->role == MUX_FX_DETACH;
        mux_fx_slot_clear(s);
        if (!scoped) f->close_hold = false;
        if (was_detach) f->detach_ready = true;
        free(out.cells);
        return;
    }
    /* Keep pane names, controls and split handles legible above the scene. */
    if (world) {
        const uint8_t *border = m->borders.w == cols && m->borders.h == rows ? m->borders.cell : NULL;
        fx_restore_pane(live, &out, border, want->cursor_visible ? want->cursor_row - r0 : -1,
                        want->cursor_col - c0);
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
}

/* The frame so far, or false (and every slot given cleared) when it cannot
 * be copied, so mux_fx_due_in never asks for frames that cannot be drawn. */
static bool take_or_clear(struct mux *m, int idx, struct mux_fx_slot *slots, int n, bool scoped,
                          struct backmux_snapshot *frame) {
    memset(frame, 0, sizeof(*frame));
    int rows = 0, cols = 0;
    comp_size(m->comp, &rows, &cols);
    const struct backmux_cell *src = comp_frame_cells(m->comp);
    size_t cells = (size_t)rows * (size_t)cols;
    struct backmux_cell *dst = src ? scratch_buf(m->fx, idx, cells) : NULL;
    if (dst) {
        if (cells) memcpy(dst, src, cells * sizeof(*dst));
        frame->cells = dst;
        frame->rows = (uint16_t)rows;
        frame->cols = (uint16_t)cols;
        return true;
    }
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
    struct backmux_snapshot frame = {0};
    /* Each persistent layer sees the entire workspace, including during
     * a selection. Copying still reads the pane's unmodified snapshot. */
    struct backmux_snapshot terminal = {0};
    if (f->world->fx && !take_or_clear(m, 0, f->slots, MUX_FX_TOTAL, true, &terminal)) return;
    if (f->world->fx) apply_slot(m, f->world, true, want, &terminal, NULL);
    if (f->scene->fx && !mux_fx_shared_sun(f) && take_or_clear(m, 1, f->scene, 1, true, &frame)) {
        apply_slot(m, f->scene, true, want, &frame, terminal.cells ? &terminal : NULL);
    }
    if (mux_sliding(m) || mux_selecting(m)) return;
    bool any = false;
    for (int i = 0; i < MUX_FX_WORLD_SLOT; i++) any |= f->slots[i].fx != NULL;
    if (!any || !take_or_clear(m, 1, f->slots, MUX_FX_WORLD_SLOT, true, &frame)) return;
    for (int i = 0; i < MUX_FX_WORLD_SLOT; i++)
        if (f->slots[i].fx) apply_slot(m, &f->slots[i], true, want, &frame, NULL);
}

void mux_fx_apply_screen(struct mux *m, struct comp_want *want) {
    if (!m || !m->fx || !m->fx->screen.fx) return;
    struct backmux_snapshot frame;
    if (!take_or_clear(m, 0, &m->fx->screen, 1, false, &frame)) return;
    apply_slot(m, &m->fx->screen, false, want, &frame, NULL);
}
