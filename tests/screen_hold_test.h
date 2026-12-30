/* Observe the same callbacks that stage primary rows in mux_scroll_feed. */
#include "../src/screen/screen_impl.h"

struct hold_probe {
    struct backmux_screen *s;
    unsigned clears, pushed, published;
    uint32_t first, last, top;
};

static void hold_clear(void *ctx) {
    struct hold_probe *p = ctx;
    CHECK(backmux_screen_sync_active(p->s), "clear escaped the hold");
    p->clears++;
    p->pushed = 0;
}

static void hold_push(void *ctx, int cols, const struct backmux_cell *row) {
    struct hold_probe *p = ctx;
    CHECK(backmux_screen_sync_active(p->s) && cols > 0, "displacement escaped the hold");
    if (!p->pushed++) p->first = row[0].ch;
    p->last = row[0].ch;
}

static void hold_publish(void *ctx) {
    struct hold_probe *p = ctx;
    CHECK(!backmux_screen_sync_active(p->s), "published before release");
    uint64_t id;
    const struct backmux_snapshot *v = backmux_screen_view(p->s, &id);
    CHECK(v && v->cells, "cannot read released snapshot");
    if (v) p->top = v->cells->ch;
    p->published++;
}

static const struct backmux_screen_hooks hold_hooks = {
    .clear_history = hold_clear, .pushline = hold_push, .publish = hold_publish,
};

static void held_write(struct hold_probe *p, const char *data, size_t len) {
    backmux_screen_set_hooks(p->s, &hold_hooks, p);
    backmux_screen_feed(p->s, data, len);
    backmux_screen_set_hooks(p->s, NULL, NULL);
}

static void test_split_holds(void) {
    const char *orders[] = {
        "\033[?2026h\033[2J\033[3J\033[HU\r\nV\r\nW\r\nX\r\nY\033[?2026l",
        "\033[2J\033[3J\033[H\033[?2026hU\r\nV\r\nW\r\nX\r\nY\033[?2026l",
    };
    for (int order = 0; order < 2; order++) {
        const char *data = orders[order];
        size_t len = strlen(data);
        /* Every two-part split, plus a read per byte (split == 0). */
        for (size_t split = 0; split <= len; split++) {
            struct backmux_screen *s = backmux_screen_new(3, 10);
            struct hold_probe p = {.s = s};
            feed(s, "A\r\nB\r\nC\r\nD\r\nE");
            uint64_t gen = backmux_screen_pub_gen(s), id;
            CHECK(backmux_screen_view(s, &id), "prime old view");
            for (size_t pos = 0; pos < len;) {
                size_t n = split ? (pos == 0 ? split : len - pos) : 1;
                held_write(&p, data + pos, n);
                pos += n;
                if (pos == len) break;
                const struct backmux_snapshot *v = backmux_screen_view(s, &id);
                CHECK(v && v->cells[0].ch == 'C' && v->cells[10].ch == 'D' && v->cells[20].ch == 'E' &&
                      !p.published && gen == backmux_screen_pub_gen(s), "leak at order %d offset %zu", order, pos);
            }
            CHECK(p.clears == 1 && p.pushed == 2 && p.first == 'U' && p.last == 'V' &&
                  p.published == 1 && p.top == 'W' && backmux_screen_pub_gen(s) == gen + 1,
                  "split %zu order %d did not publish UV and WXY together", split, order);
            backmux_screen_free(s);
        }
    }
}

