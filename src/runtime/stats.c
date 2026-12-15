#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/store.h"
#include "backmux/platform.h"
#include "backmux/observe.h"
#include "process_adapter.h"

static volatile sig_atomic_t stats_stop;
static void stop(int sig) {
    (void)sig;
    stats_stop = 1;
}

struct stat_target {
    struct backmux_run_record r;
    struct stats_sample previous, current;
};

struct stats {
    struct stat_target *targets;
    size_t count;
    bool all, one_frame, full;
    const char *format;
    char boot[128];
};

static void sample(const struct backmux_run_record *r, struct stats_sample *out) {
    memset(out, 0, sizeof(*out));
    if (r->pid <= 1 || r->pgid <= 1 || r->sid <= 0) return;
    uint64_t here = backmux_current_pid_ns();
    if (here && r->pid_ns && here != r->pid_ns) return;
    pid_t *pids = NULL;
    size_t count = 0;
    bool denied = false;
    if (backmux_observe_run_pids(r, &pids, &count, &denied) != 0) return;
    out->pids = count;
    out->known = !denied && count > 0;
    out->measured = out->known;
    for (size_t i = 0; i < count; i++) {
        uint64_t cpu, rss;
        if (backmux_proc_read_cpu_rss(pids[i], &cpu, &rss) != 0 ||
            cpu > UINT64_MAX - out->cpu || rss > UINT64_MAX - out->rss) {
            out->measured = false;
            continue;
        }
        out->cpu += cpu;
        out->rss += rss;
    }
    free(pids);
}

static void format_bytes(uint64_t bytes, char out[32]) {
    static const char *const units[] = {"B", "KiB", "MiB", "GiB", "TiB"};
    double value = (double)bytes;
    size_t u = 0;
    while (value >= 1024.0 && u + 1 < sizeof(units) / sizeof(units[0])) {
        value /= 1024.0;
        u++;
    }
    snprintf(out, 32, u ? "%.1f%s" : "%.0f%s", value, units[u]);
}

static int append(struct stats *stats, const struct backmux_run_record *r) {
    for (size_t i = 0; i < stats->count; i++)
        if (!strcmp(stats->targets[i].r.id, r->id)) return 0;
    if (stats->count == SIZE_MAX / sizeof(*stats->targets)) return -1;
    struct stat_target *next = realloc(stats->targets, (stats->count + 1) * sizeof(*next));
    if (!next) return -1;
    stats->targets = next;
    struct stat_target *t = &stats->targets[stats->count++];
    memset(t, 0, sizeof(*t));
    snprintf(t->r.id, sizeof(t->r.id), "%s", r->id);
    snprintf(t->r.name, sizeof(t->r.name), "%s", r->name);
    t->r.pid = r->pid;
    t->r.pgid = r->pgid;
    t->r.sid = r->sid;
    t->r.pid_ns = r->pid_ns;
    t->r.proc_starttime_ticks = r->proc_starttime_ticks;
    t->r.has_boot = r->has_boot;
    memcpy(t->r.boot_id, r->boot_id, sizeof(t->r.boot_id));
    t->r.has_state = r->has_state;
    memcpy(t->r.state, r->state, sizeof(t->r.state));
    t->r.has_exit_code = r->has_exit_code;
    t->r.has_term_signal = r->has_term_signal;
    return 0;
}

static int collect(const char *id, const char *path, struct backmux_run_record *r, void *arg) {
    (void)id;
    (void)path;
    struct stats *stats = arg;
    if (!r || (!stats->all && backmux_eval_state(r, stats->boot) != STATE_RUNNING)) return 0;
    return append(stats, r);
}

static void printed_value(FILE *f, const char *str) {
    if (!str) fputs("null", f);
    else {
        fputc('"', f);
        backmux_json_escape(f, str);
        fputc('"', f);
    }
}

static void measure(const struct stats_sample *a, const struct stats_sample *b, double seconds,
                    struct bm_process_stats *result) {
    *result = (struct bm_process_stats){0};
    long ticks = sysconf(_SC_CLK_TCK);
    if (a->measured && b->measured && ticks > 0 && seconds > 0 && a->cpu <= b->cpu) {
        result->cpu_percent = 100.0 * (b->cpu - a->cpu) / ((double)ticks * seconds);
        snprintf(result->cpu, sizeof(result->cpu), "%.2f%%", result->cpu_percent);
    }
    if (b->measured) {
        result->rss_bytes = b->rss;
        format_bytes(b->rss, result->memory);
    }
    if (b->known) result->pids = b->pids;
}

static int stats_row(const struct stats *stats, const struct stat_target *t, double seconds) {
    char short_id[ID_DISPLAY_HEX_LEN + 1], pids[24];
    const char *id = stats->full ? t->r.id : backmux_run_id_display(t->r.id, short_id);
    const char *name = t->r.name[0] ? t->r.name : "-";
    struct bm_process_stats result;
    measure(&t->previous, &t->current, seconds, &result);
    const struct stats_sample *b = &t->current;
    if (b->known) snprintf(pids, sizeof(pids), "%zu", b->pids);
    if (!stats->format) {
        printf("%-*s  %-20s  %-8s  %-12s  %s\n", stats->full ? ID_STR_LEN - 1 : 14, id, name,
               result.cpu[0] ? result.cpu : "--", result.memory[0] ? result.memory : "--", b->known ? pids : "--");
        return 0;
    }
    char *json = NULL;
    size_t length = 0;
    FILE *f = open_memstream(&json, &length);
    if (!f) return 3;
    fputs("{\"ID\":", f); printed_value(f, id);
    fputs(",\"Name\":", f); printed_value(f, name);
    fputs(",\"CPUPerc\":", f); printed_value(f, result.cpu[0] ? result.cpu : NULL);
    fputs(",\"MemUsage\":", f); printed_value(f, result.memory[0] ? result.memory : NULL);
    fputs(",\"PIDs\":", f); fputs(b->known ? pids : "null", f);
    fputc('}', f);
    int rc = fclose(f) == 0 ? 0 : 3;
    if (!rc && !strcmp(stats->format, "json")) puts(json);
    else if (!rc && backmux_render_json_format(NULL, stats->format, json) &&
             backmux_render_json_format(stdout, stats->format, json)) putchar('\n');
    else if (!rc) rc = 1;
    free(json);
    if (rc == 1) fprintf(stderr, "backmux stats: format field unavailable\n");
    return rc;
}

