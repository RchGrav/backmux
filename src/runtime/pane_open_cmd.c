/* runtime/pane_open_cmd.c - backmux open [--name <name>] [--cwd <dir>] [--] <cmd...> | <target>
 *
 * Opens a new command or an existing terminal process record (running, ended,
 * or lost) in the next free pane slot of the active Backmux terminal. Works
 * both inside a pane and outside every pane (e.g. from an ACP operator agent
 * or external CLI), targeting the current terminal, the only terminal, or the
 * primary terminal. */
#include "backmux/config.h"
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

static int find_local_record(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                             const struct backmux_store *system_store, const char *token,
                             struct backmux_run_record *r) {
    char id[ID_STR_LEN], path[BACKMUX_PATH_MAX];
    const struct backmux_store *stores[2] = {user_store, inv->euid_root ? system_store : NULL};
    for (int i = 0; i < 2; i++) {
        if (!stores[i] || !stores[i]->record_dir[0]) continue;
        int match = backmux_find_record_token(stores[i], token, id);
        if (match == -2) return -6;
        if (match < 0) return -3;
        if (match == 1)
            return backmux_load_record_by_id(stores[i]->record_dir, id, r, path, sizeof(path)) == 0 ? 1 : -5;
    }
    return 0;
}

static int launch_detached_tty(const char *name, const char *cwd, int argc, char **argv, char *id, size_t idn) {
    char **words = calloc((size_t)argc + 8, sizeof(*words));
    if (!words) return 1;
    int n = 0;
    words[n++] = "backmux";
    words[n++] = "-dt";
    if (name) {
        words[n++] = "--name";
        words[n++] = (char *)name;
    }
    words[n++] = "--";
    for (int i = 0; i < argc; i++) words[n++] = argv[i];
    int rc = run_self_in_dir(cwd, words, id, idn);
    free(words);
    if (rc == 0 && !backmux_valid_id(id)) {
        fprintf(stderr, "backmux: process started, but gave no process ID to open\n");
        return 1;
    }
    return rc;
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
        if (!strcmp(argv[at], "--name") && at + 1 < argc) {
            name = argv[++at];
        } else if (!strncmp(argv[at], "--name=", 7)) {
            name = argv[at] + 7;
        } else if (!strcmp(argv[at], "--cwd") && at + 1 < argc) {
            cwd = argv[++at];
        } else if (!strncmp(argv[at], "--cwd=", 6)) {
            cwd = argv[at] + 6;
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
    if (!held && !backmux_has_target_terminal(user_store, "open")) return 1;

    char id[ID_STR_LEN + 8] = "", line[ID_STR_LEN + 8] = "";
    bool check_record = !name && !saw_dashdash && rem_argc == 1;
    struct backmux_run_record r;
    int found = check_record ? find_local_record(inv, user_store, system_store, rem_argv[0], &r) : 0;
    if (found < 0) return -found;

    if (found == 1) {
        char boot[128];
        bool running = backmux_eval_state(&r, backmux_boot_id_or_null(boot)) == STATE_RUNNING;
        bool tty = r.recipe.mode_tty, multi = r.recipe.allow_multi;
        snprintf(id, sizeof(id), "%s", r.id);
        backmux_free_run_record(&r);
        if (!tty) {
            fprintf(stderr, "backmux: %s has no terminal to show\n", rem_argv[0]);
            return 1;
        }
        if (here && !strcmp(id, here)) {
            fprintf(stderr, "backmux: %s is the process this pane runs\n", rem_argv[0]);
            return 1;
        }
        if (!running || multi) {
            char *words[] = {"backmux", "manager", "launch", id, (char *)here, NULL};
            int rc = run_self_in_dir(cwd, words, line, sizeof(line));
            if (rc != 0) return rc;
            if (backmux_valid_id(line)) snprintf(id, sizeof(id), "%s", line);
        }
    } else {
        struct backmux_linked_hit hit;
        int linked = check_record ? backmux_linked_find(user_store, rem_argv[0], false, &hit) : 0;
        if (linked > 1) {
            fprintf(stderr, "backmux: error: %d linked machines have a process named %s; rename one\n", linked,
                    rem_argv[0]);
            return 6;
        } else if (linked == 1) {
            if (!hit.tty) {
                fprintf(stderr, "backmux: %s on %s %s\n", hit.name, hit.machine,
                        hit.running ? "has no terminal to show" : "has ended");
                return 1;
            }
            snprintf(id, sizeof(id), "%s", hit.id);
        } else {
            int rc = launch_detached_tty(name, cwd, rem_argc, rem_argv, id, sizeof(id));
            if (rc != 0) return rc;
        }
    }

    if (held) {
        char path[BACKMUX_PATH_MAX], label[ALIAS_MAX_LEN + 1] = "";
        struct backmux_run_record started;
        if (backmux_load_record_by_id(user_store->record_dir, id, &started, path, sizeof(path)) == 0) {
            if (started.has_name) snprintf(label, sizeof(label), "%s", started.name);
            backmux_free_run_record(&started);
        }
        int rc = linked_open_there(user_store, by, id, here, label);
        if (rc == 0 && !inv->quiet) printf("%s\n", id);
        return rc;
    }

    char body[2 * ID_STR_LEN + 16], answer[240];
    if (here) snprintf(body, sizeof(body), "open %s %s\n", id, here);
    else snprintf(body, sizeof(body), "open %s\n", id);
    if (backmux_ask_terminal(user_store, body, 5000, "open", answer, sizeof(answer)) != 0) return 1;
    if (!strncmp(answer, "ok", 2)) {
        if (!inv->quiet) printf("%s\n", id);
        return 0;
    }
    fprintf(stderr, "backmux: %s\n", !strncmp(answer, "error ", 6) ? answer + 6 : answer);
    return 1;
}
