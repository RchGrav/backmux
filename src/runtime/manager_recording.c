#include "backmux/config.h"
#include "backmux/console.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/recording.h"
#include "backmux/runtime_internal.h"
#include "backmux/log_viewer.h"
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

static bool export_range(struct backmux_recording *recording, int n, char **args,
                         uint64_t *run_start_out, uint64_t *start, uint64_t *end) {
    uint64_t run = n ? parse_run(args[0]) : 1;
    if (!run || th_reader_run_range(recording->reader, run, start, end) != TH_OK || *end < *start) return false;
    uint64_t next_start, next_end;
    bool has_next = false;
    if (!n) {
        while (run < UINT64_MAX && th_reader_run_range(recording->reader, run + 1, &next_start, &next_end) == TH_OK) {
            run++;
            *start = next_start;
            *end = next_end;
        }
    } else if (run < UINT64_MAX && th_reader_run_range(recording->reader, run + 1, &next_start, &next_end) == TH_OK) {
        has_next = true;
        if (next_start > *start && next_start <= *end) *end = next_start - 1;
    }
    if (!has_next) {
        uint64_t moves_end = backmux_moves_end(&recording->moves);
        if (moves_end > *end) *end = moves_end;
    }
    if (*end < *start) return false;
    *run_start_out = *start;
    if (n == 3) {
        uint64_t from, to, duration = *end - *start;
        if (!seconds_offset(args[1], duration, &from) || !seconds_offset(args[2], duration, &to) || from > to) return false;
        *end = *start + to;
        *start += from;
    }
    return true;
}

static bool scan_mouse_reporting_bytes(const unsigned char *buf, size_t len) {
    /* Scan for DECSET CSI ? <params> h enabling mouse tracking (1000/1002/1003/1006). */
    for (size_t i = 0; i + 4 < len; i++) {
        if (buf[i] != 0x1b || buf[i + 1] != '[' || buf[i + 2] != '?') continue;
        size_t j = i + 3;
        unsigned val = 0;
        bool has_num = false, match = false;
        while (j < len) {
            unsigned char c = buf[j++];
            if (c >= '0' && c <= '9') {
                val = val * 10u + (unsigned)(c - '0');
                has_num = true;
            } else if (c == ';' || c == 'h') {
                if (has_num && (val == 1000 || val == 1002 || val == 1003 || val == 1006)) match = true;
                val = 0;
                has_num = false;
                if (c == 'h') {
                    if (match) return true;
                    break;
                }
            } else {
                break;
            }
        }
    }
    return false;
}

static bool scan_mouse_stream(const unsigned char *data, size_t len, unsigned char carry[32], size_t *carry_len) {
    unsigned char window[BACKMUX_OUTPUT_BLOCK_SIZE + 32];
    size_t off = 0;
    while (off < len) {
        size_t chunk = len - off > BACKMUX_OUTPUT_BLOCK_SIZE ? BACKMUX_OUTPUT_BLOCK_SIZE : len - off;
        if (*carry_len) memcpy(window, carry, *carry_len);
        memcpy(window + *carry_len, data + off, chunk);
        size_t total = *carry_len + chunk;
        if (scan_mouse_reporting_bytes(window, total)) return true;
        *carry_len = total >= 32 ? 32 : total;
        memcpy(carry, window + total - *carry_len, *carry_len);
        off += chunk;
    }
    return false;
}

/* Stream-scan the recorded log in place from the run's start through the
 * clip's end for DECSET mouse-tracking sequences, without copying to a
 * temporary file or querying a live broker. */
