/* Terminal changes go to Format 6. Keep only the run boundaries in the index. */
#include "record_internal.h"
#include "th_rec.h"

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

static void record_free(struct backmux_recorder *r) {
    backmux_screen_set_hooks(r->screen, NULL, NULL);
    if (r->w) (void)th_writer_close(r->w);
    record_moves_close(r, 0, false);
    if (r->fd >= 0) close(r->fd);
    free(r);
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
    (void)split_output; /* stdout and stderr share the displayed terminal */
    return r;
}

/* Begins the run, with r->w open: no earlier than through, and the screens
 * in th6. */
static int recorder_start(struct backmux_recorder *r, uint64_t through, const char *th6, bool spool) {
    r->base_ns = clock_ns(CLOCK_REALTIME);
    if (through == UINT64_MAX) return -1;
    if (r->base_ns <= through) r->base_ns = through + 1;
    r->steady0_ns = clock_ns(CLOCK_MONOTONIC);
    r->last_ns = r->base_ns;
    uint64_t now = record_now(r);
    record_moves_open(r, th6, now, spool);
    if (r->moves) {
        uint64_t origin;
        if (th_rec_run_start(r->moves, &origin) != TH_OK || origin < now) return -1;
        /* Use the recovered recording clock for the run start. */
        r->base_ns += origin - now;
        r->moves_origin_ns = origin;
        r->last_ns = now = origin;
    }
    /* A local screen failure leaves a recorded gap. Run start and exit
     * remain available. A remote spool needs both channels to start. */
    if ((!r->moves && spool) || th_begin_run(r->w, now, r->pty ? TH_TRANSPORT_PTY : TH_TRANSPORT_PIPE,
                                  NULL, 0, NULL) != TH_OK) return -1;
    static const struct backmux_screen_hooks hooks = {
        .cursor = record_moves_cursor, .moverows = record_moves_rows, .cells = record_moves_cells
    };
    backmux_screen_set_hooks(r->screen, &hooks, r);
    record_moves_sync(r, r->screen, now);
    r->archive_through = now;
    return 0;
}

struct backmux_recorder *backmux_recorder_open(const char *log_path, int logfd, struct backmux_screen *screen,
                                         bool pty, bool split_output) {
    size_t ll = log_path ? strlen(log_path) : 0;
    char path[BACKMUX_PATH_MAX], th6[BACKMUX_PATH_MAX];
    if (ll < 5 || strcmp(log_path + ll - 4, ".log") != 0 ||
        backmux_checked_snprintf(path, sizeof(path), "%.*s.runs", (int)(ll - 4), log_path) != 0 ||
        backmux_checked_snprintf(th6, sizeof(th6), "%.*s.th6", (int)(ll - 4), log_path) != 0)
        return NULL;
    struct backmux_recorder *r = recorder_new(screen, pty, split_output);
    if (!r) {
        (void)backmux_capture_gap(log_path, ".runs", 0);
        (void)backmux_capture_gap(log_path, ".th6", 0);
        return NULL;
    }
    memcpy(r->log_path, log_path, ll + 1);
    if (backmux_record_archive_open(path, &r->fd, &r->w, &r->archive_through, true) < 0) goto fail;
    /* Under sudo the archive in a person's store stays that person's, as
     * the log beside it does. */
    struct stat st;
    if (geteuid() == 0 && logfd >= 0 && fstat(logfd, &st) == 0 && st.st_uid != 0)
        if (fchown(r->fd, st.st_uid, st.st_gid) != 0) { /* best effort: the file stays root's */ }
    if (recorder_start(r, r->archive_through, th6, false) != 0) goto fail;
    return r;
fail:
    (void)backmux_capture_gap(log_path, ".runs", r->archive_through);
    (void)backmux_capture_gap(log_path, ".th6", r->moves_through);
    record_free(r);
    return NULL;
}

struct backmux_recorder *backmux_recorder_open_spool(int (*append)(void *ctx, const void *data, size_t len), void *ctx,
                                                     const char *th6, struct backmux_screen *screen,
                                                     uint64_t not_before_ns) {
    struct backmux_recorder *r = recorder_new(screen, true, false);
    if (!r) return NULL;
    r->calls_append = append;
    r->calls_ctx = ctx;
    th_io io = {.ctx = r, .append = calls_append, .flush = calls_flush};
    if (th_writer_open_calls(&r->w, &io) != TH_OK || recorder_start(r, not_before_ns, th6, true) != 0) {
        record_free(r);
        return NULL;
    }
    return r;
}

/* A shell can hand the primary screen to another job without switching
 * buffers. Observe the controlling group before applying that job's output. */
void backmux_recorder_foreground(struct backmux_recorder **rp, int master, pid_t root,
                                 bool (*agent)(int, pid_t, char *, size_t)) {
    struct backmux_recorder *r = *rp;
    if (!r || !r->pty) return;
    pid_t fg = tcgetpgrp(master);
    if (fg <= 0 || fg == r->foreground) return;
    char name[128] = {0};
    bool detected = agent && agent(master, root, name, sizeof(name));
    /* A shell's foreground process changes for every external command.
     * A normal command inherits history until it takes over the screen. */
    r->foreground = fg;
    r->fixed = false;
    r->foreground_job = fg != root;
    if (!detected && !r->scoped) return;
    uint64_t now = record_now(r);
    record_moves_end_read(r);
    record_moves_hold(r, now, false);
    r->agent = detected;
    r->hybrid = detected && strncasecmp(name, "gemini", 6) == 0;
    r->scoped = detected;
    int col;
    backmux_screen_cursor(r->screen, &r->inherited_rows, &col);
    record_moves_open_span(r, r->screen, now);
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
    if (r->displaced && !r->moves_update_held && r->moves_held_until_ns) {
        record_moves_hold(r, now, false);
    }
    r->displaced = false;
    if (r->moves_until_ns && now < r->moves_until_ns) {
        record_moves_publish(r);
        return;
    }
    record_moves_settle(r, screen, now);
}

int64_t backmux_recorder_tick(struct backmux_recorder **rp, const struct backmux_screen *screen, int64_t timeout_ms) {
    (void)screen;
    struct backmux_recorder *r = *rp;
    if (!r) return timeout_ms;
    uint64_t now = record_now(r);
    return record_moves_tick(r, now, timeout_ms);
}

uint64_t backmux_recorder_close(struct backmux_recorder **rp, const struct backmux_screen *screen, bool ended, int wait_status) {
    struct backmux_recorder *r = *rp;
    if (!r) return 0;
    uint64_t now = record_now(r);
    record_moves_end_read(r);
    if (screen) record_moves_settle(r, screen, now);
    if (r->moves) now = th_rec_mouse_end_ns(r->moves, now);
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
    bool complete = th_end_run(r->w, now, kind, value) == TH_OK;
    if (th_writer_close(r->w) != TH_OK) complete = false;
    r->w = NULL;
    if (!complete) (void)backmux_capture_gap(r->log_path, ".runs", r->archive_through);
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
}
