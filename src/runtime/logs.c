#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/log_viewer.h"
#include "backmux/console.h"
#include "backmux/term.h"
#include "indexed_log.h"

/* Offset where the newest `lines` lines begin (a trailing newline does not
 * start an empty line). Scans backward in chunks; 0 when the file is shorter. */
static off_t offset_of_last_lines(int fd, long lines) {
    off_t end = lseek(fd, 0, SEEK_END);
    if (end <= 0) return 0;
    char last = 0;
    if (pread(fd, &last, 1, end - 1) != 1) return 0;
    long seen = last == '\n' ? -1 : 0; /* the final newline only ends the last line */
    char buf[8192];
    off_t pos = end;
    while (pos > 0) {
        size_t chunk = pos < (off_t)sizeof(buf) ? (size_t)pos : sizeof(buf);
        pos -= (off_t)chunk;
        ssize_t got = pread(fd, buf, chunk, pos);
        if (got <= 0) return 0;
        for (ssize_t i = got - 1; i >= 0; i--) {
            if (buf[i] == '\n' && ++seen == lines) return pos + i + 1;
        }
    }
    return 0;
}

static const char logs_usage[] = "usage: backmux logs [OPTIONS] <target>\n";

struct indexed_follow {
    struct backmux_indexed_log reader;
    const struct backmux_store *store;
    const struct backmux_run_record *record;
    const char *boot;
    int64_t stopped_ms;
};

static int consume_index(void *data, const char *buf, size_t size) {
    struct indexed_follow *log = data;
    return backmux_indexed_log_consume(&log->reader, buf, size);
}

static int is_done(void *data, int *deadline_ms) {
    struct indexed_follow *log = data;
    if (deadline_ms) *deadline_ms = -1;
    uint64_t wall_now = backmux_log_now();
    if (wall_now >= log->reader.until) return BACKMUX_FILE_DONE;
    int until_ms = -1;
    if (log->reader.until != UINT64_MAX) {
        uint64_t rem = (log->reader.until - wall_now) / 1000000u + 1u;
        /* --until is wall-clock time and the wait runs on the monotonic
         * clock: wake at least once a minute to recheck the wall clock. */
        until_ms = rem > 60000u ? 60000 : (int)rem;
    }
    if (backmux_eval_state(log->record, log->boot) == STATE_RUNNING) {
        if (deadline_ms) *deadline_ms = until_ms;
        return BACKMUX_FILE_RUNNING;
    }
    if (!log->store || !backmux_call_records_exit(log->record)) return BACKMUX_FILE_DONE;
    struct backmux_run_record current;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(log->store->record_dir, log->record->id, &current, path, sizeof(path)) != 0)
        return BACKMUX_FILE_DONE;
    bool published = current.has_exit_code || current.has_term_signal || !backmux_same_execution(&current, log->record);
    backmux_free_run_record(&current);
    if (published) return BACKMUX_FILE_DONE;
    int64_t now = backmux_monotonic_ms();
    if (!log->stopped_ms) log->stopped_ms = now;
    int64_t elapsed = now - log->stopped_ms;
    if (elapsed >= 2000) return BACKMUX_FILE_DONE;
    int cap_ms = (int)(2000 - elapsed);
    if (until_ms >= 0 && until_ms < cap_ms) cap_ms = until_ms;
    if (deadline_ms) *deadline_ms = cap_ms;
    return BACKMUX_FILE_STAMPING;
}

int backmux_log_status(const struct backmux_store *store, const struct backmux_run_record *record,
                       int64_t *stopped_ms, int *deadline_ms) {
    char boot[128];
    struct indexed_follow log = {.store = store, .record = record, .boot = backmux_boot_id_or_null(boot),
                                 .stopped_ms = *stopped_ms, .reader.until = UINT64_MAX};
    int status = is_done(&log, deadline_ms);
    *stopped_ms = log.stopped_ms;
    return status;
}

