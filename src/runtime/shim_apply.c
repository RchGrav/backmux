#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/console_internal.h"
#include "shim_relay.h"
#include "th.h"
#include "th_rec.h"

/* Apply remote run events to NAME.runs and append holder ranges
 * into NAME.pinot with the timestamps supplied by the holder. */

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

static int sync_data(struct shim_apply *a);

int shim_apply_open(struct shim_apply *a, const char *log_path, int out) {
    memset(a, 0, sizeof(*a));
    a->out = out;
    a->run_file_fd = -1;
    uint64_t through = 0, origin = 0, end = 0;
    if (!suffixed(a->run_file, log_path, ".runs") || !suffixed(a->th6, log_path, ".th6") ||
        !suffixed(a->place, log_path, ".place") || backmux_checked_snprintf(a->log_path, sizeof(a->log_path), "%s", log_path) != 0)
        return fail(a, "the log has no recording beside it");
    int fd = open(a->place, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0 && errno != ENOENT) return fail(a, "cannot read the relay position");
    struct stat pos;
    if (fd >= 0 && (fstat(fd, &pos) || !S_ISREG(pos.st_mode))) {
        close(fd);
        return fail(a, "invalid relay position file");
    }
    FILE *f = fd >= 0 ? fdopen(fd, "r") : NULL;
    if (fd >= 0 && !f) { close(fd); return fail(a, "cannot open the relay position"); }
    unsigned long long run = 0, applied = 0;
    if (f) {
        int ended = 0, status = 0;
        unsigned media = 0;
        int fields = fscanf(f, "run %16llx applied %20llu ended %1d status %11d", &run, &applied, &ended, &status);
        /* Older relays did not store which screen files were required. */
        int sep = fgetc(f);
        bool valid = fields == 4 && run && ended <= 1;
        if (sep == ' ') {
            valid = valid && fscanf(f, "media %1u", &media) == 1 && media <= 3;
            sep = fgetc(f);
        }
        valid = valid && sep == '\n' && fgetc(f) == EOF && !ferror(f);
        if (fclose(f) || !valid) return fail(a, "invalid relay position");
        a->run = run;
        a->applied = a->received = applied;
        a->had_exit = ended;
        a->had_status = status;
        a->has_screens = media & 1;
        a->has_tail = media & 2;
        a->replay = a->applied == 0;
        if (applied && (lstat(a->run_file, &pos) || !S_ISREG(pos.st_mode)))
            return fail(a, "missing line archive for the relay position");
    }
    int opened = backmux_record_archive_open(a->run_file, &a->run_file_fd, &a->w, &through, !applied || a->had_exit);
    if (opened < 0 || th_calls_open(&a->calls) != TH_OK)
        return fail(a, "cannot open the recording");
    if (a->applied && !a->had_exit && th_runs_resume(a->w) == TH_OK) a->replay = true;
    if (opened > 0) a->has_screens = a->has_tail = false;
    /* A run starts no earlier than the recording already reaches. */
    a->archive_ns = through;
    th_play *p = NULL;
    char pinot[BACKMUX_PATH_MAX];
    if ((suffixed(pinot, a->log_path, ".pinot") && th_play_open(pinot, &p) == TH_OK) ||
        th_play_open(a->th6, &p) == TH_OK) {
        a->has_screens = true;
        if (th_play_range(p, &origin, &end) == TH_OK && end > through) through = end;
        th_play_close(p);
    }
    a->not_before_ns = through;
    /* HELLO can release spooled bytes just like an explicit ACK. */
    if (a->run) {
        if (sync_data(a)) return fail(a, "cannot sync history for the saved relay position");
        a->durable_run = a->run;
        a->durable = a->applied;
    }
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
    if (used) a->calls_dirty = true;
    return 0;
}

static int th6_head(struct shim_apply *a, const unsigned char *p, size_t n) {
    struct stat st;
    /* A process started again goes on in its file: its header stays. */
    if (n != 16) return fail(a, "invalid screen header");
    a->has_screens = true;
    int found = lstat(a->th6, &st);
    if ((found && errno != ENOENT) || (!found && !S_ISREG(st.st_mode))) return fail(a, "cannot inspect the screen file");
    if (found || st.st_size < (off_t)n) {
        int fd = open(a->th6, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC | O_NOFOLLOW, 0600);
        if (fd < 0 || backmux_write_all(fd, p, n) != 0) {
            if (fd >= 0) close(fd);
            return fail(a, "cannot write the recording's screens");
        }
        if (close(fd)) return fail(a, "cannot close the screen file");
    }
    if (!a->rx && th_rec_rx_open(a->th6, BACKMUX_MOVES_LEVEL, &a->rx) != TH_OK) return fail(a, "cannot open the recording's screens");
    return 0;
}

/* The open chunk, as the shim's tail file holds it: kept beside NAME.th6,
 * so the recording plays here while it is made. */
