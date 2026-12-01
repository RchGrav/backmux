/* Runs the log viewer (src/viewer) on a file. The suite drives it inside a
 * backmux terminal (tests/test_viewer.sh), and it serves for trying the
 * viewer by hand. It is not part of backmux: the viewer is not linked into
 * the binary until the pane viewer exists.
 *
 *   viewer-demo [--follow] [--index | --made-up-index] [--replay] FILE
 */
#include "backmux/config.h"
#include "backmux/log_viewer.h"

#define DEMO_BASE_US 1700000000000000ULL /* 2023-11-14 22:13:20 UTC */

static const char *log_path;
static bool made_up;

/* An index worked out from the file, since nothing recorded one: a record
 * per line, one second apart from a fixed start; a line starting "ERR" is
 * stderr. --made-up-index marks it as timing that was never recorded. */
static int load_index(void *userdata, struct backmux_logidx_map *out) {
    (void)userdata;
    memset(out, 0, sizeof(*out));
    FILE *f = fopen(log_path, "r");
    if (!f) return -1;
    size_t cap = 0;
    char *line = NULL;
    size_t line_cap = 0;
    ssize_t n;
    off_t at = 0;
    while ((n = getline(&line, &line_cap, f)) > 0) {
        if (out->count == cap) {
            cap = cap ? cap * 2 : 64;
            struct backmux_logidx_record *grown = realloc(out->records, cap * sizeof(*grown));
            if (!grown) break;
            out->records = grown;
        }
        struct backmux_logidx_record *r = &out->records[out->count];
        r->offset = at;
        r->len = (uint32_t)n;
        r->ts_us = DEMO_BASE_US + (uint64_t)out->count * 1000000ULL;
        r->meta = strncmp(line, "ERR", 3) == 0 ? BACKMUX_LOGIDX_META_STREAM_STDERR : 0;
        out->count++;
        at += n;
    }
    free(line);
    fclose(f);
    out->base_unix_us = DEMO_BASE_US;
    out->synthetic = made_up;
    return out->count ? 0 : -1;
}

/* The process counts as running until FILE.exited appears; that file holds
 * its exit code. */
static bool exited_code(int *code) {
    char path[4096];
    snprintf(path, sizeof(path), "%s.exited", log_path);
    FILE *f = fopen(path, "r");
    if (!f) return false;
    if (fscanf(f, "%d", code) != 1) *code = 0;
    fclose(f);
    return true;
}

static bool is_running(void *userdata) {
    (void)userdata;
    int code;
    return !exited_code(&code);
}

static bool exit_code(void *userdata, int *code_out) {
    (void)userdata;
    return exited_code(code_out);
}

int main(int argc, char **argv) {
    struct backmux_log_viewer_follow follow = {0};
    struct backmux_log_viewer_context context = {0};
    for (int i = 1; i < argc; i++) {
        if (!strcmp(argv[i], "--follow")) follow.enabled = true;
        else if (!strcmp(argv[i], "--index")) context.load_index = load_index;
        else if (!strcmp(argv[i], "--made-up-index")) context.load_index = load_index, made_up = true;
        else if (!strcmp(argv[i], "--replay")) context.replay = true;
        else log_path = argv[i];
    }
    if (!log_path) {
        fprintf(stderr, "usage: viewer-demo [--follow] [--index | --made-up-index] [--replay] FILE\n");
        return 2;
    }
    int fd = open(log_path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        perror(log_path);
        return 1;
    }
    follow.is_running = is_running;
    follow.exit_code = exit_code;
    context.name = "demo";
    context.log_path = log_path;
    context.active = follow.enabled;
    struct backmux_log_filter_options opts;
    backmux_log_filter_options_init(&opts);
    int rc = backmux_log_viewer_tty_fd(fd, "demo", &opts, &follow, &context, false);
    close(fd);
    return rc == 0 ? 0 : 1;
}
