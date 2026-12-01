/* console/mux_th.c - a pane's recording, as the workspace reads it: the
 * archive opened read-only, and libth's screen turned into the
 * compositor's. Playback (mux_play.c) and the scrollback (mux_scroll.c)
 * both read the recording the pane's broker writes (record.c). */
#include "mux.h"

static int io_read_at(void *ctx, uint64_t offset, void *data, size_t len) {
    int fd = *(int *)ctx;
    size_t got = 0;
    while (got < len) {
        ssize_t n = pread(fd, (char *)data + got, len - got, (off_t)(offset + got));
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return -1;
        got += (size_t)n;
    }
    return 0;
}

static int io_size(void *ctx, uint64_t *size_out) {
    struct stat st;
    if (fstat(*(int *)ctx, &st) != 0) return -1;
    *size_out = (uint64_t)st.st_size;
    return 0;
}

/* A reader never writes: the calls only a writer makes fail if asked. */
static int io_append(void *ctx, const void *data, size_t len, uint64_t *at) {
    (void)ctx, (void)data, (void)len, (void)at;
    return -1;
}

static int io_nothing(void *ctx) {
    (void)ctx;
    return 0;
}

/* How long to wait for the broker's commit before reading what is there:
 * a broker from before the request ignores it. */
#define MUX_TH_COMMIT_WAIT_MS 300

th_reader *mux_th_open(const struct mux *m, struct pane *p, int *fd,
                       struct mux_history_pending *pending) {
    char path[BACKMUX_PATH_MAX];
    th_reader *r = NULL;
    *fd = -1;
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s.thst", m->store->log_dir, p->id) != 0) return NULL;
    *fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
    struct stat st;
    if (*fd < 0) return NULL;
    if (fstat(*fd, &st) != 0 || !S_ISREG(st.st_mode)) {
        close(*fd);
        *fd = -1;
        return NULL;
    }
    /* The reader retains the caller's file descriptor pointer. */
    th_io io = {.ctx = fd, .append = io_append, .read_at = io_read_at, .size = io_size, .flush = io_nothing, .sync = io_nothing};
    if (th_reader_open(&r, &io) != TH_OK) {
        close(*fd);
        *fd = -1;
        return NULL;
    }
    uint64_t committed_end;
    if (!p->ended && th_reader_committed_end(r, &committed_end) == TH_OK &&
        mux_pane_frame(p, CONSOLE_FRAME_COMMIT, NULL, 0) == 0)
        *pending = (struct mux_history_pending){st.st_size, committed_end, mux_mono_ms() + MUX_TH_COMMIT_WAIT_MS};
    return r;
}

bool mux_th_waiting(struct mux_history_pending *pending, int fd, th_reader *r, int64_t now) {
    if (!pending->deadline) return false;
    struct stat st;
    if (now < pending->deadline && fstat(fd, &st) == 0) {
        if (st.st_size == pending->size) return true;
        pending->size = st.st_size;
        uint64_t committed_end;
        if (th_reader_refresh(r) != TH_OK || th_reader_committed_end(r, &committed_end) != TH_OK ||
            committed_end == pending->committed_end) return true;
    }
    pending->deadline = 0;
    return false;
}
