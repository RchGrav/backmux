#include "backmux/config.h"
#include "backmux/cli.h"
#include "backmux/core.h"
#include "backmux/runtime.h"
#include "launch_values.h"

#define EXEC_INPUT_LIMIT (128u * 1024u)

struct options {
    const char *cwd;
    char **env;
    int envc;
    bool detach, input;
};

static int add_env(struct options *opts, const char *value) {
    if (strchr(value, '=')) return cli_append_env_assignment(value, &opts->env, &opts->envc);
    const char *inherited = getenv(value);
    if (!inherited) return 0;
    char *entry;
    if (asprintf(&entry, "%s=%s", value, inherited) < 0) return 1;
    int rc = cli_append_env_assignment(entry, &opts->env, &opts->envc);
    free(entry);
    return rc;
}

static int parse(int argc, char **argv, struct options *opts, int *first) {
    for (; *first < argc; (*first)++) {
        const char *arg = argv[*first];
        if (!strcmp(arg, "--")) {
            (*first)++;
            break;
        }
        if (arg[0] != '-' || !arg[1]) break;
        if (!strcmp(arg, "--help") || !strcmp(arg, "-h")) return BACKMUX_RC_SHOW_HELP;
        if (!strcmp(arg, "--detach") || !strcmp(arg, "-d")) opts->detach = true;
        else if (!strcmp(arg, "--interactive") || !strcmp(arg, "-i")) opts->input = true;
        else if (!strcmp(arg, "--tty") || !strcmp(arg, "-t")) {
            fprintf(stderr, "backmux exec: allocating an execution terminal is unavailable\n");
            return 1;
        } else {
            const char *eq = strchr(arg, '=');
            size_t size = eq ? (size_t)(eq - arg) : strlen(arg);
            bool cwd = !strcmp(arg, "-w") || (size == 9 && !strncmp(arg, "--workdir", size));
            bool env = !strcmp(arg, "-e") || (size == 5 && !strncmp(arg, "--env", size));
            bool file = size == 10 && !strncmp(arg, "--env-file", size);
            if (!cwd && !env && !file) {
                fprintf(stderr, "backmux exec: unknown option '%s'\n", arg);
                return 1;
            }
            const char *value = eq ? eq + 1 : ++*first < argc ? argv[*first] : NULL;
            if (!value || !*value) {
                fprintf(stderr, "backmux exec: %s requires a value\n", arg);
                return 1;
            }
            if (cwd) opts->cwd = value;
            else {
                int rc = file ? cli_append_env_file(value, &opts->env, &opts->envc) : add_env(opts, value);
                if (rc) return rc;
            }
        }
    }
    if (argc - *first < 2) {
        fprintf(stderr, "usage: backmux exec [OPTIONS] <target> PROGRAM [ARG...]\n");
        return 1;
    }
    return 0;
}

static bool write_input(FILE *f) {
    unsigned char input[4096];
    size_t total = 0, n;
    fputs(",\"stdin\":\"", f);
    while ((n = fread(input, 1, sizeof(input), stdin)) > 0) {
        if (n > EXEC_INPUT_LIMIT - total) {
            fprintf(stderr, "backmux exec: piped input exceeds 128 KiB\n");
            return false;
        }
        for (size_t i = 0; i < n; i++) fprintf(f, "%02x", (unsigned)input[i]);
        total += n;
    }
    if (ferror(stdin)) {
        fprintf(stderr, "backmux exec: could not read input: %s\n", strerror(errno));
        return false;
    }
    return fputc('"', f) != EOF;
}

static int request(const struct backmux_invocation *inv, const struct backmux_store *user, const struct backmux_store *system,
                   const struct options *opts, const char *target, int argc, char **argv) {
    if (opts->input && isatty(STDIN_FILENO)) {
        fprintf(stderr, "backmux exec: -i requires redirected input\n");
        return 1;
    }
    char *body = NULL;
    size_t len = 0;
    FILE *f = open_memstream(&body, &len);
    if (!f) return 1;
    fprintf(f, "exec%s\n{\"cwd\":\"", opts->detach ? " detach" : "");
    backmux_json_escape(f, opts->cwd ? opts->cwd : "");
    fputs("\",\"argv\":", f);
    backmux_write_json_argv(f, argc, argv);
    if (opts->envc) {
        fputs(",\"env\":", f);
        backmux_write_json_argv(f, opts->envc, opts->env);
    }
    bool ok = !opts->input || write_input(f);
    fputc('}', f);
    if (fclose(f) != 0) ok = false;
    int rc = ok ? backmux_cmd_exec_request(inv, user, system, target, body, len) : 1;
    free(body);
    return rc;
}

int backmux_cli_exec_action(const struct backmux_invocation *inv, const struct backmux_store *user,
                         const struct backmux_store *system, int argc, char **argv) {
    struct options opts = {0};
    int first = 0, rc = parse(argc, argv, &opts, &first);
    if (!rc) rc = request(inv, user, system, &opts, argv[first], argc - first - 1, argv + first + 1);
    backmux_free_argv_alloc(opts.env, opts.envc);
    return rc;
}
