#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/help_text.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/console.h"
#include "backmux/access.h"

/* How a person refers to a process: its name, else the short id. */
static void call_label(const struct backmux_run_record *r, char *out, size_t n) {
    if (r->has_name && r->name[0]) snprintf(out, n, "%s", r->name);
    else snprintf(out, n, "%.12s", r->id);
}

struct session_owner {
    pid_t sid;
    char label[ALIAS_MAX_LEN + 1];
};

static int match_session(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    (void)id;
    (void)path;
    struct session_owner *o = ctx;
    if (!r || r->sid != o->sid || r->has_exit_code) return 0;
    call_label(r, o->label, sizeof(o->label));
    return 1;
}

/* Match the attached client's session ID to a managed process when possible,
 * so the diagnostic can identify a nested attachment. */
void backmux_note_attached_elsewhere(const char *label, pid_t by, const struct backmux_store *a, const struct backmux_store *b) {
    struct session_owner o = {.sid = by > 0 ? getsid(by) : -1};
    const struct backmux_store *stores[2] = {a, b};
    for (int i = 0; i < 2 && o.sid > 0 && !o.label[0]; i++)
        if (stores[i] && stores[i]->record_dir[0]) (void)backmux_for_each_record(stores[i]->record_dir, match_session, &o);
    if (o.label[0])
        fprintf(stderr, "backmux: %s is already attached, from inside the process %s (PID %ld). Detach it there: Ctrl-Space ].\n",
                label, o.label, (long)by);
    else if (by > 0)
        fprintf(stderr, "backmux: %s is already attached in another terminal (PID %ld). Detach it there: Ctrl-Space ].\n",
                label, (long)by);
    else
        fprintf(stderr, "backmux: %s is already attached in another terminal. Detach it there: Ctrl-Space ].\n", label);
}

bool backmux_call_still_running(const struct backmux_store *store, const char *id) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX], boot[128];
    if (!store || backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) != 0) return false;
    bool running = backmux_eval_state(&r, backmux_boot_id_or_null(boot)) == STATE_RUNNING;
    backmux_free_run_record(&r);
    return running;
}

/* Looks at the record until LOOK is satisfied or LIMIT_MS pass. A change in
 * the record folder or the program's exit wakes each look; the watch is set
 * before the first look. */
static void watch_record(const struct backmux_store *store, const struct backmux_run_record *r, int64_t limit_ms,
                         bool (*look)(const struct backmux_store *, const struct backmux_run_record *, void *), void *ctx) {
    struct backmux_record_watch rw;
    backmux_record_watch_init(&rw, store->record_dir);
    (void)backmux_record_watch_arm(&rw, backmux_record_watch_pid(r));
    for (int64_t until = backmux_monotonic_ms() + limit_ms, left; !look(store, r, ctx);) {
        if ((left = until - backmux_monotonic_ms()) <= 0) break;
        backmux_record_watch_wait(&rw, left);
    }
    backmux_record_watch_close(&rw);
}

/* The broker publishes the exit status after saving its final screen. */
static bool exit_stamped(const struct backmux_store *store, const struct backmux_run_record *wanted, void *ctx) {
    (void)ctx;
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(store->record_dir, wanted->id, &r, path, sizeof(path)) != 0) return true;
    bool marked = r.has_exit_code || r.has_term_signal || !backmux_same_execution(&r, wanted);
    backmux_free_run_record(&r);
    return marked;
}

/* The broker stamps the program's exit in the record when it reaps it. A
 * stamped process has ended even when something it started lives on in its
 * process group (a background child on pipes keeps the group alive, and no
 * SIGHUP clears it). */
static enum run_state program_state(const struct backmux_store *store, const struct backmux_run_record *wanted,
                                    bool *record_missing) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX], boot[128];
    if (record_missing) *record_missing = false;
    if (backmux_load_record_by_id(store->record_dir, wanted->id, &r, path, sizeof(path)) != 0) {
        int code;
        if (backmux_removed_execution(store, wanted->id, wanted->execution_id, &code, NULL)) return STATE_EXITED;
        if (record_missing) *record_missing = errno == ENOENT;
        return STATE_UNKNOWN;
    }
    enum run_state st = r.has_exit_code || !backmux_same_execution(&r, wanted) ? STATE_EXITED : backmux_eval_state(&r, backmux_boot_id_or_null(boot));
    backmux_free_run_record(&r);
    return st;
}

static bool program_ended(enum run_state st) {
    return st == STATE_EXITED || st == STATE_STALE || st == STATE_FAILED;
}