static int th6_tail(struct shim_apply *a, const unsigned char *p, size_t n) {
    if (n < 16) return fail(a, "a damaged record came from the machine");
    char path[BACKMUX_PATH_MAX];
    uint64_t at = remote_get_u64(p + 8);
    if (backmux_checked_snprintf(path, sizeof(path), "%s.tail", a->th6) != 0) return fail(a, "the path is too long");
    int fd = open(path, O_WRONLY | O_CLOEXEC | O_NONBLOCK | O_NOFOLLOW | (at == 0 ? O_TRUNC | O_CREAT : 0), 0600);
    if (fd < 0) return fail(a, "cannot write the recording's screens");
    struct stat tail;
    if (fstat(fd, &tail) || !S_ISREG(tail.st_mode) || at > (uint64_t)tail.st_size) {
        close(fd);
        return fail(a, "missing screen history before the tail");
    }
    ssize_t w;
    do w = pwrite(fd, p + 16, n - 16, (off_t)at);
    while (w < 0 && errno == EINTR);
    a->has_tail = true;
    return close(fd) == 0 && w == (ssize_t)(n - 16) ? 0 : fail(a, "cannot write the recording's screens");
}

/* The screens of a run an earlier relay began: their file is here. */
static bool screens(struct shim_apply *a) {
    struct stat st;
    a->has_screens = true;
    if (!a->rx && lstat(a->th6, &st) == 0 && S_ISREG(st.st_mode) && st.st_size > 0) (void)th_rec_rx_open(a->th6, BACKMUX_MOVES_LEVEL, &a->rx);
    return a->rx != NULL;
}

static int render_terminal(void *ctx, const void *data, size_t len) {
    struct shim_apply *a = ctx;
    /* The receiver deduplicates replay by beat. Checkpoint at the batched ACK. */
    return backmux_write_all(a->out, data, len);
}

static int record(struct shim_apply *a, unsigned char type, const unsigned char *p, size_t n) {
    switch (type) {
    case SHIM_REC_STDERR:
        if (a->stream) (void)backmux_write_all(STDERR_FILENO, p, n);
        return 0;
    case SHIM_REC_OUTPUT:
        a->output_pending = true;
        return backmux_write_all(a->out, p, n) == 0 ? 0 : fail(a, "the terminal here closed");
    /* Calls for another relay's replay name ids this one never got. */
    case SHIM_REC_CALLS:
        if (a->replay) return calls(a, p, n);
        if (!a->gap && backmux_capture_gap(a->log_path, ".runs", a->archive_ns) != 0)
            return fail(a, "cannot save the run history gap");
        a->gap = true;
        return 0;
    case SHIM_REC_RUN:
        if (a->held_len) return fail(a, "incomplete run history at the run boundary");
        a->replay = true;
        if (a->calls) th_calls_close(a->calls), a->calls = NULL;
        return th_calls_open(&a->calls) == TH_OK ? 0 : fail(a, "cannot open the recording");
    case SHIM_REC_PINOT: {
        /* Save the identity once so a relay killed before its first batch
         * can recognize the running process and resume its run index. */
        if (a->run != a->durable_run) a->output_pending = true;
        char root[BACKMUX_PATH_MAX];
        if (a->stream || !suffixed(root, a->log_path, ".pinot") || !th_capture_receive(&a->pinot, root, p, n, a, render_terminal))
            return fail(a, "cannot apply Pinot terminal frame");
        return 0;
    }
    case SHIM_REC_TH6_HEAD: return th6_head(a, p, n);
    case SHIM_REC_TH6_TAIL: return screens(a) ? th6_tail(a, p, n) : fail(a, "missing screen history");
    case SHIM_REC_TH6_CHUNK:
        if (!screens(a) || th_rec_rx_chunk(a->rx, p, n) != TH_OK) return fail(a, "cannot apply screen chunk");
        a->has_tail = false;
        return 0;
    case SHIM_REC_TH6_END:
        if (n != 8 || !screens(a)) return fail(a, "cannot finish screen history");
        a->has_tail = false;
        /* A run that follows starts no earlier than this one reached. */
        if (n >= 8 && remote_get_u64(p) > a->not_before_ns) a->not_before_ns = remote_get_u64(p);
        if (a->rx && n >= 8) {
            int rc = th_rec_rx_finish(a->rx, remote_get_u64(p));
            a->rx = NULL;
            if (rc != TH_OK) return fail(a, "cannot end the recording's screens");
        }
        return 0;
    case SHIM_REC_EXIT:
        if (!th_capture_rx_close(&a->pinot)) return fail(a, "cannot seal terminal recording");
        if (n < 4 || a->held_len) return fail(a, "incomplete final record");
        a->exited = true, a->status = (int)remote_get_u32(p);
        return 0;
    default: return 0; /* a record this build does not know: skipped */
    }
}

