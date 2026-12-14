/* Serialize process observations and retained settings as a public response. */
#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/store.h"

static void write_key(FILE *f, bool *first, const char *name) {
    fprintf(f, "%s  \"%s\": ", *first ? "" : ",\n", name);
    *first = false;
}

static void key_number(FILE *f, bool *first, const char *key, int64_t value, bool present) {
    write_key(f, first, key);
    if (present) fprintf(f, "%" PRId64, value);
    else fputs("null", f);
}

static void key_string(FILE *f, bool *first, const char *key, const char *value) {
    write_key(f, first, key);
    if (value && *value) {
        fputc('"', f);
        backmux_json_escape(f, value);
        fputc('"', f);
    } else fputs("null", f);
}

static void key_bool(FILE *f, bool *first, const char *key, bool value) {
    write_key(f, first, key);
    fputs(value ? "true" : "false", f);
}

static void key_argv(FILE *f, bool *first, const char *key, int argc, char **argv) {
    write_key(f, first, key);
    backmux_write_json_argv(f, argc, argv);
}

static bool should_mask_env_values(void) {
    const char *v = getenv("BACKMUX_MASK_ENV");
    return v && strcmp(v, "1") == 0;
}

static void key_env_argv(FILE *f, bool *first, const char *key, int argc, char **argv, bool mask_values) {
    if (!mask_values) {
        key_argv(f, first, key, argc, argv);
        return;
    }
    write_key(f, first, key);
    fputc('[', f);
    for (int i = 0; i < argc; i++) {
        if (i) fputs(", ", f);
        const char *e = argv[i] ? argv[i] : "";
        const char *eq = strchr(e, '=');
        fputc('"', f);
        if (eq) {
            char name[256];
            size_t n = (size_t)(eq - e);
            if (n >= sizeof(name)) n = sizeof(name) - 1;
            memcpy(name, e, n);
            name[n] = '\0';
            backmux_json_escape(f, name);
            fputs("=[masked]", f);
        } else {
            backmux_json_escape(f, e);
        }
        fputc('"', f);
    }
    fputc(']', f);
}

static void start_object(FILE *f, bool *first, const char *key, bool *child) {
    write_key(f, first, key);
    fputs("{\n", f);
    *child = true;
}

static void write_terminal(FILE *f, bool *first, const struct backmux_term_state *term) {
    bool in;
    start_object(f, first, "terminal", &in);
    key_string(f, &in, "executable", term->exe);
    key_number(f, &in, "observed_unix_ns", term->observed_unix_ns, term->observed_unix_ns > 0);
    key_argv(f, &in, "argv", term->argc, term->argv);
    key_string(f, &in, "cwd", term->cwd);
    key_number(f, &in, "rows", term->rows, term->rows > 0);
    key_number(f, &in, "cols", term->cols, term->cols > 0);
    key_bool(f, &in, "hosting_shell", term->hosting_shell);
    if (term->hosting_shell) {
        key_number(f, &in, "children", term->children, term->children >= 0);
        key_string(f, &in, "foreground", term->foreground);
        key_bool(f, &in, "foreground_unread", term->foreground_unread);
        if (term->workload_argc > 0) {
            bool work;
            start_object(f, &in, "workload", &work);
            key_number(f, &work, "pid", term->workload_pid, term->workload_pid > 0);
            key_argv(f, &work, "argv", term->workload_argc, term->workload_argv);
            key_string(f, &work, "cwd", term->workload_cwd);
            fputs("\n  }", f);
        }
    }
    fputs("\n  }", f);
}

static void write_stdio(FILE *f, bool *first, pid_t pid) {
    static const char *const names[] = {"Stdin", "Stdout", "Stderr"};
    char target[BACKMUX_PATH_MAX];
    bool in = true;
    for (int fd = 0; fd < 3; fd++) {
        if (backmux_proc_fd_target(pid, fd, target, sizeof(target)) != 0) continue;
        if (in) start_object(f, first, "Stdio", &in);
        key_string(f, &in, names[fd], target);
    }
    if (!in) fputs("\n  }", f);
}

static void write_initial_launch(FILE *f, bool *first, const struct backmux_initial_launch *initial, bool docker) {
    if (!initial->argc) return;
    bool in;
    start_object(f, first, "initial_launch", &in);
    key_string(f, &in, "executable", initial->executable);
    key_argv(f, &in, "argv", initial->argc, initial->argv);
    key_string(f, &in, "cwd", initial->cwd);
    key_string(f, &in, "restart", initial->restart_policy);
    key_bool(f, &in, "tty", initial->tty);
    key_bool(f, &in, "interactive", initial->interactive);
    key_bool(f, &in, "detach", initial->detached);
    key_bool(f, &in, "auto_remove", initial->auto_remove);
    if (docker && initial->envc) key_env_argv(f, &in, "env", initial->envc, initial->env, should_mask_env_values());
    fputs("\n  }", f);
}