static bool looks_ended(const struct backmux_store *store, const struct backmux_run_record *wanted, void *state) {
    return program_ended(*(enum run_state *)state = program_state(store, wanted, NULL));
}

static enum run_state after_attach(const struct backmux_invocation *inv, const struct backmux_store *store,
                                  const struct backmux_run_record *r, const char *label, bool unseen,
                                  bool *console_closed) {
    bool missing = false;
    if (backmux_console_exited_tui()) {
        if (console_closed) *console_closed = false;
        /* Leaving the TUI returns quietly to the invoking shell. Detaches and
         * record deletions happened inside the TUI and need no CLI exit note. */
        if (backmux_console_was_detached(NULL)) return STATE_RUNNING;
        enum run_state state = program_state(store, r, &missing);
        if (program_ended(state)) {
            watch_record(store, r, 3000, exit_stamped, NULL);
            return state;
        }
        return STATE_RUNNING;
    }
    struct stat st;
    enum run_state state = program_state(store, r, &missing);
    /* The broker removes the console's endpoint as soon as no more output
     * can come: the program ended, or closed its terminal and runs on. */
    bool closed = unseen || program_ended(state) || (lstat(r->console_sock, &st) != 0 && errno == ENOENT);
    /* A console that closed under a running program is most often a program
     * on its way out: give it up to 1 s to be gone before saying it runs on. */
    if (!program_ended(state) && !missing && closed) watch_record(store, r, 1000, looks_ended, &state);
    if (program_ended(state)) watch_record(store, r, 3000, exit_stamped, NULL);
    /* The terminal stays as the attach left it: the screen from before the
     * attach, or inline, what the program wrote. The program's saved last
     * screen is not printed over it; backmux screenshot and backmux logs show it.
     * Output that no attach showed is printed from the log. */
    if (closed && unseen) (void)backmux_print_run_log(r);
    if (state == STATE_RUNNING && closed)
        backmux_sig_note(inv, "backmux: %s is still running but its console is unavailable; see 'backmux logs %s'\n",
                      label, label);
    /* A detach says so, in one line: inline, the screen stays as it was,
     * and without the line nothing shows that anything happened. */
    else if (state == STATE_RUNNING && !closed && backmux_console_was_detached(NULL)) {
        const char *names = "";
        (void)backmux_console_was_detached(&names);
        backmux_sig_note(inv, "backmux: detached %s\n", names[0] ? names : label);
    } else if (state == STATE_UNKNOWN && closed && missing)
        backmux_sig_note(inv, "backmux: %s was removed\n", label);
    else if (state == STATE_UNKNOWN && closed)
        backmux_sig_note(inv, "backmux: cannot reach %s's console; its process state is unknown - see 'backmux logs %s'\n",
                      label, label);
    else if (state == STATE_UNKNOWN)
        backmux_sig_note(inv, "backmux: detached from %s; its process state is unknown here. Reconnect: backmux attach %s\n",
                      label, label);
    if (console_closed) *console_closed = closed;
    return state;
}

bool backmux_after_attach(const struct backmux_invocation *inv, const struct backmux_store *store,
                       const struct backmux_run_record *r, const char *label, bool unseen) {
    return program_ended(after_attach(inv, store, r, label, unseen, NULL));
}

static int attach_exit_status(const struct backmux_store *store, const struct backmux_run_record *attached) {
    if (!attached->recipe.split_output) return 8;
    int code = 0;
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(store->record_dir, attached->id, &r, path, sizeof(path)) == 0) {
        bool known = backmux_execution_code(&r, attached, &code);
        backmux_free_run_record(&r);
        if (known) return code;
    }
    if (backmux_removed_execution(store, attached->id, attached->execution_id, &code, NULL)) return code;
    fprintf(stderr, "backmux attach: %.12s: exit status unavailable\n", attached->id);
    return 8;
}


