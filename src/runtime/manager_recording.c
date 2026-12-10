#include "backmux/config.h"
#include "backmux/console.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/recording.h"
#include "backmux/runtime_internal.h"
#include "backmux/store.h"
#include <math.h>
#include "indexed_log.h"

static int copy_log(const struct backmux_store *store, const char *id, FILE *out) {
    char path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s.log", store->log_dir, id) != 0) return -1;
    int indexed = backmux_indexed_log_copy(path, fileno(out));
    if (indexed <= 0) return indexed;
    int fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return -1;
    struct stat st;
    unsigned char buf[65536];
    int rc = fstat(fd, &st) == 0 && S_ISREG(st.st_mode) ? 0 : -1;
    for (off_t left = rc == 0 ? st.st_size : 0; left > 0;) {
        ssize_t len = read(fd, buf, (uint64_t)left < sizeof(buf) ? (size_t)left : sizeof(buf));
        if (len < 0 && errno == EINTR) continue;
        if (len <= 0 || fwrite(buf, 1, (size_t)len, out) != (size_t)len) { rc = -1; break; }
        left -= len;
    }
    close(fd);
    return rc;
}

static int open_recording(const struct backmux_store *store, const char *id, struct backmux_recording *recording) {
    char path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s.thst", store->log_dir, id) != 0) return -1;
    return backmux_recording_open(recording, path);
}

static uint64_t parse_run(const char *text) {
    char *end;
    errno = 0;
    uint64_t run = strtoull(text, &end, 10);
    return isdigit((unsigned char)*text) && !*end && !errno ? run : 0;
}

static bool seconds_offset(const char *text, uint64_t duration, uint64_t *out) {
    char *end;
    errno = 0;
    long double ns = strtold(text, &end) * TH_SECOND_NS;
    if (end == text || *end || errno || !isfinite(ns) || ns < 0 || ns > (long double)duration || ns >= 0x1p64L)
        return false;
    *out = (uint64_t)ns;
    return true;
}

static bool export_range(struct backmux_recording *recording, int n, char **args, uint64_t *start, uint64_t *end) {
    uint64_t run = n ? parse_run(args[0]) : 1;
    if (!run || th_reader_run_range(recording->reader, run, start, end) != TH_OK || *end < *start) return false;
    uint64_t next_start, next_end;
    if (!n) {
        while (run < UINT64_MAX && th_reader_run_range(recording->reader, run + 1, &next_start, &next_end) == TH_OK) {
            run++;
            *start = next_start;
            *end = next_end;
        }
    } else if (run < UINT64_MAX && th_reader_run_range(recording->reader, run + 1, &next_start, &next_end) == TH_OK &&
               next_start > *start && next_start <= *end) {
        *end = next_start - 1;
    }
    if (*end < *start) return false;
    if (n == 3) {
        uint64_t from, to, duration = *end - *start;
        if (!seconds_offset(args[1], duration, &from) || !seconds_offset(args[2], duration, &to) || from > to) return false;
        *end = *start + to;
        *start += from;
    }
    return true;
}

static uint16_t record_cols(const struct backmux_store *store, const char *id) {
    struct backmux_run_record rec;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(store->record_dir, id, &rec, path, sizeof(path)) != 0) return 0;
    unsigned cols = 0;
    if (rec.has_term && rec.term.cols > 0) cols = rec.term.cols;
    else if (rec.recipe.has_size && rec.recipe.size_cols > 0) cols = (unsigned)rec.recipe.size_cols;
    else if (rec.recipe.mode_tty) cols = BACKMUX_TERM_DEFAULT_COLS;
    backmux_free_run_record(&rec);
    return cols <= UINT16_MAX ? (uint16_t)cols : UINT16_MAX;
}

static int export_file(const struct backmux_store *store, const char *id, const char *format, const char *path,
                       bool crt, int range_args, char **range, FILE *progress) {
    struct stat existing;
    if (lstat(path, &existing) == 0) { errno = EEXIST; return -1; }
    if (errno != ENOENT) return -1;
    char temporary[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(temporary, sizeof(temporary), "%s.backmux.XXXXXX", path) != 0) return -1;
    int fd = mkstemp(temporary);
    if (fd < 0) return -1;
    FILE *out = fdopen(fd, "wb");
    if (!out) { close(fd); unlink(temporary); return -1; }

    int rc = -1;
    if (!strcmp(format, "log")) {
        rc = copy_log(store, id, out);
    } else {
        struct backmux_recording recording;
        if (open_recording(store, id, &recording) == 0) {
            uint64_t first, last;
            if (!strcmp(format, "archive")) {
                rc = backmux_recording_copy(&recording, out);
            } else if (!export_range(&recording, range_args, range, &first, &last)) {
                errno = EINVAL;
            } else if (!strcmp(format, "html")) {
                rc = backmux_recording_export_html(&recording, first, last, crt, record_cols(store, id), out, progress);
            } else {
                char absolute[BACKMUX_PATH_MAX];
                int closed = fclose(out);
                out = NULL;
                if (!closed && realpath(temporary, absolute))
                    rc = backmux_recording_export_video(&recording, first, last, crt, absolute, progress);
            }
            backmux_recording_close(&recording);
        }
    }
    if (out && fclose(out) != 0) rc = -1;
    if (rc == 0) rc = link(temporary, path);
    int error = errno;
    unlink(temporary);
    errno = error;
    return rc;
}

