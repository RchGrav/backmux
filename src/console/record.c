/* Record logical stream lines and spatial terminal changes in a libth archive
 * beside the output log. */
#include "record_internal.h"

/* How long after the last change the broker keeps telling libth the time.
 * libth writes a second two seconds after it ends (A2); four seconds covers
 * the second the change fell in and that delay, and then a still terminal
 * costs nothing. */
#define RECORD_SETTLE_NS (4 * TH_SECOND_NS)

static uint64_t idle_marker_interval(void) {
#ifdef BACKMUX_TESTING
    const char *value = getenv("BACKMUX_TEST_RECORD_IDLE_SECONDS");
    if (value && *value) {
        char *end;
        long seconds = strtol(value, &end, 10);
        if (!*end && seconds >= 5 && seconds <= 3600) return (uint64_t)seconds * TH_SECOND_NS;
    }
#endif
    return 3600 * TH_SECOND_NS;
}

static int io_append(void *ctx, const void *data, size_t len, uint64_t *offset_out) {
    int fd = *(int *)ctx;
    off_t at = lseek(fd, 0, SEEK_END);
    if (at < 0 || backmux_write_all(fd, data, len) != 0) return -1;
    *offset_out = (uint64_t)at;
    return 0;
}

static int io_read_at(void *ctx, uint64_t offset, void *data, size_t len) {
    int fd = *(int *)ctx;
    size_t got = 0;
    while (got < len) {
        ssize_t n = pread(fd, (char *)data + got, len - got, (off_t)(offset + got));
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0) return -1; /* a short read is a failure: the bytes asked for are not there */
        got += (size_t)n;
    }
    return 0;
}

static int io_truncate(void *ctx, uint64_t new_size) { return ftruncate(*(int *)ctx, (off_t)new_size); }

static int io_size(void *ctx, uint64_t *size_out) {
    struct stat st;
    if (fstat(*(int *)ctx, &st) != 0) return -1;
    *size_out = (uint64_t)st.st_size;
    return 0;
}

static int io_flush(void *ctx) {
    (void)ctx; /* every append is a write(): nothing is held back here */
    return 0;
}

static int io_sync(void *ctx) { return fsync(*(int *)ctx); }

static th_io io_of(int *fd) {
    return (th_io){.ctx = fd, .append = io_append, .read_at = io_read_at, .truncate = io_truncate,
                   .size = io_size, .flush = io_flush, .sync = io_sync};
}

static uint64_t clock_ns(clockid_t id) {
    struct timespec ts;
    return clock_gettime(id, &ts) == 0 ? (uint64_t)ts.tv_sec * TH_SECOND_NS + (uint64_t)ts.tv_nsec : 0;
}

/* The time told to libth: the wall clock when this run's recording began,
 * plus the steady clock since. Why not the wall clock throughout: a system
 * sets it back and forward while programs run (measured under WSL: 2.8 s
 * back within 8 s). libth refuses a time that goes back, and a time held
 * still to satisfy it would put seconds of changes on one instant, which
 * playback would then show all at once. */
static uint64_t record_now(struct backmux_recorder *r) {
    uint64_t now = r->base_ns + (clock_ns(CLOCK_MONOTONIC) - r->steady0_ns);
    if (now < r->last_ns) now = r->last_ns;
    r->last_ns = now;
    return now;
}

static th_color color_of(const struct backmux_cell *c, bool fg) {
    uint8_t is_default = fg ? BACKMUX_CELL_FG_DEFAULT : BACKMUX_CELL_BG_DEFAULT;
    uint8_t is_indexed = fg ? BACKMUX_CELL_FG_INDEXED : BACKMUX_CELL_BG_INDEXED;
    const uint8_t *rgb = fg ? c->fg : c->bg;
    if (c->flags & is_default) return (th_color){TH_COLOR_DEFAULT, 0};
    /* The index is kept where the program chose one: playback then draws
     * with the viewer's palette, as the live terminal does. */
    if (c->flags & is_indexed) return (th_color){TH_COLOR_INDEXED, fg ? c->fg_idx : c->bg_idx};
    return (th_color){TH_COLOR_RGB, ((uint32_t)rgb[0] << 16) | ((uint32_t)rgb[1] << 8) | rgb[2]};
}

