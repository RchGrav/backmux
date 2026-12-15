#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/access.h"
#include "backmux/platform.h"
#include "backmux/store.h"

/* Resolve and restart retained processes. */

struct restart_walk {
    const char *token;
    bool id_like;
    bool name_like;
    int matches;
    char *out;
};

static int restart_match_cb(const char *id, const char *path, struct backmux_run_record *r, void *vctx) {
    (void)path;
    struct restart_walk *w = vctx;
    bool hit = w->id_like && strncmp(id, w->token, strlen(w->token)) == 0;
    if (!hit && w->name_like) hit = r && r->has_name && strcmp(r->name, w->token) == 0;
    if (!hit) return 0;
    w->matches++;
    return backmux_checked_snprintf(w->out, ID_STR_LEN, "%s", id) != 0 ? -1 : 0;
}

static int find_restart_record(const struct backmux_store *store, const char *token, char out[ID_STR_LEN]) {
    if (!store || !token || !*token || !out) return 0;
    struct restart_walk w = { token, backmux_valid_id_prefix(token), backmux_valid_alias(token), 0, out };
    if (!w.id_like && !w.name_like) return 0;
    if (backmux_for_each_record(store->record_dir, restart_match_cb, &w) != 0) return -1;
    if (w.matches == 0) return 0;
    if (w.matches > 1) {
        (void)backmux_report_ambiguous(store, token, false);
        return -2;
    }
    return 1;
}

int backmux_find_record_token(const struct backmux_store *store, const char *token, char out[ID_STR_LEN]) {
    return find_restart_record(store, token, out);
}