static double now(void) {
    struct timespec ts = {0};
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec + ts.tv_nsec / 1e9;
}

static void sample_running(const struct backmux_run_record *r, const char *boot, struct stats_sample *out) {
    if (backmux_eval_state(r, boot) == STATE_RUNNING) sample(r, out);
    else memset(out, 0, sizeof(*out));
}

void bm_stats_begin(struct bm_process_snapshot *s) {
    char boot[128];
    s->sample_start = now();
    sample_running(&s->record, backmux_boot_id_or_null(boot), &s->previous);
}

void bm_stats_finish(struct bm_process_snapshot *s, struct bm_process_stats *result) {
    char boot[128];
    struct stats_sample current;
    double elapsed = now() - s->sample_start;
    sample_running(&s->record, backmux_boot_id_or_null(boot), &current);
    measure(&s->previous, &current, elapsed, result);
}

static void take(struct stats *stats, bool first) {
    for (size_t i = 0; i < stats->count; i++) {
        struct stat_target *t = &stats->targets[i];
        sample_running(&t->r, stats->boot, first ? &t->previous : &t->current);
    }
}

static int show(struct stats *stats) {
    struct sigaction sa = {.sa_handler = stop}, old_int, old_term;
    sigemptyset(&sa.sa_mask);
    sigaction(SIGINT, &sa, &old_int);
    sigaction(SIGTERM, &sa, &old_term);
    stats_stop = 0;
    bool once = stats->one_frame || !isatty(STDOUT_FILENO) || stats->count == 0;
    double previous = now();
    take(stats, true);
    int rc = 0;
    do {
        if (stats->count) {
            struct timespec delay = {.tv_sec = !once, .tv_nsec = once ? 250000000L : 0};
            if (nanosleep(&delay, NULL) != 0 && stats_stop) break;
        }
        double current = now();
        take(stats, false);
        if (!stats->format) {
            if (!once) fputs("\033[H\033[J", stdout);
            printf("%-*s  %-20s  %-8s  %-12s  %s\n", stats->full ? ID_STR_LEN - 1 : 14,
                   "BACKMUX ID", "NAME", "CPU %", "MEM (RSS)", "PIDS");
        }
        bool present = false;
        for (size_t i = 0; i < stats->count; i++) {
            int result = stats_row(stats, &stats->targets[i], current - previous);
            if (result && !rc) rc = result;
            present |= stats->targets[i].current.known;
            stats->targets[i].previous = stats->targets[i].current;
        }
        fflush(stdout);
        previous = current;
        if (!present) break;
    } while (!once && !stats_stop && rc == 0);
    sigaction(SIGINT, &old_int, NULL);
    sigaction(SIGTERM, &old_term, NULL);
    return ferror(stdout) ? 3 : rc;
}

int backmux_cmd_stats_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                          const struct backmux_store *system_store, int argc, char **argv) {
    struct stats stats = {0};
    (void)backmux_boot_id_or_null(stats.boot);
    int n = 0, result = 0;
    for (int i = 0; i < argc; i++) {
        const char *a = argv[i];
        if (!strcmp(a, "-h") || !strcmp(a, "--help")) return BACKMUX_RC_SHOW_HELP;
        if (!strcmp(a, "--no-stream")) stats.one_frame = true;
        else if (!strcmp(a, "--all") || !strcmp(a, "-a")) stats.all = true;
        else if (!strcmp(a, "--no-trunc")) stats.full = true;
        else if (!strcmp(a, "--format") || !strncmp(a, "--format=", 9)) {
            stats.format = a[8] == '=' ? a + 9 : ++i < argc ? argv[i] : NULL;
            if (!stats.format || !*stats.format || !backmux_render_json_format(NULL, stats.format, NULL)) {
                fprintf(stderr, "backmux stats: invalid format\n");
                return 1;
            }
        } else if (a[0] == '-') {
            fprintf(stderr, "backmux stats: unknown flag '%s'\n", a);
            return 1;
        } else argv[n++] = argv[i];
    }
    if (n == 0) {
        const struct backmux_store *store = inv->euid_root ? system_store : user_store;
        if (backmux_for_each_record(store->record_dir, collect, &stats) != 0) result = 3;
    }
    for (int i = 0; i < n; i++) {
        struct backmux_resolved_target target;
        bool hit = false, loaded = false;
        int rc = backmux_resolve_single(inv, user_store, system_store, "inspect", "stats", argv[i], &target, &hit);
        if (hit) {
            struct backmux_run_record r;
            char path[BACKMUX_PATH_MAX];
            rc = backmux_load_target_record(&target, false, &r, path, sizeof(path), &loaded);
            if (loaded) {
                if (append(&stats, &r) != 0) rc = 3;
                backmux_free_run_record(&r);
            }
        }
        if (rc && !result) result = rc;
    }
    if (stats.count || !result) {
        int rc = show(&stats);
        if (!result) result = rc;
    }
    free(stats.targets);
    return result;
}
