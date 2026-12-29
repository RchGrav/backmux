/* Extracted reflow, bounds, UTF-8, and DEC Mode 2026 tests for screen_test.c. */

static void test_resize_reflow(void) {
    struct backmux_screen *s = backmux_screen_new(4, 12);
    char line[128];
    feed(s, "first\r\n\033[1;31mabc中e\xcc\x81" "fg\033[0m\r\nthird\r\n$ ");
    backmux_screen_resize(s, 4, 4);
    backmux_screen_resize(s, 2, 3);
    backmux_screen_resize(s, 4, 12);
    row_text(s, 0, line, sizeof(line));
    CHECK(!strcmp(line, "first"), "restore hidden row: %s", line);
    row_text(s, 1, line, sizeof(line));
    CHECK(!strcmp(line, "abc中e\xcc\x81" "fg"), "restore wide glyph and combining mark: %s", line);
    struct backmux_snapshot snap;
    backmux_screen_snapshot(s, &snap);
    CHECK(snap.cells[15].width == 2 && snap.cells[16].width == 0 &&
          (snap.cells[15].attrs & BACKMUX_ATTR_BOLD), "wide character and style after reflow");
    backmux_snapshot_free(&snap);
    feed(s, "ok");
    row_text(s, 3, line, sizeof(line));
    CHECK(!strcmp(line, "$ ok"), "cursor after reflow: %s", line);
    backmux_screen_resize(s, 3, 4);
    feed(s, "\033[2J\033[Hnew");
    backmux_screen_resize(s, 4, 12);
    row_text(s, 0, line, sizeof(line));
    CHECK(!strcmp(line, "new"), "clear must discard hidden rows: %s", line);
    backmux_screen_free(s);

    s = backmux_screen_new(5, 16);
    feed(s, "12345678");
    backmux_screen_resize(s, 5, 4);
    feed(s, "9");
    row_text(s, 2, line, sizeof(line));
    CHECK(!strcmp(line, "9") && backmux_screen_row_continues(s, 2), "wrap at resized edge: %s", line);
    feed(s, "\033[?1049h\033[Habcdefgh\r\nmenu");
    backmux_screen_resize(s, 5, 12);
    row_text(s, 1, line, sizeof(line));
    CHECK(!strcmp(line, "efgh"), "alternate screen keeps its grid: %s", line);
    feed(s, "\033[?1049l");
    row_text(s, 0, line, sizeof(line));
    CHECK(!strcmp(line, "123456789"), "primary screen behind alternate: %s", line);
    backmux_screen_free(s);
}

static void test_screen_dimension_bounds(void) {
    struct backmux_screen *s = backmux_screen_new(2, 2);
    int rows = 0, cols = 0;
    backmux_screen_resize(s, 2000, 3000);
    backmux_screen_size(s, &rows, &cols);
    CHECK(rows == 1000 && cols == 1000, "screen dimensions are bounded: %dx%d", rows, cols);
    struct backmux_snapshot snap;
    CHECK(backmux_screen_snapshot(s, &snap) == 0, "bounded screen has a valid snapshot");
    CHECK(snap.rows == 1000 && snap.cols == 1000, "snapshot dimensions are bounded");
    backmux_snapshot_free(&snap);
    backmux_screen_free(s);
}

static void test_utf8_boundaries(void) {
    uint32_t cp;
    CHECK(comp_utf8_next("\xf4\x8f\xbf\xbf", 4, &cp) == 4 && cp == 0x10ffff, "last Unicode scalar");
    CHECK(comp_utf8_next("✓", 3, &cp) == 3 && cp == 0x2713, "UTF-8 check mark");
    CHECK(comp_utf8_next("\xe2\x9c", 2, &cp) == 1 && cp == 0xfffd, "incomplete input");
    CHECK(comp_utf8_next("\xe0\x80\x80", 3, &cp) == 1 && cp == 0xfffd, "overlong character");
    CHECK(comp_utf8_next("\xed\xa0\x80", 3, &cp) == 1 && cp == 0xfffd, "UTF-16 surrogate");
    CHECK(comp_utf8_next("\xf4\x90\x80\x80", 4, &cp) == 1 && cp == 0xfffd, "out of range");
}

static void snap_row_text(const struct backmux_snapshot *snap, int row, char *out, size_t n) {
    size_t k = 0;
    int end = snap->cols;
    while (end > 0 && (snap->cells[(size_t)row * snap->cols + end - 1].ch == 0 ||
                       snap->cells[(size_t)row * snap->cols + end - 1].ch == ' '))
        end--;
    for (int c = 0; c < end && k + 4 < n; c++) {
        uint32_t ch = snap->cells[(size_t)row * snap->cols + c].ch;
        out[k++] = (char)(ch ? ch : ' ');
    }
    out[k] = '\0';
}

