/* Record logical stream lines and spatial terminal changes in a libth archive
 * beside the output log. */
#include "record_internal.h"
#include "th_rec.h"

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
uint64_t record_now(struct backmux_recorder *r) {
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

/* r->state at the terminal's size. It holds no cells: the screen itself is
 * recorded as moves (record_moves.c). */
static int size_state(struct backmux_recorder *r, const struct backmux_screen *screen) {
    int rows = 0, cols = 0;
    backmux_screen_size(screen, &rows, &cols);
    if (rows == r->rows && cols == r->cols) return 0;
    if (th_state_resize(r->state, (uint32_t)cols, (uint32_t)rows) != TH_OK || mark_rows(r->state, rows) != 0) return -1;
    r->rows = rows;
    r->cols = cols;
    return 0;
}

static void record_free(struct backmux_recorder *r) {
    backmux_screen_set_hooks(r->screen, NULL, NULL);
    text_free(&r->text);
    text_free(&r->stderr_text);
    if (r->w) (void)th_writer_close(r->w);
    record_moves_close(r, 0, false);
    th_state_destroy(r->state);
    if (r->fd >= 0) close(r->fd);
    free(r);
}

/* A failed recorder stops and lets go: the terminal goes on unrecorded.
 * What it wrote and committed before stays readable. */
static void record_stop(struct backmux_recorder **rp) {
    struct backmux_recorder *r = *rp;
    (void)backmux_capture_gap(r->log_path, ".thst", r->archive_through);
    if (r->moves) (void)backmux_capture_gap(r->log_path, ".th5", r->moves_through);
    record_free(r);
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

int backmux_record_archive_open(const char *path, int *fd, struct th_writer **w, uint64_t *through) {
    struct stat st;
    *fd = open(path, O_RDWR | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (*fd < 0 || fstat(*fd, &st) != 0 || !S_ISREG(st.st_mode)) goto fail;
    *through = archive_through(fd);
    th_io io = io_of(fd);
    if (th_writer_open(w, &io, NULL) == TH_OK) return 0;
fail:
    if (*fd >= 0) close(*fd);
    *fd = -1;
    return -1;
}

/* The call log's frames go to the host (backmux_recorder_open_spool). */
static int calls_append(void *ctx, const void *data, size_t len, uint64_t *offset_out) {
    struct backmux_recorder *r = ctx;
    *offset_out = 0;
    return r->calls_append(r->calls_ctx, data, len);
}

static int calls_flush(void *ctx) {
    (void)ctx; /* every frame was handed to the host whole */
    return 0;
}

static struct backmux_recorder *recorder_new(struct backmux_screen *screen, bool pty, bool split_output) {
    struct backmux_recorder *r = calloc(1, sizeof(*r));
    if (!r) return NULL;
    r->fd = -1;
    r->screen = screen;
    r->pty = pty;
    r->split_output = split_output;
    return r;
}

/* Begins the run, with r->w open: no earlier than through, and the screens
 * in th5 (spooled: SPEC.md A21 in libth). */
static int recorder_start(struct backmux_recorder *r, uint64_t through, const char *th5, bool spool) {
    r->base_ns = clock_ns(CLOCK_REALTIME);
    if (through == UINT64_MAX) return -1;
    if (r->base_ns <= through) r->base_ns = through + 1;
    r->steady0_ns = clock_ns(CLOCK_MONOTONIC);
    r->last_ns = r->base_ns;
    r->rows = r->cols = 0;
    int rows = 0, cols = 0;
    backmux_screen_size(r->screen, &rows, &cols);
    /* A relaunch of the same process goes on in the same archive, as its
     * next run. The terminal's model is left empty: the broker does not
     * know what TERM the program reads, and a guess would be recorded as
     * if observed. */
    if (th_state_create(&r->state, (uint32_t)cols, (uint32_t)rows) != TH_OK || mark_rows(r->state, rows) != 0)
        return -1;
    r->rows = rows;
    r->cols = cols;
    uint64_t now = record_now(r);
    if (r->pty) record_moves_open(r, th5, now, spool);
    if (r->moves) {
        uint64_t origin;
        if (th_rec_run_start(r->moves, &origin) != TH_OK || origin < now) return -1;
        /* Recovery can place the first screen after the last line commit.
         * Both timelines must start on the same clock. */
        r->base_ns += origin - now;
        r->moves_origin_ns = origin;
        r->last_ns = now = origin;
    }
    if (th_begin_run(r->w, now, r->pty ? TH_TRANSPORT_PTY : TH_TRANSPORT_PIPE, NULL, 0, NULL) != TH_OK) return -1;
    if (text_start(r, now) != 0 || th_commit(r->w) != TH_OK) return -1;
    r->archive_through = now;
    r->idle_marker_interval_ns = idle_marker_interval();
    r->next_idle_marker_ns = now + r->idle_marker_interval_ns;
    return 0;
}

struct backmux_recorder *backmux_recorder_open(const char *log_path, int logfd, struct backmux_screen *screen,
                                         bool pty, bool split_output) {
    size_t ll = log_path ? strlen(log_path) : 0;
    char path[BACKMUX_PATH_MAX], th5[BACKMUX_PATH_MAX];
    if (ll < 5 || strcmp(log_path + ll - 4, ".log") != 0 ||
        backmux_checked_snprintf(path, sizeof(path), "%.*s.thst", (int)(ll - 4), log_path) != 0 ||
        backmux_checked_snprintf(th5, sizeof(th5), "%.*s.th5", (int)(ll - 4), log_path) != 0)
        return NULL;
    struct backmux_recorder *r = recorder_new(screen, pty, split_output);
    if (!r) {
        (void)backmux_capture_gap(log_path, ".thst", 0);
        if (pty) (void)backmux_capture_gap(log_path, ".th5", 0);
        return NULL;
    }
    memcpy(r->log_path, log_path, ll + 1);
    r->fd = open(path, O_RDWR | O_NONBLOCK | O_CREAT | O_CLOEXEC | O_NOFOLLOW, 0600);
    struct stat archive_stat;
    if (r->fd < 0 || fstat(r->fd, &archive_stat) != 0 || !S_ISREG(archive_stat.st_mode)) goto fail;
    /* Under sudo the archive in a person's store stays that person's, as
     * the log beside it does. */
    struct stat st;
    if (geteuid() == 0 && logfd >= 0 && fstat(logfd, &st) == 0 && st.st_uid != 0)
        if (fchown(r->fd, st.st_uid, st.st_gid) != 0) { /* best effort: the file stays root's */ }
    /* A relaunch begins no earlier than the archive already reaches. */
    uint64_t through = archive_through(&r->fd);
    r->archive_through = through;
    th_io io = io_of(&r->fd);
    if (th_writer_open(&r->w, &io, NULL) != TH_OK || recorder_start(r, through, th5, false) != 0) goto fail;
    return r;
fail:
    (void)backmux_capture_gap(log_path, ".thst", r->archive_through);
    if (pty) (void)backmux_capture_gap(log_path, ".th5", r->moves_through);
    record_free(r);
    return NULL;
}

struct backmux_recorder *backmux_recorder_open_spool(int (*append)(void *ctx, const void *data, size_t len), void *ctx,
                                                     const char *th5, struct backmux_screen *screen,
                                                     uint64_t not_before_ns) {
    struct backmux_recorder *r = recorder_new(screen, true, false);
    if (!r) return NULL;
    r->calls_append = append;
    r->calls_ctx = ctx;
    th_io io = {.ctx = r, .append = calls_append, .flush = calls_flush};
    if (th_writer_open_calls(&r->w, &io) != TH_OK || recorder_start(r, not_before_ns, th5, true) != 0) {
        record_free(r);
        return NULL;
    }
    return r;
}

/* When a screen begins: at the start of the beat `now` falls in, when the
 * lines recorded nothing in that beat and hold no line still open; `now`
 * otherwise. A screen begun inside a beat divides it, and players show the
 * screen's changes of that beat in the rest of the beat only (libth SPEC
 * A19), which is under a millisecond when the switch comes as the beat
 * ends. Begun at the beat's start, it has the whole beat for them. */
static uint64_t screen_start(struct backmux_recorder *r, uint64_t now) {
    const struct text_rec *t = &r->text, *e = &r->stderr_text;
    uint64_t beat = record_moves_beat_start(r, now);
    if (r->lines_ns >= beat || t->line || t->len || t->utf8_left || e->line || e->len || e->utf8_left) return now;
    return beat;
}

/* A stream control selects the representation before the next line edit
 * (libth SPEC 1.1): lines while the program writes lines of text, screens
 * once it places the cursor or takes the alternate screen. Only a screen
 * span records moves: the screen model reports changes to the recorder
 * from the span's first screen to its end, and not at all in between, so
 * lines of text cost the screen model nothing. */
int record_change_mode(struct backmux_recorder *r, bool spatial, uint64_t now) {
    static const struct backmux_screen_hooks hooks = {
        .cursor = record_moves_cursor, .moverows = record_moves_rows, .cells = record_moves_cells
    };
    if (spatial == !r->text.active) return 0;
    if (spatial) {
        uint64_t start = screen_start(r, now);
        if (text_stop(r, start, TH_ENDING_LAYOUT_BREAK) != 0 || size_state(r, r->screen) != 0) return -1;
        if (th_begin_spatial_span(r->w, start, r->state, NULL) != TH_OK) return -1;
        r->settle_until_ns = now + RECORD_SETTLE_NS;
        if (r->pty) {
            record_moves_open_span(r, r->screen, now);
            backmux_screen_set_hooks(r->screen, &hooks, r);
            /* A live export reads both files without asking the broker for
             * a commit. Publish the span that selects the new moves. */
            if (th_commit(r->w) != TH_OK) return -1;
        }
        return 0;
    }
    if (r->pty) {
        record_moves_end_read(r);
        backmux_screen_set_hooks(r->screen, NULL, NULL);
        /* An update still held ends with the span. The screen has left it
         * already, so there is no screen of the span to record. */
        r->moves_held_until_ns = 0;
        r->moves_update_held = false;
    }
    if (th_end_span(r->w, now) != TH_OK) return -1;
    return text_start(r, now);
}

/* A shell can hand the primary screen to another job without switching
 * buffers. Observe the controlling group before applying that job's output. */
void backmux_recorder_foreground(struct backmux_recorder **rp, int master, pid_t root,
                                 bool (*agent)(int, pid_t, char *, size_t)) {
    struct backmux_recorder *r = *rp;
    if (!r || !r->pty) return;
    pid_t fg = tcgetpgrp(master);
    if (fg <= 0 || fg == r->foreground) return;
    uint64_t now = record_now(r);
    if (r->foreground && !r->text.active) {
        record_moves_leave(r);
        r->text.spatial = r->text.alternate = false;
        if (record_change_mode(r, false, now) != 0) {
            record_stop(rp);
            return;
        }
    }
    r->foreground = fg;
    r->agent = agent && agent(master, root, NULL, 0);
    r->scoped = fg != root || r->agent;
    int col;
    backmux_screen_cursor(r->screen, &r->inherited_rows, &col);
    if (r->agent) {
        r->text.spatial = true;
        if (record_change_mode(r, true, now) != 0) record_stop(rp);
    }
}

void backmux_recorder_feed(struct backmux_recorder **rp, unsigned channel, const char *buf, size_t len) {
    struct backmux_recorder *r = *rp;
    if (!r) return;
    uint64_t now = record_now(r);
    if (len) r->next_idle_marker_ns = now + r->idle_marker_interval_ns;
    if (text_feed(r, channel, now, buf, len) != 0) record_stop(rp);
}

void backmux_recorder_input(struct backmux_recorder **rp, const struct backmux_screen *screen,
                            const void *buf, size_t len) {
    if (rp && *rp) record_moves_input(*rp, screen, buf, len);
}

/* After a run of the program's output, or a resize. The cells are recorded
 * already, each as it changed; this records where the cursor rests. */
void backmux_recorder_read(struct backmux_recorder **rp, const struct backmux_screen *screen) {
    struct backmux_recorder *r = *rp;
    if (!r) return;
    uint64_t now = record_now(r);
    r->moves_output_ns = now;
    record_moves_settle(r, screen, now);
    if (r->text.active) return;
    if (size_state(r, screen) != 0) {
        record_stop(rp);
        return;
    }
    r->settle_until_ns = now + RECORD_SETTLE_NS;
    r->next_idle_marker_ns = now + r->idle_marker_interval_ns;
}

static int publish_recording(struct backmux_recorder *r, uint64_t now) {
    if (!r->text.active &&
        (th_end_span(r->w, now) != TH_OK || th_begin_spatial_span(r->w, now, r->state, NULL) != TH_OK))
        return -1;
    if (th_commit(r->w) != TH_OK) return -1;
    r->archive_through = now;
    r->dirty_since = 0;
    r->lines_since_commit = 0;
    r->next_idle_marker_ns = now + r->idle_marker_interval_ns;
    return 0;
}

int64_t backmux_recorder_tick(struct backmux_recorder **rp, const struct backmux_screen *screen, int64_t timeout_ms) {
    (void)screen;
    struct backmux_recorder *r = *rp;
    if (!r) return timeout_ms;
    uint64_t now = record_now(r);
    if (now >= r->next_idle_marker_ns) {
        /* The screen stream already owns the cells. An idle marker
         * advances time without ending the span or writing another anchor. */
        if (th_publish_idle_time(r->w, now) != TH_OK) {
            record_stop(rp);
            return timeout_ms;
        }
        if (r->text.active) r->lines_ns = now;
        r->next_idle_marker_ns = now + r->idle_marker_interval_ns;
    }
    int64_t marker_due = (int64_t)((r->next_idle_marker_ns - now) / 1000000ULL) + 1;
    if (marker_due < timeout_ms) timeout_ms = marker_due;
    if (r->text.active) {
        int64_t due = text_tick(r, now, timeout_ms);
        if (due < 0) record_stop(rp);
        return due < 0 ? timeout_ms : due;
    }
    timeout_ms = record_moves_tick(r, now, timeout_ms);
    if (now >= r->settle_until_ns) return timeout_ms;
    if (th_advance_time(r->w, now) != TH_OK) {
        record_stop(rp);
        return timeout_ms;
    }
    /* Four times a second until the archive's time has caught up. */
    return 250 < timeout_ms ? 250 : timeout_ms;
}

uint64_t backmux_recorder_close(struct backmux_recorder **rp, const struct backmux_screen *screen, bool ended, int wait_status) {
    struct backmux_recorder *r = *rp;
    if (!r) return 0;
    uint64_t now = record_now(r);
    record_moves_end_read(r);
    if (screen) record_moves_settle(r, screen, now);
    record_moves_close(r, now, true);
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
    bool complete = ended_span == 0 && th_end_run(r->w, now, kind, value) == TH_OK;
    if (th_writer_close(r->w) != TH_OK) complete = false;
    r->w = NULL;
    if (!complete) (void)backmux_capture_gap(r->log_path, ".thst", r->archive_through);
    uint64_t reached = r->last_ns > now ? r->last_ns : now;
    if (!complete) reached = r->archive_through;
    record_free(r);
    *rp = NULL;
    return reached;
}

/* Publish the current recording boundary when a pane opens its history. */
void backmux_recorder_commit(struct backmux_recorder **rp) {
    struct backmux_recorder *r = *rp;
    if (!r) return;
    uint64_t now = record_now(r);
    if (r->moves_until_ns) {
        record_moves_end_read(r);
        record_moves_settle(r, r->screen, now);
    }
    bool idle = r->text.active ? !r->dirty_since : now >= r->settle_until_ns;
    if (idle) {
        if (th_publish_idle_time(r->w, now) != TH_OK) record_stop(rp);
        else if (r->text.active) r->lines_ns = now;
        return;
    }
    if (publish_recording(r, now) != 0) record_stop(rp);
}
