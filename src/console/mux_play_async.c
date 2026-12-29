/* Shared async Pinot loading helpers for recording_player, mux_play, and mux_scroll. */
#include "mux_play_async.h"
#include "backmux/core.h"

static int runs_read_at(void *ctx, uint64_t offset, void *data, size_t len) {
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

static int runs_size(void *ctx, uint64_t *size_out) {
    struct stat st;
    if (fstat(*(int *)ctx, &st) != 0) return -1;
    *size_out = (uint64_t)st.st_size;
    return 0;
}

static int runs_append(void *ctx, const void *data, size_t len, uint64_t *at) {
    (void)ctx, (void)data, (void)len, (void)at;
    return -1;
}

static int runs_noop(void *ctx) {
    (void)ctx;
    return 0;
}

bool mux_play_pinot_path(const char *runs_path, char *out, size_t n) {
    if (!runs_path) return false;
    size_t len = strlen(runs_path);
    if (len < 6 || strcmp(runs_path + len - 5, ".runs") != 0) return false;
    return backmux_checked_snprintf(out, n, "%.*s.pinot", (int)(len - 5), runs_path) == 0;
}

th_reader *mux_play_open_runs_file(const char *runs_path, int *fd_out) {
    *fd_out = -1;
    if (!runs_path || !*runs_path) return NULL;
    int fd = open(runs_path, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return NULL;
    struct stat st;
    if (fstat(fd, &st) != 0 || !S_ISREG(st.st_mode)) {
        close(fd);
        return NULL;
    }
    *fd_out = fd;
    th_io io = {
        .ctx = fd_out,
        .append = runs_append,
        .read_at = runs_read_at,
        .size = runs_size,
        .flush = runs_noop,
        .sync = runs_noop,
    };
    th_reader *r = NULL;
    th_status st_open = th_reader_open(&r, &io);
    if (st_open != TH_OK) {
        close(fd);
        *fd_out = -1;
        errno = st_open == TH_ERR_UNSUPPORTED ? EPROTONOSUPPORT : st_open == TH_ERR_IO ? EIO : EINVAL;
        return NULL;
    }
    return r;
}

void mux_play_draw_loading(struct compositor *comp, int row, int col, int rows, int cols,
                           const char *label) {
    if (!comp || rows < 1 || cols < 1) return;
    static const struct comp_style ST_BG = {0, -1, -1};
    static const struct comp_style ST_TITLE = {BACKMUX_ATTR_BOLD, 252, -1};
    static const struct comp_style ST_HINT = {0, 244, -1};
    for (int r = 0; r < rows; r++) comp_fill(comp, row + r, col, cols, &ST_BG);
    const char *msg = label && *label ? label : "Loading recording...";
    int mlen = (int)strlen(msg);
    int mr = row + rows / 2;
    int mc = col + (mlen < cols ? (cols - mlen) / 2 : 0);
    comp_text(comp, mr, mc, cols, msg, (size_t)mlen, &ST_TITLE);
    if (rows >= 3) {
        static const char hint[] = "Esc / q: cancel";
        int hlen = (int)(sizeof(hint) - 1);
        int hc = col + (hlen < cols ? (cols - hlen) / 2 : 0);
        comp_text(comp, mr + 1, hc, cols, hint, (size_t)hlen, &ST_HINT);
    }
}

bool mux_play_async_start(struct mux_play_async *a, const char *log_dir, const char *id) {
    if (backmux_checked_snprintf(a->pinot_path, sizeof(a->pinot_path), "%s/%s.pinot", log_dir, id) != 0 ||
        !backmux_path_exists(a->pinot_path))
        return false;
    if (!a->loader && !(a->loader = th_play_loader_new())) return false;
    uint64_t gen = th_play_loader_open(a->loader, a->pinot_path, 0);
    if (gen == 0) return false;
    a->loading = true;
    a->reloading = false;
    a->load_gen = gen;
    return true;
}

void mux_play_async_refresh(struct mux_play_async *a, th_play *play) {
    if (!a->loader || !play) return;
    bool needs_reload = false;
    if ((th_play_refresh_incremental(play, &needs_reload) != TH_OK || needs_reload) && !a->reloading) {
        uint64_t gen = th_play_loader_open(a->loader, a->pinot_path, 0);
        if (gen != 0) {
            a->reloading = true;
            a->load_gen = gen;
        }
    }
}

int mux_play_async_poll(struct mux_play_async *a, struct backmux_moves *moves) {
    if (!a->loader || (!a->loading && !a->reloading)) return 0;
    th_play *play = NULL;
    th_status status = TH_OK;
    uint64_t gen = 0;
    if (th_play_loader_take(a->loader, &play, &status, &gen) != 1) return 0;
    if (gen != a->load_gen) {
        if (play) th_play_close(play);
        return 0;
    }
    bool init = a->loading;
    a->loading = a->reloading = false;
    if (status == TH_OK && play) {
        if (moves->play) th_play_close(moves->play);
        moves->play = play;
        return init ? 1 : 2;
    }
    if (play) th_play_close(play);
    if (init) moves->unsupported = (status == TH_ERR_UNSUPPORTED);
    return init ? -1 : 0;
}

int mux_play_async_fd(const struct mux_play_async *a) {
    return a && a->loader && (a->loading || a->reloading) ? th_play_loader_fd(a->loader) : -1;
}

void mux_play_async_close(struct mux_play_async *a) {
    if (a && a->loader) {
        th_play_loader_free(a->loader);
        a->loader = NULL;
    }
}

void mux_play_apply_cursor_style(const th_cursor *cursor, bool playing, uint64_t elapsed_ns,
                                 struct comp_want *want) {
    if (playing) {
        /* Playhead drives blink phase so blink rate scales with playback speed. */
        want->cursor_style = 2 * (cursor->shape + 1);
        want->cursor_visible = !cursor->blink || elapsed_ns % TH_SECOND_NS < TH_SECOND_NS / 2;
    } else {
        /* While paused, let the terminal blink naturally when cursor blink is enabled. */
        want->cursor_style = 2 * cursor->shape + (cursor->blink ? 1 : 2);
        want->cursor_visible = true;
    }
}
