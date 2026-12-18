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
    bool ok = crop_snap(&full, r0, c0, rows, cols, out);
    free(full.cells);
    return ok;
}

/* Only overlapping simulations need a depth copy. Keep one scratch
 * buffer for the sequential pane crops and the combined screen surface. */
static float *depth_buffer(struct mux_fx *f, size_t n) {
    if (n > f->depth_capacity) {
        float *buf = realloc(f->depth, n * sizeof(*buf));
        if (!buf) return NULL;
        f->depth = buf;
        f->depth_capacity = n;
    }
    return f->depth;
}

static const float *layer_depth(struct mux *m, bool local, int r, int c, int rows, int cols) {
    struct mux_fx *f = m->fx;
    const float *water = fx_view_depth(f->world->fx, m->arows, m->tcols);
    size_t n = (size_t)rows * cols * 2;
    if (local) {
        if (!water || r < 0 || c < 0 || r + rows > m->arows || c + cols > m->tcols) return NULL;
        float *buf = depth_buffer(f, n);
        if (!buf) return NULL;
        for (int y = 0; y < rows; y++)
            memcpy(buf + 2 * y * cols, water + 2 * ((y + r) * m->tcols + c), 2 * cols * sizeof(*buf));
        return buf;
    }
    float *buf = NULL;
    for (int k = 0; k < MUX_FX_SLOTS; k++) {
        const struct mux_fx_slot *s = &f->slots[k];
        if (s->role != MUX_FX_PANE || !fx_is_water(s->kind)) continue;
        struct pane *p = find_pane_by_id(m, s->pane_id);
        if (!p || !p->visible || p->row < 0 || p->col < 0 || p->row + p->rows > rows || p->col + p->cols > cols) continue;
        const float *pool = fx_view_depth(s->fx, p->rows, p->cols);
        if (!pool) continue;
        if (!buf) {
            buf = depth_buffer(f, n);
            if (!buf) return water;
            if (water) memcpy(buf, water, n * sizeof(*buf));
            else memset(buf, 0, n * sizeof(*buf));
        }
        for (int y = 0; y < p->rows; y++) {
            float *dst = buf + 2 * ((p->row + y) * cols + p->col);
            for (int x = 0; x < 2 * p->cols; x++, pool++)
                if (*pool > dst[x]) dst[x] = *pool;
        }
    }
    return buf ? buf : water;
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
    bool local = s->role == MUX_FX_PANE;
    bool world = s == f->world || s == f->scene || s->role == MUX_FX_PREVIEW;
    struct bm_divider lines[MUX_VIEW_CELLS];
    struct fx_rain_area areas[MUX_FX_SLOTS];
    size_t nareas = 0;
    if (scoped) {
        if (world) {
            if (m->arows <= 0 || m->arows > rows) {
                mux_fx_slot_clear(s);
                return;
            }
            rows = full_live.rows = m->arows;
            struct bm_sky sky = f->sky;
            if (s == f->world && s->role == MUX_FX_SCENE && f->fx_rain != BM_RAIN_REPORT) sky.thunder = 1;
            size_t count = 0;
            for (int i = 0; !m->zoom && i < m->ndiv && count < MUX_VIEW_CELLS; i++) {
                const struct mux_divider *d = &m->div[i];
                lines[count++] = (struct bm_divider){d->at, d->from, d->to, d->across};
            }
            if (s == f->world) {
                for (int k = 0; k < MUX_FX_SLOTS; k++) {
                    struct mux_fx_slot *layer = &f->slots[k];
                    if (layer->role != MUX_FX_PANE || !fx_is_water(layer->kind) || layer->kind == s->kind) continue;
                    struct pane *p = find_pane_by_id(m, layer->pane_id);
                    if (!p || !p->visible || p->cols <= 0 || p->rows <= 0) continue;
                    areas[nareas++] = (struct fx_rain_area){p->row, p->col, p->rows, p->cols,
                                                            layer->kind == FX_OCEAN ? layer->fx : NULL};
                }
                fx_rain_areas(s->fx, areas, nareas, false);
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
    struct backmux_snapshot original = {0};
    if (local) {
        struct bm_sky sky = f->sky;
        if ((s->kind == FX_STORM || (f->world->role == MUX_FX_SCENE && f->world->kind == FX_STORM)) && f->fx_rain != BM_RAIN_REPORT) sky.thunder = 1;
        fx_set_sky(s->fx, sky, NULL, 0);
        if (terminal) {
            if (!crop_snap(terminal, r0, c0, rows, cols, &original)) {
                free(sub_live.cells);
                mux_fx_slot_clear(s);
                return;
            }
            // A local storm obscures clear-sky stars and wildlife. Retain
            // the shared water beneath it and leave the terminal untouched.
            if (s->kind == FX_OCEAN) {
                memcpy(sub_live.cells, original.cells, (size_t)rows * cols * sizeof(*original.cells));
            } else if (s->kind == FX_STORM && f->world->role == MUX_FX_WEATHER && !sky.rain) {
                const float *pool = layer_depth(m, true, r0, c0, rows, cols);
                for (size_t i = 0; i < (size_t)rows * cols; i++)
                    if (!pool || (!pool[2 * i] && !pool[2 * i + 1])) sub_live.cells[i] = original.cells[i];
            }
            terminal = &original;
        }
    }
    if (local && s->kind == FX_OCEAN)
        fx_rain_areas(s->fx, NULL, 0, f->world->fx && f->world->kind == FX_STORM);
    if (s->kind == FX_STORM || (s->kind == FX_OCEAN && nareas))
        fx_set_rain(s->fx, s->role == MUX_FX_WEATHER ? BM_RAIN_REPORT : f->fx_rain);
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
    const float *depth = terminal && !fx_is_water(s->kind) ? layer_depth(m, local, r0, c0, rows, cols) : NULL;
    int rc = s->kind == FX_OCEAN ? fx_ocean_view(s->fx, in, &out, vnow)
           : terminal ? fx_draw_layer(s->fx, in, terminal, depth, &out, vnow)
                      : fx_draw(s->fx, in, under, &out, vnow);
    if (s == f->world) fx_rain_areas(s->fx, NULL, 0, false);
    free(original.cells);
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
    if (world || local) {
        bool selecting = mux_selecting(m);
        const uint8_t *border = world && m->borders.w == cols && m->borders.h == rows ? m->borders.cell : NULL;
        if (selecting || border)
            for (size_t i = 0; i < (size_t)rows * cols; i++)
                if ((border && border[i]) || (selecting && (live->cells[i].attrs & BACKMUX_ATTR_REVERSE)))
                    out.cells[i] = live->cells[i];
        int cy = want->cursor_row - r0, cx = want->cursor_col - c0;
        if (want->cursor_visible && (unsigned)cy < (unsigned)rows && (unsigned)cx < (unsigned)cols) {
            size_t i = (size_t)cy * cols + cx;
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
    bool local = false;
    // A zoom or window change can hide a live pane. Stop its clock
    // until the pane returns. Only release it when the pane is gone.
    for (int i = 0; i < MUX_FX_SLOTS; i++) {
        struct mux_fx_slot *s = &f->slots[i];
        if (s->role != MUX_FX_PANE) continue;
        struct pane *p = find_pane_by_id(m, s->pane_id);
        if (!p) {
            mux_fx_slot_clear(s);
            continue;
        }
        bool hidden = !p->visible || p->rows <= 0 || p->cols <= 0;
        if (s->hidden != hidden) {
            s->virt_anchor = mux_fx_virt_now(s, m->now);
            s->real_anchor = m->now;
            s->hidden = hidden;
        }
        local |= !hidden && !mux_fx_rain_on_sea(f, s);
    }
    if ((f->world->fx || local) && !take_or_clear(m, f->slots, MUX_FX_TOTAL, true, &terminal)) return;
    if (f->world->fx) apply_slot(m, f->world, true, want, &terminal, NULL);
    if (local) {
        const struct backmux_snapshot *back = &terminal;
        if (f->world->fx && take_or_clear(m, f->slots, MUX_FX_SLOTS, true, &frame)) back = &frame;
        for (int i = 0; i < MUX_FX_SLOTS; i++)
            if (!f->slots[i].hidden && f->slots[i].role == MUX_FX_PANE && !mux_fx_rain_on_sea(f, &f->slots[i]))
                apply_slot(m, &f->slots[i], true, want, back, back == &terminal ? NULL : &terminal);
        if (back == &frame) free(frame.cells);
    }
    if (f->scene->fx && !mux_fx_shared_sun(f) && take_or_clear(m, f->scene, 1, true, &frame)) {
        apply_slot(m, f->scene, true, want, &frame, terminal.cells ? &terminal : NULL);
        free(frame.cells);
    }
    free(terminal.cells);
    if (mux_sliding(m) || mux_selecting(m)) return;
    bool any = false;
    for (int i = 0; i < MUX_FX_WORLD_SLOT; i++) any |= f->slots[i].fx && f->slots[i].role != MUX_FX_PANE;
    if (!any || !take_or_clear(m, f->slots, MUX_FX_WORLD_SLOT, true, &frame)) return;
    for (int i = 0; i < MUX_FX_WORLD_SLOT; i++)
        if (f->slots[i].fx && f->slots[i].role != MUX_FX_PANE) apply_slot(m, &f->slots[i], true, want, &frame, NULL);
    free(frame.cells);
}

void mux_fx_apply_screen(struct mux *m, struct comp_want *want) {
    if (!m || !m->fx || !m->fx->screen.fx) return;
    struct backmux_snapshot frame;
    if (!take_or_clear(m, &m->fx->screen, 1, false, &frame)) return;
    apply_slot(m, &m->fx->screen, false, want, &frame, NULL);
    free(frame.cells);
}