enum run_state backmux_info_state(const struct backmux_store *store, struct backmux_run_record *r) {
    char boot[128];
    const char *boot_id = backmux_boot_id_or_null(boot);
    if (backmux_record_needs_prior_boot_reconcile(r, boot_id) &&
        backmux_reconcile_prior_boot_record(store, r->id, boot_id) == 1) {
        struct backmux_run_record fresh;
        char path[BACKMUX_PATH_MAX];
        if (backmux_load_record_by_id(store->record_dir, r->id, &fresh, path, sizeof(path)) == 0) {
            backmux_free_run_record(r);
            *r = fresh;
        }
    }
    return backmux_eval_state(r, boot_id);
}

int backmux_write_process_json(FILE *f, const struct backmux_run_record *r, enum run_state state, bool docker,
                               const struct backmux_store *store) {
    bool first = true, in;
    const char *status = backmux_state_str(state);
    const struct backmux_recipe *recipe = &r->recipe;
    fputs("{\n", f);
    key_string(f, &first, "id", r->id);
    if (r->execution_id[0]) key_string(f, &first, "execution_id", r->execution_id);
    key_string(f, &first, "name", r->name);
    key_string(f, &first, "type", backmux_record_execution_type(r));
    key_number(f, &first, "uid", r->uid, true);
    key_number(f, &first, "gid", r->gid, true);
    key_number(f, &first, "local_launch_uid", r->uid, r->has_started_at);
    key_number(f, &first, "invoking_uid", r->invoked_by_uid, r->has_invocation);
    key_string(f, &first, "store", store->kind == STORE_SYSTEM_MANAGED ? "system" : "user");
    struct stat dir;
    if (!lstat(store->base, &dir) && S_ISDIR(dir.st_mode))
        key_number(f, &first, "store_directory_uid", dir.st_uid, true);
    if (!lstat(store->log_dir, &dir) && S_ISDIR(dir.st_mode))
        key_number(f, &first, "history_directory_uid", dir.st_uid, true);
    struct backmux_coverage c = backmux_coverage_read(store, r->id);
    key_bool(f, &first, "log_incomplete", c.log_gap);
    key_bool(f, &first, "lines_incomplete", c.line_gap);
    key_bool(f, &first, "screens_incomplete", c.screen_gap);
    if (c.log_gap) key_number(f, &first, "log_good_bytes", c.log_end, true);
    if (c.line_gap) key_number(f, &first, "lines_good_ns", c.line_ns, c.line_ns != 0);
    if (c.screen_gap) key_number(f, &first, "screens_good_ns", c.screen_ns, c.screen_ns != 0);
    key_string(f, &first, "state", status);
    if (r->has_state && strcmp(r->state, status)) key_string(f, &first, "recorded_state", r->state);
    key_number(f, &first, "pid", r->pid, r->pid > 1);
    key_number(f, &first, "pgid", r->pgid, r->pgid > 1);
    key_number(f, &first, "sid", r->sid, r->sid > 0);
    if (r->has_broker) key_number(f, &first, "broker_pid", r->broker_pid, r->broker_pid > 1);
    key_bool(f, &first, "saved", r->saved);
    key_bool(f, &first, "auto_remove", r->auto_remove);
    key_number(f, &first, "exit_code", r->exit_code, r->has_exit_code);
    key_number(f, &first, "term_signal", r->term_signal, r->has_term_signal);
    key_string(f, &first, "created_at", r->has_created_at ? r->created_at : NULL);
    key_string(f, &first, "started_at", r->has_started_at ? r->started_at : NULL);
    key_string(f, &first, "ended_at", r->has_ended_at ? r->ended_at : NULL);
    key_string(f, &first, "launch_error", r->launch_error);
    key_string(f, &first, "log_path", r->log_path);
    key_number(f, &first, "log_start", r->log_start, r->has_started_at);
    if (r->has_console) key_string(f, &first, "console_sock", r->console_sock);
    key_argv(f, &first, "argv", recipe->argc, recipe->argv);
    key_string(f, &first, "executable", recipe->has_executable ? recipe->executable : NULL);
    write_initial_launch(f, &first, &r->initial, docker);
    key_string(f, &first, "working", recipe->has_working ? recipe->working : NULL);
    key_string(f, &first, "restart", recipe->has_restart_policy ? recipe->restart_policy : NULL);
    key_string(f, &first, "env_source", recipe->has_env_source ? recipe->env_source : NULL);
    key_string(f, &first, "host", recipe->has_host ? recipe->host : NULL);
    key_string(f, &first, "shell", recipe->has_shell ? recipe->shell : NULL);
    if (recipe->has_policy) key_string(f, &first, "policy", recipe->policy);
    if (recipe->sandbox) key_bool(f, &first, "sandbox", true);
    start_object(f, &first, "mode", &in);
    key_bool(f, &in, "tty", recipe->mode_tty);
    key_bool(f, &in, "interactive", recipe->mode_interactive);
    key_bool(f, &in, "detach", recipe->mode_detach);
    key_bool(f, &in, "wait", recipe->mode_wait);
    key_bool(f, &in, "shell", recipe->mode_shell);
    key_bool(f, &in, "allow_multi", recipe->allow_multi);
    fputs("\n  }", f);
    if (r->has_observed) {
        start_object(f, &first, "observed", &in);
        key_string(f, &in, "exe", r->observed_exe);
        key_string(f, &in, "cwd", r->observed_cwd);
        key_argv(f, &in, "argv", r->observed_argc, r->observed_argv);
        fputs("\n  }", f);
    }
    if (r->has_term) write_terminal(f, &first, &r->term);
    if (state == STATE_RUNNING && r->pid > 1) write_stdio(f, &first, r->pid);
    if (docker) {
        key_string(f, &first, "Id", r->id);
        key_string(f, &first, "Name", r->name);
        start_object(f, &first, "State", &in);
        key_string(f, &in, "Status", status);
        key_bool(f, &in, "Running", state == STATE_RUNNING);
        key_number(f, &in, "Pid", r->pid, state == STATE_RUNNING && r->pid > 1);
        key_number(f, &in, "ExitCode", r->has_exit_code ? r->exit_code : 128 + r->term_signal,
                   r->has_exit_code || r->has_term_signal);
        key_string(f, &in, "StartedAt", r->has_started_at ? r->started_at : NULL);
        key_string(f, &in, "FinishedAt", r->has_ended_at ? r->ended_at : NULL);
        fputs("\n  }", f);
        start_object(f, &first, "Config", &in);
        key_argv(f, &in, "Cmd", recipe->argc, recipe->argv);
        key_env_argv(f, &in, "Env", recipe->envc, recipe->env, should_mask_env_values());
        key_string(f, &in, "WorkingDir", recipe->has_working ? recipe->working : NULL);
        key_bool(f, &in, "Tty", recipe->mode_tty);
        key_bool(f, &in, "OpenStdin", recipe->mode_interactive);
        fputs("\n  }", f);
    }
    fputs("\n}", f);
    return ferror(f) ? -1 : 0;
}

