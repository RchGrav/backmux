/* Local terminal changes are published by the masked Pinot stream. */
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
static uint64_t record_now(struct backmux_recorder *r) {
    uint64_t now = r->base_ns + (clock_ns(CLOCK_MONOTONIC) - r->steady0_ns);
    if (now < r->last_ns) now = r->last_ns;
    r->last_ns = now;
    return now;
}

static void record_free(struct backmux_recorder *r) {
    if (r->w) (void)th_writer_close(r->w);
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

/* The index records process lifetimes. The holder owns all pictures. */
static int recorder_start(struct backmux_recorder *r, uint64_t through) {
    r->base_ns = clock_ns(CLOCK_REALTIME);
    if (through == UINT64_MAX) return -1;
    if (r->base_ns <= through) r->base_ns = through + 1;
    r->steady0_ns = clock_ns(CLOCK_MONOTONIC);
    r->last_ns = r->base_ns;
    uint64_t now = record_now(r);
    if (th_begin_run(r->w, now, r->pty ? TH_TRANSPORT_PTY : TH_TRANSPORT_PIPE, NULL, 0, NULL) != TH_OK)
        return -1;
    r->archive_through = now;
    return 0;
}

struct backmux_recorder *backmux_recorder_index_open(const char *log_path, int logfd, struct backmux_screen *screen,
                                         bool pty, bool split_output, uint64_t *origin) {
    size_t ll = log_path ? strlen(log_path) : 0;
    char path[BACKMUX_PATH_MAX];
    if (ll < 5 || strcmp(log_path + ll - 4, ".log") != 0 ||
        backmux_checked_snprintf(path, sizeof(path), "%.*s.runs", (int)(ll - 4), log_path) != 0)
        return NULL;
    struct backmux_recorder *r = recorder_new(screen, pty, split_output);
    if (!r) {
        (void)backmux_capture_gap(log_path, ".runs", 0);
        (void)backmux_capture_gap(log_path, ".pinot", 0);
        return NULL;
    }
    memcpy(r->log_path, log_path, ll + 1);
    if (backmux_record_archive_open(path, &r->fd, &r->w, &r->archive_through, true) < 0) goto fail;
    /* Under sudo the archive in a person's store stays that person's, as
     * the log beside it does. */
    struct stat st;
    if (geteuid() == 0 && logfd >= 0 && fstat(logfd, &st) == 0 && st.st_uid != 0)
        if (fchown(r->fd, st.st_uid, st.st_gid) != 0) { /* best effort: the file stays root's */ }
    if (recorder_start(r, r->archive_through) != 0) goto fail;
    *origin = r->archive_through;
    return r;
fail:
    (void)backmux_capture_gap(log_path, ".runs", r->archive_through);
    (void)backmux_capture_gap(log_path, ".pinot", r->moves_through);
    record_free(r);
    return NULL;
}

struct backmux_recorder *backmux_recorder_open_spool(int (*append)(void *ctx, const void *data, size_t len), void *ctx,
                                                     uint64_t *origin, struct backmux_screen *screen,
                                                     uint64_t not_before_ns) {
    struct backmux_recorder *r = recorder_new(screen, true, false);
    if (!r) return NULL;
    r->calls_append = append;
    r->calls_ctx = ctx;
    th_io io = {.ctx = r, .append = calls_append, .flush = calls_flush};
    if (th_writer_open_calls(&r->w, &io) != TH_OK || recorder_start(r, not_before_ns) != 0) {
        record_free(r);
        return NULL;
    }
    *origin = r->archive_through;
    return r;
}

uint64_t backmux_recorder_close(struct backmux_recorder **rp, const struct backmux_screen *screen, bool ended, int wait_status) {
    struct backmux_recorder *r = *rp;
    if (!r) return 0;
    uint64_t now = record_now(r);
    (void)screen;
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