th_style record_style_of(const struct backmux_cell *c) {
    th_style s = {0};
    if (c->attrs & BACKMUX_ATTR_BOLD) s.flags |= TH_FLAG_BOLD;
    if (c->attrs & BACKMUX_ATTR_DIM) s.flags |= TH_FLAG_FAINT;
    if (c->attrs & BACKMUX_ATTR_ITALIC) s.flags |= TH_FLAG_ITALIC;
    if (c->attrs & BACKMUX_ATTR_BLINK) s.flags |= TH_FLAG_BLINK;
    if (c->attrs & BACKMUX_ATTR_REVERSE) s.flags |= TH_FLAG_REVERSE;
    if (c->attrs & BACKMUX_ATTR_CONCEAL) s.flags |= TH_FLAG_CONCEAL;
    if (c->attrs & BACKMUX_ATTR_STRIKE) s.flags |= TH_FLAG_STRIKE;
    s.underline = (c->attrs & BACKMUX_ATTR_UNDERLINE) ? 1 : 0;
    s.fg = color_of(c, true);
    s.bg = color_of(c, false);
    return s;
}

/* One cell of the broker's screen as libth's cell. `left` and `right` are
 * its neighbours on the row, or NULL at an edge: the second half of a wide
 * glyph carries the first half's style, so both halves draw one background.
 * The screen keeps a half whose other half was overwritten; libth requires
 * the halves as a pair (§5.7), and a terminal erases a wide glyph when
 * either half is overwritten, so such a half is recorded as empty. */
static void set_cell(struct backmux_recorder *r, int row, int col, const struct backmux_cell *c,
                     const struct backmux_cell *left, const struct backmux_cell *right) {
    char text[BACKMUX_CELL_UTF8];
    th_cell cell = {0};
    bool first_half = left && left->width == 2 && left->ch;
    bool second_half = right && right->width == 0;
    if (c->width == 0 && first_half) {
        cell.role = TH_ROLE_CONTINUATION;
        cell.meaningful = 1;
        cell.style = record_style_of(left);
    } else if (c->ch == 0 || c->width == 0 || (c->width == 2 && !second_half)) {
        /* Never written, erased, or half a wide glyph: only its background
         * shows. */
        cell.role = TH_ROLE_EMPTY;
        cell.width = 1;
        cell.style.bg = color_of(c, false);
    } else {
        size_t n = backmux_cell_utf8(c, text);
        cell.role = TH_ROLE_LEADING;
        cell.width = c->width == 2 ? 2 : 1;
        cell.meaningful = 1;
        cell.style = record_style_of(c);
        cell.utf8 = text;
        cell.utf8_len = (uint16_t)n;
    }
    if (th_state_set_cell(r->state, (uint8_t)r->buffer, (uint32_t)row, (uint32_t)col, &cell) != TH_OK) {
        /* A cell libth will not take (a code point it refuses) is recorded
         * as empty and the recording goes on. */
        th_cell empty = {.role = TH_ROLE_EMPTY, .width = 1};
        (void)th_state_set_cell(r->state, (uint8_t)r->buffer, (uint32_t)row, (uint32_t)col, &empty);
    }
}

/* Every row of both buffers is a screen row: on such a row an erased cell
 * and a plain space are one value, so a program that clears a line and one
 * that writes spaces over it record the same thing. */
static int mark_rows(th_state *s, int rows) {
    th_row_meta meta = {.ending = TH_ROW_SPATIAL};
    for (uint8_t buf = 0; buf < 2; buf++)
        for (int row = 0; row < rows; row++)
            if (th_state_set_row_meta(s, buf, (uint32_t)row, &meta) != TH_OK) return -1;
    return 0;
}

/* Brings r->state to the screen as it is now. Returns the cells that
 * differed, or -1. *kind is how libth should file the change. */