int backmux_cmd_inspect_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                            const struct backmux_store *system_store, int argc, char **argv) {
    const char *format = NULL;
    int n = 0;
    for (int i = 0; i < argc; i++) {
        const char *a = argv[i];
        if (!strcmp(a, "-h") || !strcmp(a, "--help")) return BACKMUX_RC_SHOW_HELP;
        if (!strcmp(a, "--format") || !strcmp(a, "-f") || !strncmp(a, "--format=", 9) || !strncmp(a, "-f=", 3)) {
            const char *eq = strchr(a, '=');
            format = eq ? eq + 1 : ++i < argc ? argv[i] : NULL;
            if (!format || !*format || !backmux_render_json_format(NULL, format, NULL)) {
                fprintf(stderr, "backmux inspect: invalid format\n");
                return BACKMUX_EXIT_USAGE;
            }
        } else if (a[0] == '-') {
            fprintf(stderr, "backmux: error: unknown flag '%s'\n", a);
            return BACKMUX_EXIT_USAGE;
        } else argv[n++] = argv[i];
    }
    if (!n) {
        fprintf(stderr, "usage: backmux inspect [--format FORMAT] <target>...\n");
        return BACKMUX_EXIT_USAGE;
    }
    if (!format) fputs("[\n", stdout);
    bool first = true;
    int result = 0;
    for (int i = 0; i < n; i++) {
        struct backmux_resolved_target target;
        bool found = false, loaded = false;
        int rc = backmux_resolve_single(inv, user_store, system_store, "inspect", "inspect", argv[i], &target, &found);
        if (found) {
            struct backmux_run_record r;
            char path[BACKMUX_PATH_MAX], boot[128];
            rc = backmux_load_target_record(&target, false, &r, path, sizeof(path), &loaded);
            if (loaded) {
                const char *boot_id = backmux_boot_id_or_null(boot);
                if (backmux_record_needs_prior_boot_reconcile(&r, boot_id) &&
                    backmux_reconcile_prior_boot_record(&target.store, target.id, boot_id) == 1) {
                    struct backmux_run_record fresh;
                    if (backmux_load_record_by_id(target.store.record_dir, target.id, &fresh, path, sizeof(path)) == 0) {
                        backmux_free_run_record(&r);
                        r = fresh;
                    }
                }
                enum run_state state = backmux_eval_state(&r, boot_id);
                if (format) {
                    char *json = NULL;
                    size_t length = 0;
                    FILE *mem = open_memstream(&json, &length);
                    if (!mem) rc = 3;
                    else {
                        rc = backmux_write_process_json(mem, &r, state, true, &target.store) == 0 ? 0 : 3;
                        if (fclose(mem) != 0) rc = 3;
                        if (!rc && (!backmux_render_json_format(NULL, format, json) || !backmux_render_json_format(stdout, format, json))) {
                            fprintf(stderr, "backmux inspect: %s: format field unavailable\n", argv[i]);
                            rc = 1;
                        }
                        if (!rc) putchar('\n');
                        free(json);
                    }
                } else {
                    if (!first) fputs(",\n", stdout);
                    first = false;
                    rc = backmux_write_process_json(stdout, &r, state, true, &target.store) == 0 ? 0 : 3;
                }
                backmux_free_run_record(&r);
            }
        }
        if (rc && !result) result = rc;
    }
    if (!format) fputs("\n]\n", stdout);
    return ferror(stdout) ? 3 : result;
}