static bool log_signals_mouse_reporting(const struct backmux_store *store, const char *id,
                                        uint64_t run_start_ns, uint64_t last_ns) {
    char path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s.log", store->log_dir, id) != 0) return false;
    unsigned char carry[32];
    size_t carry_len = 0;
    struct backmux_indexed_log reader;
    if (backmux_indexed_log_open(&reader, path, 0) == 0) {
        struct stat idx_st;
        bool found = false;
        uint64_t min_ns = run_start_ns > TH_SECOND_NS ? run_start_ns - TH_SECOND_NS : 0;
        if (fstat(reader.index, &idx_st) == 0) {
            off_t total = idx_st.st_size - idx_st.st_size % BACKMUX_OUTPUT_EVENT_SIZE;
            for (off_t pos = 0; pos < total && !found; pos += BACKMUX_OUTPUT_EVENT_SIZE) {
                unsigned char wire[BACKMUX_OUTPUT_EVENT_SIZE];
                struct backmux_output_event ev;
                if (pread(reader.index, wire, sizeof(wire), pos) != (ssize_t)sizeof(wire) ||
                    !backmux_output_event_decode(wire, &ev)) break;
                if (ev.time_ns && last_ns >= run_start_ns && (ev.time_ns < min_ns || ev.time_ns > last_ns)) continue;
                if (ev.compressed) {
                    char decoded[BACKMUX_OUTPUT_BLOCK_SIZE];
                    size_t n = 0;
                    if (backmux_output_read_compressed(reader.log, &ev, decoded, &n) == 0 &&
                        scan_mouse_stream((const unsigned char *)decoded, n, carry, &carry_len))
                        found = true;
                } else {
                    unsigned char raw[BACKMUX_OUTPUT_BLOCK_SIZE];
                    uint64_t left = ev.length, at = ev.offset;
                    while (left > 0 && !found) {
                        size_t want = left > sizeof(raw) ? sizeof(raw) : (size_t)left;
                        ssize_t got = pread(reader.log, raw, want, (off_t)at);
                        if (got <= 0) break;
                        if (scan_mouse_stream(raw, (size_t)got, carry, &carry_len)) found = true;
                        at += (uint64_t)got;
                        left -= (uint64_t)got;
                    }
                }
            }
        }
        backmux_indexed_log_close(&reader);
        return found;
    }
    int fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return false;
    struct stat st;
    bool found = false;
    if (fstat(fd, &st) == 0 && S_ISREG(st.st_mode)) {
        unsigned char raw[16384];
        for (off_t left = st.st_size; left > 0 && !found;) {
            size_t want = (uint64_t)left < sizeof(raw) ? (size_t)left : sizeof(raw);
            ssize_t got = read(fd, raw, want);
            if (got < 0 && errno == EINTR) continue;
            if (got <= 0) break;
            if (scan_mouse_stream(raw, (size_t)got, carry, &carry_len)) found = true;
            left -= got;
        }
    }
    close(fd);
    return found;
}

static void record_export_meta(const struct backmux_store *store, const char *id,
                               uint64_t first_ns, uint64_t last_ns,
                               uint16_t *cols_out, bool *agent_out, bool *mouse_out) {
    *cols_out = 0;
    *agent_out = false;
    *mouse_out = false;
    struct backmux_run_record rec;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(store->record_dir, id, &rec, path, sizeof(path)) == 0) {
        unsigned cols = 0;
        if (rec.has_term && rec.term.cols > 0) cols = rec.term.cols;
        else if (rec.recipe.has_size && rec.recipe.size_cols > 0) cols = (unsigned)rec.recipe.size_cols;
        else if (rec.recipe.mode_tty) cols = BACKMUX_TERM_DEFAULT_COLS;
        *cols_out = cols <= UINT16_MAX ? (uint16_t)cols : UINT16_MAX;

        *agent_out = backmux_record_is_acp_broker(&rec) ||
                     backmux_agent_of_record(&rec, NULL, 0) ||
                     (rec.has_term && backmux_agent_of_argv(rec.term.argv, rec.term.argc, NULL, 0)) ||
                     (rec.has_term && backmux_agent_of_argv(rec.term.workload_argv, rec.term.workload_argc, NULL, 0));
        backmux_free_run_record(&rec);
    }
    *mouse_out = log_signals_mouse_reporting(store, id, first_ns, last_ns);
}

