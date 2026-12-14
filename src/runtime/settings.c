/* Process settings and related commands:
 * set/unset (working, program, args, name), info, recall, and delete.
 * (purge all is in purge_all.c.)
 *
 * Settings can change while a process is running or after it ends. name
 * changes target resolution immediately; working, program, and args affect
 * the next launch. */
#include "backmux/config.h"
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
    if (strcmp(key, "working") && strcmp(key, "program") && !is_args && strcmp(key, "name") && strcmp(key, "source") &&
        strcmp(key, "multi") && strcmp(key, "shell")) {
        fprintf(stderr, "backmux: error: unknown setting '%s'\n%s", key, set_usage);
        return BACKMUX_EXIT_USAGE;
    }
    if (unset && value) {
        fprintf(stderr, "backmux: error: unset accepts a setting name without a value: backmux unset %s %s\n", token, key);
        return BACKMUX_EXIT_USAGE;
    }
    if (unset && (!strcmp(key, "program") || !strcmp(key, "name"))) {
        fprintf(stderr, "backmux: error: %s cannot be unset: %s\n", key,
                !strcmp(key, "program") ? "a managed process requires a program; use backmux set NAME program=..."
                                        : "the process name is required; use backmux set NAME name=...");
        return BACKMUX_EXIT_USAGE;
    }
    if (!unset &&
        (!strcmp(key, "working") || !strcmp(key, "program") || !strcmp(key, "name") || !strcmp(key, "source") || !strcmp(key, "shell")) &&
        (!value || !*value)) {
        fprintf(stderr, "backmux: error: %s requires a value: backmux set %s %s=...\n", key, token, key);
        return BACKMUX_EXIT_USAGE;
    }
    if (!unset && !strcmp(key, "multi") && (!value || (strcmp(value, "on") && strcmp(value, "off")))) {
        fprintf(stderr, "backmux: error: multi is on or off: backmux set %s multi=on\n", token);
        return BACKMUX_EXIT_USAGE;
    }
    /* Renaming releases the previous name for reuse. */
    if (!strcmp(key, "name")) return backmux_cmd_rename_action(inv, user_store, system_store, token, value);

    char new_working[BACKMUX_PATH_MAX] = "";
    char new_program[BACKMUX_PATH_MAX] = "";
    char new_source[BACKMUX_PATH_MAX] = "";
    char new_shell[BACKMUX_PATH_MAX] = "";
    if (!unset && !strcmp(key, "shell") && backmux_shell_resolve(value, new_shell, sizeof(new_shell)) != 0) {
        fprintf(stderr, "backmux: error: shell: '%s' was not found: give on (your login shell), a shell /etc/shells lists, or a path\n",
                value);
        return 127;
    }
    if (!unset && !strcmp(key, "source")) {
        char cwd[BACKMUX_PATH_MAX], abs[BACKMUX_PATH_MAX];
        struct stat st;
        if (!getcwd(cwd, sizeof(cwd)) ||
            backmux_absolute_existing_path_from_cwd(value, cwd, abs, sizeof(abs)) != 0 || !realpath(abs, new_source) ||
            stat(new_source, &st) != 0 || !S_ISREG(st.st_mode)) {
            fprintf(stderr, "backmux: error: source: cannot resolve '%s' to an existing file\n", value);
            return 5;
        }
    }
    if (!unset && !strcmp(key, "working")) {
        char cwd[BACKMUX_PATH_MAX], abs[BACKMUX_PATH_MAX];
        struct stat st;
        if (!getcwd(cwd, sizeof(cwd)) ||
            backmux_absolute_existing_path_from_cwd(value, cwd, abs, sizeof(abs)) != 0 || !realpath(abs, new_working) ||
            stat(new_working, &st) != 0 || !S_ISDIR(st.st_mode)) {
            fprintf(stderr, "backmux: error: working: cannot resolve '%s' to an existing directory\n", value);
            return 5;
        }
    }
    if (!unset && !strcmp(key, "program") && backmux_find_binary_path(value, new_program, sizeof(new_program)) != 0) {
        fprintf(stderr, "backmux: error: program: '%s' %s\n", value,
                errno == EACCES ? "is not executable" : "was not found (as a path, or on PATH)");
        return errno == EACCES ? 126 : 127;
    }

    struct backmux_resolved_target target;
    bool hit = false;
    int rc = backmux_resolve_single(inv, user_store, system_store, "inspect", "set", token, &target, &hit);
    if (!hit) return rc;
    if (target.requires_root) return backmux_report_requires_root(target.id);
    if (backmux_refresh_terminal(target.store.record_dir, target.id) != 0) return 1;
    /* The store lock serializes this read-modify-write with the exit stamp,
     * which could otherwise rewrite the record from an older copy. */
    int lock_fd = backmux_store_lock(target.store.record_dir);
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (lock_fd < 0) return 1;
    if (backmux_load_record_by_id(target.store.record_dir, target.id, &r, path, sizeof(path)) != 0) {
        backmux_store_unlock(lock_fd);
        return 5;
    }
    char *j = NULL;
    char **old_argv = NULL, **new_argv = NULL, **words = NULL;
    int old_argc = 0, new_argc = 0, nwords = 0;
    rc = 0;
    if (backmux_read_owned_file_no_symlink(path, &j) != 0 || backmux_json_get_argv_alloc(j, &old_argv, &old_argc) != 0 ||
        old_argc < 1) {
        fprintf(stderr, "backmux: error: cannot read %s's record\n", token);
        rc = 5;
        goto out;
    }
    new_argv = old_argv;
    new_argc = old_argc;
    const char *when = "from the next launch (backmux recall)";
    if (!strcmp(key, "working")) {
        r.recipe.has_working = !unset;
        r.recipe.explicit_working = !unset;
        snprintf(r.recipe.working, sizeof(r.recipe.working), "%s", unset ? "" : new_working);
        /* A directory set now replaces the one last observed: the person's
         * word is newer. (A later observation of the running terminal is
         * newer still.) */
        if (r.has_term) snprintf(r.term.cwd, sizeof(r.term.cwd), "%s", unset ? "" : new_working);
    } else if (!strcmp(key, "multi")) {
        /* on: each launch from the Record Manager starts a new process. */
        r.recipe.allow_multi = !unset && !strcmp(value, "on");
    } else if (!strcmp(key, "shell")) {
        if (r.recipe.has_host && !unset) {
            fprintf(stderr, "backmux: error: shell: %s runs on %s, where its command starts in the login shell\n", token, r.recipe.host);
            rc = BACKMUX_EXIT_USAGE;
            goto out;
        }
        /* on: the program is typed into this shell at launch, and its pane
         * stays at the prompt when it ends (runtime/restore.c) */
        r.recipe.has_shell = !unset;
        snprintf(r.recipe.shell, sizeof(r.recipe.shell), "%s", unset ? "" : new_shell);
    } else if (!strcmp(key, "source")) {
        r.recipe.has_env_source = !unset;
        snprintf(r.recipe.env_source, sizeof(r.recipe.env_source), "%s", unset ? "" : new_source);
    } else if (!strcmp(key, "program")) {
        r.recipe.has_executable = true;
        snprintf(r.recipe.executable, sizeof(r.recipe.executable), "%s", new_program);
        free(old_argv[0]);
        if (!(old_argv[0] = strdup(new_program))) {
            rc = 1;
            goto out;
        }
    } else { /* args */
        if (!unset) {
            if (eq) {
                if (split_words(value, &words, &nwords) != 0) {
                    rc = 1;
                    goto out;
                }
            } else {
                nwords = argc - extra_first;
                words = calloc((size_t)nwords + 1, sizeof(*words));
                if (!words) {
                    rc = 1;
                    goto out;
                }
                for (int i = 0; i < nwords; i++)
                    if (!(words[i] = strdup(argv[extra_first + i]))) {
                        rc = 1;
                        goto out;
                    }
            }
        }
        new_argc = 1 + nwords;
        new_argv = calloc((size_t)new_argc + 1, sizeof(*new_argv));
        if (!new_argv) {
            rc = 1;
            goto out;
        }
        new_argv[0] = old_argv[0];
        for (int i = 0; i < nwords; i++) new_argv[1 + i] = words[i];
    }
    /* the launch record, not the terminal last observed, says what starts */
    if (is_args || !strcmp(key, "program") || !strcmp(key, "shell")) r.recipe.explicit_command = true;
    char out_path[BACKMUX_PATH_MAX];
    if (backmux_write_record_atomic(target.store.record_dir, &r, new_argc, new_argv, out_path, sizeof(out_path)) != 0) {
        fprintf(stderr, "backmux: error: cannot write %s's record: %s\n", token, strerror(errno));
        rc = 1;
        goto out;
    }
    if (target.store.kind == STORE_SYSTEM_MANAGED) (void)backmux_write_public_index_atomic(&target.store, &r, NULL);
    char display[ID_DISPLAY_HEX_LEN + 1];
    const char *label = label_of(&r, display, sizeof(display));
    if (unset)
        backmux_sig_note(inv, "backmux: %s: %s unset, %s\n", label, key, when);
    else
        backmux_sig_note(inv, "backmux: %s: %s set, %s\n", label, key, when);