static int restart_existing_run(const struct backmux_invocation *inv,
                                const struct backmux_store *store,
                                bool tail,
                                bool console_mode,
                                bool auto_remove,
                                bool wait,
                                bool interactive_stdin,
                                bool explicit_session_mode,
                                const char *restart_policy,
                                int restart_delay_seconds,
                                int size_cols,
                                int size_rows,
                                const char *id, bool suppress_launch_id, int signal, int timeout_ms, const char *home,
                                bool here, bool workload, const struct backmux_publication *publication) {
    struct backmux_run_record old;
    char record_path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(store->record_dir, id, &old, record_path, sizeof(record_path)) != 0) {
        return 5;
    }
    /* Redial honors the recipe's recorded session mode: a -it recipe reattaches,
     * a -d recipe detaches (printing the id), a foreground recipe streams. An
     * explicit mode flag on the redial invocation overrides the recipe. */
    if (!explicit_session_mode) {
        tail = !old.recipe.mode_detach;
        console_mode = old.recipe.mode_tty;
        interactive_stdin = old.recipe.mode_interactive;
        wait = wait || old.recipe.mode_wait;
    }
    /* Retained broker-chat profiles default to an attached PTY. */
    if (old.recipe.mode_chat && !explicit_session_mode) {
        tail = true;
        console_mode = true;
        interactive_stdin = false;
    }
    char boot[128];
    const char *boot_id = backmux_boot_id_or_null(boot);
    enum run_state st = backmux_eval_state(&old, boot_id);
    if (st == STATE_RUNNING && !signal) {
        char display[ID_DISPLAY_HEX_LEN + 1];
        backmux_run_id_display(old.id, display);
        fprintf(stderr, "backmux: error: process %s is already running\n", display);
        backmux_free_run_record(&old);
        return 6;
    }
    if (!old.has_log || !old.log_path[0]) {
        fprintf(stderr, "backmux: error: process %s has no retained log path\n", id);
        backmux_free_run_record(&old);
        return 5;
    }
    if (old.recipe.argc <= 0 || !old.recipe.argv || !old.recipe.argv[0]) {
        fprintf(stderr, "backmux: error: failed to load restart argv for %s\n", id);
        backmux_free_run_record(&old);
        return 5;
    }
    struct backmux_restore plan;
    if (backmux_restore_plan(&old, workload, &plan) != 0) {
        backmux_free_run_record(&old);
        return 1;
    }
    if (plan.note[0]) backmux_sig_note(inv, "backmux: %s: %s\n", old.has_name ? old.name : id, plan.note);
    /* here: start in the caller's folder (the Record Manager runs this in the
     * active pane's), unless the record pins one with -w or set working=. */
    bool stay = here && !old.recipe.explicit_working;
    if (stay) plan.dir[0] = '\0';
    if (plan.dir[0] && chdir(plan.dir) != 0) plan.dir[0] = '\0';
    if (!stay && !plan.dir[0] && old.recipe.has_working && chdir(old.recipe.working) != 0) {
        fprintf(stderr, "backmux: error: cannot start %s in %s: %s\n"
                        "  backmux set %s working=DIR changes the directory; backmux unset %s working uses the current directory\n",
                old.has_name ? old.name : id, old.recipe.working, strerror(errno),
                old.has_name ? old.name : id, old.has_name ? old.name : id);
        backmux_restore_free(&plan);
        backmux_free_run_record(&old);
        return 5;
    }
    if (console_mode && !size_cols && old.has_term && backmux_term_size_valid(old.term.cols, old.term.rows)) {
        size_cols = (int)old.term.cols;
        size_rows = (int)old.term.rows;
    }
    struct backmux_start_options opts = {
        .no_working = !old.recipe.has_working,
        .tail = tail,
        .suppress_launch_id = suppress_launch_id,
        .publication = publication,
        .console_mode = console_mode,
        .auto_remove = auto_remove,
        .wait = wait,
        .interactive_stdin = interactive_stdin,
        .split_output = old.recipe.split_output,
        .restart_signal = signal, .restart_timeout_ms = timeout_ms,
        .argc = plan.argc ? plan.argc : old.recipe.argc,
        .argv = plan.argv ? plan.argv : old.recipe.argv,
        .exec_path = plan.exec_path ? plan.exec_path : old.recipe.has_executable ? old.recipe.executable : old.recipe.argv[0],
        .working = old.recipe.explicit_working ? old.recipe.working : NULL,
        .envc = old.recipe.envc,
        .env = old.recipe.env,
        .secretc = old.recipe.secretc,
        .secrets = old.recipe.secrets,
        .restart_policy = restart_policy ? restart_policy : (old.recipe.has_restart_policy ? old.recipe.restart_policy : NULL),
        .restart_delay_seconds = restart_delay_seconds != BACKMUX_RESTART_BACKOFF
                                     ? restart_delay_seconds
                                     : (!restart_policy && old.recipe.has_restart_delay ? old.recipe.restart_delay_seconds
                                                                                        : BACKMUX_RESTART_BACKOFF),
        /* The recipe's --size replays (on a PTY again) unless this
         * invocation gave its own. */
        .size_cols = size_cols ? size_cols : (console_mode && old.recipe.has_size ? old.recipe.size_cols : 0),
        .size_rows = size_cols ? size_rows : (console_mode && old.recipe.has_size ? old.recipe.size_rows : 0),
        /* The chat window needs a terminal to be drawn on: redialed from a
         * script, a user-mode process comes back attached without it. */
        .chat = old.recipe.mode_chat && !explicit_session_mode && isatty(STDIN_FILENO) && isatty(STDOUT_FILENO),
        /* the intent survives a redial from a script, where chat cannot be drawn */
        .user_mode = old.recipe.mode_chat && !explicit_session_mode,
        .shell = old.recipe.mode_shell && tail && isatty(STDIN_FILENO) && isatty(STDOUT_FILENO),
        .chat_key = old.recipe.has_chat_key ? (unsigned char)old.recipe.chat_key : 0,
        .host = old.recipe.has_host ? old.recipe.host : NULL,
        .existing_id = old.id,
        .existing_log_path = old.log_path,
        .existing_run_name = old.has_name ? old.name : NULL,
        .existing_created_unix_ns = old.created_unix_ns,
        .existing_created_at = old.has_created_at ? old.created_at : NULL,
        .initial_input = plan.input,
        .existing_record = &old,
        .inherited_home = old.dynamic_home ? home : NULL,
        .env_source = old.recipe.has_env_source ? old.recipe.env_source : NULL,
        .sandbox = old.recipe.has_policy ? old.recipe.sandbox_explicit : old.recipe.sandbox,
        .sandbox_read_only = old.recipe.sandbox_read_only,
        .sandbox_network = old.recipe.has_sandbox_network ? old.recipe.sandbox_network : NULL,
        .sandbox_mountc = old.recipe.sandbox_mountc,
        .sandbox_mounts = old.recipe.sandbox_mounts,
        .sandbox_tmpfsc = old.recipe.sandbox_tmpfsc,
        .sandbox_tmpfs = old.recipe.sandbox_tmpfs,
        .sandbox_portc = old.recipe.sandbox_portc,
        .sandbox_ports = old.recipe.sandbox_ports,
        .policy = old.recipe.has_policy ? old.recipe.policy : NULL,
    };
    int rc = backmux_perform_start_options(inv, store, &opts);
    backmux_restore_free(&plan);
    backmux_free_run_record(&old);
    return rc;
}