int shim_apply_log(struct shim_apply *a, uint64_t offset, const unsigned char *p, size_t n) {
    /* Bytes this side has already, sent again: skipped. */
    if (n > UINT64_MAX - offset) return fail(a, "invalid spool position");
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

void shim_apply_state(struct shim_apply *a, uint64_t run, uint64_t first, bool ended) {
    if (run == a->run && a->applied >= first) {
        if (ended && a->had_exit) a->exited = true, a->status = a->had_status;
        return;
    }
    /* Another run, or a place behind what the holder kept: its first byte
     * kept is where this side starts. From byte 0, the replay has the run's
     * calls from their start. */
    if (a->calls) th_calls_close(a->calls), a->calls = NULL;
    if (!a->stream && !a->calls && th_calls_open(&a->calls) != TH_OK) a->calls = NULL;
    a->run = run, a->applied = a->received = first, a->rec_len = a->held_len = 0;
    a->replay = first == 0 && a->calls;
    a->had_exit = a->exited = false;
}

static int sync_fd(int fd) {
    int rc;
    do rc = fsync(fd); while (rc < 0 && errno == EINTR);
    return rc;
}

static int sync_path(const char *path, bool optional) {
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK);
    if (fd < 0) return optional && errno == ENOENT ? 0 : -1;
    struct stat st;
    int rc = fstat(fd, &st) == 0 && S_ISREG(st.st_mode) ? sync_fd(fd) : -1;
    return close(fd) == 0 ? rc : -1;
}

/* Publish a whole checkpoint only after the data and their directory
 * entries are durable. A short write must leave the old position intact. */
static int publish(struct shim_apply *a) {
    char dir[BACKMUX_PATH_MAX], temp[BACKMUX_PATH_MAX], text[128];
    if (backmux_checked_snprintf(temp, sizeof(temp), "%s.XXXXXX", a->place) != 0) return -1;
    memcpy(dir, a->place, strlen(a->place) + 1);
    char *slash = strrchr(dir, '/');
    if (slash) slash[slash == dir] = 0;
    int parent = open(slash ? dir : ".", O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (parent < 0) return -1;
    int result = -1;
    if (sync_fd(parent) == 0) {
        int fd = mkstemp(temp);
        if (fd >= 0) {
            int n = snprintf(text, sizeof(text), "run %016llx applied %020llu ended %d status %011d media %u\n",
                             (unsigned long long)a->run, (unsigned long long)a->applied,
                             a->exited, a->exited ? a->status : 0,
                             (a->has_screens ? 1u : 0u) | (a->has_tail ? 2u : 0u));
            bool ok = backmux_write_all(fd, text, (size_t)n) == 0 && sync_fd(fd) == 0;
            if (close(fd) == 0 && ok && rename(temp, a->place) == 0) result = sync_fd(parent);
            else unlink(temp);
        }
    }
    close(parent);
    return result;
}

static int sync_data(struct shim_apply *a) {
    char path[BACKMUX_PATH_MAX];
    if (!a->run || a->held_len || a->run_file_fd < 0 || !a->w) return -1;
    if (!th_capture_rx_checkpoint(a->pinot)) return -1;
    if (a->calls_dirty && th_commit(a->w) != TH_OK) return -1;
    a->calls_dirty = false;
    struct stat archive, named;
    if (fstat(a->run_file_fd, &archive) || lstat(a->run_file, &named) ||
        archive.st_ino != named.st_ino || archive.st_dev != named.st_dev) return -1;
    if (sync_fd(a->run_file_fd) != 0 || sync_path(a->th6, !a->has_screens) != 0 ||
        sync_path(a->log_path, false) != 0 || !suffixed(path, a->log_path, ".output") ||
        sync_path(path, false) != 0) return -1;
    if (!suffixed(path, a->log_path, ".th6.tail") || sync_path(path, !a->has_tail) != 0 ||
        !suffixed(path, a->log_path, ".th6.closing") || sync_path(path, true) != 0) return -1;
    if (a->gap && (!suffixed(path, a->log_path, ".runs.gap") || sync_path(path, false) != 0)) return -1;
    return 0;
}

int shim_apply_keep_place(struct shim_apply *a) {
    /* The stream's consumer is the existing broker. Its transcript is the
     * recording. ACK only whole spool records delivered to that process. */
    if (a->why[0] || (!a->stream && (sync_data(a) != 0 || publish(a) != 0))) return -1;
    a->output_pending = false;
    a->durable_run = a->run;
    a->durable = a->applied;
    return 0;
}

void shim_apply_drop_place(struct shim_apply *a) {
    if (!a->stream) (void)unlink(a->place);
}

void shim_apply_reconnect(struct shim_apply *a) {
    a->received = a->applied;
    a->rec_len = 0;
}

void shim_apply_close(struct shim_apply *a) {
    (void)th_capture_rx_close(&a->pinot);
    if (a->rx) th_rec_rx_close(a->rx);
    if (a->calls) th_calls_close(a->calls);
    if (a->w) (void)th_writer_close(a->w);
    if (a->run_file_fd >= 0) close(a->run_file_fd);
    free(a->held);
    free(a->rec);
    a->rx = NULL, a->calls = NULL, a->w = NULL, a->run_file_fd = -1;
    a->held = a->rec = NULL;
}