out:
    backmux_store_unlock(lock_fd);
    if (new_argv != old_argv) free(new_argv); /* its strings belong to old_argv and words */
    backmux_free_argv_alloc(old_argv, old_argc);
    backmux_free_argv_alloc(words, nwords);
    free(j);
    backmux_free_run_record(&r);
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
    char boot[128];
    const char *boot_id = backmux_boot_id_or_null(boot);
    if (backmux_record_needs_prior_boot_reconcile(&r, boot_id) &&
        backmux_reconcile_prior_boot_record(&target.store, target.id, boot_id) == 1) {
        struct backmux_run_record fresh;
        if (backmux_load_record_by_id(target.store.record_dir, target.id, &fresh, path, sizeof(path)) == 0) {
            backmux_free_run_record(&r);
            r = fresh;
        }
    }
    enum run_state st = backmux_eval_state(&r, boot_id);
    if (json) {
        rc = backmux_write_process_json(stdout, &r, st, false, &target.store) == 0 ? 0 : 3;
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
    bool hit = false, ok = false;
    int rc = backmux_resolve_single(inv, user_store, system_store, "inspect", "recall", token, &target, &hit);
    if (!hit) return rc;
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    rc = backmux_load_target_record(&target, false, &r, path, sizeof(path), &ok);
    if (!ok) return rc;
    char boot[128];
    bool running = backmux_eval_state(&r, backmux_boot_id_or_null(boot)) == STATE_RUNNING;
    char display[ID_DISPLAY_HEX_LEN + 1];
    char label[ALIAS_MAX_LEN + 1];
    snprintf(label, sizeof(label), "%s", label_of(&r, display, sizeof(display)));
    backmux_free_run_record(&r);
    /* Reject a confirmed running target before attempting a relaunch. */
    if (running) {
        fprintf(stderr, "backmux: %s is running; use backmux attach %s (console) or backmux tail <target> (log)\n", label, label);
        return 1;
    }
    bool redialed = false;
    rc = backmux_cmd_redial(inv, user_store, system_store, true, false, false, false, false, false, NULL,
                         BACKMUX_RESTART_BACKOFF, 0, 0, target.id, &redialed);
    if (!redialed) return backmux_report_not_found(token);
    return rc;
}

int backmux_cmd_delete_action(const struct backmux_invocation *inv,
                           const struct backmux_store *user_store,
                           const struct backmux_store *system_store,
                           const char *token) {
    struct backmux_resolved_target target;
    bool hit = false, ok = false;
    int rc = backmux_resolve_single(inv, user_store, system_store, "inspect", "delete", token, &target, &hit);
    if (!hit) return rc;
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    rc = backmux_load_target_record(&target, false, &r, path, sizeof(path), &ok);
    if (!ok) return rc;
    char boot[128];
    bool running = backmux_eval_state(&r, backmux_boot_id_or_null(boot)) == STATE_RUNNING;
    char display[ID_DISPLAY_HEX_LEN + 1];
    char label[ALIAS_MAX_LEN + 1];
    snprintf(label, sizeof(label), "%s", label_of(&r, display, sizeof(display)));
    backmux_free_run_record(&r);
    /* delete removes; it never ends a process. A running one is refused, with
     * the command that ends it. */
    if (running) {
        fprintf(stderr, "backmux: %s is running; run backmux end %s before deleting it\n", label, label);
        return 1;
    }
    return backmux_remove_target(inv, user_store, system_store, target.id);
}
