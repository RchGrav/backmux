/* runtime/pane_open.c - open a command, process record, remote machine, or
 * saved layout in a new pane of a Backmux terminal.
 *
 * Shared by:
 * - `backmux NAME` typed inside a pane (`backmux_open_as_pane`), where the
 *   focus returns to the pane it was typed in when the new pane ends.
 * - `backmux open [--name <name>] [--cwd <dir>] [--] <cmd...> | <target>`
 *   (`backmux_cmd_open_action`), which works both inside a pane and outside
 *   every pane (e.g. from an ACP operator agent or external shell), targeting
 *   the current terminal, the only terminal, or the primary terminal. */
#include "backmux/config.h"
#include "backmux/app.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/remote.h"
#include "remote_internal.h"
#include <sys/stat.h>

static const char usage_open[] =
    "usage: backmux open [--name <name>] [--cwd <dir>] [--] <cmd...>\n"
    "       backmux open <target>";

/* Run `backmux WORDS` (optionally in `cwd`) and read its first stdout line into
 * `out`. Stdout goes to a temporary file, not a pipe: a detached launch leaves
 * a broker running that holds inherited descriptors open. */
static int run_self_in_dir(const char *cwd, char *const *words, char *out, size_t on) {
    char self[BACKMUX_PATH_MAX];
    out[0] = '\0';
    FILE *tmp = tmpfile();
    if (!tmp || backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0) {
        if (tmp) fclose(tmp);
        return 1;
    }
    pid_t pid = fork();
    if (pid == 0) {
        if (cwd && chdir(cwd) != 0) {
            fprintf(stderr, "backmux: cannot use working directory %s: %s\n", cwd, strerror(errno));
            _exit(1);
        }
        int null = open("/dev/null", O_RDONLY | O_CLOEXEC);
        if (null >= 0) dup2(null, STDIN_FILENO);
        dup2(fileno(tmp), STDOUT_FILENO);
        size_t n = 0;
        while (words[n]) n++;
        char **argv = malloc((n + 1) * sizeof(*argv));
        if (!argv) _exit(127);
        argv[0] = self;
        for (size_t i = 1; i <= n; i++) argv[i] = words[i];
        execv(self, argv);
        free(argv);
        _exit(127);
    }
    int st = 0;
    while (pid > 0 && waitpid(pid, &st, 0) < 0 && errno == EINTR) {}
    rewind(tmp);
    if (pid > 0 && !fgets(out, (int)on, tmp)) out[0] = '\0';
    out[strcspn(out, "\n")] = '\0';
    fclose(tmp);
    return pid > 0 && WIFEXITED(st) ? WEXITSTATUS(st) : 1;
}

/* The record a lone token names, in this user's store (root: also the
 * system's). When `path_beats_short_id` is true, a short hex prefix that also
 * names a binary on PATH does not hijack the binary unless a record has that
 * exact name. Returns 1 found, 0 none, else negative exit status. */
static int find_record(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                       const struct backmux_store *system_store, const char *token, bool path_beats_short_id,
                       struct backmux_run_record *r) {
    char id[ID_STR_LEN], path[BACKMUX_PATH_MAX], bin[BACKMUX_PATH_MAX];
    bool short_prefix_on_path = path_beats_short_id && backmux_valid_id_prefix(token) && !backmux_valid_id(token) &&
                                backmux_find_binary_path(token, bin, sizeof(bin)) == 0;
    const struct backmux_store *stores[2] = {user_store, inv->euid_root ? system_store : NULL};
    for (int i = 0; i < 2; i++) {
        if (!stores[i] || !stores[i]->record_dir[0]) continue;
        int match = backmux_find_record_token(stores[i], token, id);
        if (match == -2) return short_prefix_on_path ? 0 : -6;
        if (match < 0) return -3;
        if (match == 1) {
            if (backmux_load_record_by_id(stores[i]->record_dir, id, r, path, sizeof(path)) != 0) return -5;
            if (short_prefix_on_path && (!r->has_name || strcmp(r->name, token) != 0)) {
                backmux_free_run_record(r);
                continue;
            }
            return 1;
        }
    }
    return 0;
}

