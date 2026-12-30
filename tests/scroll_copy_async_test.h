/* Copy more than a cache of archive pages. The initial press pins the
 * document, including the grid below the live ring, until the last wake. */
static void copy_page_wake(struct mux *m) {
    struct pollfd fd = {.fd = mux_scroll_loader_fd(m), .events = POLLIN};
    assert(fd.fd >= 0 && poll(&fd, 1, 5000) == 1 && (fd.revents & POLLIN));
    mux_scroll_growth(m);
}

static void record_copy_history(void) {
    struct pane p = {.rows = 4, .cols = 12, .id = "c0ffee"};
    assert(mkdir(p.id, 0700) == 0 && chdir(p.id) == 0);
    th_capture *rec = th_capture_new(p.rows, p.cols, 789, NULL, discard_packet);
    assert(rec);
    /* R05's continuation is the first row of the third copy page.
     * R74..R77 occur in both sources and must appear exactly once. */
    char data[512] = "\033[?1002h\033[?1006h\033[?2026h";
    for (int i = 0; i <= 81; i++) {
        size_t used = strlen(data);
        int n = snprintf(data + used, sizeof(data) - used, "%sR%02d%s", i ? "\r\n" : "",
                         i, i == 5 ? "abcdeFGHIjk" : "");
        assert(n > 0 && (size_t)n < sizeof(data) - used);
    }
    strcat(data, "\033[?2026l");
    th_capture_output(rec, data, strlen(data), p.rows, p.cols);
    assert(th_capture_finish(rec) && chdir("..") == 0);
}

static void async_copy_history(bool chunked) {
    if (!chunked) record_copy_history();
    struct pane p = {.rows = 4, .cols = 12, .id = "c0ffee"};
    if (chunked) strcpy(p.id, "a11ce");
    struct mux *m = sync_fixture(&p);
    feed(m, &p, "\033[?1002h\033[?1006h\033[?2026hR74\r\nR75\r\nR76\r\nR77\r\nR78\r\nR79\r\nR80\r\nR81\r\n"
                "W12345678901XYZ\r\nR84\r\nR85\r\nR86\033[?2026l");
    assert(bm_live_rows_count(p.live_rows, p.cols) == 9 && backmux_screen_row_continues(p.scr, 0));
    assert(setenv("BACKMUX_TEST_ARCHIVE_DELAY_MS", "5", 1) == 0);
    mux_scroll_enter(m, 1);
    assert(m->scroll && mux_scroll_key(m, (const unsigned char *)"\033[H", 3));
    for (int wakes = 0;; wakes++) {
        assert(mux_scroll_blit(m, &p));
        if (m->scroll->drawn && m->scroll->frame.cells[0].ch == 'R' &&
            m->scroll->frame.cells[1].ch == '0') break;
        assert(wakes < 16);
        copy_page_wake(m);
    }
    assert(m->scroll->prefix == 75 && m->scroll->spatial_up == 84);
    expect_rows(m, 0);
    assert(mux_scroll_mouse(m, 0, 0, 0, false));
    for (int i = 0; i < 27; i++) assert(mux_scroll_key(m, (const unsigned char *)"\033[6~", 4));
    assert(mux_scroll_mouse(m, 32, 3, 2, false));
    for (int i = 0; i < 2; i++) assert(mux_scroll_key(m, (const unsigned char *)"\033[B", 3));
    assert(m->scroll->spatial_up == 1 && mux_scroll_blit(m, &p));
    const struct backmux_cell *bottom = m->scroll->frame.cells;
    assert(bottom[0].ch == 'W' && bottom[12].ch == 'X' && (bottom[12].flags & BACKMUX_CELL_WRAPPED));

    int fds[2], saved = dup(STDOUT_FILENO);
    assert(saved >= 0 && pipe(fds) == 0 && dup2(fds[1], STDOUT_FILENO) >= 0);
    close(fds[1]);
    assert(mux_scroll_mouse(m, 0, 3, 2, true));
    assert(m->scroll->copy && m->scroll->sp_sel);
    feed(m, &p, "\r\nR87\r\nR88\r\nR89\r\nR90");
    struct pollfd clipboard = {.fd = fds[0], .events = POLLIN};
    for (int wakes = 0; m->scroll->copy; wakes++) {
        assert(wakes < 100 && poll(&clipboard, 1, 0) == 0);
        assert(mux_scroll_blit(m, &p));
        if (m->scroll->copy) copy_page_wake(m);
    }
    assert(!m->scroll->sp_sel && dup2(saved, STDOUT_FILENO) >= 0);
    close(saved);
    assert(unsetenv("BACKMUX_TEST_ARCHIVE_DELAY_MS") == 0);

    /* R00..R81, then W12345678901XYZ (no newline at the grid seam),
     * R84 and R85. New streamed rows must not replace the selected ones. */
    static const char expected[] =
        "\033]52;c;UjAwClIwMQpSMDIKUjAzClIwNApSMDVhYmNkZUZHSElqawpSMDYKUjA3ClIwOApSMDkKUjEwClIxMQpSMTIK"
        "UjEzClIxNApSMTUKUjE2ClIxNwpSMTgKUjE5ClIyMApSMjEKUjIyClIyMwpSMjQKUjI1ClIyNgpSMjcKUjI4ClIyOQpS"
        "MzAKUjMxClIzMgpSMzMKUjM0ClIzNQpSMzYKUjM3ClIzOApSMzkKUjQwClI0MQpSNDIKUjQzClI0NApSNDUKUjQ2ClI0"
        "NwpSNDgKUjQ5ClI1MApSNTEKUjUyClI1MwpSNTQKUjU1ClI1NgpSNTcKUjU4ClI1OQpSNjAKUjYxClI2MgpSNjMKUjY0"
        "ClI2NQpSNjYKUjY3ClI2OApSNjkKUjcwClI3MQpSNzIKUjczClI3NApSNzUKUjc2ClI3NwpSNzgKUjc5ClI4MApSODEK"
        "VzEyMzQ1Njc4OTAxWFlaClI4NApSODU=\a";
    char got[sizeof(expected)] = {0};
    assert(read(fds[0], got, sizeof(got)) == (ssize_t)sizeof(expected) - 1);
    assert(!memcmp(got, expected, sizeof(expected)));
    close(fds[0]);
    if (chunked) {
        th_scroll_counters work;
        th_scroll_stats(m->scroll->cache->worker, &work);
        assert(work.chunks_total == 16 && work.chunks_decoded >= 16);
        puts("PASS: exact OSC 52 across 16 chunks, wrapped archive pages, live ring and streaming grid");
    } else puts("PASS: resumable OSC 52 across archive pages, soft wraps, live ring and streaming grid");
    sync_fixture_free(m);
}
