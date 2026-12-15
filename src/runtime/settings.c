/* Process settings and related commands:
 * set/unset (working, program, args, name), info, recall, and delete.
 * (purge all is in purge_all.c.)
 *
 * Settings can change while a process is running or after it ends. name
 * changes target resolution immediately; working, program, and args affect
 * the next launch. */
#include "backmux/config.h"
#include "backmux/app.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/console.h"
#include "backmux/observe.h"

static const char set_usage[] =
    "usage: backmux set <target> <setting>[=<value>]\n"
    "       backmux unset <target> <setting>\n"
    "settings: working=DIR, program=PROGRAM, args=ARGS (or: args -- ARG...), name=NAME, source=FILE,\n"
    "          multi=on|off, shell=on|SHELL\n";

static const char *label_of(const struct backmux_run_record *r, char *display, size_t n) {
    if (r->has_name && r->name[0]) return r->name;
    backmux_run_id_display(r->id, display);
    (void)n;
    return display;
}

/* args= splits on spaces and tabs. args -- preserves the argument
 * boundaries supplied by the invoking shell, including embedded spaces. */
static int split_words(const char *s, char ***out, int *outc) {
    *out = NULL;
    *outc = 0;
    while (*s) {
        while (*s == ' ' || *s == '\t') s++;
        if (!*s) break;
        const char *start = s;
        while (*s && *s != ' ' && *s != '\t') s++;
        char **next = realloc(*out, ((size_t)*outc + 1) * sizeof(*next));
        if (!next) return -1;
        *out = next;
        if (!((*out)[*outc] = strndup(start, (size_t)(s - start)))) return -1;
        (*outc)++;
    }
    return 0;
}

enum setting_error {
    INVALID_SETTING = 20, INVALID_SOURCE, INVALID_WORKING, INVALID_SHELL, REMOTE_SHELL
};

static int resolve_setting(const char *token, const struct bm_setting *setting, bool report,
                           char resolved[BACKMUX_PATH_MAX]) {
    const char *key = setting->key, *value = setting->value;
    bool unset = setting->unset, is_args = !strcmp(key, "args");
    if (setting->count < 0 || (setting->count && (!setting->args || !is_args || value || unset))) return INVALID_SETTING;
    if (strcmp(key, "working") && strcmp(key, "program") && !is_args && strcmp(key, "name") && strcmp(key, "source") &&
        strcmp(key, "multi") && strcmp(key, "shell")) {
        if (report) fprintf(stderr, "backmux: error: unknown setting '%s'\n%s", key, set_usage);
        return INVALID_SETTING;
    }
    if (unset && value) {
        if (report) fprintf(stderr, "backmux: error: unset accepts a setting name without a value: backmux unset %s %s\n", token, key);
        return INVALID_SETTING;
    }
    if (unset && (!strcmp(key, "program") || !strcmp(key, "name"))) {
        if (report) fprintf(stderr, "backmux: error: %s cannot be unset: %s\n", key,
                !strcmp(key, "program") ? "a managed process requires a program; use backmux set NAME program=..."
                                        : "the process name is required; use backmux set NAME name=...");
        return INVALID_SETTING;
    }
    if (!unset &&
        (!strcmp(key, "working") || !strcmp(key, "program") || !strcmp(key, "name") || !strcmp(key, "source") || !strcmp(key, "shell")) &&
        (!value || !*value)) {
        if (report) fprintf(stderr, "backmux: error: %s requires a value: backmux set %s %s=...\n", key, token, key);
        return INVALID_SETTING;
    }
    if (!unset && !strcmp(key, "multi") && (!value || (strcmp(value, "on") && strcmp(value, "off")))) {
        if (report) fprintf(stderr, "backmux: error: multi is on or off: backmux set %s multi=on\n", token);
        return INVALID_SETTING;
    }
    if (unset) return 0;
    if (!strcmp(key, "source") || !strcmp(key, "working")) {
        bool source = !strcmp(key, "source");
        struct stat st;
        if (!realpath(value, resolved) || stat(resolved, &st) ||
            !(source ? S_ISREG(st.st_mode) : S_ISDIR(st.st_mode))) {
            if (report) fprintf(stderr, "backmux: error: %s: cannot resolve '%s' to an existing %s\n",
                                key, value, source ? "file" : "directory");
            return source ? INVALID_SOURCE : INVALID_WORKING;
        }
    }
    bool shell = !strcmp(key, "shell");
    if (shell || !strcmp(key, "program")) {
        int rc = shell ? backmux_shell_resolve(value, resolved, BACKMUX_PATH_MAX)
                       : backmux_find_binary_path(value, resolved, BACKMUX_PATH_MAX);
        struct stat st;
        if (rc || stat(resolved, &st) || !S_ISREG(st.st_mode) || access(resolved, X_OK)) {
            bool denied = !rc || errno == EACCES;
            if (report) fprintf(stderr, "backmux: error: %s: '%s' %s\n", key, value,
                                denied ? "is not executable" : "was not found (as a path, or on PATH)");
            return denied ? 126 : shell ? INVALID_SHELL : 127;
        }
    }
    return 0;
}