const char *backmux_lone_machine(const char *word) {
    static struct backmux_remote machine;
    char path[BACKMUX_PATH_MAX], home_buf[BACKMUX_PATH_MAX];
    const char *home = backmux_home_dir(home_buf, sizeof(home_buf));
    return home && backmux_valid_alias(word) && backmux_find_binary_path(word, path, sizeof(path)) != 0 &&
                   backmux_remote_find(home, word, &machine) == 0
               ? machine.name : NULL;
}

bool backmux_lone_layout(const char *word) {
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX], found[BACKMUX_PATH_MAX], home_buf[BACKMUX_PATH_MAX];
    const char *home = backmux_home_dir(home_buf, sizeof(home_buf));
    return home && backmux_valid_alias(word) && backmux_find_binary_path(word, found, sizeof(found)) != 0 &&
           backmux_layouts_dir(home, dir, sizeof(dir)) == 0 &&
           backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, word) == 0 && backmux_path_exists(path);
}

static int start_program(const char *cwd, const char *name, bool dashdash, int argc, char **argv, const char *machine,
                         char *id, size_t idn) {
    char **words = calloc((size_t)argc + 9, sizeof(*words));
    int n = 0;
    if (!words) return 1;
    words[n++] = "backmux", words[n++] = "-dt";
    if (name) words[n++] = "--name", words[n++] = (char *)name;
    if (machine) {
        for (int i = 0; i < argc - 1; i++) words[n++] = argv[i];
        words[n++] = "--host", words[n++] = (char *)machine;
    } else {
        if (dashdash) words[n++] = "--";
        for (int i = 0; i < argc; i++) words[n++] = argv[i];
    }
    int rc = run_self_in_dir(cwd, words, id, idn);
    free(words);
    if (rc == 0 && !backmux_valid_id(id)) {
        fprintf(stderr, "backmux: process started, but gave no process ID to open\n");
        return 1;
    }
    return rc;
}

struct pane_open_req {
    const char *here;
    const char *cwd;
    const char *name;
    const char *verb;
    pid_t target_pid; /* >0: already chosen; <=0: pick when asking */
    bool lone;
    bool dashdash;
    bool allow_non_tty_fallback; /* true for bare `backmux NAME`, false for `backmux open` */
    bool print_id;
    bool path_beats_short_id;
    int raw_argc;
    char **raw_argv;
    int cmd_argc;
    char **cmd_argv;
};

static int send_open_to_terminal(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                                 const struct pane_open_req *req, bool held, const char *by, const char *id,
                                 bool launched_new) {
    if (held) {
        char path[BACKMUX_PATH_MAX], label[ALIAS_MAX_LEN + 1] = "";
        struct backmux_run_record started;
        if (backmux_load_record_by_id(user_store->record_dir, id, &started, path, sizeof(path)) == 0) {
            if (started.has_name) snprintf(label, sizeof(label), "%s", started.name);
            backmux_free_run_record(&started);
        }
        int rc = linked_open_there(user_store, by, id, req->here, label);
        if (rc == 0 && req->print_id && !inv->quiet) printf("%s\n", id);
        return rc;
    }
    char body[2 * ID_STR_LEN + 16], answer[240];
    if (req->here) snprintf(body, sizeof(body), "open %s %s\n", id, req->here);
    else snprintf(body, sizeof(body), "open %s\n", id);
    int ask_rc = req->target_pid > 0
                     ? backmux_ask_terminal_pid(user_store, req->target_pid, body, 5000, answer, sizeof(answer))
                     : backmux_ask_terminal(user_store, body, 5000, req->verb, answer, sizeof(answer));
    if (ask_rc != 0) return 1;
    if (!strncmp(answer, "ok", 2) || (launched_new && !strcmp(answer, "error it has ended"))) {
        if (req->print_id && !inv->quiet) printf("%s\n", id);
        return 0;
    }
    fprintf(stderr, "backmux: %s\n", !strncmp(answer, "error ", 6) ? answer + 6 : answer);
    return 1;
}

