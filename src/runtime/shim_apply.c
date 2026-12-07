#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/console_internal.h"
#include "shim_relay.h"
#include "th.h"
#include "th_rec.h"

/* runtime/shim_apply.c - the shim's spool log applied here (shim_relay.h).
 * The process's output goes to the relay's terminal. The recorder ran
 * there, beside the process, so the recording has the process's own times:
 * its archive calls are replayed on NAME.thst (libth's call log, SPEC.md
 * A22), and its screens, recorded in spool mode, are put together in
 * NAME.th5 (A21), each closed chunk compressed here. A process started
 * again goes on in both files, as one started here does. */

static int fail(struct shim_apply *a, const char *what) {
    if (!a->why[0]) snprintf(a->why, sizeof(a->why), "%s", what);
    return -1;
}

static bool grow(unsigned char **buf, size_t *cap, size_t need) {
    if (need <= *cap) return true;
    size_t next = *cap ? *cap : 65536;
    while (next < need) next *= 2;
    unsigned char *g = realloc(*buf, next);
    if (!g) return false;
    *buf = g, *cap = next;
    return true;
}

static bool suffixed(char *out, const char *log_path, const char *suffix) {
    size_t n = strlen(log_path);
    return n > 4 && !strcmp(log_path + n - 4, ".log") &&
           backmux_checked_snprintf(out, BACKMUX_PATH_MAX, "%.*s%s", (int)(n - 4), log_path, suffix) == 0;
}

int shim_apply_open(struct shim_apply *a, const char *log_path, int out) {
    memset(a, 0, sizeof(*a));
    a->out = out;
    a->thst_fd = -1;
    uint64_t through = 0, origin = 0, end = 0;
    if (!suffixed(a->thst, log_path, ".thst") || !suffixed(a->th5, log_path, ".th5")) return fail(a, "the log has no recording beside it");
    if (backmux_record_archive_open(a->thst, &a->thst_fd, &a->w, &through) != 0 || th_calls_open(&a->calls) != TH_OK)
        return fail(a, "cannot open the recording");
    /* A run starts no earlier than the recording already reaches. */
    th_play *p = NULL;
    if (th_play_open(a->th5, &p) == TH_OK) {
        if (th_play_range(p, &origin, &end) == TH_OK && end > through) through = end;
        th_play_close(p);
    }
    a->not_before_ns = through;
    return 0;
}

static int calls(struct shim_apply *a, const unsigned char *p, size_t n) {
    if (!grow(&a->held, &a->held_cap, a->held_len + n)) return fail(a, "out of memory");
    memcpy(a->held + a->held_len, p, n);
    a->held_len += n;
    size_t used = 0;
    if (th_calls_apply(a->calls, a->w, a->held, a->held_len, &used) != TH_OK) return fail(a, "the recording could not be written");
    memmove(a->held, a->held + used, a->held_len - used);
    a->held_len -= used;
    return 0;
}

static int th5_head(struct shim_apply *a, const unsigned char *p, size_t n) {
    struct stat st;
    /* A process started again goes on in its file: its header stays. */
    if (stat(a->th5, &st) != 0 || st.st_size < (off_t)n) {
        int fd = open(a->th5, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC | O_NOFOLLOW, 0600);
        if (fd < 0 || backmux_write_all(fd, p, n) != 0) {
            if (fd >= 0) close(fd);
            return fail(a, "cannot write the recording's screens");
        }
        close(fd);
    }
    if (!a->rx && th_rec_rx_open(a->th5, BACKMUX_MOVES_LEVEL, &a->rx) != TH_OK) return fail(a, "cannot open the recording's screens");
    return 0;
}

/* The open chunk, as the shim's tail file holds it: kept beside NAME.th5,
 * so the recording plays here while it is made. */