static int attach_console_record(const struct backmux_invocation *inv,
                                 const struct backmux_store *store,
                                 const struct backmux_run_record *r,
                                 enum run_state st,
                                 const struct backmux_store *user_store,
                                 const struct backmux_store *system_store) {
    char label[ALIAS_MAX_LEN + 1];
    call_label(r, label, sizeof(label));
    if (program_ended(st)) {
        backmux_sig_note(inv, "backmux: %s has ended - see 'backmux logs %s'\n", label, label);
        return 8;
    }
    if (!r->has_console) {
        backmux_sig_note(inv, "backmux: %s has no console (start with -it)\n", label);
        return BACKMUX_EXIT_NO_SCREEN;
    }
    /* Attaching to the process this very command runs in would show a screen
     * inside itself. */
    const char *here = getenv("BACKMUX_ID");
    if (here && !strcmp(here, r->id)) {
        fprintf(stderr, "backmux: cannot attach to %s from inside the same managed process\n", label);
        return 3;
    }
    /* Retained broker-chat profiles interpret keys in the broker; other
     * attachments interpret them in the client. */
    backmux_console_set_composited(r->recipe.mode_chat && r->recipe.has_keys);
    /* A process with a console but no PTY runs on pipes (backmux -i): attach in
     * line mode. */
    backmux_console_set_line_mode(!r->recipe.mode_tty, r->recipe.split_output);
    backmux_console_set_forward_term(r->recipe.split_output);
    backmux_prepare_mux(inv, store);
    /* a backmux shell comes back as it started: the compositor's, with the bar */
    backmux_console_set_resident(r->recipe.mode_shell && r->recipe.mode_tty);
    backmux_console_tell_attached(store, r->id); /* its pane leaves the machine's map */
    int rc = backmux_run_native_console(r->console_sock);
    pid_t by = 0;
    if (backmux_console_was_refused(&by)) {
        backmux_note_attached_elsewhere(label, by, user_store, system_store);
        rc = 3;
    } else if (backmux_console_was_gone()) {
        /* Its console closed between the look at its record and the attach. */
        enum run_state state = after_attach(inv, store, r, label, true, NULL);
        bool ended = program_ended(state);
        if (ended) backmux_sig_note(inv, "backmux: %s has ended - see 'backmux logs %s'\n", label, label);
        rc = ended ? attach_exit_status(store, r) : state == STATE_UNKNOWN ? 3 : 0;
    } else if (rc == 0) {
        bool closed = false;
        enum run_state state = after_attach(inv, store, r, label, false, &closed);
        rc = program_ended(state) ? attach_exit_status(store, r) : state == STATE_UNKNOWN && closed ? 3 : 0;
    }
    return rc;
}

void backmux_note_enclosing_call(const struct backmux_store *a, const struct backmux_store *b) {
    const char *id = getenv("BACKMUX_ID");
    const struct backmux_store *stores[2] = {a, b};
    if (!id || !backmux_valid_id(id)) return;
    for (int i = 0; i < 2; i++) {
        char path[BACKMUX_PATH_MAX];
        struct stat st;
        if (!stores[i] || !stores[i]->console_dir[0]) continue;
        if (backmux_format_console_sock_path(stores[i], id, path, sizeof(path)) == 0 && lstat(path, &st) == 0) {
            backmux_console_set_enclosing(path);
            return;
        }
    }
}

int backmux_cmd_console_action(const struct backmux_invocation *inv,
                              const struct backmux_store *user_store,
                              const struct backmux_store *system_store,
                              const char *id_token) {
    struct backmux_resolved_target *targets = NULL;
    int ntargets = 0;
    int rc = backmux_resolve_action_token(inv, user_store, system_store, "console", id_token, false, &targets, &ntargets);
    if (rc != 0) {
        free(targets);
        return rc;
    }
    if (ntargets == 0) {
        free(targets);
        backmux_sig_note(inv, "backmux: nothing to attach\n");
        return 0;
    }
    struct backmux_resolved_target target = targets[0];
    if (target.requires_root) {
        free(targets);
        return backmux_report_requires_root(target.id);
    }
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(target.store.record_dir, target.id, &r, path, sizeof(path)) != 0) {
        free(targets);
        return 5;
    }
    char boot[128];
    const char *boot_id = backmux_boot_id_or_null(boot);
    enum run_state st = backmux_eval_state(&r, boot_id);
    backmux_note_enclosing_call(user_store, system_store);
    rc = attach_console_record(inv, &target.store, &r, st, user_store, system_store);
    backmux_free_run_record(&r);
    free(targets);
    return rc;
}

void backmux_usage(void) {
    /* Keep the introduction in the compiled plain-text overview. An agent
     * gets its own front page instead: its task index (help_reader.c). */
    struct backmux_help_view view;
    backmux_help_reader_view(&view, false);
    if (view.operator_role) {
        (void)backmux_help_print_view("operator", &view);
        return;
    }
    if (view.agent) {
        (void)backmux_help_print_view("tasks/index", &view);
        return;
    }
    printf("backmux %s - keeps programs running, shares their terminals\n", BACKMUX_BUILD_VERSION);
    (void)backmux_help_print_view("overview", &view);
}
