/* Start the stopwatch inside an actual size request, after the worker has
 * passed every cooperative cancellation check. */
#include "link_files.h"

struct blocked_stream {
    int entered[2], interrupt[2];
    unsigned cancelled, released;
    bool owned, returned;
};

static void wait_for_read(int fd) {
    struct pollfd p = {.fd = fd, .events = POLLIN};
    char c;
    assert(poll(&p, 1, 2000) == 1 && read(fd, &c, 1) == 1 && c == 'r');
}

static int blocked_size(void *ctx, int file, uint64_t *size) {
    struct blocked_stream *s = ctx;
    (void)file;
    (void)size;
    struct pollfd p = {.fd = s->interrupt[0], .events = POLLIN};
    assert(write(s->entered[1], "r", 1) == 1);
    int rc = poll(&p, 1, 300);
    if (s->owned) assert(rc == 1 && (p.revents & POLLIN));
    else assert(rc == 0);
    s->returned = true;
    return -1;
}

static int unexpected_read(void *ctx, int file, uint64_t off, void *data, size_t len) {
    (void)ctx;
    (void)file;
    (void)off;
    (void)data;
    (void)len;
    abort();
}

static void signal_stream(void *ctx) {
    struct blocked_stream *s = ctx;
    assert(++s->cancelled == 1);
    assert(write(s->interrupt[1], "x", 1) == 1);
}

static void release_stream(void *ctx) {
    struct blocked_stream *s = ctx;
    assert(s->returned && s->cancelled == 1 && ++s->released == 1);
}

static uint64_t no_probe(void *ctx, th_play *play, uint64_t count, uint32_t rows, uint32_t cols) {
    (void)ctx;
    (void)play;
    (void)count;
    (void)rows;
    (void)cols;
    abort();
}

static void cancel_callback(bool owned, bool explicit_cancel) {
    struct blocked_stream s = {.owned = owned};
    assert(pipe(s.entered) == 0 && pipe(s.interrupt) == 0);
    th_play_io io = {&s, blocked_size, unexpected_read};
    size_t bytes = sizeof(struct backmux_cell);
    th_scroll_worker *w = owned ?
        th_scroll_new_owned(&io, signal_stream, release_stream, bytes, backmux_recording_cells, 0) :
        th_scroll_new(NULL, &io, bytes, backmux_recording_cells, 0);
    assert(w);
    th_scroll_layout(w, 3, 12, 1, 0, NULL, no_probe, release_stream, true);
    wait_for_read(s.entered[0]);
    uint64_t start = async_now_us();
    if (explicit_cancel) {
        th_scroll_cancel(w);
        assert(s.cancelled == (unsigned)owned);
    }
    th_scroll_free(w);
    uint64_t elapsed = async_now_us() - start;
    check_latency(elapsed, "in-flight callback cancellation and free", HOT_SCROLL_US);
    /* The borrowed stream stays alive through this off-compositor barrier. */
    th_scroll_drain();
    uint64_t total = async_now_us() - start;
    assert(s.returned && s.released == (unsigned)owned && s.cancelled == (unsigned)owned);
    if (owned) assert(total < 250000);
    else assert(total >= 250000);
    for (int i = 0; i < 2; i++) {
        close(s.entered[i]);
        close(s.interrupt[i]);
    }
    printf("PASS: %s size callback, %sfree=%" PRIu64 " us, through drain=%" PRIu64 " us\n",
           owned ? "owned" : "300 ms borrowed", explicit_cancel ? "cancel+" : "", elapsed, total);
}

static void cancel_transport(bool leave) {
    int request[2], response[2], entered[2];
    assert(pipe(request) == 0 && pipe(response) == 0 && pipe(entered) == 0);
    struct pane p = {.machine = "test", .rows = 3, .cols = 12};
    struct mux_scroll_cache *cache = mux_scroll_cache_new();
    assert(cache);
    cache->link = link_files_test_open(request[1], response[0], entered[1]);
    assert(cache->link);
    struct mux_scroll s = {.cache = cache, .pane = &p, .rows = 3, .cols = 12, .initial_step = -1};
    struct mux *m = calloc(1, sizeof(*m));
    assert(m);
    m->base[0] = &p;
    assert(mux_scroll_cache_start(m, &s));
    wait_for_read(entered[0]);
    char buf[32];
    assert(read(request[0], buf, sizeof(buf)) == 8 && !memcmp(buf, "s pinot\n", 8));
    /* Leave the reply writer open and silent through cleanup. Only the
     * cancel pipe can interrupt the production 10-second poll. */
    uint64_t start = async_now_us();
    if (leave) {
        mux_scroll_cache_park(m, &s);
        assert(!s.cache && !p.scroll_cache);
    } else mux_scroll_cache_free(cache);
    uint64_t elapsed = async_now_us() - start;
    check_latency(elapsed, "linked cache free", HOT_SCROLL_US);
    struct pollfd eof = {.fd = request[0], .events = POLLIN};
    assert(poll(&eof, 1, 250) == 1 && read(request[0], buf, sizeof(buf)) == 0);
    th_scroll_drain();
    uint64_t total = async_now_us() - start;
    assert(total < 250000);
    free(m);
    close(request[0]);
    close(response[1]);
    close(entered[0]);
    close(entered[1]);
    printf("PASS: linked wait_read cache %s=%" PRIu64 " us, through drain=%" PRIu64 " us\n",
           leave ? "leave" : "free", elapsed, total);
}

static void cancel_io(void) {
    th_scroll_drain();
#if defined(__APPLE__) || defined(__linux__)
    int fds = async_resource_count(false), threads = async_resource_count(true);
#endif
    cancel_callback(false, true);
    cancel_callback(true, true);
    cancel_callback(true, false);
    cancel_transport(false);
    cancel_transport(true);
#if defined(__APPLE__) || defined(__linux__)
    assert(async_resource_count(false) == fds);
    async_check_threads(threads);
    printf("PASS: in-flight cancellation, fds=%d threads=%d unchanged\n", fds, threads);
#endif
}
