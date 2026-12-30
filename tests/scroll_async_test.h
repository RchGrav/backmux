/* Exercise the compositor API with the real archive worker stalled. Each
 * blit starts with an empty compositor so a no-op cannot pass for retention. */
static uint64_t async_now_us(void) {
    struct timespec now;
    assert(clock_gettime(CLOCK_MONOTONIC, &now) == 0);
    return (uint64_t)now.tv_sec * 1000000 + (uint64_t)now.tv_nsec / 1000;
}

static uint64_t max_compositor_us;

/* Ready pages and teardown never wait for archive work. */
#if defined(__SANITIZE_ADDRESS__)
#define HOT_SCROLL_US 1000
#elif defined(__has_feature)
#if __has_feature(address_sanitizer)
#define HOT_SCROLL_US 1000
#endif
#endif
#ifndef HOT_SCROLL_US
#define HOT_SCROLL_US 500
#endif

static void check_latency(uint64_t elapsed, const char *operation, uint64_t limit) {
    if (elapsed > max_compositor_us) max_compositor_us = elapsed;
    if (elapsed > limit) fprintf(stderr, "%s took %" PRIu64 " us\n", operation, elapsed);
    assert(elapsed <= limit);
}

static void async_latency(uint64_t start, const char *operation) {
    check_latency(async_now_us() - start, operation, 5 * 1000 - 1);
}

static bool async_blit(struct mux *m, int held, int requested) {
    struct pane *p = m->active;
    comp_begin(m->comp, NULL);
    uint64_t start = async_now_us();
    assert(mux_scroll_blit(m, p));
    async_latency(start, "blit");
    const struct mux_scroll *s = m->scroll;
    bool committed = s->ready && s->drawn && s->drawn_spatial_up == s->spatial_up && s->frame.cols == p->cols;
    int first = committed ? requested : held;
    assert(first >= 0);
    const struct backmux_cell *cells = comp_frame_cells(m->comp);
    for (int r = 0; r < p->rows; ++r) {
        const struct backmux_cell *line = cells + (size_t)r * p->cols;
        if (line[0].ch != 'R' || line[1].ch != (uint32_t)('0' + (first + r) / 10) ||
            line[2].ch != (uint32_t)('0' + (first + r) % 10)) {
            fprintf(stderr, "expected R%02d, got %c%c%c (held=%d requested=%d committed=%d)\n",
                    first + r, (int)line[0].ch, (int)line[1].ch, (int)line[2].ch, held, requested, committed);
            assert(false);
        }
        /* Nothing else in the pane except the transient scrollbar. */
        for (int x = 3; x < p->cols - 1; ++x) assert(line[x].ch == ' ');
    }
    return committed;
}

static void async_growth(struct mux *m) {
    uint64_t start = async_now_us();
    mux_scroll_growth(m);
    async_latency(start, "growth");
    assert(m->scroll);
}

static void async_wait_for(struct mux *m, uint64_t since, int held, int requested) {
    uint64_t deadline = since + 5000000;
    for (;;) {
        struct pollfd fd = {.fd = mux_scroll_loader_fd(m), .events = POLLIN};
        uint64_t now = async_now_us();
        assert(fd.fd >= 0 && now < deadline);
        int result = poll(&fd, 1, (int)((deadline - now + 999) / 1000));
        if (result < 0 && errno == EINTR) continue;
        assert(result == 1 && (fd.revents & POLLIN));
        async_growth(m);
        if (async_blit(m, held, requested)) break;
    }
    /* A missing test hook or accidentally warm request cannot pass. */
    assert(async_now_us() - since >= 250000);
}

static void async_wheel(struct mux *m, bool up) {
    uint64_t start = async_now_us();
    assert(mux_scroll_wheel(m, m->active, up));
    async_latency(start, "wheel");
}

static void async_key(struct mux *m, const char *key) {
    uint64_t start = async_now_us();
    assert(mux_scroll_key(m, (const unsigned char *)key, strlen(key)));
    async_latency(start, "key");
}

#ifdef __APPLE__
#include <mach/notify.h>

/* A joined pthread can still have a Mach thread port during kernel teardown.
 * In this single-threaded fixture require death of every remaining peer,
 * including a port that died between enumeration and registration. */