static bool parse_html_controls(const char *arg, uint32_t *out) {
    if (!arg || !*arg) return false;
    if (!strcmp(arg, "all")) { *out = BACKMUX_HTML_CTRL_ALL; return true; }
    if (!strcmp(arg, "none")) { *out = 0; return true; }
    if (isdigit((unsigned char)arg[0])) {
        char *end = NULL;
        errno = 0;
        unsigned long v = strtoul(arg, &end, 10);
        if (errno || !end || *end || v > BACKMUX_HTML_CTRL_ALL) return false;
        *out = (uint32_t)v;
        return true;
    }
    uint32_t mask = 0;
    const char *p = arg;
    for (;;) {
        const char *comma = strchr(p, ',');
        size_t len = comma ? (size_t)(comma - p) : strlen(p);
        if (len == 0) return false; /* rejects leading, duplicate, or trailing comma */
        if (len == 8 && !memcmp(p, "playback", 8)) mask |= BACKMUX_HTML_CTRL_PLAYBACK;
        else if (len == 5 && !memcmp(p, "scrub", 5)) mask |= BACKMUX_HTML_CTRL_SCRUB;
        else if (len == 5 && !memcmp(p, "speed", 5)) mask |= BACKMUX_HTML_CTRL_SPEED;
        else if (len == 3 && !memcmp(p, "jog", 3)) mask |= BACKMUX_HTML_CTRL_JOG;
        else if (len == 9 && !memcmp(p, "font-size", 9)) mask |= BACKMUX_HTML_CTRL_FONT_SIZE;
        else if (len == 4 && !memcmp(p, "time", 4)) mask |= BACKMUX_HTML_CTRL_TIME;
        else if (len == 3 && !memcmp(p, "crt", 3)) mask |= BACKMUX_HTML_CTRL_CRT;
        else return false;
        if (!comma) break;
        p = comma + 1;
    }
    *out = mask;
    return true;
}