static long take_screen(struct backmux_recorder *r, const struct backmux_screen *screen, uint8_t *kind) {
    struct backmux_snapshot snap;
    if (backmux_screen_snapshot(screen, &snap) != 0) return -1;
    long changed = 0;
    bool all = false;
    *kind = TH_EVENT_UPDATE;
    if (snap.rows != r->rows || snap.cols != r->cols) {
        if (th_state_resize(r->state, snap.cols, snap.rows) != TH_OK || mark_rows(r->state, snap.rows) != 0) goto fail;
        r->rows = snap.rows;
        r->cols = snap.cols;
        all = true;
        *kind = TH_EVENT_RESIZE;
    }
    int buffer = snap.modes.alt_screen ? 1 : 0;
    if (buffer != r->buffer) {
        if (th_state_set_active_buffer(r->state, (uint8_t)buffer) != TH_OK) goto fail;
        r->buffer = buffer;
        all = true; /* r->prev holds the other buffer's cells */
        if (*kind == TH_EVENT_UPDATE) *kind = TH_EVENT_BUFFER_SWITCH;
    }
    size_t count = (size_t)snap.rows * snap.cols;
    for (int row = 0; row < snap.rows; row++) {
        const struct backmux_cell *now = snap.cells + (size_t)row * snap.cols;
        const struct backmux_cell *was = all || !r->prev ? NULL : r->prev + (size_t)row * snap.cols;
        if (was && memcmp(now, was, (size_t)snap.cols * sizeof(*now)) == 0) continue;
        for (int col = 0; col < snap.cols; col++) {
            /* The cells beside a changed one are set too: a second half
             * takes its style from the first, and each half is recorded
             * only with the other. */
            bool differs = !was || memcmp(&now[col], &was[col], sizeof(*now)) != 0 ||
                           (col > 0 && memcmp(&now[col - 1], &was[col - 1], sizeof(*now)) != 0) ||
                           (col + 1 < snap.cols && memcmp(&now[col + 1], &was[col + 1], sizeof(*now)) != 0);
            if (!differs) continue;
            set_cell(r, row, col, &now[col], col > 0 ? &now[col - 1] : NULL, col + 1 < snap.cols ? &now[col + 1] : NULL);
            changed++;
        }
    }
    int style = backmux_screen_cursor_style(screen); /* DECSCUSR: 0-2 block, 3-4 underline, 5-6 bar; odd blinks */
    th_cursor cur = {.row = snap.cursor_row < snap.rows ? snap.cursor_row : (uint32_t)snap.rows - 1,
                     .column = snap.cursor_col < snap.cols ? snap.cursor_col : (uint32_t)snap.cols - 1,
                     .shape = (uint8_t)(style <= 2 ? 0 : style <= 4 ? 1 : 2),
                     .blink = (uint8_t)(style == 0 || (style & 1)),
                     .visible = snap.modes.cursor_visible ? 1 : 0};
    if (th_state_set_cursor(r->state, (uint8_t)r->buffer, &cur) != TH_OK ||
        th_state_set_title(r->state, snap.title, strlen(snap.title)) != TH_OK)
        goto fail;
    struct backmux_cell *kept = realloc(r->prev, (count ? count : 1) * sizeof(*kept));
    if (!kept) goto fail;
    memcpy(kept, snap.cells, count * sizeof(*kept));
    r->prev = kept;
    backmux_snapshot_free(&snap);
    return changed;
fail:
    backmux_snapshot_free(&snap);
    return -1;
}

static void record_free(struct backmux_recorder *r) {
    backmux_screen_set_hooks(r->screen, NULL, NULL);
    text_free(&r->text);
    text_free(&r->stderr_text);
    if (r->w) (void)th_writer_close(r->w);
    th_state_destroy(r->state);
    free(r->prev);
    if (r->fd >= 0) close(r->fd);
    free(r);
}

/* A failed recorder stops and lets go: the terminal goes on unrecorded.
 * What it wrote and committed before stays readable. */
static void record_stop(struct backmux_recorder **rp) {
    record_free(*rp);
    *rp = NULL;
}