static int update_setting(const struct backmux_resolved_target *t, const struct bm_setting *setting,
                          const char *resolved, const char *token, struct bm_record_edit *out) {
    bool report = token != NULL;
    const char *key = setting->key, *value = setting->value;
    bool unset = setting->unset, is_args = !strcmp(key, "args");
    if (backmux_refresh_terminal(t->store.record_dir, t->id)) return 7;
    int lock_fd = backmux_store_lock(t->store.record_dir);
    if (lock_fd < 0) return 4;
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(t->store.record_dir, t->id, &r, path, sizeof(path))) {
        int rc = errno == ENOENT ? 5 : 4;
        backmux_store_unlock(lock_fd);
        return rc;
    }
    int rc = 4;
    if (!r.recipe.argv || r.recipe.argc < 1) goto out;
    if (!strcmp(key, "working")) {
        out->changed = r.recipe.has_working != !unset || r.recipe.explicit_working != !unset ||
                       strcmp(r.recipe.working, resolved) || (r.has_term && strcmp(r.term.cwd, resolved));
        r.recipe.has_working = r.recipe.explicit_working = !unset;
        snprintf(r.recipe.working, sizeof(r.recipe.working), "%s", resolved);
        if (r.has_term) snprintf(r.term.cwd, sizeof(r.term.cwd), "%s", resolved);
    } else if (!strcmp(key, "multi")) {
        bool multi = !unset && !strcmp(value, "on");
        out->changed = r.recipe.allow_multi != multi;
        r.recipe.allow_multi = multi;
    } else if (!strcmp(key, "shell")) {
        if (r.recipe.has_host && !unset) {
            if (report) fprintf(stderr, "backmux: error: shell: %s runs on %s, where its command starts in the login shell\n",
                                token, r.recipe.host);
            rc = REMOTE_SHELL;
            goto out;
        }
        out->changed = r.recipe.has_shell != !unset || strcmp(r.recipe.shell, resolved);
        r.recipe.has_shell = !unset;
        snprintf(r.recipe.shell, sizeof(r.recipe.shell), "%s", resolved);
    } else if (!strcmp(key, "source")) {
        out->changed = r.recipe.has_env_source != !unset || strcmp(r.recipe.env_source, resolved);
        r.recipe.has_env_source = !unset;
        snprintf(r.recipe.env_source, sizeof(r.recipe.env_source), "%s", resolved);
    } else if (!strcmp(key, "program")) {
        out->changed = !r.recipe.has_executable || strcmp(r.recipe.executable, resolved) || strcmp(r.recipe.argv[0], resolved);
        char *program = strdup(resolved);
        if (!program) goto out;
        free(r.recipe.argv[0]);
        r.recipe.argv[0] = program;
        r.recipe.has_executable = true;
        snprintf(r.recipe.executable, sizeof(r.recipe.executable), "%s", resolved);
    } else {
        char **words = NULL;
        int n = 0;
        if (value && split_words(value, &words, &n)) {
            backmux_free_argv_alloc(words, n);
            goto out;
        }
        if (!value) n = setting->count;
        char **args = calloc((size_t)n + 2, sizeof(*args));
        if (!args) {
            backmux_free_argv_alloc(words, value ? n : 0);
            goto out;
        }
        out->changed = n != r.recipe.argc - 1;
        for (int i = 0; i < n; i++) {
            args[i + 1] = value ? words[i] : strdup(setting->args[i]);
            if (!args[i + 1]) {
                backmux_free_argv_alloc(args, i + 1);
                goto out;
            }
            if (!out->changed && strcmp(args[i + 1], r.recipe.argv[i + 1])) out->changed = true;
        }
        free(words);
        args[0] = r.recipe.argv[0];
        r.recipe.argv[0] = NULL;
        backmux_free_argv_alloc(r.recipe.argv, r.recipe.argc);
        r.recipe.argv = args;
        r.recipe.argc = n + 1;
    }
    /* Explicit commands take precedence over the last terminal observation. */
    if (is_args || !strcmp(key, "program") || !strcmp(key, "shell")) {
        if (!r.recipe.explicit_command) out->changed = true;
        r.recipe.explicit_command = true;
    }
    if (backmux_write_record_atomic(t->store.record_dir, &r, r.recipe.argc, r.recipe.argv, NULL, 0)) {
        if (report) fprintf(stderr, "backmux: error: cannot write %s's record: %s\n", token, strerror(errno));
        rc = 1;
        goto out;
    }
    out->system_store = t->store.kind == STORE_SYSTEM_MANAGED;
    if (out->system_store) out->index_write_failed = backmux_write_public_index_atomic(&t->store, &r, NULL) != 0;
    memcpy(out->process, r.id, sizeof(out->process));
    if (r.has_name) snprintf(out->name, sizeof(out->name), "%s", r.name);
    out->saved = r.saved;
    rc = 0;