int backmux_cmd_redial(const struct backmux_invocation *inv,
                      const struct backmux_store *user_store,
                      const struct backmux_store *system_store,
                      bool tail,
                      bool console_mode,
                      bool auto_remove,
                      bool wait,
                      bool interactive_stdin,
                      bool explicit_session_mode,
                      const char *restart_policy,
                      int restart_delay_seconds,
                      int size_cols,
                      int size_rows,
                      const char *token,
                      bool *redialed) {
    *redialed = false;
    char restart_id[ID_STR_LEN];
    const struct backmux_store *restart_store = NULL;
    int match = 0;
    if (user_store && user_store->record_dir[0]) {
        match = find_restart_record(user_store, token, restart_id);
        if (match == 1) restart_store = user_store;
    }
    if (match == 0 && system_store && system_store->record_dir[0] && inv->euid_root) {
        match = find_restart_record(system_store, token, restart_id);
        if (match == 1) restart_store = system_store;
    }
    if (match == -2) {
        *redialed = true;
        return 6;
    }
    if (match < 0) {
        *redialed = true;
        return 3;
    }
    if (!restart_store) {
        /* Not a retained process; the caller launches it as a command instead. */
        return 0;
    }
    *redialed = true;
    /* A running target is attached when it has a console, otherwise its log
     * is followed. An explicit detached invocation returns its ID instead
     * of starting another instance. */
    struct backmux_run_record cur;
    char cur_path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(restart_store->record_dir, restart_id, &cur, cur_path, sizeof(cur_path)) == 0) {
        char boot[128];
        bool running = backmux_eval_state(&cur, backmux_boot_id_or_null(boot)) == STATE_RUNNING;
        bool console = cur.has_console;
        char display[ID_DISPLAY_HEX_LEN + 1];
        backmux_run_id_display(cur.id, display);
        backmux_free_run_record(&cur);
        if (running) {
            if (explicit_session_mode && !tail) {
                printf("%s\n", restart_id);
                fprintf(stderr, "backmux: %s is already running\n", token);
                return 0;
            }
            return console ? backmux_cmd_console_action(inv, user_store, system_store, restart_id)
                           : backmux_cmd_tail_action(inv, user_store, system_store, restart_id);
        }
    }
    return restart_existing_run(inv, restart_store, tail, console_mode, auto_remove, wait,
                                interactive_stdin, explicit_session_mode, restart_policy,
                                restart_delay_seconds, size_cols, size_rows, restart_id, false, 0, 0, NULL, false, true, NULL);
}

int backmux_recall_retained(const struct backmux_invocation *inv, const struct backmux_resolved_target *target,
                            const struct backmux_publication *publication) {
    return restart_existing_run(inv, &target->store, true, false, false, false, false, false, NULL,
                                BACKMUX_RESTART_BACKOFF, 0, 0, target->id, false, 0, 0, NULL, false, true, publication);
}

int backmux_start_retained(const struct backmux_invocation *inv, const struct backmux_store *store,
                        const struct backmux_run_record *r, bool attached, int signal, int timeout_ms,
                        const struct backmux_publication *publication) {
    int cwd = open(".", O_RDONLY | O_CLOEXEC | O_DIRECTORY);
    if (cwd < 0) return 3;
    int rc = restart_existing_run(inv, store, attached, r->recipe.mode_tty, r->auto_remove,
                                  r->recipe.mode_wait, r->recipe.mode_interactive, true, NULL,
                                  BACKMUX_RESTART_BACKOFF, 0, 0, r->id, true, signal, timeout_ms, NULL, false, true, publication);
    if (fchdir(cwd) != 0 && rc == 0) rc = 3;
    close(cwd);
    return rc;
}

int backmux_start_retained_home(const struct backmux_invocation *inv, const struct backmux_store *store,
                             const struct backmux_run_record *r, const char *home, bool here,
                             const struct backmux_publication *publication) {
    return restart_existing_run(inv, store, false, r->recipe.mode_tty, r->auto_remove,
                                r->recipe.mode_wait, r->recipe.mode_interactive, true, NULL,
                                BACKMUX_RESTART_BACKOFF, 0, 0, r->id, publication != NULL, 0, 0, home, here, true, publication);
}

int backmux_start_retained_shell(const struct backmux_invocation *inv, const struct backmux_store *store,
                                 const struct backmux_run_record *r) {
    return restart_existing_run(inv, store, false, r->recipe.mode_tty, r->auto_remove,
                                r->recipe.mode_wait, r->recipe.mode_interactive, true, NULL,
                                BACKMUX_RESTART_BACKOFF, 0, 0, r->id, false, 0, 0, NULL, false, false, NULL);
}
