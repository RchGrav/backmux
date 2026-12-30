/* Verify the adapter at the point where the completed retained views and
 * their display-space motion are submitted to the engine. */
#include "compose_internal.h"
#include "scroll_motion_render.h"

static int accept_frame(void *ctx, const void *bytes, size_t len) {
    (void)ctx;
    (void)bytes;
    (void)len;
    return 0;
}

static void motion_frame(struct mux *m, int offset, int top, int bottom, uint64_t base) {
    struct comp_want want;
    m->now += 16;
    mux_compose_panes(m, &want);
    const struct bm_scroll_motion *scroll = &m->comp->scroll;
    if (offset) {
        struct pane *p = m->active;
        assert(scroll->id && scroll->id == backmux_screen_surface_id(p->scr));
        assert(scroll->offset_rows == offset && scroll->base == base);
        assert(scroll->top == p->row + top && scroll->bottom == p->row + bottom);
        assert(scroll->left == p->col && scroll->right == p->col + p->cols);
    } else assert(!scroll->id);
    assert(!comp_present_to(m->comp, &m->presenter, &want, NULL, accept_frame));
}

static void scroll_motion(void) {
    struct mux *m = calloc(1, sizeof(*m));
    struct pane p = {.row = 1, .col = 2, .rows = 10, .cols = 18, .visible = true};
    struct pane q = {.row = 1, .col = 21, .rows = 10, .cols = 18, .visible = true};
    assert(m);
    p.scr = backmux_screen_new(p.rows, p.cols);
    q.scr = backmux_screen_new(q.rows, q.cols);
    assert(p.scr && q.scr);
    m->active = m->base[0] = &p;
    m->base[1] = &q;
    m->part[0] = (struct mux_part){1, 2, 11, 20, &p};
    m->part[1] = (struct mux_part){1, 21, 11, 39, &q};
    m->nparts = 2;
    m->tcols = 40;
    m->arows = m->trows = 12;
    m->comp = comp_new();
    assert(m->comp && !comp_set_size(m->comp, m->arows, m->tcols));
    for (int i = 0; i < 60; ++i) {
        char line[16];
        snprintf(line, sizeof(line), "%02d\r\n", i);
        feed(m, &p, line);
        feed(m, &q, line);
    }
    motion_frame(m, 0, 0, 0, 0);
    feed(m, &p, "\033[S");
    motion_frame(m, 0, 0, 0, 0); /* default off */
    m->scene.smooth_scroll = true;
    motion_frame(m, 0, 0, 0, 0); /* no replay of the previous VT delta */
    uint64_t base = backmux_screen_pub_gen(p.scr);
    feed(m, &p, "\033[3;9r\033[2S");
    motion_frame(m, -2, 2, 9, base);
    motion_frame(m, 0, 0, 0, 0);
    base = backmux_screen_pub_gen(p.scr);
    feed(m, &p, "\033[T");
    motion_frame(m, 1, 2, 9, base);
    feed(m, &p, "\033[T\033[S");
    motion_frame(m, 0, 0, 0, 0); /* opposite moves in one publication */
    base = backmux_screen_pub_gen(p.scr);
    feed(m, &p, "\033[?2026h\033[S");
    motion_frame(m, 0, 0, 0, 0); /* held until publication */
    feed(m, &p, "\033[?2026l");
    motion_frame(m, -1, 2, 9, base);
    feed(m, &p, "\033[S");
    uint64_t id;
    assert(backmux_screen_view(p.scr, &id));
    feed(m, &p, "\033[S");
    motion_frame(m, 0, 0, 0, 0); /* intermediate cache delta was never presented */
    feed(m, &p, "\033[r\033[S");
    feed(m, &q, "\033[S");
    motion_frame(m, 0, 0, 0, 0); /* two moving surfaces */

    assert(mux_scroll_wheel(m, &p, true));
    motion_frame(m, 3, 0, p.rows, 0);
    motion_frame(m, 0, 0, 0, 0);
    assert(mux_scroll_wheel(m, &p, false) && !m->scroll);
    assert(mux_scroll_wheel(m, &p, true));
    motion_frame(m, 0, 0, 0, 0); /* crossed live, same page after coalescing */
    assert(mux_scroll_wheel(m, &p, true));
    m->adj_drag = 1;
    motion_frame(m, 0, 0, 0, 0); /* retained old frame */
    assert(m->scroll->drawn_spatial_up == 3 && m->scroll->spatial_up == 6);
    m->adj_drag = 0;
    assert(mux_scroll_wheel(m, &p, true));
    motion_frame(m, 6, 0, p.rows, 0); /* coalesced wheel events */
    assert(mux_scroll_wheel(m, &p, false));
    motion_frame(m, -3, 0, p.rows, 0);
    assert(mux_scroll_wheel(m, &p, false));
    assert(mux_scroll_wheel(m, &p, false));
    assert(!m->scroll);
    motion_frame(m, -6, 0, p.rows, 0); /* back to live */
    motion_frame(m, 0, 0, 0, 0);
    assert(mux_scroll_wheel(m, &p, true));
    motion_frame(m, 3, 0, p.rows, 0);
    assert(mux_scroll_key(m, (const unsigned char *)"q", 1));
    motion_frame(m, 0, 0, 0, 0); /* explicit exit */

    scroll_render(m, &p, &q, false);
    scroll_render(m, &p, &q, true);
    bm_present_drop(m->presenter);
    comp_free(m->comp);
    free(m->borders.cell);
    backmux_screen_free(p.scr);
    backmux_screen_free(q.scr);
    bm_live_rows_free(p.live_rows);
    bm_live_rows_free(q.live_rows);
    free(m);
    puts("PASS: signed live VT and history motion, coalescing, conflict and redraw suppression");
}