/* The moment up to which an archive already there is whole; 0 for a new or
 * unreadable one. A new run must not start before it. */
static uint64_t archive_through(int *fd) {
    th_io io = io_of(fd);
    th_reader *reader = NULL;
    uint64_t first = 0, through = 0;
    if (th_reader_open(&reader, &io) != TH_OK) return 0;
    if (th_reader_time_range(reader, &first, &through) != TH_OK) through = 0;
    th_reader_close(reader);
    return through;
}

/* A move of rows since the screen was last recorded. Moves of one region
 * in one direction add up to one (a program scrolling line by line), so the
 * recording can store one scroll. After any other second move the writer
 * compares the two screens, and its motion search can still find a scroll
 * there (libth SPEC.md A15). */
static void record_rows_moved(void *context, int dest, int source, int count) {
    struct backmux_recorder *r = context;
    if (r->text.active || dest < 0 || source < 0 || count <= 0 || dest == source) return;
    if (r->row_moves >= 2) return;
    if (r->row_moves == 1) {
        int top = source < dest ? source : dest, was_top = r->source_row < r->dest_row ? (int)r->source_row : (int)r->dest_row;
        int extent = count + abs(source - dest), was_extent = (int)r->moved_rows + abs((int)r->source_row - (int)r->dest_row);
        int distance = abs(source - dest) + abs((int)r->source_row - (int)r->dest_row);
        bool up = source > dest, was_up = r->source_row > r->dest_row;
        if (top != was_top || extent != was_extent || up != was_up || distance >= extent) {
            r->row_moves = 2;
            return;
        }
        source = up ? top + distance : top;
        dest = up ? top : top + distance;
        count = extent - distance;
    } else {
        r->row_moves = 1;
    }
    r->source_row = (uint32_t)source;
    r->dest_row = (uint32_t)dest;
    r->moved_rows = (uint32_t)count;
}