static void wait_for_thread_exit(mach_port_t task, thread_t thread) {
    mach_port_t notify, previous;
    assert(mach_port_allocate(task, MACH_PORT_RIGHT_RECEIVE, &notify) == KERN_SUCCESS);
    assert(mach_port_request_notification(task, thread, MACH_NOTIFY_DEAD_NAME, 1, notify,
                                         MACH_MSG_TYPE_MAKE_SEND_ONCE, &previous) == KERN_SUCCESS);
    assert(previous == MACH_PORT_NULL);
    mach_dead_name_notification_t event;
    assert(mach_msg(&event.not_header, MACH_RCV_MSG | MACH_RCV_TIMEOUT, 0, sizeof(event),
                    notify, 1000, MACH_PORT_NULL) == MACH_MSG_SUCCESS);
    assert(event.not_header.msgh_id == MACH_NOTIFY_DEAD_NAME && event.not_port == thread);
    assert(mach_port_deallocate(task, event.not_port) == KERN_SUCCESS);
    assert(mach_port_mod_refs(task, notify, MACH_PORT_RIGHT_RECEIVE, -1) == KERN_SUCCESS);
}
#endif

#if defined(__APPLE__) || defined(__linux__)
static int async_resource_count(bool threads) {
#if defined(__APPLE__)
    if (threads) {
        /* Enumerate Mach ports so a joined thread must actually disappear. */
        thread_act_array_t list;
        mach_msg_type_number_t count;
        task_t task = mach_task_self();
        assert(task_threads(task, &list, &count) == KERN_SUCCESS);
        for (mach_msg_type_number_t i = 0; i < count; i++)
            assert(mach_port_deallocate(task, list[i]) == KERN_SUCCESS);
        assert(vm_deallocate(task, (vm_address_t)list, count * sizeof(*list)) == KERN_SUCCESS);
        return (int)count;
    }
    struct proc_fdinfo fds[1024];
    int n = proc_pidinfo(getpid(), PROC_PIDLISTFDS, 0, fds, sizeof(fds));
    assert(n > 0 && n < (int)sizeof(fds));
    return n / (int)sizeof(*fds);
#else
    DIR *d = opendir(threads ? "/proc/self/task" : "/proc/self/fd");
    assert(d);
    int n = 0;
    struct dirent *e;
    while ((e = readdir(d))) n += e->d_name[0] != '.';
    closedir(d);
    return n;
#endif
}

static void async_check_threads(int baseline) {
#ifdef __APPLE__
    if (baseline == 1) {
        thread_act_array_t list;
        mach_msg_type_number_t count;
        task_t task = mach_task_self();
        thread_t self = mach_thread_self();
        assert(task_threads(task, &list, &count) == KERN_SUCCESS);
        for (mach_msg_type_number_t i = 0; i < count; i++) {
            if (list[i] != self && MACH_PORT_VALID(list[i])) wait_for_thread_exit(task, list[i]);
            assert(mach_port_deallocate(task, list[i]) == KERN_SUCCESS);
        }
        assert(mach_port_deallocate(task, self) == KERN_SUCCESS);
        assert(vm_deallocate(task, (vm_address_t)list, count * sizeof(*list)) == KERN_SUCCESS);
    }
#endif
    int after = async_resource_count(true);
    if (after != baseline) fprintf(stderr, "threads before=%d after=%d\n", baseline, after);
    assert(after == baseline);
}

static void async_cancel_cycles(int fds, int threads) {
    for (int i = 0; i < 16; ++i) {
        struct pane p = {.id = "delayed", .rows = 3, .cols = 24};
        struct mux *m = sync_fixture(&p);
        feed(m, &p, "R96\r\nR97\r\nR98");
        mux_scroll_enter(m, 3);
        assert(mux_scroll_loader_fd(m) >= 0);
        mux_scroll_leave(m);
        mux_scroll_enter(m, 6);
        assert(mux_scroll_loader_fd(m) >= 0);
        sync_fixture_free(m);
    }
    th_scroll_drain();
    assert(async_resource_count(false) == fds);
    async_check_threads(threads);
    printf("PASS: 16 cold enter/leave/re-enter/free cycles, fds=%d threads=%d unchanged\n", fds, threads);
}
#endif