static void check_display_cursor(struct backmux_screen *s) {
    struct backmux_snapshot snap;
    int row = -1, col = -1;
    bool visible = false;
    if (backmux_screen_snapshot(s, &snap) != 0) {
        CHECK(0, "cursor reference snapshot failed");
        return;
    }
    CHECK(backmux_screen_display_cursor(s, &row, &col, &visible) &&
          row == snap.cursor_row && col == snap.cursor_col && visible == snap.modes.cursor_visible,
          "display cursor differs from published screen at %d,%d", row, col);
    backmux_snapshot_free(&snap);
}

static void test_redundant_sync_reset(void) {
    const char input[] = "b\033[?2026l";
    for (size_t split = 1; split < sizeof(input); split++) {
        struct backmux_screen *s = backmux_screen_new(2, 8);
        uint64_t id, same;
        feed(s, "a");
        CHECK(backmux_screen_view(s, &id), "prime cached view");
        uint64_t before = backmux_screen_pub_gen(s);
        backmux_screen_feed(s, input, split);
        backmux_screen_feed(s, input + split, sizeof(input) - 1 - split);
        CHECK(backmux_screen_pub_gen(s) == before + 1, "visible prefix published once at split %zu", split);
        const struct backmux_snapshot *view = backmux_screen_view(s, &same);
        struct backmux_snapshot owned;
        if (backmux_screen_snapshot(s, &owned) == 0) {
            CHECK(view && same == id && owned.cells[1].ch == 'b' && view->cells[1].ch == owned.cells[1].ch &&
                  view->cursor_col == owned.cursor_col, "cached view differs after redundant reset at split %zu", split);
            backmux_snapshot_free(&owned);
        } else CHECK(0, "reference snapshot failed");
        backmux_screen_free(s);
    }
}

static void test_synchronized_update_2026(void) {
    struct backmux_screen *s = backmux_screen_new(4, 24);
    struct backmux_snapshot snap;
    char line[64], reply[64];
    size_t rlen;

    feed(s, "OLD");
    feed(s, "\033[?2026$p");
    rlen = backmux_screen_take_output(s, reply, sizeof(reply) - 1);
    reply[rlen] = '\0';
    CHECK(!strcmp(reply, "\033[?2026;2$y"), "DECRPM inactive reply: %s", reply);

    uint64_t id, same;
    const struct backmux_snapshot *view = backmux_screen_view(s, &id);
    CHECK(view && id && view == backmux_screen_view(s, &same) && id == same, "stable published view");
    const struct backmux_cell *storage = view->cells;
    /* Split ?2026h latches snapshot and freezes pub_gen across partial writes. */
    uint64_t g0 = backmux_screen_pub_gen(s);
    feed(s, "\033[?20");
    feed(s, "26h\033[2J\033[HPART1");
    CHECK(backmux_screen_sync_active(s), "sync active after split ?2026h");
    CHECK(backmux_screen_pub_gen(s) == g0, "pub_gen unchanged while sync open");
    view = backmux_screen_view(s, &same);
    CHECK(view && same == id && view->cells[0].ch == 'O', "view honors the open latch");
    CHECK(backmux_screen_snapshot(s, &snap) == 0, "snapshot valid during sync");
    snap_row_text(&snap, 0, line, sizeof(line));
    backmux_snapshot_free(&snap);
    CHECK(!strcmp(line, "OLD"), "snapshot latched pre-sync frame: %s", line);

    feed(s, "\033[?2026$p");
    rlen = backmux_screen_take_output(s, reply, sizeof(reply) - 1);
    reply[rlen] = '\0';
    CHECK(!strcmp(reply, "\033[?2026;1$y"), "DECRPM active reply: %s", reply);

    feed(s, " PART2");
    CHECK(backmux_screen_pub_gen(s) == g0, "pub_gen still frozen on second chunk");
    feed(s, "\033[?2026l");
    CHECK(!backmux_screen_sync_active(s), "sync cleared on ?2026l");
    CHECK(backmux_screen_pub_gen(s) > g0, "pub_gen advances on ?2026l");
    row_text(s, 0, line, sizeof(line));
    view = backmux_screen_view(s, &same);
    CHECK(view && same == id && view->cells == storage && storage[0].ch == 'P', "release updates in place");
    CHECK(!strcmp(line, "PART1 PART2"), "released frame visible: %s", line);

    /* Combined ?25;2026h opens sync; ESC c (RIS) releases it. */
    uint64_t g1 = backmux_screen_pub_gen(s);
    feed(s, "\033[?25;2026h\033[HHELD");
    CHECK(backmux_screen_sync_active(s), "combined ?25;2026h activates sync");
    feed(s, "\033c");
    CHECK(!backmux_screen_sync_active(s) && backmux_screen_pub_gen(s) > g1, "RIS clears sync");

    /* Resize keeps active sync latched and resizes held snapshot. */
    uint64_t g2 = backmux_screen_pub_gen(s);
    feed(s, "\033[?2026h\033[2J\033[HWAIT");
    backmux_screen_resize(s, 5, 24);
    uint64_t g2_after_resize = backmux_screen_pub_gen(s);
    CHECK(backmux_screen_sync_active(s) && g2_after_resize > g2,
          "resize keeps sync active and updates geometry gen");
    CHECK(backmux_screen_snapshot(s, &snap) == 0 && snap.rows == 5 && snap.cols == 24,
          "resized held snapshot matches new dimensions");
    backmux_snapshot_free(&snap);
    feed(s, " MORE");
    CHECK(backmux_screen_pub_gen(s) == g2_after_resize,
          "pub_gen stays frozen across writes after resize during sync");
    feed(s, "\033[?2026l");
    CHECK(!backmux_screen_sync_active(s) && backmux_screen_pub_gen(s) > g2_after_resize,
          "sync closes on ?2026l after resize");
    row_text(s, 0, line, sizeof(line));
    CHECK(!strcmp(line, "WAIT MORE"), "post-resize frame released atomically: %s", line);

    /* Explicit end_sync (EOF/detach) releases sync. */
    uint64_t g3 = backmux_screen_pub_gen(s);
    feed(s, "\033[?2026h\033[2J\033[HFINAL");
    backmux_screen_end_sync(s);
    CHECK(!backmux_screen_sync_active(s) && backmux_screen_pub_gen(s) > g3, "end_sync clears sync");
    row_text(s, 0, line, sizeof(line));
    CHECK(!strcmp(line, "FINAL"), "end_sync exposes final frame: %s", line);

    feed(s, "\033[?25h\033[1;1H中e\xcc\x81");
    check_display_cursor(s);
    feed(s, "\033[?2026h\033[?25l\033[3;6H");
    check_display_cursor(s);
    backmux_screen_resize(s, 2, 3);
    check_display_cursor(s);
    feed(s, "\033[?2026l");
    check_display_cursor(s);
    feed(s, "\033[?1049h\033[?25h\033[Habc");
    check_display_cursor(s);
    feed(s, "\033[?1049l");
    check_display_cursor(s);
    int row = -1, col = -1;
    bool visible = true;
    CHECK(!backmux_screen_display_cursor(NULL, &row, &col, &visible) &&
          row == -1 && col == -1 && visible, "invalid screen changed cursor");
    backmux_screen_free(s);
}

