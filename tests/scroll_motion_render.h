/* Render into an independent terminal. The compositor shadow and PTY must
 * stay native even when the actual ANSI stream contains fractional motion. */
#include <math.h>

struct scroll_probe {
    struct mux *m;
    struct pane *p, *q;
    struct backmux_screen *terminal;
    FILE *strip;
    unsigned frames;
};

static int read_ansi(void *ctx, const void *bytes, size_t len) {
    backmux_screen_feed(ctx, bytes, len);
    return 0;
}

static uint32_t glyph(const struct backmux_cell *c) {
    return c->ch ? c->ch : ' ';
}

/* Optional motion sheets for tests/weather_motion.py. The fixture uses
 * one-column BMP glyphs. Preserve their terminal colors in the JSON rows. */
static void save_scroll_frame(struct scroll_probe *probe, const struct backmux_snapshot *s,
                              const char *caption) {
    FILE *f = probe->strip;
    if (!f || !caption) return;
    fprintf(f, "%c{\"ns\":%" PRId64 ",\"caption\":\"%s\",\"rows\":%u,\"cols\":%u,\"lines\":[",
            probe->frames++ ? ',' : '[', probe->m->now * INT64_C(1000000), caption, s->rows, s->cols);
    for (int r = 0; r < s->rows; ++r) {
        if (r) fputc(',', f);
        fputc('"', f);
        for (int x = 0; x < s->cols; ++x) {
            const struct backmux_cell *c = &s->cells[r * s->cols + x];
            assert(c->width == 1 && glyph(c) <= 0xffff && !c->marks);
            fputs("\\u001b[0", f);
            if (c->attrs & BACKMUX_ATTR_BOLD) fputs(";1", f);
            if (c->attrs & BACKMUX_ATTR_REVERSE) fputs(";7", f);
            if (c->flags & BACKMUX_CELL_FG_INDEXED) fprintf(f, ";38;5;%u", c->fg_idx);
            else if (!(c->flags & BACKMUX_CELL_FG_DEFAULT))
                fprintf(f, ";38;2;%u;%u;%u", c->fg[0], c->fg[1], c->fg[2]);
            if (c->flags & BACKMUX_CELL_BG_INDEXED) fprintf(f, ";48;5;%u", c->bg_idx);
            else if (!(c->flags & BACKMUX_CELL_BG_DEFAULT))
                fprintf(f, ";48;2;%u;%u;%u", c->bg[0], c->bg[1], c->bg[2]);
            fprintf(f, "m\\u%04x", glyph(c));
        }
        fputs("\\u001b[0m\"", f);
    }
    fputs("]}", f);
}

/* Check both programs against the independently parsed stream. Only the
 * translating rows of the left pane can depart from their native glyphs. */
static void check_pane(const struct scroll_probe *probe, const struct pane *p,
                       const struct backmux_snapshot *s, bool moving) {
    uint64_t id;
    const struct backmux_snapshot *src = backmux_screen_view(p->scr, &id);
    assert(src && src->rows == p->rows && src->cols == p->cols);
    for (int r = 0; r < p->rows; ++r) {
        for (int x = 0; x < p->cols; ++x) {
            size_t i = (size_t)(p->row + r) * s->cols + p->col + x;
            const struct backmux_cell *native = &src->cells[r * p->cols + x];
            const struct backmux_cell *out = &s->cells[i];
            assert(glyph(&probe->m->comp->frame[i]) == glyph(native));
            assert(glyph(&probe->m->comp->shown[i]) == glyph(native));
            if (moving && r >= 2 && r < 9) continue;
            if (glyph(out) != glyph(native))
                fprintf(stderr, "scroll: y=%d x=%d expected U+%04x, got U+%04x at %" PRId64 " ms\n",
                        p->row + r, p->col + x, glyph(native), glyph(out), probe->m->now);
            assert(glyph(native) == glyph(out) && native->marks == out->marks);
            assert(native->width == out->width && native->attrs == out->attrs);
            if (native->flags & BACKMUX_CELL_FG_INDEXED)
                assert((out->flags & BACKMUX_CELL_FG_INDEXED) && native->fg_idx == out->fg_idx);
        }
    }
}