static int th5_tail(struct shim_apply *a, const unsigned char *p, size_t n) {
    if (n < 16) return fail(a, "a damaged record came from the machine");
    char path[BACKMUX_PATH_MAX];
    uint64_t at = remote_get_u64(p + 8);
    if (backmux_checked_snprintf(path, sizeof(path), "%s.tail", a->th5) != 0) return fail(a, "the path is too long");
    int fd = open(path, O_WRONLY | O_CREAT | O_CLOEXEC | O_NOFOLLOW | (at == 0 ? O_TRUNC : 0), 0600);
    if (fd < 0) return fail(a, "cannot write the recording's screens");
    ssize_t w;
    do w = pwrite(fd, p + 16, n - 16, (off_t)at);
    while (w < 0 && errno == EINTR);
    close(fd);
    return w == (ssize_t)(n - 16) ? 0 : fail(a, "cannot write the recording's screens");
}

static int record(struct shim_apply *a, unsigned char type, const unsigned char *p, size_t n) {
    switch (type) {
    case SHIM_REC_OUTPUT: return backmux_write_all(a->out, p, n) == 0 ? 0 : fail(a, "the terminal here closed");
    case SHIM_REC_CALLS: return calls(a, p, n);
    case SHIM_REC_TH5_HEAD: return th5_head(a, p, n);
    case SHIM_REC_TH5_TAIL: return a->rx ? th5_tail(a, p, n) : 0;
    case SHIM_REC_TH5_CHUNK:
        return !a->rx || th_rec_rx_chunk(a->rx, p, n) == TH_OK ? 0 : fail(a, "a damaged chunk of screens came from the machine");
    case SHIM_REC_TH5_END:
        if (a->rx && n >= 8) {
            int rc = th_rec_rx_finish(a->rx, remote_get_u64(p));
            a->rx = NULL;
            if (rc != TH_OK) return fail(a, "cannot end the recording's screens");
        }
        return 0;
    case SHIM_REC_EXIT:
        if (n >= 4) a->exited = true, a->status = (int)remote_get_u32(p);
        return 0;
    default: return 0; /* a record this build does not know: skipped */
    }
}

int shim_apply_log(struct shim_apply *a, uint64_t offset, const unsigned char *p, size_t n) {
    /* Bytes this side has already, sent again: skipped. */
    if (offset > a->received) return fail(a, "the machine skipped part of the log");
    if (offset + n <= a->received) return 0;
    p += a->received - offset, n -= (size_t)(a->received - offset);
    a->received += n;
    while (n) {
        if (a->rec_len < SHIM_REC_HEAD) {
            size_t take = SHIM_REC_HEAD - a->rec_len < n ? SHIM_REC_HEAD - a->rec_len : n;
            if (!grow(&a->rec, &a->rec_cap, SHIM_REC_HEAD)) return fail(a, "out of memory");
            memcpy(a->rec + a->rec_len, p, take);
            a->rec_len += take, p += take, n -= take;
            if (a->rec_len < SHIM_REC_HEAD) break;
        }
        uint32_t len = remote_get_u32(a->rec + 1);
        if (len > SHIM_REC_MAX) return fail(a, "a damaged record came from the machine");
        size_t need = SHIM_REC_HEAD + (size_t)len, take = need - a->rec_len < n ? need - a->rec_len : n;
        if (!grow(&a->rec, &a->rec_cap, need)) return fail(a, "out of memory");
        memcpy(a->rec + a->rec_len, p, take);
        a->rec_len += take, p += take, n -= take;
        if (a->rec_len < need) break;
        if (record(a, a->rec[0], a->rec + SHIM_REC_HEAD, len) != 0) return -1;
        a->applied += need;
        a->rec_len = 0;
    }
    return 0;
}

void shim_apply_reconnect(struct shim_apply *a) {
    a->received = a->applied;
    a->rec_len = 0;
}

void shim_apply_close(struct shim_apply *a) {
    if (a->rx) th_rec_rx_close(a->rx);
    if (a->calls) th_calls_close(a->calls);
    if (a->w) (void)th_writer_close(a->w);
    if (a->thst_fd >= 0) close(a->thst_fd);
    free(a->held);
    free(a->rec);
    a->rx = NULL, a->calls = NULL, a->w = NULL, a->thst_fd = -1;
    a->held = a->rec = NULL;
}