static int print_indexed(struct indexed_follow *log, bool follow, bool running) {
    char index_path[BACKMUX_PATH_MAX] = {0};
    const char *watch_path = backmux_output_index_path(log->record->log_path, index_path, sizeof(index_path)) == 0
                                 ? index_path
                                 : NULL;
    uint64_t here = backmux_current_pid_ns();
    bool foreign = log->record->pid_ns != 0 && here != 0 && log->record->pid_ns != here;
    struct backmux_file_events ev = {
        .notify_fd = -1,
        .out_path = watch_path,
        .record_dir = log->store ? log->store->record_dir : NULL,
        .pid = foreign ? 0 : log->record->pid,
    };
    struct backmux_client client = {.out_fd = log->reader.index, .in_fd = -1, .out_is_file = true,
                                  .want_sigint = true, .file_done = follow ? is_done : NULL,
                                  .file_events = follow ? &ev : NULL,
                                  .on_output = consume_index, .ctx = log};
    enum backmux_client_end end = backmux_client_run(&client);
    int rc = end == BACKMUX_CLIENT_ERROR ? -1 : 0;
    if (end == BACKMUX_CLIENT_OUTPUT_ENDED && (follow || !running)) rc = backmux_indexed_log_drain_legacy(&log->reader);
    int error = errno;
    backmux_indexed_log_close(&log->reader);
    if (end == BACKMUX_CLIENT_SIGNALED) backmux_term_reraise_stop();
    if (rc < 0 && error == EPIPE) {
        signal(SIGPIPE, SIG_DFL);
        raise(SIGPIPE);
    }
    errno = error;
    return rc;
}

int backmux_follow_indexed_log(const struct backmux_store *store, const struct backmux_run_record *r, bool from_end, bool follow) {
    char boot[128];
    struct indexed_follow log = {.store = store, .record = r, .boot = backmux_boot_id_or_null(boot)};
    if (backmux_indexed_log_open(&log.reader, r->log_path, 0) != 0) return r->recipe.compressed_output ? 1 : -1;
    log.reader.compressed = r->recipe.compressed_output;
    log.reader.compressed_from = r->log_start;
    if (from_end && backmux_indexed_log_seek_tail(&log.reader, 0) != 0) {
        backmux_indexed_log_close(&log.reader);
        return 1;
    }
    return print_indexed(&log, follow, follow) == 0 ? 0 : 1;
}

/* backmux logs: the process's captured output as plain bytes. -n N starts at the
 * newest N lines; -f keeps following until the process ends (Ctrl-C stops). */
static int watch_output(void *context, int fd, const char *path) {
    struct backmux_event_watch *watch = context;
    return backmux_event_watch_add_file(watch, fd, path) ? watch->watch_fd : -1;
}

static void drain_output(void *context) {
    (void)backmux_event_watch_drain(context);
}

