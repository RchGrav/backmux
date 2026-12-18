#include "backmux/config.h"
#include "backmux/app.h"
#include "backmux/console.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/recording.h"
#include "backmux/runtime_internal.h"
#include "backmux/store.h"
#include <math.h>
#include "indexed_log.h"
#include "th_rec.h"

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
    uint64_t run = n ? parse_run(args[0]) : 0;
    if ((n && !run) ||
        th_play_select_run(recording->reader, recording->moves.play, run, start, end) != TH_OK) return false;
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

/* The save dialog passes a complete ordered list. Open one recording at a time. */
struct chapter_arg { char *id, *range[3], *name, *screen; };

static int export_chapters(const struct backmux_store *store, const struct backmux_html_export_opts *options,
                           struct chapter_arg *list, FILE *out, FILE *progress) {
    for (size_t i = 0; i < options->chapter_count; i++) {
        struct chapter_arg *ch = list + i;
        struct backmux_html_export_opts opts = *options;
        opts.chapter_index = i;
        opts.chapter_name = ch->name;
        struct backmux_recording rec = {0};
        int rc = -1;
        if (ch->screen) {
            if (th_play_open(ch->screen, &rec.moves.play) != TH_OK) { errno = EINVAL; return -1; }
            rc = backmux_recording_export_html(&rec, 0, 0, &opts, out, NULL);
            th_play_close(rec.moves.play);
        } else {
            if (!*ch->id || strchr(ch->id, '/') || open_recording(store, ch->id, &rec)) return -1;
            uint64_t run, first, last;
            if (export_range(&rec, *ch->range[1] ? 3 : 1, ch->range, &run, &first, &last)) {
                record_export_meta(store, ch->id, run, last, &opts.cols, &opts.agent_harness, &opts.mouse_reporting);
                rc = backmux_recording_export_html(&rec, first, last, &opts, out, NULL);
            } else errno = EINVAL;
            backmux_recording_close(&rec);
        }
        if (rc) return rc;
        if (progress) {
            fprintf(progress, "%03u\n", (unsigned)((i+1)*99/options->chapter_count));
            fflush(progress);
        }
    }
    return 0;
}