/* Count the two Braille columns independently, in quarter-row coordinates. */
static int dot_mass(const struct backmux_snapshot *s, const struct pane *p,
                    int top, int end, int *moment) {
    static const unsigned masks[4] = {0x09, 0x12, 0x24, 0xc0};
    int dots = 0;
    for (int y = top; y < end; ++y) {
        for (int x = 0; x < 10; ++x) {
            uint32_t ch = glyph(&s->cells[(p->row + y) * s->cols + p->col + x]);
            if (ch < 0x2801 || ch > 0x28ff) continue;
            for (int i = 0; i < 4; ++i) {
                unsigned bits = (ch - 0x2800) & masks[i];
                int weight = (bits != 0) + (bits == masks[i]);
                dots += weight;
                if (moment) *moment += weight * (4 * y + i);
            }
        }
    }
    return dots;
}

static double sample_scroll(struct scroll_probe *probe, int ms, const char *caption,
                            bool moving, int quarter) {
    struct mux *m = probe->m;
    struct comp_want want;
    m->now += ms;
    mux_compose_panes(m, &want);
    mux_scene_prepare(m);
    assert(!comp_present_to(m->comp, &m->presenter, &want, probe->terminal, read_ansi));
    struct backmux_snapshot screen = {0};
    assert(!backmux_screen_snapshot(probe->terminal, &screen));
    check_pane(probe, probe->q, &screen, false);
    check_pane(probe, probe->p, &screen, moving);
    save_scroll_frame(probe, &screen, caption);
    double center = 0;
    if (moving && !quarter) {
        // Installing a plan must never hide both native and projected text
        // before the first step, even if presentation precedes the next tick.
        const struct pane *p = probe->p;
        size_t i = (size_t)(p->row + 4) * screen.cols + p->col;
        assert(glyph(&screen.cells[i]) == 'F' || glyph(&screen.cells[i + screen.cols]) == 'F' ||
               dot_mass(&screen, p, 4, 6, NULL) > 0);
    }
    if (quarter) {
        int moment = 0;
        int dots = dot_mass(&screen, probe->p, 4, 6, &moment);
        if (!dots) fprintf(stderr, "scroll: %s has no moving Braille dots\n", caption);
        assert(dots > 0);
        center = (double)moment / dots;
        /* Native marker centers are at 21.5 and 17.5 dots. Allow glyph
         * asymmetry and fixed-step rounding but not a skipped row. */
        if (fabs(center - (21.5 - quarter)) >= 0.85)
            fprintf(stderr, "scroll: %s at %" PRId64 " ms center=%.3f target=%.3f\n",
                    caption, m->now, center, 21.5 - quarter);
        assert(fabs(center - (21.5 - quarter)) < 0.85);
        if (quarter == 2) {
            assert(dot_mass(&screen, probe->p, 2, 3, NULL) > 0);
            assert(dot_mass(&screen, probe->p, 8, 9, NULL) > 0);
        }
    }
    backmux_snapshot_free(&screen);
    return center;
}