static int list_runs(const struct backmux_store *store, const char *id, bool json) {
    struct backmux_recording recording;
    if (open_recording(store, id, &recording) != 0) return -1;
    if (json) putchar('[');
    else puts(" RUN  STARTED (UTC)                        DURATION");
    uint64_t run = 1, start, end;
    th_status status;
    while ((status = th_reader_run_range(recording.reader, run, &start, &end)) == TH_OK) {
        if (end < start) { status = TH_ERR_CORRUPT; break; }
        if (json) {
            printf("%s{\"run\":%" PRIu64 ",\"start_ns\":%" PRIu64 ",\"end_ns\":%" PRIu64 "}",
                   run == 1 ? "" : ",", run, start, end);
        } else {
            char stamp[64] = "";
            if (start <= INT64_MAX) backmux_format_rfc3339_utc_from_ns((int64_t)start, stamp, sizeof(stamp));
            printf("%4" PRIu64 "  %-34s %.3fs\n", run, stamp, (double)(end - start) / TH_SECOND_NS);
        }
        if (run == UINT64_MAX) { status = TH_ERR_CORRUPT; break; }
        run++;
    }
    if (json) puts("]");
    backmux_recording_close(&recording);
    if (status == TH_ERR_NOT_FOUND && !ferror(stdout)) return 0;
    errno = EINVAL;
    return -1;
}

int backmux_manager_recording(const struct backmux_session_item *item, const struct backmux_store *store,
                           const char *home, int argc, char **argv, bool json) {
    if (argc == 2 && !strcmp(argv[0], "runs")) {
        if (list_runs(store, item->id, json) == 0) return 0;
    } else if (argc >= 4 && !strcmp(argv[0], "export")) {
        bool report = false, saw_crt = false, saw_no_crt = false;
        char *pos[8];
        int pos_argc = 0;
        for (int i = 2; i < argc; i++) {
            if (!strcmp(argv[i], "--progress")) report = true;
            else if (!strcmp(argv[i], "--crt")) saw_crt = true;
            else if (!strcmp(argv[i], "--no-crt")) saw_no_crt = true;
            else if (pos_argc < (int)(sizeof(pos) / sizeof(pos[0]))) pos[pos_argc++] = argv[i];
            else return BACKMUX_EXIT_USAGE;
        }
        if (saw_crt && saw_no_crt) {
            fputs("backmux: error: --crt and --no-crt cannot be used together\n", stderr);
            return BACKMUX_EXIT_USAGE;
        }
        int crt_flag = saw_crt ? 1 : saw_no_crt ? 0 : -1;
        if (pos_argc < 2) return BACKMUX_EXIT_USAGE;
        const char *format = pos[0], *path = pos[1];
        bool native = !strcmp(format, "archive") || !strcmp(format, "log");
        bool rendered = !strcmp(format, "html") || !strcmp(format, "video");
        if (native && crt_flag >= 0) {
            fputs("backmux: error: --crt and --no-crt apply only to html and video exports\n", stderr);
            return BACKMUX_EXIT_USAGE;
        }
        if ((native && pos_argc != 2) || (!native && !rendered) || pos_argc == 4 || pos_argc > 5) return BACKMUX_EXIT_USAGE;
        bool crt = crt_flag >= 0 ? crt_flag != 0 : backmux_export_crt_default(home);
        char ffmpeg[BACKMUX_PATH_MAX];
        if (!strcmp(format, "video") && backmux_find_binary_path("ffmpeg", ffmpeg, sizeof(ffmpeg)) != 0) {
            fputs("Install FFmpeg with libx264 to export MP4.\n", stderr);
            return 1;
        }
        if (report) { puts("000"); fflush(stdout); }
        if (export_file(store, item->id, format, path, crt, pos_argc - 2, pos + 2, report ? stdout : NULL) == 0) {
            if (report) puts("100");
            return 0;
        }
        if (errno == EEXIST) {
            fputs("File exists. Choose another name.\n", stderr);
            return 1;
        }
        fprintf(stderr, "Export failed: %s\n", strerror(errno));
        return 1;
    } else if ((argc == 2 || argc == 3) && !strcmp(argv[0], "play")) {
        uint64_t run = 0;
        if (argc == 3) {
            run = parse_run(argv[2]);
            if (!run) return BACKMUX_EXIT_USAGE;
        }
        char path[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(path, sizeof(path), "%s/%s.thst", store->log_dir, item->id) == 0 &&
            backmux_play_recording(path, run) == 0) return 0;
    } else {
        fprintf(stderr, "usage: backmux manager runs <target>\n"
                        "       backmux manager play <target> [<run>]\n"
                        "       backmux manager export <target> archive|log <path>\n"
                        "       backmux manager export <target> html|video <path> [--crt|--no-crt] [<run> [<from-seconds> <to-seconds>]]\n");
        return BACKMUX_EXIT_USAGE;
    }
    fprintf(stderr, "backmux: could not %s %s: %s\n", argv[0], argv[1], strerror(errno));
    return 1;
}
