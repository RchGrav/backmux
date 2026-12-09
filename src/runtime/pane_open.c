/* runtime/pane_open.c - backmux NAME typed in a pane that a terminal
 * shows: NAME opens in a new pane of that terminal, never in the pane it
 * was typed in, and the terminal moves to it; when it exits, the
 * terminal goes back to the pane it was typed in (console/mux_open.c).
 * Why: typing backmux before a command asks for a pane of its own; to run
 * it in this pane, run it without backmux.
 *
 * NAME alone is, in this order: a process record here (an ID, then a
 * name); a linked machine's process (runtime/linked_find.c), typed with
 * no machine after it; a program on PATH; a remote machine (backmux remote
 * add), where a terminal starts as backmux -dt --host MACHINE starts it;
 * a saved layout, loaded into the zone in view (backmux layout load). With
 * words after it, a program. Why a program before a machine: a
 * machine's name can be changed, a program's cannot; a launch record for
 * that machine's terminal starts it by another name. The start of a name
 * has become the whole name before this (runtime/shorten.c), after a
 * program of that name: vi stays vi when a machine is named vince. Its folder is the folder this runs in, which is the
 * pane's current folder. A record that runs is shown, or with multi=on a
 * new process starts from its launch recipe; one that ended is launched as
 * the Record Manager launches it (backmux manager launch). A program
 * starts as backmux -dt starts it, with every option given. A record
 * without a terminal is left to the caller, which runs it as before.
 *
 * When a linked machine's terminal holds the pane over the link, NAME
 * starts here the same way, and that terminal opens it (linked_open.c). */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/remote.h"
#include "remote_internal.h"

/* backmux WORDS (executed with this program's path as argv[0]); what it
 * prints on stdout, its first line, in out. Its stderr is this command's,
 * so its errors are seen. Stdout goes to a temporary file, not a pipe: a
 * detached launch leaves a broker running that holds it open. The exit
 * status, or 1 when it did not run. */