struct backmux_recorder *backmux_recorder_open(const char *log_path, int logfd, struct backmux_screen *screen,
                                         bool pty, bool split_output, struct backmux_recording_settings recording) {
    size_t ll = log_path ? strlen(log_path) : 0;
    char path[BACKMUX_PATH_MAX];
    if (ll < 5 || strcmp(log_path + ll - 4, ".log") != 0 ||
        backmux_checked_snprintf(path, sizeof(path), "%.*s.thst", (int)(ll - 4), log_path) != 0)
        return NULL;
    struct backmux_recorder *r = calloc(1, sizeof(*r));
    if (!r) return NULL;
    r->screen = screen;
    r->pty = pty;
    r->split_output = split_output;
    r->fd = open(path, O_RDWR | O_NONBLOCK | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    struct stat archive_stat;
    if (r->fd < 0 || fstat(r->fd, &archive_stat) != 0 || !S_ISREG(archive_stat.st_mode)) {
        if (r->fd >= 0) close(r->fd);
        free(r);
        return NULL;
    }
    /* Under sudo the archive in a person's store stays that person's, as
     * the log beside it does. */
    struct stat st;
    if (geteuid() == 0 && logfd >= 0 && fstat(logfd, &st) == 0 && st.st_uid != 0)
        if (fchown(r->fd, st.st_uid, st.st_gid) != 0) { /* best effort: the file stays root's */ }
    /* A relaunch begins no earlier than the archive already reaches. */
    uint64_t through = archive_through(&r->fd);
    r->base_ns = clock_ns(CLOCK_REALTIME);
    if (r->base_ns < through) r->base_ns = through;
    r->steady0_ns = clock_ns(CLOCK_MONOTONIC);
    r->last_ns = r->base_ns;
    r->rows = r->cols = 0;
    th_io io = io_of(&r->fd);
    int rows = 0, cols = 0;
    backmux_screen_size(screen, &rows, &cols);
    uint8_t kind;
    /* A relaunch of the same process goes on in the same archive, as its
     * next run. The terminal's model is left empty: the broker does not
     * know what TERM the program reads, and a guess would be recorded as
     * if observed. */
    r->sample_ns = TH_SECOND_NS / (recording.rate ? recording.rate : 32);
    unsigned keyframe_seconds = recording.keyframe_seconds ? recording.keyframe_seconds : 16;
    if (th_writer_open(&r->w, &io, NULL) != TH_OK || th_set_keyframe_seconds(r->w, keyframe_seconds) != TH_OK ||
        th_state_create(&r->state, (uint32_t)cols, (uint32_t)rows) != TH_OK ||
        mark_rows(r->state, rows) != 0)
        goto fail;
    r->rows = rows;
    r->cols = cols;
    if (take_screen(r, screen, &kind) < 0) goto fail;
    uint64_t now = record_now(r);
    if (th_begin_run(r->w, now, pty ? TH_TRANSPORT_PTY : TH_TRANSPORT_PIPE, NULL, 0, NULL) != TH_OK) goto fail;
    if (text_start(r, now) != 0 || th_commit(r->w) != TH_OK) goto fail;
    r->idle_marker_interval_ns = idle_marker_interval();
    r->next_idle_marker_ns = now + r->idle_marker_interval_ns;
    static const struct backmux_screen_hooks hooks = {.moverows = record_rows_moved};
    if (pty) backmux_screen_set_hooks(screen, &hooks, r);
    return r;
fail:
    record_free(r);
    return NULL;
}

static void record_screen(struct backmux_recorder **rp, const struct backmux_screen *screen, uint64_t now) {
    struct backmux_recorder *r = *rp;
    uint8_t kind;
    long changed = take_screen(r, screen, &kind);
    th_status rc = TH_ERR_INVALID_ARG;
    if (changed >= 0) {
        if (kind == TH_EVENT_UPDATE && r->row_moves == 1)
            rc = th_record_scroll(r->w, r->state, now, r->source_row, r->dest_row, r->moved_rows);
        else rc = th_diff_states(NULL, r->state, kind, r->w, now);
    }
    r->row_moves = 0;
    if (rc != TH_OK) {
        record_stop(rp);
        return;
    }
    r->settle_until_ns = now + RECORD_SETTLE_NS;
    r->next_idle_marker_ns = now + r->idle_marker_interval_ns;
}

void record_sync(struct backmux_recorder *r, uint64_t now, bool enabled) {
    r->sync_until_ns = enabled ? now + TH_SECOND_NS : 0;
}

/* A stream control selects the representation before the next line edit. */
int record_change_mode(struct backmux_recorder *r, bool spatial, uint64_t now) {
    if (spatial == !r->text.active) return 0;
    r->row_moves = 0;
    if (spatial) {
        uint8_t kind;
        if (text_stop(r, now, TH_ENDING_LAYOUT_BREAK) != 0 || take_screen(r, r->screen, &kind) < 0) return -1;
        return th_begin_spatial_span(r->w, now, r->state, NULL) == TH_OK ? 0 : -1;
    }
    if (th_end_span(r->w, now) != TH_OK) return -1;
    r->pending = false;
    r->sync_until_ns = 0;
    return text_start(r, now);
}

void backmux_recorder_feed(struct backmux_recorder **rp, unsigned channel, const char *buf, size_t len) {
    struct backmux_recorder *r = *rp;
    if (!r) return;
    uint64_t now = record_now(r);
    if (len) r->next_idle_marker_ns = now + r->idle_marker_interval_ns;
    if (text_feed(r, channel, now, buf, len) != 0) record_stop(rp);
}

void backmux_recorder_read(struct backmux_recorder **rp, const struct backmux_screen *screen) {
    struct backmux_recorder *r = *rp;
    if (!r || r->text.active) return;
    uint64_t now = record_now(r);
    int rows, cols;
    backmux_screen_size(screen, &rows, &cols);
    if (rows != r->rows || cols != r->cols) {
        r->pending = false;
        record_screen(rp, screen, now);
        return;
    }
    if (!r->pending) r->pending_sample = now / r->sample_ns;
    r->pending = true; /* backmux_recorder_tick records it when its interval has passed */
}

static int publish_recording(struct backmux_recorder *r, uint64_t now) {
    if (!r->text.active &&
        (th_end_span(r->w, now) != TH_OK || th_begin_spatial_span(r->w, now, r->state, NULL) != TH_OK))
        return -1;
    if (th_commit(r->w) != TH_OK) return -1;
    r->dirty_since = 0;
    r->lines_since_commit = 0;
    r->next_idle_marker_ns = now + r->idle_marker_interval_ns;
    return 0;
}

int64_t backmux_recorder_tick(struct backmux_recorder **rp, const struct backmux_screen *screen, int64_t timeout_ms) {
    struct backmux_recorder *r = *rp;
    if (!r) return timeout_ms;
    uint64_t now = record_now(r);
    if (now >= r->next_idle_marker_ns) {
        if ((r->text.active && th_advance_time(r->w, now) != TH_OK) || publish_recording(r, now) != 0) {
            record_stop(rp);
            return timeout_ms;
        }
    }
    int64_t marker_due = (int64_t)((r->next_idle_marker_ns - now) / 1000000ULL) + 1;
    if (marker_due < timeout_ms) timeout_ms = marker_due;
    if (r->text.active) {
        int64_t due = text_tick(r, now, timeout_ms);
        if (due < 0) record_stop(rp);
        return due < 0 ? timeout_ms : due;
    }
    /* A synchronized update is recorded once it is drawn: the interval waits
     * for its end, or for its time limit. */
    if (r->pending && now / r->sample_ns != r->pending_sample && now >= r->sync_until_ns) {
        r->pending = false;
        record_screen(rp, screen, now);
        if (!(r = *rp)) return timeout_ms;
    }
    if (!r->pending && now >= r->settle_until_ns) return timeout_ms;
    if (th_advance_time(r->w, now) != TH_OK) {
        record_stop(rp);
        return timeout_ms;
    }
    /* Wake at the end of the interval, or of a synchronized update, while a
     * change waits; otherwise four times a second until the last seconds
     * are written. */
    int64_t due = 250;
    if (r->pending && now < r->sync_until_ns) due = (int64_t)((r->sync_until_ns - now) / 1000000ULL) + 1;
    else if (r->pending) due = (int64_t)((r->sample_ns - now % r->sample_ns) / 1000000ULL) + 1;
    return due < timeout_ms ? due : timeout_ms;
}

void backmux_recorder_close(struct backmux_recorder **rp, const struct backmux_screen *screen, bool ended, int wait_status) {
    struct backmux_recorder *r = *rp;
    if (!r) return;
    uint64_t now = record_now(r);
    if (screen && !r->text.active) record_screen(rp, screen, now); /* the last screen, whatever was pending */
    if (!(r = *rp)) return;
    th_exit_kind kind = TH_EXIT_UNKNOWN;
    int32_t value = 0;
    if (ended && WIFEXITED(wait_status)) {
        kind = TH_EXIT_EXITED;
        value = WEXITSTATUS(wait_status);
    } else if (ended && WIFSIGNALED(wait_status)) {
        kind = TH_EXIT_SIGNALLED;
        value = WTERMSIG(wait_status);
    }
    int ended_span = r->text.active ? text_stop(r, now, TH_ENDING_RUN_EOF) : (th_end_span(r->w, now) == TH_OK ? 0 : -1);
    if (ended_span == 0) (void)th_end_run(r->w, now, kind, value);
    record_stop(rp);
}

/* Publish the current recording boundary when a pane opens its history. */
void backmux_recorder_commit(struct backmux_recorder **rp) {
    struct backmux_recorder *r = *rp;
    if (!r) return;
    uint64_t now = record_now(r);
    bool idle = r->text.active ? !r->dirty_since : !r->pending && now >= r->settle_until_ns;
    if (idle) {
        if (th_publish_idle_time(r->w, now) != TH_OK) record_stop(rp);
        return;
    }
    if (!r->text.active && r->pending && now >= r->sync_until_ns) {
        r->pending = false;
        record_screen(rp, r->screen, now);
        if (!(r = *rp)) return;
    }
    if (publish_recording(r, now) != 0) record_stop(rp);
}
