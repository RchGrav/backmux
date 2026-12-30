/* Host adapter for the existing C widgets. Preserve the clean scratch
 * cells used by copy, search, Pinot and effect source sampling, independently
 * of the retained graph's terminal encoding. */
#include "mux.h"
#include "compose_internal.h"

/* Slots are overwritten in painter order. Only animate a translation of
 * the same visible pane at the same geometry in consecutive frames. */
static void motion(struct mux *m, const struct pane *p, uint64_t base, struct backmux_row_shift shift) {
    struct compositor *c = m->comp;
    if (!shift.offset || c->scroll_conflict || c->view_count >= c->previous_view_count ||
        m->dry || m->zooming || m->assumed || c->transient || p->pan_up || p->pan_right ||
        p->row < 0 || p->col < 0 || p->row + p->rows > c->rows || p->col + p->cols > c->cols) return;
    const struct bm_surface_view *prev = &c->views[c->view_count];
    if (!prev->id || prev->id != backmux_screen_surface_id(p->scr) ||
        prev->row != p->row || prev->col != p->col || prev->rows != p->rows || prev->cols != p->cols ||
        (base && prev->generation != base)) return;
    if (c->scroll.id) {
        c->scroll_conflict = true;
        c->scroll.id = 0;
        return;
    }
    c->scroll = (struct bm_scroll_motion){prev->id, base, p->row + shift.top, p->col,
                                         p->row + shift.end, p->col + p->cols, shift.offset};
}

void mux_live_motion(struct mux *m, const struct pane *p, uint64_t base) {
    struct compositor *c = m->comp;
    const struct bm_source *prev = &c->sources[c->view_count];
    if (c->wheel_return_id && !prev->height && prev->id == c->wheel_return_id) {
        motion(m, p, 0, (struct backmux_row_shift){0, p->rows, -c->wheel_return_rows});
    } else if (base && prev->height && prev->generation == base) {
        motion(m, p, base, backmux_screen_row_shift(p->scr));
    }
}

void mux_history_motion(struct mux *m, const struct pane *p, uint64_t from, uint64_t to) {
    /* Opposite wheel ticks can cross live and reopen history before one
     * presentation. The origin is still the last displayed history page. */
    if (m->comp->wheel_return_id && m->comp->wheel_return_id == backmux_screen_surface_id(p->scr))
        from = (uint64_t)m->comp->wheel_return_rows;
    uint64_t distance = to > from ? to - from : from - to;
    if (!distance || p->rows <= 0 || distance >= (uint64_t)p->rows) return;
    int shift = to > from ? (int)distance : -(int)distance;
    motion(m, p, 0, (struct backmux_row_shift){0, p->rows, shift});
}

void mux_snapshot_view(struct compositor *c, const struct pane *p, int64_t now) {
    if (!p) {
        comp_begin(c, NULL);
        c->transient = true;
        return;
    }
    c->reuse = false;
    if (c->view_count >= 72 || p->row < 0 || p->col < 0 || p->row + p->rows > c->rows ||
        p->col + p->cols > c->cols || p->rows < 1 || p->cols < 1) {
        c->transient = true;
        return;
    }
    uint64_t id = backmux_screen_surface_id(p->scr);
    if (!id) { c->transient = true; return; }
    /* A null cells pointer denotes a local snapshot, not a borrowed live PTY. */
    c->sources[c->view_count] = (struct bm_source){.id = id, .row = p->row, .col = p->col,
        .rows = p->rows, .cols = p->cols};
    c->views[c->view_count++] = (struct bm_surface_view){id, (uint64_t)now, p->row, p->col, p->rows, p->cols, false};
}

static bool same_views(struct mux *m, struct pane **visible, int count) {
    struct compositor *c = m->comp;
    if (!c->shown_valid || !c->exposed || m->assumed || m->dry || m->zooming ||
        c->transient || !count || c->view_count != (size_t)count) return false;
    for (int i = 0; i < count; ++i) {
        const struct pane *p = visible[i];
        const struct bm_source *v = &c->sources[i];
        if (!v->height || v->id != backmux_screen_surface_id(p->scr) || v->row != p->row || v->col != p->col ||
            v->rows != p->rows || v->cols != p->cols || v->pan_up || v->pan_right || p->pan_right || p->pan_up ||
            v->height != p->rows || v->width != p->cols || p->row < 0 || p->col < 0 ||
            p->row + p->rows > c->rows || p->col + p->cols > c->cols) return false;
    }
    return true;
}

void mux_begin_views(struct mux *m, struct pane **visible, int count) {
    struct compositor *c = m->comp;
    if (!same_views(m, visible, count)) {
        comp_begin(c, NULL);
        return;
    }
    c->overlay = false;
    c->reuse = true;
    comp_begin_views(c);
    c->layer = BM_LABEL;
    memset(c->exposed, 0, c->rows * sizeof(*c->exposed));
    while (c->paint.count) {
        size_t i = c->paint.indices[--c->paint.count];
        c->paint.tags[i] = 0;
        c->chrome[i] = false;
        c->roles[i] = 0;
        if (c->protection_slots) comp_protection_change(c, i);
        c->frame[i] = (struct backmux_cell){.ch = ' ', .width = 1,
                                           .flags = BACKMUX_CELL_FG_DEFAULT | BACKMUX_CELL_BG_DEFAULT};
        struct backmux_row_damage *d = &c->exposed[i / c->cols];
        int x = i % c->cols;
        if (!d->end || x < d->first) d->first = x;
        if (x >= d->end) d->end = x + 1;
    }
}

static void rail(struct mux *m, int row, int col) {
    struct backmux_lines *grid = &m->borders;
    if (row < 0 || row >= grid->h || col < 0 || col >= grid->w) return;
    size_t index = (size_t)row * grid->w + col;
    if (m->comp->roles[index] == BM_DIVIDER) return;
    comp_put(m->comp, row, col, backmux_lines_piece(grid, col, row), &ST_SEP);
    m->comp->roles[index] = BM_DIVIDER;
    if (m->comp->protection_slots) comp_protection_change(m->comp, index);
}

/* Shared edges take the heavier weight. Resolve the complete junction
 * before drawing any labels, including the first row of name bars. */
void mux_draw_splits(struct mux *m, const struct mux_part *parts, int count) {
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
        if (m->comp->edge_count < 72)
            m->comp->edges[m->comp->edge_count++] = (struct bm_perimeter){top, p->c0 - 1, p->r1, p->c1, weight == BACKMUX_LINE_HEAVY};
        else m->comp->transient = true;
        backmux_lines_rect(grid, p->c0 - 1, top, p->c1 - p->c0 + 2, p->r1 - top + 1, weight);
    }
    m->comp->layer = BM_SPLITS;
    for (size_t i = 0; i < m->comp->edge_count; i++) {
        const struct bm_perimeter *edge = &m->comp->edges[i];
        for (int x = edge->left; x <= edge->right; x++) {
            rail(m, edge->top, x);
            rail(m, edge->bottom, x);
        }
        for (int y = edge->top; y <= edge->bottom; y++) {
            rail(m, y, edge->left);
            rail(m, y, edge->right);
        }
    }
    m->comp->layer = BM_LABEL;
}