static int export_file(const struct backmux_store *store, const char *id, const char *format, const char *path,
                       const struct backmux_html_export_opts *html_opts, int range_args, char **range, FILE *progress, struct chapter_arg *list) {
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
    if (html_opts->chapter_count) rc = export_chapters(store, html_opts, list, out, progress);
    else if (!strcmp(format, "log")) {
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
    int failed = errno;
    if (out && fclose(out) != 0 && rc == 0) { rc = -1; failed = errno; }
    if (rc != 0) errno = failed;
    if (rc == 0) rc = link(temporary, path);
    int error = errno;
    unlink(temporary);
    errno = error;
    return rc;
}

int backmux_manager_recording(const struct backmux_session_item *item, const struct backmux_store *store,
                           const char *home, int argc, char **argv, bool json) {
    if (argc == 2 && !strcmp(argv[0], "runs")) {
        int error = bm_recording_runs(store->log_dir, item->id, json);
        if (!error) return 0;
        errno = error;
    } else if (argc >= 4 && !strcmp(argv[0], "export")) {
        bool report = false, saw_crt = false, saw_no_crt = false, saw_html_opt = false;
        bool saw_filter = false, saw_no_filter = false;
        struct backmux_html_export_opts html_opts = {
            .initial_speed = 1.0,
            .initial_font = 0, /* Fit */
            .controls = BACKMUX_HTML_CTRL_ALL,
        };
        struct chapter_arg list[32] = {0};
        uint32_t modules = 0;
        char *pos[8];
        char *pres_buf = NULL;
        int pos_argc = 0;
        for (int i = 2; i < argc; i++) {
            if (!strcmp(argv[i], "--progress")) report = true;
            else if (!strcmp(argv[i], "--clip") || !strcmp(argv[i], "--screen")) {
                bool screen = !strcmp(argv[i], "--screen");
                if (i + (screen ? 2 : 5) >= argc || html_opts.chapter_count == 32) {
                    free(pres_buf);
                    return BACKMUX_EXIT_USAGE;
                }
                struct chapter_arg *ch = &list[html_opts.chapter_count++];
                if (screen) ch->screen = argv[++i];
                else {
                    ch->id = argv[++i];
                    for (int j = 0; j < 3; j++) ch->range[j] = argv[++i];
                }
                ch->name = argv[++i];
                saw_html_opt = true;
            }
            else if (!strcmp(argv[i], "--no-pointer")) { modules |= TH_HTML_NO_POINTER; saw_html_opt = true; }
            else if (!strcmp(argv[i], "--stream")) { modules |= TH_HTML_STREAM; saw_html_opt = true; }
            else if (!strcmp(argv[i], "--crt")) saw_crt = true;
            else if (!strcmp(argv[i], "--no-crt")) saw_no_crt = true;
            else if (!strcmp(argv[i], "--autoplay")) { html_opts.autoplay = true; saw_html_opt = true; }
            else if (!strcmp(argv[i], "--no-autoplay")) { html_opts.autoplay = false; saw_html_opt = true; }
            else if (!strcmp(argv[i], "--loop")) { html_opts.loop = true; saw_html_opt = true; }
            else if (!strcmp(argv[i], "--no-loop")) { html_opts.loop = false; saw_html_opt = true; }
            else if (!strcmp(argv[i], "--filter")) { saw_filter = true; html_opts.no_filter = false; saw_html_opt = true; }
            else if (!strcmp(argv[i], "--no-filter")) { saw_no_filter = true; html_opts.no_filter = true; saw_html_opt = true; }
            else if (!strcmp(argv[i], "--speed")) {
                if (i + 1 >= argc) {
                    free(pres_buf);
                    fputs("backmux: error: --speed requires a value (0, or 0.0001..100 with optional -)\n", stderr);
                    return BACKMUX_EXIT_USAGE;
                }
                char *end = NULL;
                double v = strtod(argv[++i], &end);
                if (!end || end == argv[i] || *end || !backmux_export_speed_valid(v)) {
                    free(pres_buf);
                    fputs("backmux: error: --speed must be 0 or between 0.0001 and 100 (positive or negative)\n", stderr);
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
            } else if (!strcmp(argv[i], "--views")) {
                if (i + 1 >= argc || !(html_opts.views = th_html_views(argv[++i]))) {
                    free(pres_buf);
                    fputs("backmux: error: --views requires all or a list of terminal,classic,studio,wide,lcd\n", stderr);
                    return BACKMUX_EXIT_USAGE;
                }
                saw_html_opt = true;
            } else if (!strcmp(argv[i], "--aspect")) {
                if (i + 1 >= argc) {
                    free(pres_buf);
                    fputs("backmux: error: --aspect requires 4:3, 16:9 or fit-browser\n", stderr);
                    return BACKMUX_EXIT_USAGE;
                }
                const char *a = argv[++i];
                if (!strcmp(a, "4x3") || !strcmp(a, "4:3")) html_opts.aspect_ratio = "4:3";
                else if (!strcmp(a, "16x9") || !strcmp(a, "16:9")) html_opts.aspect_ratio = "16:9";
                else if (!strcmp(a, "fit-browser")) html_opts.aspect_ratio = "fit-browser";
                else {
                    free(pres_buf);
                    fputs("backmux: error: --aspect must be 4:3, 16:9 or fit-browser\n", stderr);
                    return BACKMUX_EXIT_USAGE;
                }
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
        html_opts.controls |= modules;
        if (html_opts.chapter_count && (pos_argc != 2 || strcmp(pos[0], "html"))) {
            free(pres_buf);
            return BACKMUX_EXIT_USAGE;
        }
        if (saw_crt && saw_no_crt) {
            free(pres_buf);
            fputs("backmux: error: --crt and --no-crt cannot be used together\n", stderr);
            return BACKMUX_EXIT_USAGE;
        }
        if (saw_filter && saw_no_filter) {
            free(pres_buf);
            fputs("backmux: error: --filter and --no-filter cannot be used together\n", stderr);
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
        if (html_opts.views && html_opts.aspect_ratio) {
            uint32_t need = !strcmp(html_opts.aspect_ratio, "16:9") ? TH_VIEW_WIDE :
                            !strcmp(html_opts.aspect_ratio, "4:3") ? TH_VIEW_CLASSIC | TH_VIEW_STUDIO : TH_VIEWS_ALL;
            if (!(html_opts.views & need)) {
                free(pres_buf);
                fputs("backmux: error: --views does not include the requested --aspect\n", stderr);
                return BACKMUX_EXIT_USAGE;
            }
        }
        char ffmpeg[BACKMUX_PATH_MAX];
        if (!strcmp(format, "video") && backmux_find_binary_path("ffmpeg", ffmpeg, sizeof(ffmpeg)) != 0) {
            fputs("Install FFmpeg with libx264 to export MP4.\n", stderr);
            return 1;
        }
        if (home && home[0]) backmux_agents_set_home(home);
        if (report) { puts("000"); fflush(stdout); }
        if (export_file(store, item->id, format, path, &html_opts, pos_argc - 2, pos + 2, report ? stdout : NULL, list) == 0) {
            free(pres_buf);
            if (report) puts("100");
            return 0;
        }
        int error = errno;
        free(pres_buf);
        if (error == EPROTONOSUPPORT) {
            fputs("Export failed. Unsupported recording format.\n", stderr);
            return 1;
        }
        if (error == EEXIST) {
            fputs("File exists. Choose another name.\n", stderr);
            return 1;
        }
        fprintf(stderr, "Export failed: %s\n", strerror(error));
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
                        "              [--views all|LIST] [--aspect 4:3|16:9|fit-browser] [--filter|--no-filter]\n"
                        "              [--font-size fit|8..128] [--autoplay|--no-autoplay] [--loop|--no-loop]\n"
                        "              [--controls all|none|0..127|LIST] [<run> [<from-seconds> <to-seconds>]]\n"
                        "       backmux manager export <target> video <path> [--crt|--no-crt] [<run> [<from-seconds> <to-seconds>]]\n");
        return BACKMUX_EXIT_USAGE;
    }
    if (errno == EPROTONOSUPPORT) fputs("Unsupported recording format.\n", stderr);
    else fprintf(stderr, "backmux: could not %s %s: %s\n",
                 !strcmp(argv[0], "runs") ? "list runs for" : argv[0], argv[1], strerror(errno));
    return 1;
}
