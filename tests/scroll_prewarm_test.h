/* Wait before the first input. The gesture and its first frame must then
 * complete without a wake, using the actual 16-chunk recording. */
static void first_wheel(bool live) {
    struct pane p = {.id = "a11ce", .rows = 4, .cols = 12};
    struct mux *m = sync_fixture(&p);
    if (live) feed(m, &p, "R76\r\nR77\r\n");
    feed(m, &p, "R78\r\nR79\r\nR80\r\nR81");
    if (!live) {
        p.rows = p.cols = 0;
        mux_scroll_cache_prewarm(m, &p);
        assert(!p.scroll_cache);
        m->nparts = 1;
        m->part[0].pane = &p;
        m->part[0].r1 = m->arows = 4;
        m->part[0].c1 = m->tcols = 12;
        mux_place_parts(m);
    } else mux_scroll_cache_prewarm(m, &p);
    assert(p.scroll_cache && p.scroll_cache->worker && p.scroll_cache->loading);
    th_scroll_worker *worker = p.scroll_cache->worker;
    struct pollfd fd = {.fd = th_scroll_fd(worker), .events = POLLIN};
    assert(fd.fd >= 0 && poll(&fd, 1, 5000) == 1 && (fd.revents & POLLIN));
    mux_scroll_cache_prewarm(m, &p);
    assert(p.scroll_cache->worker == worker && !m->scroll);

    uint64_t start = async_now_us();
    assert(mux_scroll_wheel(m, &p, true));
    assert(m->scroll && m->scroll->ready && m->scroll->archive_ready);
    assert(m->scroll->spatial_up == 3 && m->scroll->cache->worker == worker);
    assert(m->scroll->cache->info.overlap == (live ? 2u : 0u));
    th_scroll_counters before, after;
    th_scroll_stats(worker, &before);
    assert(before.chunks_total == 16 && before.chunks_decoded && before.chunks_decoded <= 2);
    expect_rows(m, 75);
    assert(m->scroll->drawn && !m->scroll->page_pending);
    th_scroll_stats(worker, &after);
    assert(before.bytes_read == after.bytes_read && before.chunks_decoded == after.chunks_decoded);
    uint64_t elapsed = async_now_us() - start;
    check_latency(elapsed, "first wheel through blit", HOT_SCROLL_US);
    printf("PASS: first wheel from RAM (%s), %" PRIu64 "/16 chunks, %" PRIu64
           " B background reads, no further reads, %" PRIu64 " us through blit\n",
           live ? "2 live rows" : "no ring", before.chunks_decoded, before.bytes_read, elapsed);
    sync_fixture_free(m);
}

static void prewarm_history(void) {
    first_wheel(false);
    first_wheel(true);
    struct pane p = {.id = "a11ce", .rows = 4, .cols = 12};
    struct mux *m = sync_fixture(&p);
    feed(m, &p, "R78\r\nR79\r\nR80\r\nR81");
    mux_scroll_cache_prewarm(m, &p);
    assert(p.scroll_cache && p.scroll_cache->worker);
    struct pollfd fd = {.fd = th_scroll_fd(p.scroll_cache->worker), .events = POLLIN};
    assert(fd.fd >= 0 && poll(&fd, 1, 5000) == 1 && (fd.revents & POLLIN));
    feed(m, &p, "\033[?2026h");
    assert(mux_scroll_wheel(m, &p, true));
    assert(m->scroll && !m->scroll->ready && mux_scroll_loader_fd(m) < 0);
    feed(m, &p, "\033[?2026l");
    assert(mux_scroll_loader_fd(m) == fd.fd);
    mux_scroll_growth(m);
    expect_rows(m, 75);
    sync_fixture_free(m);
    puts("PASS: prewarmed scrollback waits for synchronized publication");
}