static void scroll_render(struct mux *m, struct pane *p, struct pane *q, bool edits) {
    struct scroll_probe probe = {.m = m, .p = p, .q = q};
    probe.terminal = backmux_screen_new(m->trows, m->tcols);
    assert(probe.terminal);
    const char *dir = getenv("BACKMUX_MOTION_DIR");
    if (edits && dir && *dir) {
        char path[BACKMUX_PATH_MAX];
        assert(!backmux_checked_snprintf(path, sizeof(path), "%s/smooth-scroll.json", dir));
        probe.strip = fopen(path, "w");
        assert(probe.strip);
    }
    /* The metadata probe discarded its terminal output. Prime the real
     * terminal and then the engine with a complete native frame. */
    bm_present_drop(m->presenter);
    m->presenter = NULL;
    comp_invalidate(m->comp);
    m->scene.percent = 100;
    m->scene.smooth_scroll = true;
    feed(m, p, "\033[?2026h\033[r\033[2J\033[2;1H\033[38;5;75mFixed header\033[0m"
               "\033[3;1HOUTGOING A\033[6;1HFLIGHT 754"
               "\033[10;1H\033[38;5;214mFixed footer\033[0m\033[3;9r\033[?2026l");
    feed(m, q, "\033[?2026h\033[2J\033[2;1HAdjacent terminal\033[5;1HNo translation"
               "\033[7;1H\033[38;5;117mSELECTED TEXT\033[0m\033[?2026l");
    sample_scroll(&probe, 16, NULL, false, 0);
    sample_scroll(&probe, 16, "Native", false, 0);
    feed(m, p, "\033[S\033[9;1HINCOMING B");
    sample_scroll(&probe, 0, NULL, true, 0);
    sample_scroll(&probe, 16, NULL, true, 0);
    double a = sample_scroll(&probe, 100, "Up 1/4", true, 1);
    double b = sample_scroll(&probe, 100, "Up 1/2", true, 2);
    if (edits) {
        feed(m, p, "\033[5;12HEDITED");
        // A repaint without a clock tick cannot restart the animation.
        double edit = sample_scroll(&probe, 0, "Edit in flight", true, 2);
        assert(fabs(edit - b) < 0.25);
    }
    double c = sample_scroll(&probe, 100, "Up 3/4 + edit", true, 3);
    assert(a > b && b > c);
    sample_scroll(&probe, 100, "Up aligned", false, 0);
    assert(bm_scene_due(m->presenter, m->now) < 0);
    feed(m, p, "\033[T\033[3;1HRETURN   C");
    sample_scroll(&probe, 0, NULL, true, 0);
    sample_scroll(&probe, 16, NULL, true, 0);
    double d = sample_scroll(&probe, 100, "Down 1/4", true, 3);
    double e = sample_scroll(&probe, 100, "Down 1/2", true, 2);
    double f = sample_scroll(&probe, 100, "Down 3/4", true, 1);
    assert(d < e && e < f);
    sample_scroll(&probe, 100, "Down aligned", false, 0);
    /* Reverse before the next move completes, then disable mid-flight. */
    feed(m, p, "\033[S\033[9;1HINCOMING D");
    sample_scroll(&probe, 0, NULL, true, 0);
    sample_scroll(&probe, 16, NULL, true, 0);
    double before = sample_scroll(&probe, 200, "Moving up", true, 2);
    feed(m, p, "\033[T\033[3;1HRETURN   E");
    sample_scroll(&probe, 0, NULL, true, 0);
    /* Reverse from a half-row offset. The first sample preserves that
     * geometry and halfway back we have a quarter-row offset. */
    double turn = sample_scroll(&probe, 16, "Direction change", true, 2);
    double after = sample_scroll(&probe, 200, "Reversing", true, 1);
    assert(fabs(before - turn) < 0.25 && after > turn);
    feed(m, p, "\033[6;1HLATEST 918");
    m->scene.smooth_scroll = false;
    sample_scroll(&probe, 0, "Toggle off", false, 0);
    sample_scroll(&probe, 100, NULL, false, 0);
    if (probe.strip) {
        fputs("]\n", probe.strip);
        assert(!fclose(probe.strip));
    }
    backmux_screen_free(probe.terminal);
    printf("PASS: rendered quarter-row centers up %.2f %.2f %.2f, down %.2f %.2f %.2f, "
           "native handoff, edit=%d, reversal and cancellation\n", a, b, c, d, e, f, edits);
}