static int export_file(const struct backmux_store *store, const char *id, const char *format, const char *path,
                       const struct backmux_html_export_opts *html_opts, int range_args, char **range, FILE *progress) {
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
            uint64_t run_start, first, last;
            if (!strcmp(format, "archive")) {
                rc = backmux_recording_copy(&recording, out);
            } else if (!export_range(&recording, range_args, range, &run_start, &first, &last)) {
                errno = EINVAL;
            } else if (!strcmp(format, "html")) {
                struct backmux_html_export_opts resolved = *html_opts;
                record_export_meta(store, id, run_start, last, &resolved.cols, &resolved.agent_harness, &resolved.mouse_reporting);
                rc = backmux_recording_export_html(&recording, first, last, &resolved, out, progress);
            } else {
                char absolute[BACKMUX_PATH_MAX];
                int closed = fclose(out);
                out = NULL;
                if (!closed && realpath(temporary, absolute))
                    rc = backmux_recording_export_video(&recording, first, last, html_opts->crt, absolute, progress);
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
    uint64_t run = 1, start, end, next_start, next_end;
    uint64_t moves_end = backmux_moves_end(&recording.moves);
    th_status status;
    while ((status = th_reader_run_range(recording.reader, run, &start, &end)) == TH_OK) {
        if (end < start) { status = TH_ERR_CORRUPT; break; }
        bool has_next = run < UINT64_MAX && th_reader_run_range(recording.reader, run + 1, &next_start, &next_end) == TH_OK;
        if (!has_next && moves_end > end) end = moves_end;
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
        bool report = false, saw_crt = false, saw_no_crt = false, saw_html_opt = false;
        struct backmux_html_export_opts html_opts = {
            .initial_speed = 1.0,
            .initial_font = 14, /* CLI default matches web player default (Save Export dialog defaults to 32) */
            .controls = BACKMUX_HTML_CTRL_ALL,
        };
        char *pos[8];
        char *pres_buf = NULL;
        int pos_argc = 0;
        for (int i = 2; i < argc; i++) {
            if (!strcmp(argv[i], "--progress")) report = true;
            else if (!strcmp(argv[i], "--crt")) saw_crt = true;
            else if (!strcmp(argv[i], "--no-crt")) saw_no_crt = true;
            else if (!strcmp(argv[i], "--autoplay")) { html_opts.autoplay = true; saw_html_opt = true; }
            else if (!strcmp(argv[i], "--no-autoplay")) { html_opts.autoplay = false; saw_html_opt = true; }
            else if (!strcmp(argv[i], "--loop")) { html_opts.loop = true; saw_html_opt = true; }
            else if (!strcmp(argv[i], "--no-loop")) { html_opts.loop = false; saw_html_opt = true; }
            else if (!strcmp(argv[i], "--speed")) {
                if (i + 1 >= argc) {
                    free(pres_buf);
                    fputs("backmux: error: --speed requires a value (0, or 0.01..100 with optional -)\n", stderr);
                    return BACKMUX_EXIT_USAGE;
                }
                char *end = NULL;
                double v = strtod(argv[++i], &end);
                double mag = fabs(v);
                if (!end || end == argv[i] || *end || !isfinite(v) || mag > 100.0 || (v != 0.0 && mag < 0.01)) {
                    free(pres_buf);
                    fputs("backmux: error: --speed must be 0 or between 0.01 and 100 (positive or negative)\n", stderr);
                    return BACKMUX_EXIT_USAGE;
                }
                html_opts.initial_speed = v;
                saw_html_opt = true;
            } else if (!strcmp(argv[i], "--font-size")) {
                if (i + 1 >= argc) {
                    fputs("backmux: error: --font-size requires a value (fit or 8..128)\n", stderr);
                    return BACKMUX_EXIT_USAGE;
                }
                const char *v = argv[++i];
                if (!strcmp(v, "fit") || !strcmp(v, "Fit")) {
                    html_opts.initial_font = 0;
                } else {
                    char *end = NULL;
                    unsigned long f = strtoul(v, &end, 10);
                    if (!end || end == v || *end || f < 8 || f > 128) {
                        fputs("backmux: error: --font-size must be fit or an integer from 8 to 128\n", stderr);
                        return BACKMUX_EXIT_USAGE;
                    }
                    html_opts.initial_font = (uint16_t)f;
                }
                saw_html_opt = true;
            } else if (!strcmp(argv[i], "--controls")) {
                if (i + 1 >= argc) {
                    free(pres_buf);
                    fputs("backmux: error: --controls requires all, none, 0..127, or comma-separated names (playback,scrub,speed,jog,font-size,time,crt)\n", stderr);
                    return BACKMUX_EXIT_USAGE;
                }
                if (!parse_html_controls(argv[++i], &html_opts.controls)) {
                    free(pres_buf);
                    fputs("backmux: error: --controls must be all, none, 0..127, or comma-separated names (playback,scrub,speed,jog,font-size,time,crt)\n", stderr);
                    return BACKMUX_EXIT_USAGE;
                }
                saw_html_opt = true;
            } else if (!strcmp(argv[i], "--crt-profile")) {
                if (i + 1 >= argc) {
                    free(pres_buf);
                    fputs("backmux: error: --crt-profile requires a profile name\n", stderr);
                    return BACKMUX_EXIT_USAGE;
                }
                html_opts.crt_profile = argv[++i];
                saw_html_opt = true;
            } else if (!strcmp(argv[i], "--controls-mode")) {
                if (i + 1 >= argc) {
                    free(pres_buf);
                    fputs("backmux: error: --controls-mode requires always, button, on-complete, or hidden\n", stderr);
                    return BACKMUX_EXIT_USAGE;
                }
                const char *m = argv[++i];
                if (strcmp(m, "always") && strcmp(m, "button") && strcmp(m, "on-complete") && strcmp(m, "hidden")) {
                    free(pres_buf);
                    fputs("backmux: error: --controls-mode must be always, button, on-complete, or hidden\n", stderr);
                    return BACKMUX_EXIT_USAGE;
                }
                html_opts.control_visibility = m;
                saw_html_opt = true;
            } else if (!strcmp(argv[i], "--presentation")) {
                if (i + 1 >= argc) {
                    free(pres_buf);
                    fputs("backmux: error: --presentation requires a JSON file path\n", stderr);
                    return BACKMUX_EXIT_USAGE;
                }
                FILE *pf = fopen(argv[++i], "rb");
                if (!pf) {
                    free(pres_buf);
                    fprintf(stderr, "backmux: error: cannot read presentation file: %s\n", strerror(errno));
                    return 1;
                }
                fseek(pf, 0, SEEK_END);
                long sz = ftell(pf);
                rewind(pf);
                if (sz <= 0 || sz > 4 * 1024 * 1024) {
                    fclose(pf);
                    free(pres_buf);
                    fputs("backmux: error: presentation JSON file is empty or too large\n", stderr);
                    return BACKMUX_EXIT_USAGE;
                }
                free(pres_buf);
                pres_buf = malloc((size_t)sz + 1);
                if (!pres_buf || fread(pres_buf, 1, (size_t)sz, pf) != (size_t)sz) {
                    free(pres_buf);
                    fclose(pf);
                    fputs("backmux: error: failed to read presentation JSON\n", stderr);
                    return 1;
                }
                pres_buf[sz] = '\0';
                fclose(pf);
                html_opts.presentation_json = pres_buf;
                saw_html_opt = true;
            } else if (pos_argc < (int)(sizeof(pos) / sizeof(pos[0]))) pos[pos_argc++] = argv[i];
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
        if (saw_html_opt && strcmp(format, "html") != 0) {
            fputs("backmux: error: HTML options (--speed, --font-size, --autoplay, --no-autoplay, --loop, --no-loop, --controls) apply only to html exports\n", stderr);
            return BACKMUX_EXIT_USAGE;
        }
        if ((native && pos_argc != 2) || (!native && !rendered) || pos_argc == 4 || pos_argc > 5) return BACKMUX_EXIT_USAGE;
        html_opts.crt = crt_flag >= 0 ? crt_flag != 0 : backmux_export_crt_default(home);
        char ffmpeg[BACKMUX_PATH_MAX];
        if (!strcmp(format, "video") && backmux_find_binary_path("ffmpeg", ffmpeg, sizeof(ffmpeg)) != 0) {
            fputs("Install FFmpeg with libx264 to export MP4.\n", stderr);
            return 1;
        }
        if (home && home[0]) backmux_agents_set_home(home);
        if (report) { puts("000"); fflush(stdout); }
        if (export_file(store, item->id, format, path, &html_opts, pos_argc - 2, pos + 2, report ? stdout : NULL) == 0) {
            free(pres_buf);
            if (report) puts("100");
            return 0;
        }
        free(pres_buf);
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
                        "       backmux manager export <target> html <path> [--crt|--no-crt] [--speed N]\n"
                        "              [--font-size fit|8..128] [--autoplay|--no-autoplay] [--loop|--no-loop]\n"
                        "              [--controls all|none|0..127|LIST] [<run> [<from-seconds> <to-seconds>]]\n"
                        "       backmux manager export <target> video <path> [--crt|--no-crt] [<run> [<from-seconds> <to-seconds>]]\n");
        return BACKMUX_EXIT_USAGE;
    }
    fprintf(stderr, "backmux: could not %s %s: %s\n", argv[0], argv[1], strerror(errno));
    return 1;
}

int backmux_mcp_recording(const struct backmux_store *store, char **args) {
    struct backmux_recording recording;
    uint64_t run = parse_run(args[1]), ms = parse_run(args[2]), start, end;
    if (!backmux_valid_id(args[0]) || !run || (!ms && strcmp(args[2], "0")) ||
        open_recording(store, args[0], &recording) != 0) return 1;
    struct backmux_snapshot frame = {0};
    th_cursor cursor;
    th_seek_result position;
    int rc = 1;
    char *range[] = {args[1]};
    if (export_range(&recording, 1, range, &start, &start, &end) &&
        ms <= (end - start) / 1000000 &&
        th_seek_time(recording.reader, start + ms * 1000000, &position) == TH_OK &&
        position.selected_time_ns >= start && position.selected_time_ns <= end &&
        backmux_recording_frame(&recording, start + ms * 1000000, false, 80, 24, &frame, &cursor) == 0 &&
        backmux_secret_mask_frame(store, &frame) == 0) {
        printf("{\"at_ms\":%" PRIu64 ",\"rows\":%u,\"cols\":%u}%c",
               (position.selected_time_ns - start) / 1000000, frame.rows, frame.cols, 0);
        if (!strcmp(args[3], "png")) {
            struct backmux_render_options opts;
            backmux_render_options_init(&opts);
            rc = backmux_snapshot_write_png(&frame, &opts, stdout) != 0;
        } else rc = backmux_snapshot_write_text(&frame, stdout, !strcmp(args[3], "ruler")) != 0;
    }
    backmux_snapshot_free(&frame);
    backmux_recording_close(&recording);
    return rc;
}

/* The broker supplies the masked output of a scope-checked logs command. */
int backmux_mcp_filter(int argc, char **args) {
    struct backmux_log_filter_options opts;
    backmux_log_filter_options_init(&opts);
    opts.literal = args[0];
    uint64_t offset = parse_run(args[1]), count = parse_run(args[2]);
    if (argc > BACKMUX_LOG_VIEWER_MAX_EXAMPLES + 3 || !count || count > 500 || offset > INT64_MAX) return 1;
    opts.visible_capacity = opts.max_results = count;
    FILE *file = tmpfile();
    if (!file) return 1;
    char *examples[BACKMUX_LOG_VIEWER_MAX_EXAMPLES] = {0};
    int rc = 1;
    char buf[16384];
    size_t n;
    while ((n = fread(buf, 1, sizeof(buf), stdin)))
        if (fwrite(buf, 1, n, file) != n) goto done;
    if (ferror(stdin) || fflush(file)) goto done;
    for (int i = 3; i < argc; i++) {
        size_t cap = 0;
        if (fseeko(file, (off_t)parse_run(args[i]), SEEK_SET) ||
            getline(&examples[i-3], &cap, file) < 0) goto done;
        examples[i-3][strcspn(examples[i-3], "\r\n")] = 0;
        opts.exclude_examples[opts.exclude_example_count++] = examples[i-3];
    }
    struct backmux_log_filter_result page = {0};
    if (lseek(fileno(file), (off_t)offset, SEEK_SET) < 0 ||
        backmux_log_filter_fd(fileno(file), &opts, &page) != 0) goto done;
    printf("{\"cursor\":\"%jd\",\"eof\":%s,\"lines\":[", (intmax_t)page.next_offset,
           page.reached_eof ? "true" : "false");
    for (size_t i = 0; i < page.line_count; i++) {
        printf("%s{\"id\":\"line-%jd\",\"text\":\"", i ? "," : "", (intmax_t)page.line_offsets[i]);
        backmux_json_escape(stdout, page.lines[i]);
        printf("\"}");
    }
    puts("]}");
    backmux_log_filter_result_free(&page);
    rc = ferror(stdout) ? 1 : 0;
done:
    for (int i = 3; i < argc; i++) free(examples[i-3]);
    fclose(file);
    return rc;
}