static void async_history(void) {
    struct pane p = {.id = "delayed", .rows = 3, .cols = 24};
    assert(mkdir(p.id, 0700) == 0 && chdir(p.id) == 0);
    th_capture *rec = th_capture_new(p.rows, p.cols, 789, NULL, discard_packet);
    assert(rec);
    char data[1024] = "\033[?1002h\033[?1006h\033[?2026h";
    size_t n = strlen(data);
    for (int i = 0; i < 99; ++i)
        n += (size_t)snprintf(data + n, sizeof(data) - n, "%sR%02d", i ? "\r\n" : "", i);
    n += (size_t)snprintf(data + n, sizeof(data) - n, "\033[?2026l");
    assert(n < sizeof(data));
    th_capture_output(rec, data, n, p.rows, p.cols);
    assert(th_capture_finish(rec) && chdir("..") == 0);

    assert(setenv("BACKMUX_TEST_ARCHIVE_DELAY_MS", "300", 1) == 0);
#if defined(__APPLE__) || defined(__linux__)
    /* Establish the baseline before the first worker is created. */
    int fds = async_resource_count(false), threads = async_resource_count(true);
#endif
    struct mux *m = sync_fixture(&p);
    feed(m, &p, "R96\r\nR97\r\nR98");
    assert(!p.live_rows);
    uint64_t start = async_now_us();
    mux_scroll_enter(m, 3);
    async_latency(start, "enter");
    assert(m->scroll && !m->scroll->ready);
    async_blit(m, 96, -1);
    async_wheel(m, true);
    async_growth(m);
    async_blit(m, 96, -1);
    async_wait_for(m, start, 96, 90);
    assert(m->scroll->spatial_max == 96 && m->scroll->spatial_up == 6);

    start = async_now_us();
    async_key(m, "\033[H");
    async_blit(m, 90, -1);
    /* Force a distinct live pane so fallback to live is observable. */
    feed(m, &p, "\033[HLIVE");
    async_growth(m);
    async_blit(m, 90, -1);
    async_wait_for(m, start, 90, 0);

    /* No wait or growth dispatch between gestures. At three rows a wheel
     * moves a full page, while PgDn/PgUp overlap by one row. */
    for (int i = 0; i < 4; ++i) {
        async_wheel(m, i >= 2);
        async_blit(m, -1, (int[]){3, 6, 3, 0}[i]);
    }
    async_key(m, "\033[6~");
    async_blit(m, -1, 2);
    async_key(m, "\033[5~");
    async_blit(m, -1, 0);

    /* A cold scrollbar jump to the middle is superseded by another jump
     * beyond its prefetch radius before the delayed read completes. */
    m->now = mux_mono_ms();
    start = async_now_us();
    assert(mux_scroll_mouse(m, 0, 1, p.cols - 1, false));
    assert(mux_scroll_mouse(m, 0, 1, p.cols - 1, true));
    assert(m->scroll->spatial_up == 48);
    async_blit(m, 0, -1);
    for (int i = 0; i < 8; ++i) async_key(m, "\033[6~");
    async_blit(m, 0, -1);
    async_wait_for(m, start, 0, 64);
    /* Both sides of the new center were cold before the worker woke us. */
    const int around[] = {61, 58, 61, 64, 67, 70, 67, 64};
    for (size_t i = 0; i < sizeof(around) / sizeof(*around); ++i) {
        async_wheel(m, i < 2 || i >= 6);
        async_blit(m, -1, around[i]);
    }

    start = async_now_us();
    p.cols = 27;
    backmux_screen_resize(p.scr, p.rows, p.cols);
    assert(comp_set_size(m->comp, p.rows, p.cols) == 0);
    async_blit(m, 64, -1);
    async_latency(start, "resize");
    async_wait_for(m, start, 64, 64);
    assert(m->scroll->frame.cols == p.cols);
    sync_fixture_free(m);
#if defined(__APPLE__) || defined(__linux__)
    async_cancel_cycles(fds, threads);
#endif
    assert(unsetenv("BACKMUX_TEST_ARCHIVE_DELAY_MS") == 0);
    printf("PASS: 300 ms archive delay, retained frames, supersession, ±2-page prefetch and resize, "
           "max compositor_us=%" PRIu64 "\n", max_compositor_us);
}