static int pane_open_common(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                            const struct backmux_store *system_store, const struct pane_open_req *req) {
    char id[ID_STR_LEN + 8] = "", line[ID_STR_LEN + 8], by[ALIAS_MAX_LEN + 1] = "";
    bool held = req->here && linked_held_by(user_store, req->here, by, sizeof(by));
    bool launched_new = false;
    struct backmux_run_record r;
    int found = req->lone ? find_record(inv, user_store, system_store, req->cmd_argv[0], req->path_beats_short_id, &r)
                          : 0;
    if (found < 0) return -found;
    struct backmux_linked_hit hit;
    int linked = req->lone && found == 0 ? backmux_linked_find(user_store, req->cmd_argv[0], false, &hit) : 0;
    if (found == 1) {
        char boot[128];
        bool running = backmux_eval_state(&r, backmux_boot_id_or_null(boot)) == STATE_RUNNING;
        bool tty = r.recipe.mode_tty, multi = r.recipe.allow_multi;
        bool acp = backmux_record_is_acp_broker(&r);
        snprintf(id, sizeof(id), "%s", r.id);
        backmux_free_run_record(&r);
        if (!tty && !acp) {
            if (req->allow_non_tty_fallback) return -1;
            fprintf(stderr, "backmux: %s has no terminal to show\n", req->cmd_argv[0]);
            return 1;
        }
        if (req->here && !strcmp(id, req->here)) {
            fprintf(stderr, "backmux: %s is the process this pane runs\n", req->cmd_argv[0]);
            return 1;
        }
        if (running && !multi && req->cwd) {
            fprintf(stderr, "backmux: error: --cwd cannot be used when attaching a running process\n");
            return BACKMUX_EXIT_USAGE;
        }
        if (!running || (multi && !acp)) {
            int rc = EILSEQ;
            char error[240] = "";
            if (!inv->euid_root && backmux_self_exe_unchanged())
                rc = bm_pane_launch_record(user_store->base, id, req->here, req->cwd, true, line, error, sizeof(error));
            if (rc == EILSEQ) {
                char *words[] = {"backmux", "manager", "launch", id, (char *)req->here, NULL};
                rc = run_self_in_dir(req->cwd, words, line, sizeof(line));
                if (rc) return rc;
            } else if (rc) {
                fprintf(stderr, "backmux: %s\n", *error ? error : "Cannot launch the process.");
                return -rc;
            }
            if (!backmux_valid_id(line)) {
                fputs("backmux: check the process list before opening another pane.\n", stderr);
                return 1;
            }
            memcpy(id, line, ID_STR_LEN);
            launched_new = true;
        }
    } else if (linked > 1) {
        fprintf(stderr, "backmux: error: %d linked machines have a process named %s; rename one\n", linked,
                req->cmd_argv[0]);
        return 6;
    } else if (linked == 1) {
        if (req->cwd) {
            fprintf(stderr, "backmux: error: --cwd cannot be used when opening a linked process\n");
            return BACKMUX_EXIT_USAGE;
        }
        if (!hit.tty) {
            fprintf(stderr, "backmux: %s on %s %s\n", hit.name, hit.machine,
                    hit.running ? "has no terminal to show" : "has ended");
            return 1;
        }
        snprintf(id, sizeof(id), "%s", hit.id);
    } else {
        if (req->lone && getenv("BACKMUX_MCP_TERMINAL_PID")) {
            fputs("The selected process is unavailable.\n", stderr);
            return 1;
        }
        const char *machine = req->lone ? backmux_lone_machine(req->cmd_argv[0]) : NULL;
        if (machine && req->cwd) {
            fprintf(stderr, "backmux: error: --cwd cannot be used when opening a remote machine\n");
            return BACKMUX_EXIT_USAGE;
        }
        if (req->lone && !machine && backmux_lone_layout(req->cmd_argv[0])) {
            if (req->cwd) {
                fprintf(stderr, "backmux: error: --cwd cannot be used when loading a layout\n");
                return BACKMUX_EXIT_USAGE;
            }
            if (held) {
                char layout[ALIAS_MAX_LEN + 2];
                snprintf(layout, sizeof(layout), "@%s", req->cmd_argv[0]);
                return linked_open_there(user_store, by, layout, req->here, NULL);
            }
            char *words[] = {"load", req->cmd_argv[0], NULL};
            return backmux_cmd_layout_action(inv, user_store, 2, words);
        }
        int rc = start_program(req->cwd, req->name, req->dashdash, req->raw_argc, req->raw_argv, machine, id,
                               sizeof(id));
        if (rc != 0) return rc;
        launched_new = true;
    }
    return send_open_to_terminal(inv, user_store, req, held, by, id, launched_new);
}