static void test_implicit_clear(void) {
    struct backmux_screen *s = backmux_screen_new(3, 8);
    struct hold_probe p = {.s = s};
    backmux_screen_set_hooks(s, &hold_hooks, &p);
    feed(s, "old\033[2J\033[H");
    int64_t start = s->sync_since_ms;
    char line[64];
    feed(s, "\033[2J\033[H\033[?2026$p");
    CHECK(take(s, line, sizeof(line)) && !strcmp(line, "\033[?2026;2$y"), "implicit clear advertised DEC sync");
    row_text(s, 0, line, sizeof(line));
    CHECK(!strcmp(line, "old") && !p.clears && !p.published && backmux_screen_sync_due(s, start + 199) == 1,
          "bare ED2 or cursor motion published early");
    CHECK(backmux_screen_sync_due(s, start + 200) == 0 && p.published == 1 && !p.clears && !p.top,
          "ED2 should publish an empty screen and retain history");
    feed(s, "new\033[3J");
    start = s->sync_since_ms;
    CHECK(p.clears == 1 && p.published == 1 && backmux_screen_sync_due(s, start + 199) == 1, "early ED3");
    CHECK(backmux_screen_sync_due(s, start + 200) == 0 && p.published == 2 && p.top == 'n',
          "bare ED3 should only clear history");
    feed(s, "\033[2J\033[H\xe7");
    CHECK(backmux_screen_sync_active(s), "incomplete UTF-8 published an empty frame");
    feed(s, "\x95\x8c");
    CHECK(!backmux_screen_sync_active(s) && p.top == 0x754c, "glyph did not resolve ED2");
    feed(s, "\033[3J\033[H1\r\n2\r\n3\r\n4");
    CHECK(backmux_screen_sync_active(s) && p.pushed == 1, "unbraced refill published at a read boundary");
    backmux_screen_end_sync(s);
    CHECK(p.published == 4 && p.top == '2' && backmux_screen_sync_due(s, start) == -1, "EOF must publish the refill");
    feed(s, "\033[?1049h\033[2J\033[3J\033[?1049l\033[H\033[J");
    CHECK(!backmux_screen_sync_active(s) && p.clears == 2, "alternate clear or ED0 started a primary hold");
    backmux_screen_free(s);
}

/* A short tail redraw and a status-only redraw can precede the actual
 * transcript refill. A broker without scrollback hooks must agree with mux. */
static void test_transcript_prelude(void) {
    for (int hooked = 0; hooked <= 1; hooked++) {
        struct backmux_screen *s = backmux_screen_new(24, 20);
        struct hold_probe p = {.s = s};
        feed(s, "01234567890123456789OLD\033]0;before\007\033[5 q");
        if (hooked) backmux_screen_set_hooks(s, &hold_hooks, &p);
        uint64_t gen = backmux_screen_pub_gen(s);
        feed(s, "\033[2J\033[3J\033[H\033[?2026hrow 495\r\nrow 496\r\nrow 497\r\n\033[?2026l");
        CHECK(backmux_screen_sync_active(s) && !p.published, "tail-only redraw escaped");
        /* Move the synthetic start back so an accidental timer reset is observable. */
        s->sync_since_ms -= 50;
        int64_t start = s->sync_since_ms;
        feed(s, "\033[2J\033[3J\033[H\033[?2026h\033[?1002h\033[?1006h\033[?25l\033]0;after\007\033[2 qstatus\033[?2026l");
        feed(s, "\033[?2026$p");
        char buf[64];
        CHECK(take(s, buf, sizeof(buf)) && !strcmp(buf, "\033[?2026;2$y"), "prelude advertised DEC sync");
        struct backmux_screen_modes modes;
        backmux_screen_modes(s, &modes);
        CHECK(!p.published && backmux_screen_pub_gen(s) == gen && s->sync_since_ms == start &&
              backmux_screen_row_continues(s, 1) && modes.cursor_visible && !modes.mouse &&
              !strcmp(backmux_screen_title(s), "before") && backmux_screen_cursor_style(s) == 5,
              "status redraw replaced committed metadata or extended the deadline");
        struct backmux_snapshot raw;
        CHECK(backmux_screen_capture_live(s, &raw) == 0, "raw prelude capture");
        CHECK(raw.cells->ch == 's' && raw.modes.mouse == BACKMUX_MOUSE_DRAG && !raw.modes.cursor_visible &&
              !(raw.cells[20].flags & BACKMUX_CELL_WRAPPED), "live parser did not advance under hold");
        backmux_snapshot_free(&raw);
        feed(s, "\033[?2026h\033[H");
        for (int r = 0; r < 504; r++) {
            snprintf(buf, sizeof(buf), "%srow %03d", r ? "\r\n" : "", r);
            feed(s, buf);
        }
        CHECK(!p.published && backmux_screen_pub_gen(s) == gen && backmux_screen_sync_due(s, start + 200) > 0,
              "a real refill inherits the full explicit sync interval");
        feed(s, "\033[?2026l");
        row_text(s, 0, buf, sizeof(buf));
        CHECK(!backmux_screen_sync_active(s) && !strcmp(buf, "row 480") && backmux_screen_pub_gen(s) == gen + 1,
              "completed refill hidden or wrong: %s", buf);
        if (hooked) CHECK(p.clears == 2 && p.pushed == 480 && p.published == 1, "wrong staged transcript length");
        backmux_screen_free(s);
    }
}
