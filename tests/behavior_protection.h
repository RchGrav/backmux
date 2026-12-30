/* Use the console's real pre-overlay journal, including erase/repaint,
 * plus the sparse legacy paint path used by standalone ABI clients. */
#include "../src/console/compose_internal.h"

static void protection_case(uint16_t rows, bool indexed) {
    size_t n = (size_t)rows * COLS;
    struct compositor *c = comp_new();
    assert(c && !comp_set_size(c, rows, COLS));
    struct backmux_cell *pty = calloc(n, sizeof(*pty));
    assert(pty);
    for (size_t i = 0; i < n; i++) pty[i] = base[0];
    pty[2].ch = 'Y';    /* covered by a name */
    pty[1024].ch = 'T'; /* a late window must leave this source intact */
    struct bm_source source = {.id = 19, .rows = rows, .cols = COLS, .width = COLS,
                               .height = rows, .cells = pty};
    struct bm_surface_view view = {.id = 19, .rows = rows, .cols = COLS};
    struct bm_display display = {.sources = &source, .count = 1, .edges = c->edges,
                                 .paint = &c->paint, .shown = c->shown};
    struct bm_scene_input input = {.percent = 100, .views = &view, .view_count = 1,
                                   .display = &display, .borders = c->roles, .names = true};
    const uint16_t dims[4] = {rows, COLS};
    const uint8_t modes[10] = {0};
    const struct comp_style style = {0, -1, -1};
    void *sink = NULL;
    comp_begin(c, NULL);
    assert(!bm_present_frame(&sink, c->frame, NULL, c->chrome, c->roles, dims, modes,
                             "", 0, backmux_marks, discard, NULL, false, NULL));
    assert(!bm_scene_copy_stats(sink, NULL));
    const bool archive = indexed && rows == ROWS;
    for (int k = 0; k < 7; ++k) {
        comp_begin(c, NULL);
        comp_fill(c, 0, 0, COLS, &style);
        if (k >= 2 && k <= 4) {
            comp_put(c, 10, 25, '|', &style);
            if (k <= 3) {
                c->roles[1025] = BM_DIVIDER;
                if (indexed) comp_protection_change(c, 1025);
            }
        }
        struct bm_protection_delta delta;
        if (indexed) {
            assert(comp_protection_publish(c, &delta));
            input.protection = &delta;
            assert(delta.count == (size_t)(k == 2 || k == 4 || k == 5));
            if (delta.count) assert(delta.indices[0] == 1025);
            else if (k) assert(delta.generation == delta.base);
        }
        input.now = k * 16;
        input.living = k == 0;
        assert(bm_scene_prepare(sink, &input, rows, COLS, c->frame, c->chrome, backmux_marks));
        struct bm_scene_copies stats;
        assert(bm_scene_copy_stats(sink, &stats));
        assert(stats.mask_bytes == (k ? (size_t)(k == 2 || k == 5) : n));
        assert(stats.role_bytes == (k ? (size_t)(k == 2 || k == 4) : n));
        assert(stats.view_bytes == (k ? 0 : sizeof(view)));
        if (indexed && k) assert(stats.protection_visits == delta.count);
        if (k == 1 || k == 2)
            fprintf(stderr, "%ux%d %s %s: mask=%zu roles=%zu views=%zu visits=%zu\n",
                    rows, COLS, indexed ? "indexed" : "paint", k == 1 ? "steady" : "edit",
                    stats.mask_bytes, stats.role_bytes, stats.view_bytes, stats.protection_visits);
        if (indexed && k == 2) {
            /* A second prepare before present must not drop the first delta. */
            assert(comp_protection_publish(c, &delta));
            assert(!delta.count && delta.base == delta.generation);
            assert(bm_scene_prepare(sink, &input, rows, COLS, c->frame, c->chrome, backmux_marks));
            assert(bm_scene_copy_stats(sink, &stats));
            assert(!stats.mask_bytes && !stats.role_bytes && !stats.view_bytes && !stats.protection_visits);
        }
        /* Draw after prepare using the same C planes. Neither this window
         * nor the bottom bar may enter the physical source or become a rail. */
        c->overlay = true;
        c->layer = BM_PANELS;
        comp_put(c, 10, 24, 'W', &style);
        comp_restyle(c, 10, 24, 1, &style, true);
        c->layer = BM_BAR;
        comp_put(c, rows - 1, 2, 'B', &style);
        assert(!bm_present_frame(&sink, c->frame, c->shown, c->chrome, c->roles, dims, modes,
                                 "", 0, backmux_marks, discard, NULL, false, &display));
        if (archive && !k) assert(bm_scene_behavior_attach(sink, "protection.pinot", 46, 1, 1));
    }
    if (archive) bm_scene_behavior_detach(sink);
    if (indexed) {
        /* A skipped publication forces a fresh owned snapshot. Reject a
         * subsequent out-of-bounds offset without indexing the C buffers. */
        struct bm_protection_delta gap = {.base = 500, .generation = 501};
        struct bm_scene_copies stats;
        input.protection = &gap;
        comp_begin(c, NULL);
        assert(bm_scene_prepare(sink, &input, rows, COLS, c->frame, c->chrome, backmux_marks));
        assert(bm_scene_copy_stats(sink, &stats) && stats.mask_bytes == n && stats.role_bytes == n);
        uint32_t invalid = (uint32_t)n;
        gap = (struct bm_protection_delta){501, 502, &invalid, 1};
        assert(!bm_scene_prepare(sink, &input, rows, COLS, c->frame, c->chrome, backmux_marks));
    }
    bm_present_drop(sink);
    comp_free(c);
    free(pty);
}