out:
    backmux_store_unlock(lock_fd);
    backmux_free_run_record(&r);
    return rc;
}

int bm_process_setting(const char *directory, bool system_allowed, const char *token,
                       const struct bm_setting *setting, bm_record_admit admit, void *context,
                       struct bm_record_edit *out) {
    if (!directory || !token || !setting || !setting->key || !out) return 3;
    *out = (struct bm_record_edit){0};
    char resolved[BACKMUX_PATH_MAX] = "";
    int rc = resolve_setting(token, setting, false, resolved);
    if (rc) return rc;
    if (!strcmp(setting->key, "name"))
        return bm_process_edit(directory, system_allowed, token, setting->value, admit, context, out);
    struct backmux_invocation inv;
    struct backmux_resolved_target target;
    rc = backmux_select_record(directory, system_allowed, token, false, &inv, &target);
    if (rc) return rc;
    if (bm_process_store_id(target.store.base, out->store, sizeof(out->store))) return 4;
    if (admit && !admit(context)) return 10;
    return update_setting(&target, setting, resolved, NULL, out);
}

int backmux_cmd_set_action(const struct backmux_invocation *inv,
                        const struct backmux_store *user_store,
                        const struct backmux_store *system_store,
                        int argc,
                        char **argv,
                        bool unset,
                        const char *scoped_target) {
    if (argc < 2) {
        fputs(set_usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    const char *token = scoped_target ? scoped_target : argv[0];
    char key[32];
    const char *value = NULL;
    const char *eq = strchr(argv[1], '=');
    size_t kl = eq ? (size_t)(eq - argv[1]) : strlen(argv[1]);
    if (kl == 0 || kl >= sizeof(key)) {
        fputs(set_usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    memcpy(key, argv[1], kl);
    key[kl] = '\0';
    if (eq) value = eq + 1;
    bool is_args = !strcmp(key, "args");
    /* Words after the setting belong only to "args" (args -- a b c). */
    int extra_first = 2;
    if (is_args && !eq && argc > 2 && !strcmp(argv[2], "--")) extra_first = 3;
    if (!(is_args && !eq && !unset) && argc > 2) {
        fputs(set_usage, stderr);
        return BACKMUX_EXIT_USAGE;
    }
    struct bm_setting setting = {key, value, (const char *const *)(argv + extra_first), argc - extra_first, unset};
    struct bm_record_edit out = {0};
    char resolved[BACKMUX_PATH_MAX] = "";
    int rc = resolve_setting(token, &setting, true, resolved);
    if (rc == INVALID_SETTING) return BACKMUX_EXIT_USAGE;
    if (rc == INVALID_SOURCE || rc == INVALID_WORKING) return 5;
    if (rc == INVALID_SHELL) return 127;
    if (rc) return rc;
    if (!strcmp(key, "name")) {
        if (bm_process_name_reserved(value)) {
            fprintf(stderr, "backmux: error: reserved process name '%s'\n", value);
            return BACKMUX_EXIT_USAGE;
        }
        return backmux_cmd_rename_action(inv, user_store, system_store, token, value);
    }
    struct backmux_resolved_target target;
    bool hit = false;
    rc = backmux_resolve_single(inv, user_store, system_store, "inspect", "set", token, &target, &hit);
    if (!hit) return rc ? rc : backmux_report_not_found(token);
    if (target.requires_root) return backmux_report_requires_root(target.id);
    rc = update_setting(&target, &setting, resolved, token, &out);
    if (rc == REMOTE_SHELL) return BACKMUX_EXIT_USAGE;
    if (rc == 7) return 1;
    if (!rc) {
        backmux_sig_note(inv, "backmux: %s: %s %s, from the next launch (backmux recall)\n",
                         out.name[0] ? out.name : out.process, key, unset ? "unset" : "set");
        if (out.index_write_failed) backmux_sig_note(inv, "backmux: could not update the public process index.\n");
    }
    return rc;
}

/* Describe the stored launch mode using the corresponding command name. */
static const char *call_kind(const struct backmux_run_record *r) {
    if (r->recipe.mode_shell) return "shell";
    if (r->recipe.mode_detach) return r->recipe.mode_tty ? "detach" : "server";
    if (r->recipe.mode_tty) return "call";
    return "server";
}

/* The terminal as last observed: its shell, its directory, the shell's
 * foreground workload - what save keeps and recall rebuilds. */
static void print_terminal_state(const struct backmux_run_record *r, enum run_state st) {
    if (!r->has_term) return;
    const struct backmux_term_state *t = &r->term;
    puts("\nTERMINAL STATE");
    char line[BACKMUX_PATH_MAX];
    if (t->argc <= 0 || backmux_format_argv_human(line, sizeof(line), t->argc, t->argv) != 0) snprintf(line, sizeof(line), "?");
    printf("%s%s\n", t->hosting_shell ? "shell:     " : "running:   ", line);
    printf("directory: %s\n", t->cwd);
    if (t->rows && t->cols) printf("size:      %u columns by %u rows\n", t->cols, t->rows);
    if (t->hosting_shell) {
        if (t->workload_argc > 0) {
            if (backmux_format_argv_human(line, sizeof(line), t->workload_argc, t->workload_argv) != 0) line[0] = '\0';
            printf("workload:  %s%s%s\n", line, !strcmp(t->foreground, "pipeline") ? " (part of a pipeline)" : "",
                   t->foreground_unread ? " (as last read; it could not be read now)" : "");
            printf("           pid %d, in %s\n", (int)t->workload_pid, t->workload_cwd);
        } else {
            printf("workload:  %s%s\n", !strcmp(t->foreground, "idle") ? "none (the shell is idle)" : "unavailable",
                   t->foreground_unread && !strcmp(t->foreground, "idle") ? " (as last read; it could not be read now)" : "");
        }
    }
    char when[64];
    backmux_format_rfc3339_utc_from_ns(t->observed_unix_ns, when, sizeof(when));
    printf("observed:  %s%s\n", when, st == STATE_RUNNING ? "" : " (the last observation before it ended)");
}

static void print_resources(const struct backmux_run_record *r, enum run_state st) {
    if (st != STATE_RUNNING) return;
    uint64_t here = backmux_current_pid_ns();
    if (r->pid_ns && here && r->pid_ns != here) return;
    pid_t *pids = NULL;
    size_t count = 0;
    bool denied = false;
    if (backmux_observe_run_pids(r, &pids, &count, &denied) != 0) return;
    uint64_t rss = 0;
    bool measured = count > 0 && !denied;
    for (size_t i = 0; i < count && measured; i++) {
        uint64_t cpu, bytes;
        measured = backmux_proc_read_cpu_rss(pids[i], &cpu, &bytes) == 0 && bytes <= UINT64_MAX - rss;
        if (measured) rss += bytes;
    }
    free(pids);
    puts("\nPROCESS GROUP RESOURCES");
    if (count && !denied) printf("processes: %zu\n", count);
    else puts("processes: unavailable");
    if (measured) printf("resident memory: %" PRIu64 " bytes (sum across processes)\n", rss);
    else puts("resident memory: unavailable");
    char ports[BACKMUX_PATH_MAX];
    backmux_observe_run_ports_column(r, ports, sizeof(ports));
    if (ports[0]) printf("endpoints: %s\n", ports);
}

static void print_initial_launch(const struct backmux_run_record *r) {
    const struct backmux_initial_launch *initial = &r->initial;
    const struct backmux_recipe *current = &r->recipe;
    if (!initial->argc) return;
    bool changed = initial->argc != current->argc || strcmp(initial->executable, current->executable) ||
                   strcmp(initial->cwd, current->working);
    for (int i = 0; i < initial->argc && !changed; i++) changed = strcmp(initial->argv[i], current->argv[i]) != 0;
    if (!changed) return;
    puts("\nINITIAL LAUNCH");
    printf("program:   %s\n", initial->executable[0] ? initial->executable : initial->argv[0]);
    if (initial->cwd[0]) printf("directory: %s\n", initial->cwd);
    fputs("argv:      ", stdout);
    backmux_write_json_argv(stdout, initial->argc, initial->argv);
    putchar('\n');
}

int backmux_cmd_info_action(const struct backmux_invocation *inv,
                         const struct backmux_store *user_store,
                         const struct backmux_store *system_store,
                         const char *token, bool json) {
    struct backmux_resolved_target target;
    bool hit = false, ok = false;
    int rc = backmux_resolve_single(inv, user_store, system_store, "inspect", "info", token, &target, &hit);
    if (!hit) return rc;
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    rc = backmux_load_target_record(&target, false, &r, path, sizeof(path), &ok);
    if (!ok) return rc;
    enum run_state st = backmux_info_state(&target.store, &r);
    if (json) {
        rc = backmux_write_process_json(stdout, &r, st, false, false, &target.store) == 0 ? 0 : 3;
        putchar('\n');
        backmux_free_run_record(&r);
        return rc;
    }
    char args[BACKMUX_PATH_MAX] = "";
    if (r.recipe.argc > 1) (void)backmux_format_argv_human(args, sizeof(args), r.recipe.argc - 1, r.recipe.argv + 1);
    puts("IDENTITY");
    printf("name:      %s\n", r.has_name ? r.name : "-");
    printf("id:        %s\n", r.id);
    struct backmux_passwd_entry owner;
    printf("%s UID: ", r.has_started_at ? "local launch" : "recorded");
    if (backmux_lookup_passwd_by_uid(r.uid, &owner) == 0) printf("%s (%u)\n", owner.name, (unsigned)r.uid);
    else printf("%u\n", (unsigned)r.uid);
    if (r.has_invocation) printf("invoking UID: %u\n", (unsigned)r.invoked_by_uid);
    printf("type:      %s\n", backmux_record_execution_type(&r));
    printf("saved:     %s\n", r.saved ? "yes" : "no");
    if (r.has_created_at) printf("created:   %s\n", r.created_at);
    puts("\nEXECUTION");
    printf("kind:      %s\n", call_kind(&r));
    printf("state:     %s", backmux_state_str(st));
    if (st != STATE_RUNNING && r.has_exit_code) printf(" (exit %d)", r.exit_code);
    if (st != STATE_RUNNING && r.has_term_signal && r.term_signal) printf(" (signal %d)", r.term_signal);
    putchar('\n');
    if (r.has_started_at) printf("started:   %s\n", r.started_at);
    if (r.has_ended_at && st != STATE_RUNNING) printf("ended:     %s\n", r.ended_at);
    if (st == STATE_RUNNING) {
        printf("pid:       %d\n", (int)r.pid);
        if (r.has_broker) printf("broker pid: %d\n", (int)r.broker_pid);
        if (r.start_unix_ns > 0 && (int64_t)time(NULL) >= r.start_unix_ns / 1000000000LL) {
            char duration[64];
            backmux_format_duration_human((int64_t)time(NULL) - r.start_unix_ns / 1000000000LL,
                                       duration, sizeof(duration));
            printf("uptime:    %s\n", duration);
        }
    }
    print_terminal_state(&r, st);
    puts("\nLAUNCH AND RESTORATION");
    if (r.recipe.has_shell) printf("shell:     %s (the program is typed into it)\n", r.recipe.shell);
    printf("program:   %s\n", r.recipe.has_executable ? r.recipe.executable :
           r.recipe.argc > 0 && r.recipe.argv ? r.recipe.argv[0] : "?");
    printf("args:      %s\n", args[0] ? args : "-");
    printf("working:   %s\n", r.recipe.has_working ? r.recipe.working : "- (recall uses the current working directory)");
    if (r.has_observed && r.observed_cwd[0]) printf("started in: %s\n", r.observed_cwd);
    if (r.recipe.has_size) printf("launch size: %dx%d\n", r.recipe.size_cols, r.recipe.size_rows);
    if (r.recipe.has_env_source) printf("source:    %s\n", r.recipe.env_source);
    if (r.recipe.allow_multi) printf("multi:     on (each launch starts a new process)\n");
    if (r.recipe.has_restart_policy) printf("restart:   %s\n", r.recipe.restart_policy);
    /* Omit environment values from this summary; inspect shows the record. */
    for (int i = 0; i < r.recipe.envc; i++) {
        const char *e = r.recipe.env[i];
        const char *q = strchr(e, '=');
        printf("%s%.*s\n", i == 0 ? "env:       " : "           ", q ? (int)(q - e) : (int)strlen(e), e);
    }
    print_initial_launch(&r);
    print_resources(&r, st);
    puts("\nLOG AND STORE");
    struct backmux_coverage coverage = backmux_coverage_read(&target.store, r.id);
    backmux_coverage_print(stdout, &coverage);
    struct stat dir;
    if (lstat(path, &dir) == 0 && S_ISREG(dir.st_mode))
        printf("record file UID: %u\n", (unsigned)dir.st_uid);
    if (lstat(target.store.base, &dir) == 0 && S_ISDIR(dir.st_mode))
        printf("store directory UID: %u\n", (unsigned)dir.st_uid);
    if (lstat(target.store.log_dir, &dir) == 0 && S_ISDIR(dir.st_mode))
        printf("history directory UID: %u\n", (unsigned)dir.st_uid);
    if (r.has_log) {
        struct stat log;
        printf("log:       %s\n", r.log_path);
        int fd = backmux_open_owned_file_no_symlink(r.log_path, &log);
        if (fd >= 0) {
            printf("log file UID: %u\n", (unsigned)log.st_uid);
            printf("log size:  %jd bytes\n", (intmax_t)log.st_size);
            close(fd);
        } else puts("log size:  unavailable");
    }
    if (r.has_console) printf("console:   %s\n", r.console_sock);
    printf("store:     %s\n", target.store.kind == STORE_SYSTEM_MANAGED ? "system" : "user");
    backmux_free_run_record(&r);
    return 0;
}

int backmux_cmd_recall_action(const struct backmux_invocation *inv,
                           const struct backmux_store *user_store,
                           const struct backmux_store *system_store,
                           const char *token) {
    struct backmux_resolved_target target;
    bool hit = false;
    int rc = backmux_resolve_single(inv, user_store, system_store, "inspect", "recall", token, &target, &hit);
    if (!hit) return rc;
    return backmux_recall_resolved(inv, &target, NULL);
}

int backmux_recall_resolved(const struct backmux_invocation *inv, const struct backmux_resolved_target *target,
                            const struct backmux_publication *publication) {
    bool ok = false;
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    int rc = backmux_load_target_record(target, false, &r, path, sizeof(path), &ok);
    if (!ok) return rc;
    char boot[128];
    bool running = backmux_eval_state(&r, backmux_boot_id_or_null(boot)) == STATE_RUNNING;
    char display[ID_DISPLAY_HEX_LEN + 1];
    char label[ALIAS_MAX_LEN + 1];
    snprintf(label, sizeof(label), "%s", label_of(&r, display, sizeof(display)));
    backmux_free_run_record(&r);
    if (running) {
        fprintf(stderr, "backmux: %s is running; use backmux attach %s (console) or backmux tail <target> (log)\n", label, label);
        return 1;
    }
    return backmux_recall_retained(inv, target, publication);
}
