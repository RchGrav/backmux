/* console/mux_th.c - a pane's recording, as the workspace reads it
 * (mux_th.h): the archive the pane's broker writes (record.c), opened
 * read-only, here or on the pane's machine. */
#include "mux_th.h"
#include "link_files.h"
#include "th_rec.h"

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
 * a broker from before the request ignores it. Another machine's commit
 * comes back over the stream, and its size is asked for at most each
 * LINK_ASK_MS. */
#define MUX_TH_COMMIT_WAIT_MS 300
#define LINK_COMMIT_WAIT_MS 2000
#define LINK_ASK_MS 100
#define LINK_CONNECT_MS 20000 /* the machine's command connects first */

bool mux_th_linked(const struct mux_th_src *src) { return src->link != NULL; }

static int archive_size(struct mux_th_src *src, uint64_t *size) {
    if (src->link) return src->io.size(src->io.ctx, BACKMUX_RECORDING_THST, size);
    struct stat st;
    if (fstat(src->fd, &st) != 0) return -1;
    *size = (uint64_t)st.st_size;
    return 0;
}

static th_reader *open_here(const struct mux *m, const struct pane *p, struct mux_th_src *src) {
    char path[BACKMUX_PATH_MAX];
    th_reader *r = NULL;
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s.thst", m->store->log_dir, p->id) != 0) return NULL;
    src->fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
    struct stat st;
    if (src->fd < 0) return NULL;
    if (fstat(src->fd, &st) != 0 || !S_ISREG(st.st_mode)) {
        close(src->fd);
        src->fd = -1;
        return NULL;
    }
    /* The reader retains the pointer to the caller's file descriptor. */
    th_io io = {.ctx = &src->fd, .append = io_append, .read_at = io_read_at, .size = io_size, .flush = io_nothing, .sync = io_nothing};
    if (th_reader_open(&r, &io) != TH_OK) {
        close(src->fd);
        src->fd = -1;
        return NULL;
    }
    return r;
}

/* The commit is asked for once the stream is up: the bytes pass through
 * it (docs/linked-workspaces.md, section 10, rule 4). */
th_reader *mux_th_open(const struct mux *m, struct pane *p, struct mux_th_src *src, struct mux_history_pending *pending) {
    th_reader *r;
    *pending = (struct mux_history_pending){0};
    if (!src->link) src->fd = -1;
    if (p->machine[0] && !src->link) {
        if (!(src->link = link_files_open(m->store, p->machine, p->id))) return NULL;
        link_files_io(src->link, &src->io);
        *pending = (struct mux_history_pending){.connecting = true, .deadline = mux_mono_ms() + LINK_CONNECT_MS};
        return NULL;
    }
    if (src->link) r = link_files_ready(src->link) > 0 ? backmux_archive_open_io(&src->io) : NULL;
    else r = open_here(m, p, src);
    uint64_t committed_end, size;
    if (!r || th_reader_committed_end(r, &committed_end) != TH_OK) return r;
    if (src->link) link_files_stable(src->link, BACKMUX_RECORDING_THST, committed_end);
    if (!p->ended && archive_size(src, &size) == 0 && mux_pane_frame(p, CONSOLE_FRAME_COMMIT, NULL, 0) == 0) {
        int64_t now = mux_mono_ms();
        *pending = (struct mux_history_pending){(off_t)size, committed_end,
                                                now + (src->link ? LINK_COMMIT_WAIT_MS : MUX_TH_COMMIT_WAIT_MS), now, false};
    }
    return r;
}

bool mux_th_waiting(struct mux_history_pending *pending, struct mux_th_src *src, th_reader *r, int64_t now) {
    if (!pending->deadline) return false;
    if (pending->connecting) {
        if (now < pending->deadline && link_files_ready(src->link) == 0) return true;
    } else if (now < pending->deadline) {
        if (src->link && now - pending->asked < LINK_ASK_MS) return true;
        pending->asked = now;
        uint64_t size, committed_end;
        if (archive_size(src, &size) == 0) {
            if ((off_t)size == pending->size) return true;
            pending->size = (off_t)size;
            if (!mux_th_refresh(src, r, NULL) || th_reader_committed_end(r, &committed_end) != TH_OK ||
                committed_end == pending->committed_end) return true;
        }
    }
    pending->deadline = 0;
    pending->connecting = false;
    return false;
}

void mux_th_moves(const struct mux *m, const struct pane *p, struct mux_th_src *src, struct backmux_moves *moves) {
    char archive[BACKMUX_PATH_MAX];
    if (src->link) backmux_moves_open_io(moves, &src->io);
    else if (backmux_checked_snprintf(archive, sizeof(archive), "%s/%s.thst", m->store->log_dir, p->id) == 0)
        backmux_moves_open(moves, archive);
    uint64_t stable;
    if (src->link && moves->play && th_play_kept_end(moves->play, &stable) == TH_OK)
        link_files_stable(src->link, BACKMUX_RECORDING_TH5, stable);
}

bool mux_th_refresh(struct mux_th_src *src, th_reader *r, struct backmux_moves *moves) {
    uint64_t stable;
    if (moves) {
        backmux_moves_refresh(moves);
        if (src->link && moves->play && th_play_kept_end(moves->play, &stable) == TH_OK)
            link_files_stable(src->link, BACKMUX_RECORDING_TH5, stable);
    }
    if (th_reader_refresh(r) != TH_OK) return false;
    if (src->link && th_reader_committed_end(r, &stable) == TH_OK) link_files_stable(src->link, BACKMUX_RECORDING_THST, stable);
    return true;
}

void mux_th_close(struct mux_th_src *src) {
    if (src->fd >= 0) close(src->fd);
    link_files_close(src->link);
    *src = (struct mux_th_src){.fd = -1};
}