int backmux_cmd_view_action(const struct backmux_invocation *inv,
                         const struct backmux_store *user_store,
                         const struct backmux_store *system_store,
                         int argc,
                         char **argv) {
    const char *token = NULL;
    bool follow = false, view = false, timestamps = false;
    uint64_t since = 0, until = UINT64_MAX, now = backmux_log_now();
    long tail = -1;
    for (int i = 0; i < argc; i++) {
        const char *a = argv[i], *v = NULL;
        if (!strcmp(a, "--follow") || !strcmp(a, "-f")) {
            follow = true;
        } else if (!strcmp(a, "--view")) {
            view = true;
        } else if (!strcmp(a, "-t") || !strcmp(a, "--timestamps")) {
            timestamps = true;
        } else if (!strcmp(a, "--since") || !strncmp(a, "--since=", 8) ||
                   !strcmp(a, "--until") || !strncmp(a, "--until=", 8)) {
            const char *eq = strchr(a, '=');
            const char *value = eq ? eq + 1 : ++i < argc ? argv[i] : NULL;
            if (!backmux_log_time(value, now, a[2] == 's' ? &since : &until)) {
                fprintf(stderr, "backmux logs: invalid time for %s\n", a);
                return BACKMUX_EXIT_USAGE;
            }
        } else if (!strcmp(a, "--tail") || !strcmp(a, "-n")) {
            if (++i >= argc) {
                fputs(logs_usage, stderr);
                return BACKMUX_EXIT_USAGE;
            }
            v = argv[i];
        } else if (!strncmp(a, "--tail=", 7)) {
            v = a + 7;
        } else if (!strcmp(a, "--plain") || !strcmp(a, "--print") || !strcmp(a, "-p")) {
            /* output is always plain; accepted for older scripts */
        } else if (!strcmp(a, "--help") || !strcmp(a, "-h")) {
            return BACKMUX_RC_SHOW_HELP;
        } else if (a[0] == '-' && a[1]) {
            fprintf(stderr, "backmux: error: unknown flag '%s'\n%s", a, logs_usage);
            return BACKMUX_EXIT_USAGE;
        } else if (!token) {
            token = a;
        } else {
            fputs(logs_usage, stderr);
            return BACKMUX_EXIT_USAGE;
        }
        if (v) {
            char *end = NULL;
            errno = 0;
            tail = strtol(v, &end, 10);
            if (!*v || *end || errno || tail < 0) {
                fprintf(stderr, "backmux: error: invalid log line limit\n");
                return BACKMUX_EXIT_USAGE;
            }
        }
    }
    bool timing = timestamps || since || until != UINT64_MAX;
    if (!token || since > until || (view && (tail >= 0 || timing))) {
        fputs(logs_usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    struct backmux_resolved_target target;
    bool hit = false, ok = false;
    int rc = backmux_resolve_single(inv, user_store, system_store, "view", "log", token, &target, &hit);
    if (!hit) return rc;
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    rc = backmux_load_target_record(&target, true, &r, path, sizeof(path), &ok);
    if (!ok) return rc;
    char boot[128];
    const char *boot_id = backmux_boot_id_or_null(boot);
    enum run_state state = backmux_eval_state(&r, boot_id);
    bool running = state == STATE_RUNNING;
    bool mask_err = false;
    struct backmux_secret_masker *masker = backmux_secret_masker_open(user_store, &mask_err);
    if (mask_err && r.recipe.secretc > 0) {
        fprintf(stderr, "backmux: error: refusing to print unmasked logs for process with secrets\n");
        backmux_free_run_record(&r);
        return 1;
    }
    struct indexed_follow indexed = {.store = &target.store, .record = &r, .boot = boot_id};
    if (view) {
        struct backmux_event_watch watch;
        backmux_event_watch_init(&watch);
        const struct backmux_view_events events = {&watch, watch_output, drain_output, backmux_play_line};
        rc = backmux_log_archive_tty(r.log_path, r.name, follow, !r.recipe.compressed_output, &events);
        backmux_event_watch_close(&watch);
        if (rc == 1 && !r.recipe.compressed_output && isatty(STDIN_FILENO) && isatty(STDOUT_FILENO)) {
            int fd = open(r.log_path, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
            struct stat st;
            struct backmux_log_filter_options opts;
            backmux_log_filter_options_init(&opts);
            struct backmux_log_viewer_context context = {.run_id = r.id, .name = r.name, .active = running};
            struct backmux_log_viewer_follow fl = {.enabled = follow && running, .is_running = NULL};
            rc = fd >= 0 && fstat(fd, &st) == 0 && S_ISREG(st.st_mode) ?
                backmux_log_viewer_tty_fd(fd, r.name, &opts, &fl, &context, false) : -1;
            if (fd >= 0) close(fd);
        }
        if (rc != 0) {
            fprintf(stderr, "backmux logs: %s: cannot open log viewer\n", token);
            rc = 1;
        }
    } else if (backmux_indexed_log_open(&indexed.reader, r.log_path, 0) == 0) {
        indexed.reader.masker = masker;
        indexed.reader.compressed = r.recipe.compressed_output;
        indexed.reader.compressed_from = r.log_start;
        indexed.reader.timestamps = timestamps;
        indexed.reader.since = since;
        indexed.reader.until = until;
        if (tail >= 0 && backmux_indexed_log_seek_tail(&indexed.reader, tail) != 0) {
            backmux_indexed_log_close(&indexed.reader);
            rc = -1;
        } else rc = print_indexed(&indexed, follow && running, running);
        if (rc != 0) {
            fprintf(stderr, "backmux logs: %s: could not read indexed output: %s\n", token, strerror(errno));
            rc = 1;
        }
    } else if (r.recipe.compressed_output) {
        fprintf(stderr, "backmux logs: %s: could not open the compressed output index\n", token);
        rc = 1;
    } else if (state == STATE_CREATED) {
        rc = 0;
    } else if (timing) {
        fprintf(stderr, "backmux logs: %s: timestamps unavailable\n", token);
        rc = 1;
    } else if (tail >= 0 || (!follow && masker)) {
        int fd = open(r.log_path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
        if (fd < 0) backmux_die_errno("backmux: failed to open log");
        off_t from = tail < 0 ? 0 : tail == 0 ? lseek(fd, 0, SEEK_END) : offset_of_last_lines(fd, tail);
        char buf[8192];
        ssize_t got;
        while ((got = pread(fd, buf, sizeof(buf), from)) > 0) {
            if (backmux_secret_mask_stream_write(masker, STDOUT_FILENO, buf, (size_t)got) != 0)
                backmux_die_errno("backmux: failed writing log");
            from += got;
        }
        if (backmux_secret_mask_stream_finish(masker, STDOUT_FILENO) != 0)
            backmux_die_errno("backmux: failed writing log");
        close(fd);
        rc = follow ? backmux_tail_log_until_exit(&target.store, &r, true, running) : 0;
    } else {
        rc = backmux_tail_log_until_exit(&target.store, &r, false, follow && running);
    }
    backmux_secret_masker_close(masker);
    backmux_free_run_record(&r);
    return rc;
}