/* Exercise the same borrowed journal consumed by the retained compositor.
 * Update a separate shadow exclusively through published ranges and compare
 * every frame to a fresh decode, including overlapping and reverse moves. */
static void test_display_deltas(void) {
    struct backmux_screen *s = backmux_screen_new(5, 19);
    struct backmux_cell shadow[5 * 19] = {0};
    uint64_t id = 0;
    const char *batches[] = {
        "one\r\ntwo\r\nthree\r\nfour\r\nfive",
        "\033[3;7HX", "\033[5;1H\r\n0012\r\n0013",
        "\033[1;1H\033M\033M", "\033[2;4r\033[2;1H\033[2L\033[1M",
        "\033[r\033[H界e\314\201\033[31mred\033[0m", "\033[1;2H\033[P",
        "\033[?1049h\033[2J\033[Halt", "\033[?1049l",
        "\033[?2026h\033[5;1H\r\nhidden", "\033[?2026l",
        "\033[H\033[2J\033[5;1H", "0123456789012345678901234567890123456789",
        "\033[1;1H\033[3@\033[4P", "\033[2;4r\033[4;1H\n\033[2;1H\033M",
    };
    for (size_t i = 0; i < sizeof(batches) / sizeof(*batches); i++) {
        uint64_t prev = backmux_screen_pub_gen(s), base = 0;
        feed(s, batches[i]);
        const struct backmux_snapshot *view = backmux_screen_view(s, &id);
        const struct backmux_row_damage *delta = backmux_screen_delta(s, &base);
        if (i == 1)
            CHECK(delta && base == prev && delta[2].first == 6 && delta[2].end == 7 &&
                  !delta[0].end && !delta[1].end && !delta[3].end && !delta[4].end, "single cell damage");
        struct backmux_snapshot reference;
        if (!view || backmux_screen_snapshot(s, &reference)) {
            CHECK(0, "snapshot failed at batch %zu", i);
            break;
        }
        if (delta && base == prev) {
            for (int r = 0; r < 5; r++) {
                size_t start = r * 19 + delta[r].first;
                memcpy(shadow + start, view->cells + start, (delta[r].end - delta[r].first) * sizeof(*shadow));
            }
        } else memcpy(shadow, view->cells, sizeof(shadow));
        CHECK(!memcmp(shadow, reference.cells, sizeof(shadow)), "published damage disagrees with VT at batch %zu", i);
        backmux_snapshot_free(&reference);
    }
    backmux_screen_free(s);
}