static int run_self(char *const *words, char *out, size_t on) {
    char self[BACKMUX_PATH_MAX];
    out[0] = '\0';
    FILE *tmp = tmpfile();
    if (!tmp || backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0) {
        if (tmp) fclose(tmp);
        return 1;
    }
    pid_t pid = fork();
    if (pid == 0) {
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
 * system's). 1 found, 0 none, else the exit status for an error. */
static int find_record(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                       const struct backmux_store *system_store, const char *token, struct backmux_run_record *r) {
    char id[ID_STR_LEN], path[BACKMUX_PATH_MAX];
    const struct backmux_store *stores[2] = {user_store, inv->euid_root ? system_store : NULL};
    for (int i = 0; i < 2; i++) {
        if (!stores[i] || !stores[i]->record_dir[0]) continue;
        int match = backmux_find_record_token(stores[i], token, id);
        if (match == -2) return -6;
        if (match < 0) return -3;
        if (match == 1) return backmux_load_record_by_id(stores[i]->record_dir, id, r, path, sizeof(path)) == 0 ? 1 : -5;
    }
    return 0;
}

const char *backmux_lone_machine(const char *word) {
    static struct backmux_remote machine;
    char path[BACKMUX_PATH_MAX];
    const char *home = getenv("HOME");
    return home && backmux_valid_alias(word) && backmux_find_binary_path(word, path, sizeof(path)) != 0 &&
                   backmux_remote_find(home, word, &machine) == 0
               ? machine.name : NULL;
}

bool backmux_lone_layout(const char *word) {
    char dir[BACKMUX_PATH_MAX], path[BACKMUX_PATH_MAX], found[BACKMUX_PATH_MAX];
    const char *home = getenv("HOME");
    return home && backmux_valid_alias(word) && backmux_find_binary_path(word, found, sizeof(found)) != 0 &&
           backmux_layouts_dir(home, dir, sizeof(dir)) == 0 &&
           backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, word) == 0 && backmux_path_exists(path);
}

/* backmux -dt with the options given (argv without its last word) and
 * --host MACHINE, which starts a terminal there; without a machine, every
 * word given. Its ID in id. */
static int start_program(int argc, char **argv, const char *machine, char *id, size_t idn) {
    char **words = calloc((size_t)argc + 5, sizeof(*words));
    int n = 0;
    if (!words) return 1;
    words[n++] = "backmux", words[n++] = "-dt";
    for (int i = 0; i < (machine ? argc - 1 : argc); i++) words[n++] = argv[i];
    if (machine) words[n++] = "--host", words[n++] = (char *)machine;
    int rc = run_self(words, id, idn);
    free(words);
    if (rc == 0 && !backmux_valid_id(id)) {
        fprintf(stderr, "backmux: it started, but gave no process ID to show\n");
        return 1;
    }
    return rc;
}

int backmux_open_as_pane(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                         const struct backmux_store *system_store, int argc, char **argv, int cmd_argc, char **cmd_argv,
                         bool plain, bool named) {
    const char *here = getenv("BACKMUX_ID");
    char id[ID_STR_LEN + 8] = "", line[ID_STR_LEN + 8], by[ALIAS_MAX_LEN + 1];
    if (!backmux_valid_id(here) || cmd_argc < 1 || argc < cmd_argc) return -1;
    bool held = linked_held_by(user_store, here, by, sizeof(by)); /* the terminal is on machine by */
    struct backmux_run_record r;
    bool lone = plain && !named && cmd_argc == 1;
    int found = lone ? find_record(inv, user_store, system_store, cmd_argv[0], &r) : 0;
    struct backmux_linked_hit hit;
    int linked = lone && found == 0 ? backmux_linked_find(user_store, cmd_argv[0], false, &hit) : 0;
    if (found < 0) return -found;
    if (found == 1) {
        char boot[128];
        bool running = backmux_eval_state(&r, backmux_boot_id_or_null(boot)) == STATE_RUNNING;
        bool tty = r.recipe.mode_tty, multi = r.recipe.allow_multi;
        snprintf(id, sizeof(id), "%s", r.id);
        backmux_free_run_record(&r);
        if (!tty) return -1;
        if (!strcmp(id, here)) {
            fprintf(stderr, "backmux: %s is the process this pane runs\n", cmd_argv[0]);
            return 1;
        }
        if (!running || multi) {
            char *words[] = {"backmux", "manager", "launch", id, (char *)here, NULL};
            int rc = run_self(words, line, sizeof(line));
            if (rc != 0) return rc;
            if (backmux_valid_id(line)) snprintf(id, sizeof(id), "%s", line);
        }
    } else if (linked > 1) {
        fprintf(stderr, "backmux: error: %d linked machines have a process named %s; rename one\n", linked, cmd_argv[0]);
        return 6;
    } else if (linked == 1) {
        if (!hit.tty) {
            fprintf(stderr, "backmux: %s on %s %s\n", hit.name, hit.machine,
                    hit.running ? "has no terminal to show" : "has ended");
            return 1;
        }
        snprintf(id, sizeof(id), "%s", hit.id);
    } else {
        const char *machine = lone ? backmux_lone_machine(cmd_argv[0]) : NULL;
        if (lone && !machine && backmux_lone_layout(cmd_argv[0]) && held) {
            char layout[ALIAS_MAX_LEN + 2];
            snprintf(layout, sizeof(layout), "@%s", cmd_argv[0]);
            return linked_open_there(user_store, by, layout, here, NULL);
        }
        if (lone && !machine && backmux_lone_layout(cmd_argv[0])) {
            char *words[] = {"load", cmd_argv[0], NULL};
            return backmux_cmd_layout_action(inv, user_store, 2, words);
        }
        int rc = start_program(argc, argv, machine, id, sizeof(id));
        if (rc != 0) return rc;
    }
    if (held) {
        char path[BACKMUX_PATH_MAX];
        struct backmux_run_record started;
        bool named = backmux_load_record_by_id(user_store->record_dir, id, &started, path, sizeof(path)) == 0;
        char label[ALIAS_MAX_LEN + 1] = "";
        if (named && started.has_name) snprintf(label, sizeof(label), "%s", started.name);
        if (named) backmux_free_run_record(&started);
        return linked_open_there(user_store, by, id, here, label);
    }
    char body[2 * ID_STR_LEN + 16], answer[240];
    snprintf(body, sizeof(body), "open %s %s\n", id, here);
    if (backmux_ask_terminal(user_store, body, 5000, "it", answer, sizeof(answer)) != 0) return 1;
    if (!strncmp(answer, "ok", 2)) return 0;
    fprintf(stderr, "backmux: it runs, but the terminal did not show it: %s\n",
            !strncmp(answer, "error ", 6) ? answer + 6 : answer);
    return 1;
}