int backmux_open_as_pane(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                         const struct backmux_store *system_store, int argc, char **argv, int cmd_argc, char **cmd_argv,
                         bool plain, bool named) {
    const char *here = getenv("BACKMUX_ID");
    if (!backmux_valid_id(here) || cmd_argc < 1 || argc < cmd_argc) return -1;
    struct pane_open_req req = {
        .here = here,
        .verb = "it",
        .lone = plain && !named && cmd_argc == 1,
        .allow_non_tty_fallback = true,
        .raw_argc = argc,
        .raw_argv = argv,
        .cmd_argc = cmd_argc,
        .cmd_argv = cmd_argv,
    };
    return pane_open_common(inv, user_store, system_store, &req);
}

int backmux_cmd_open_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                            const struct backmux_store *system_store, int argc, char **argv) {
    const char *name = NULL, *cwd = NULL;
    bool saw_dashdash = false;
    int at = 0;
    for (; at < argc && argv[at][0] == '-'; at++) {
        if (!strcmp(argv[at], "-h") || !strcmp(argv[at], "--help")) return BACKMUX_RC_SHOW_HELP;
        if (!strcmp(argv[at], "--")) {
            saw_dashdash = true;
            at++;
            break;
        }
        if (!strcmp(argv[at], "--name")) {
            if (at + 1 >= argc || !argv[at + 1][0]) {
                fprintf(stderr, "backmux: error: --name requires a value\n%s\n", usage_open);
                return BACKMUX_EXIT_USAGE;
            }
            name = argv[++at];
        } else if (!strncmp(argv[at], "--name=", 7)) {
            name = argv[at] + 7;
            if (!name[0]) {
                fprintf(stderr, "backmux: error: --name requires a value\n%s\n", usage_open);
                return BACKMUX_EXIT_USAGE;
            }
        } else if (!strcmp(argv[at], "--cwd")) {
            if (at + 1 >= argc || !argv[at + 1][0]) {
                fprintf(stderr, "backmux: error: --cwd requires a directory\n%s\n", usage_open);
                return BACKMUX_EXIT_USAGE;
            }
            cwd = argv[++at];
        } else if (!strncmp(argv[at], "--cwd=", 6)) {
            cwd = argv[at] + 6;
            if (!cwd[0]) {
                fprintf(stderr, "backmux: error: --cwd requires a directory\n%s\n", usage_open);
                return BACKMUX_EXIT_USAGE;
            }
        } else {
            fprintf(stderr, "backmux: error: unknown flag '%s'\n%s\n", argv[at], usage_open);
            return BACKMUX_EXIT_USAGE;
        }
    }
    int rem_argc = argc - at;
    char **rem_argv = argv + at;
    if (rem_argc < 1) {
        fprintf(stderr, "%s\n", usage_open);
        return BACKMUX_EXIT_USAGE;
    }
    if (name && !backmux_valid_alias(name)) {
        fprintf(stderr, "backmux: error: invalid name '%s'\n", name);
        return 5;
    }
    if (cwd) {
        struct stat st;
        if (stat(cwd, &st) != 0 || !S_ISDIR(st.st_mode)) {
            fprintf(stderr, "backmux: cannot use working directory %s: %s\n", cwd,
                    stat(cwd, &st) != 0 ? strerror(errno) : "Not a directory");
            return 1;
        }
    }
    const char *here = getenv("BACKMUX_ID");
    if (!backmux_valid_id(here)) here = NULL;
    char by[ALIAS_MAX_LEN + 1] = "";
    bool held = here && linked_held_by(user_store, here, by, sizeof(by));
    pid_t target_pid = 0;
    if (!held) {
        const char *selected = getenv("BACKMUX_MCP_TERMINAL_PID");
        target_pid = selected ? (pid_t)atoi(selected) : backmux_pick_target_terminal(user_store, "open");
        if (target_pid <= 0) return 1;
    }
    struct pane_open_req req = {
        .here = here,
        .cwd = cwd,
        .name = name,
        .verb = "open",
        .target_pid = target_pid,
        .lone = !name && !saw_dashdash && rem_argc == 1,
        .dashdash = true,
        .print_id = true,
        .path_beats_short_id = true,
        .raw_argc = rem_argc,
        .raw_argv = rem_argv,
        .cmd_argc = rem_argc,
        .cmd_argv = rem_argv,
    };
    return pane_open_common(inv, user_store, system_store, &req);
}
