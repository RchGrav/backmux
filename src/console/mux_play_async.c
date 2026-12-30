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

bool mux_play_async_start(struct mux_play_async *a, const char *log_dir, const char *id, uint64_t run_start) {
    if (backmux_checked_snprintf(a->pinot_path, sizeof(a->pinot_path), "%s/%s.pinot", log_dir, id) != 0 ||
        !backmux_path_exists(a->pinot_path))
        return false;
    if (!a->loader && !(a->loader = th_play_loader_new())) return false;
    return mux_play_async_open(a, run_start, 0);
}

bool mux_play_async_open(struct mux_play_async *a, uint64_t run, uint64_t at) {
    uint64_t gen = th_play_loader_open_at(a->loader, a->pinot_path, run, at, a->rows);
    if (!gen) return false;
    a->loading = true;
    a->reloading = a->seeking = a->has_preview = false;
    a->target = at;
    a->up = 0;
    a->load_gen = gen;
    return true;
}

/* Retain the last picture until the requested generation becomes readable.
 * A redraw of the same cut must never cancel its own decode. */
static bool request(struct mux_play_async *a, th_play *play, uint64_t at,
                    uint16_t rows, uint16_t cols, uint64_t up) {
    if (!a->loader) return true;
    if (a->seeking && a->target == at && a->rows == rows && a->cols == cols && a->up == up)
        return false;
    a->rows = rows;
    a->cols = cols;
    a->target = at;
    a->up = up;
    if (th_play_window_ready(play, at, rows, up)) {
        if (a->seeking) th_play_loader_cancel(a->loader);
        a->seeking = a->has_preview = false;
        return true;
    }
    a->load_gen = th_play_loader_seek(a->loader, play, at, rows, cols, up, false);
    a->seeking = a->load_gen != 0;
    a->reloading = false;
    return false;
}

bool mux_play_async_ready(struct mux_play_async *a, const struct backmux_moves *moves, uint64_t at, int rows, int cols) {
    uint64_t up = a->seeking ? a->up : moves->history_up;
    return request(a, moves->play, at, (uint16_t)rows, (uint16_t)cols, up);
}

void mux_play_reset_scroll(struct mux_play_async *a, struct backmux_moves *moves) {
    if (a->seeking && a->up) {
        th_play_loader_cancel(a->loader);
        a->seeking = false;
    }
    a->up = 0;
    if (moves->history_up && moves->play) {
        bool changed;
        (void)th_play_wheel(moves->play, 0, 0, -INT32_MAX, &changed);
        moves->history_up = 0;
    }
}

bool mux_play_async_scroll(struct mux_play_async *a, struct backmux_moves *moves, uint64_t at, int delta) {
    uint64_t base = a->seeking ? a->up : moves->history_up;
    int64_t up = (int64_t)base + delta;
    if (up < 0) up = 0;
    if (!request(a, moves->play, at, a->rows, a->cols, (uint64_t)up)) return false;
    int64_t step = up - (int64_t)moves->history_up;
    bool changed = false;
    if (step > INT32_MAX) step = INT32_MAX;
    if (step < -INT32_MAX) step = -INT32_MAX;
    if (th_play_wheel(moves->play, 0, 0, (int)step, &changed) != TH_OK || !changed) return false;
    (void)th_play_scrollbar(moves->play, &moves->history_rows, &moves->history_up);
    return true;
}

void mux_play_async_refresh(struct mux_play_async *a, const struct backmux_moves *moves) {
    if (!a->loader || !moves || !moves->play || a->seeking || a->loading || a->reloading) return;
    uint64_t up = a->seeking ? a->up : moves->history_up;
    uint64_t gen = th_play_loader_seek(a->loader, moves->play, a->target, a->rows, a->cols, up, true);
    if (gen) {
        a->reloading = true;
        a->load_gen = gen;
    }
}

int mux_play_async_poll(struct mux_play_async *a, struct backmux_moves *moves) {
    if (!a->loader || (!a->loading && !a->reloading && !a->seeking)) return 0;
    th_play *play = NULL;
    th_status status = TH_OK;
    uint64_t gen = 0;
    if (th_play_loader_take_any(a->loader, &play, &status, &gen) != 1) return 0;
    if (gen != a->load_gen) {
        if (a->seeking && gen < a->load_gen && status == TH_OK && play) {
            if (moves->play) th_play_close(moves->play);
            moves->play = play;
            a->preview_at = th_play_target_time(play);
            a->has_preview = a->preview_at != 0;
            return 3;
        }
        if (play) th_play_close(play);
        return 0;
    }
    bool init = a->loading, seek = a->seeking;
    a->loading = a->reloading = a->seeking = a->has_preview = false;
    if (status == TH_OK && play) {
        if (moves->play) th_play_close(moves->play);
        moves->play = play;
        return init ? 1 : seek ? 3 : 2;
    }
    if (play) th_play_close(play);
    if (init) moves->unsupported = (status == TH_ERR_UNSUPPORTED);
    return init || seek ? -1 : 0;
}

int mux_play_async_fd(const struct mux_play_async *a) {
    return a && a->loader && (a->loading || a->reloading || a->seeking) ? th_play_loader_fd(a->loader) : -1;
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

int mux_play_page_key(const unsigned char *k, size_t n) {
    if (n < 4 || k[0] != 0x1b || k[1] != '[' || (k[2] != '5' && k[2] != '6') || k[n - 1] != '~') return 0;
    if (n != 4 && !(n == 6 && k[3] == ';')) return 0;
    return k[2] == '5' ? 1 : -1;
}

void mux_play_fit_frame(struct backmux_snapshot *frame, th_cursor *cursor, int rows) {
    /* The transport occupies one row. At native size keep the actual
     * recorded grid, including an input line on the final row. */
    if (frame->rows == rows && frame->rows > 1 && cursor->row > 0) {
        unsigned last = frame->rows - 1, cols = frame->cols;
        const struct backmux_cell *bottom = frame->cells + last * cols;
        bool shift = cursor->row >= last;
        for (unsigned x = 0; !shift && x < cols; x++)
            shift = bottom[x].ch > ' ' || !(bottom[x].flags & BACKMUX_CELL_BG_DEFAULT);
        if (shift) {
            memmove(frame->cells, frame->cells + cols, last * cols * sizeof(*bottom));
            frame->rows--;
            cursor->row--;
        }
    }
}
