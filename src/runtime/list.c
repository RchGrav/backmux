#include "backmux/config.h"
#include "backmux/types.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/console.h"
#include "backmux/access.h"
#include "backmux/observe.h"

/* ---- the row model ----------------------------------------------------- */

#include "list_rows.h"

static void free_list_rows(struct list_rows *rows) {
    for (size_t i = 0; i < rows->count; i++) backmux_free_argv_alloc(rows->items[i].argv, rows->items[i].argc);
    free(rows->items);
    rows->items = NULL;
    rows->count = 0;
}

static int append_list_row(struct list_rows *rows, const struct list_row *row) {
    struct list_row *next = realloc(rows->items, (rows->count + 1) * sizeof(*rows->items));
    if (!next) return -1;
    rows->items = next;
    rows->items[rows->count++] = *row;
    return 0;
}

/* Running first, then newest start, then id: the pinned ledger order. */
static int compare_list_rows(const void *a, const void *b) {
    const struct list_row *ra = (const struct list_row *)a;
    const struct list_row *rb = (const struct list_row *)b;
    if (ra->running != rb->running) return ra->running ? -1 : 1;
    if (ra->start_unix_ns != rb->start_unix_ns) return ra->start_unix_ns > rb->start_unix_ns ? -1 : 1;
    return strcmp(ra->id, rb->id);
}

/* Seconds elapsed since a past instant given in unix nanoseconds. */
static int64_t seconds_since(int64_t ref_unix_ns) {
    struct timespec now;
    if (ref_unix_ns <= 0 || clock_gettime(CLOCK_REALTIME, &now) != 0) return 0;
    int64_t now_ns = (int64_t)now.tv_sec * 1000000000LL + now.tv_nsec;
    return now_ns > ref_unix_ns ? (now_ns - ref_unix_ns) / 1000000000LL : 0;
}

/* Humanized Docker-style age of a past instant: "About a minute", "2 days". */
static void format_age(int64_t ref_unix_ns, char *out, size_t n) {
    backmux_format_duration_human(seconds_since(ref_unix_ns), out, n);
}

/* The instant a process last stopped running: its recorded end time when we have
 * one, otherwise its start (a good enough anchor for short-lived processes). */
static int64_t ended_reference_ns(const struct backmux_run_record *r) {
    int64_t ns = 0;
    if (r->has_ended_at && backmux_parse_rfc3339_utc_to_ns(r->ended_at, &ns)) return ns;
    return r->start_unix_ns;
}

static void format_status(enum run_state st, const struct backmux_run_record *r, char *out, size_t n) {
    char human[48];
    int64_t anchor = (st == STATE_EXITED || st == STATE_FAILED) ? ended_reference_ns(r) : r->start_unix_ns;
    format_age(anchor, human, sizeof(human));
    switch (st) {
    case STATE_CREATED: snprintf(out, n, "Created"); break;
    case STATE_RUNNING: snprintf(out, n, "Up %s", human); break;
    case STATE_EXITED:
        if (r->has_exit_code) snprintf(out, n, "Exited (%d) %s ago", r->exit_code, human);
        else if (r->has_term_signal) snprintf(out, n, "Exited (%d) %s ago", 128 + r->term_signal, human);
        else if (!backmux_call_records_exit(r)) snprintf(out, n, "Exited %s ago", human); /* plain -d: by design */
        else if (r->has_ended_at) snprintf(out, n, "Exited (?) %s ago", human);
        else snprintf(out, n, "Exited (?)"); /* no end recorded: the start would give a false age */
        break;
    case STATE_FAILED: snprintf(out, n, "Failed %s ago", human); break;
    /* Lost is Backmux-specific: the boot id no longer matches (a restart
     * took the process), or the pid is another process now, so this one
     * cannot be running. Report the age without a false exit story. */
    case STATE_STALE: snprintf(out, n, "Lost %s", human); break;
    default: snprintf(out, n, "Unknown"); break;
    }
}

/* The USER column for a private record: a system-scope record is attributed to
 * its recorded invoking user (fallback "root"); a personal record to the
 * account owning its uid, with the numeric uid as an honest fallback. */
static void resolve_user_label(const struct backmux_run_record *r, bool system_scope, char *out, size_t n) {
    if (system_scope) {
        if (r->has_invocation && r->invoked_by_user[0]) snprintf(out, n, "%.*s", (int)(n - 1), r->invoked_by_user);
        else snprintf(out, n, "root");
        return;
    }
    struct backmux_passwd_entry pw;
    if (backmux_lookup_passwd_by_uid(r->uid, &pw) == 0 && pw.name[0]) snprintf(out, n, "%.*s", (int)(n - 1), pw.name);
    else snprintf(out, n, "%u", (unsigned)r->uid);
}

/* Parse "<id><suffix>" into a validated full-hex process id; rejects anything
 * else. Shared by the public projection reader and the orphan sweeps. */
static bool id_from_artifact_name(const char *fname, const char *suffix, char id[ID_STR_LEN]) {
    size_t len = strlen(fname), suffix_len = strlen(suffix);
    if (!backmux_has_suffix(fname, suffix) || len <= suffix_len || len - suffix_len >= ID_STR_LEN) return false;
    memcpy(id, fname, len - suffix_len);
    id[len - suffix_len] = '\0';
    return backmux_valid_id(id);
}

/* ---- collectors -------------------------------------------------------- */

/* Records from a private store (the caller's own, a peer's, or root's global
 * store). running_only narrows to live processes; system_scope picks the USER
 * attribution. Corrupt records warn and are skipped, never fatal. */
struct private_walk {
    const char *name_filter, *boot_id;
    bool running_only, system_scope, native, json, need_reconcile;
    struct list_rows *rows;
    char (*live_tty)[ID_STR_LEN]; /* running terminals, refreshed after the walk */
    int n_live_tty, cap_live_tty;
};

/* Note a running terminal for the refresh after the walk: refreshing rewrites
 * its record, and a directory changed while it is being read may list an
 * entry twice or skip one. */
static void note_live_tty(struct private_walk *w, const struct backmux_run_record *r) {
    if (w->n_live_tty == w->cap_live_tty) {
        int cap = w->cap_live_tty ? w->cap_live_tty * 2 : 8;
        void *a = realloc(w->live_tty, (size_t)cap * sizeof(*w->live_tty));
        if (!a) return;
        w->live_tty = a;
        w->cap_live_tty = cap;
    }
    snprintf(w->live_tty[w->n_live_tty++], ID_STR_LEN, "%s", r->id);
}

static void observe_native_row(const struct backmux_run_record *r, struct list_row *row) {
    row->saved = r->saved;
    row->pid = r->pid;
    struct backmux_term_state fresh = {0};
    bool observed = row->running && r->recipe.mode_tty && backmux_observe_terminal(r, &fresh) == 0;
    const struct backmux_term_state *term = observed ? &fresh : r->has_term ? &r->term : NULL;
    if (term && term->hosting_shell && term->argc > 0) {
        const char *path = term->argv[0], *base = strrchr(path, '/');
        snprintf(row->shell, sizeof(row->shell), "%s", base ? base + 1 : path);
        if (term->workload_argc > 0)
            (void)backmux_format_argv_human(row->current, sizeof(row->current), term->workload_argc, term->workload_argv);
        else if (term->foreground_unread || strcmp(term->foreground, "idle"))
            snprintf(row->current, sizeof(row->current), "Unavailable");
    } else if (term && term->argc > 0) {
        (void)backmux_format_argv_human(row->current, sizeof(row->current), term->argc, term->argv);
    } else {
        snprintf(row->current, sizeof(row->current), "%s", row->cmd);
    }
    backmux_free_term_state(&fresh);
}

static int collect_private_cb(const char *id, const char *path, struct backmux_run_record *r, void *vctx) {
    (void)path;
    struct private_walk *w = vctx;
    if (!r) {
        fprintf(stderr, "backmux: warning: skipping corrupt record %s.json\n", id);
        return 0;
    }
    if (backmux_record_needs_prior_boot_reconcile(r, w->boot_id)) w->need_reconcile = true;
    if (w->name_filter && (!r->has_name || strcmp(r->name, w->name_filter) != 0)) return 0;
    enum run_state st = backmux_eval_state(r, w->boot_id);
    /* Unknown stays: a process this shell cannot see (another PID namespace)
     * may well be running, and a list of what runs must not hide it. */
    if (w->running_only && st != STATE_RUNNING && st != STATE_UNKNOWN) return 0;
    struct list_row row;
    memset(&row, 0, sizeof(row));
    char display_id[ID_DISPLAY_HEX_LEN + 1];
    backmux_run_id_display(r->id, display_id);
    snprintf(row.id, sizeof(row.id), "%s", display_id);
    snprintf(row.full_id, sizeof(row.full_id), "%s", r->id);
    snprintf(row.type, sizeof(row.type), "%s", backmux_record_execution_type(r));
    resolve_user_label(r, w->system_scope, row.owner, sizeof(row.owner));
    if (r->has_name && r->name[0]) snprintf(row.name, sizeof(row.name), "%s", r->name);
    snprintf(row.state, sizeof(row.state), "%s", backmux_state_str(st));
    row.start_unix_ns = r->start_unix_ns;
    row.running = st == STATE_RUNNING;
    snprintf(row.cmd, sizeof(row.cmd), "%s", r->cmdline[0] ? r->cmdline : "?");
    /* CREATED is humanized Docker-style: "About a minute ago", "2 days ago". */
    char human[48];
    format_age(r->has_created_at && r->created_unix_ns > 0 ? r->created_unix_ns : r->start_unix_ns,
               human, sizeof(human));
    snprintf(row.created, sizeof(row.created), "%s ago", human);
    format_status(st, r, row.status, sizeof(row.status));
    if (r->saved) {
        /* Surface protection where the eye already rests: a STATUS suffix. */
        size_t used = strlen(row.status);
        snprintf(row.status + used, sizeof(row.status) - used, " (saved)");
    }
    if (st == STATE_RUNNING) backmux_observe_run_ports_column(r, row.ports, sizeof(row.ports));
    if (st == STATE_RUNNING && r->recipe.mode_tty) note_live_tty(w, r);
    if (w->native) observe_native_row(r, &row);
    if (w->json && backmux_copy_argv(&row.argv, r->recipe.argc, r->recipe.argv) != 0) return -1;
    row.argc = w->json ? r->recipe.argc : 0;
    if (append_list_row(w->rows, &row) == 0) return 0;
    backmux_free_argv_alloc(row.argv, row.argc);
    return -1;
}

static int collect_list_private(const struct backmux_store *store, const char *name_filter,
                                bool running_only, bool system_scope, bool native, bool json, struct list_rows *rows) {
    char boot[128];
    struct private_walk w = {.name_filter = name_filter, .boot_id = backmux_boot_id_or_null(boot),
                             .running_only = running_only, .system_scope = system_scope, .native = native,
                             .json = json, .rows = rows};
    int rc = backmux_for_each_record(store->record_dir, collect_private_cb, &w);
    if (w.need_reconcile) backmux_reconcile_prior_boot(store);
    /* list is one of the looks that keeps each terminal's state current */
    for (int i = 0; i < w.n_live_tty; i++) (void)backmux_refresh_terminal(store->record_dir, w.live_tty[i]);
    free(w.live_tty);
    return rc;
}

/* The redacted global projection every user may see: the public index only,
 * never the root-private records. COMMAND and owner both read the literal
 * "hidden" -- exists-but-not-yours-to-see rather than "-"'s none. A row
 * carries the process id, its name if published, the honest projected status,
 * CREATED, and the ports root last observed. */
/* Is a global process running? Anyone can see root's processes (/proc on Linux,
 * sysctl on macOS), so look: live members of its process group in its
 * session. The entry's hint is only what root wrote when it started (or a
 * waiter at exit); it decides only when there is no group to look at or the
 * process table cannot be read. Display only: acting on a global process goes
 * through root, which checks the private record first. */
static bool public_call_running(const struct backmux_public_index *pi) {
    bool hint = pi->state_hint[0] && strcmp(pi->state_hint, "running") == 0;
    if (pi->has_exit_code || !strcmp(pi->state_hint, "lost") || !strcmp(pi->state_hint, "failed") ||
        !strcmp(pi->state_hint, "created"))
        return false;
    if (pi->pgid <= 1 || pi->sid <= 0) return hint;
    enum group_liveness gl = backmux_group_session_liveness(pi->pgid, pi->sid);
    if (gl == GROUP_LIVE) return true;
    if (gl == GROUP_EMPTY || gl == GROUP_ZOMBIE_ONLY) return false;
    return hint;
}

static int collect_list_public(const struct backmux_store *store, const char *name_filter,
                               bool running_only, struct list_rows *rows) {
    DIR *d = opendir(store->public_dir);
    if (!d) return 0;
    const struct dirent *e;
    while ((e = readdir(d))) {
        char file_id[ID_STR_LEN], path[BACKMUX_PATH_MAX];
        if (!id_from_artifact_name(e->d_name, ".json", file_id)) continue;
        if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", store->public_dir, e->d_name) != 0) continue;
        struct backmux_public_index pi;
        if (backmux_load_public_index(path, &pi) != 0 || strcmp(pi.id, file_id) != 0) continue;
        if (name_filter && (!pi.has_name || strcmp(pi.name, name_filter) != 0)) continue;
        bool running = public_call_running(&pi);
        if (running_only && !running) continue;
        struct list_row row;
        memset(&row, 0, sizeof(row));
        char display_id[ID_DISPLAY_HEX_LEN + 1];
        backmux_run_id_display(pi.id, display_id);
        snprintf(row.id, sizeof(row.id), "%s", display_id);
        snprintf(row.full_id, sizeof(row.full_id), "%s", pi.id);
        snprintf(row.type, sizeof(row.type), "%s", pi.type);
        snprintf(row.owner, sizeof(row.owner), "hidden");
        if (pi.has_name && pi.name[0]) snprintf(row.name, sizeof(row.name), "%s", pi.name);
        snprintf(row.state, sizeof(row.state), "%s",
                 running ? "running" : !strcmp(pi.state_hint, "created") ? "created"
                 : !strcmp(pi.state_hint, "lost") ? "lost" : "exited");
        row.running = running;
        row.redacted = true;
        row.start_unix_ns = 0;
        snprintf(row.ports, sizeof(row.ports), "%s", pi.observed_ports);
        /* Projected rows speak the table's Docker phrasing too: "Up <age>"
         * from the published start time when the hint says running. */
        char human[48];
        int64_t ns = 0;
        if (running && pi.started_at[0] && backmux_parse_rfc3339_utc_to_ns(pi.started_at, &ns)) {
            format_age(ns, human, sizeof(human));
            snprintf(row.status, sizeof(row.status), "Up %s", human);
        } else if (running) {
            snprintf(row.status, sizeof(row.status), "Up");
        } else if (!strcmp(row.state, "created")) {
            snprintf(row.status, sizeof(row.status), "Created");
        } else if (!strcmp(row.state, "lost")) {
            snprintf(row.status, sizeof(row.status), "Lost");
        } else if (pi.has_exit_code) {
            snprintf(row.status, sizeof(row.status), "Exited (%d)", pi.exit_code);
        } else {
            snprintf(row.status, sizeof(row.status), "Exited");
        }
        /* The table never shows a raw ISO stamp: humanize the published
         * created_at, falling back to "-" when unparseable. */
        if (backmux_parse_rfc3339_utc_to_ns(pi.created_at, &ns)) {
            format_age(ns, human, sizeof(human));
            snprintf(row.created, sizeof(row.created), "%s ago", human);
        } else {
            snprintf(row.created, sizeof(row.created), "-");
        }
        if (append_list_row(rows, &row) != 0) {
            closedir(d);
            return -1;
        }
    }
    closedir(d);
    return 0;
}

/* The home root the cross-user scan walks; a test override keeps the scan
 * exercisable without writing under a real /home. */
static const char *user_home_root(void) {
#ifdef BACKMUX_TESTING
    const char *override = getenv("BACKMUX_TEST_HOME_ROOT");
    if (override && *override) return override;
#endif
#if defined(__APPLE__)
    return "/Users"; /* macOS keeps home directories here, not in /home */
#else
    return "/home";
#endif
}

/* Enumerate every user's personal store under the home root. Each row's USER
 * comes from the record's own uid, so a home named differently from its
 * account still attributes honestly. Unreadable stores are simply skipped. */
static int collect_all_user_stores(const char *name_filter, bool running_only, bool json, struct list_rows *rows) {
    DIR *d = opendir(user_home_root());
    if (!d) return 0;
    int rc = 0;
    const struct dirent *e;
    while ((e = readdir(d))) {
        if (e->d_name[0] == '.') continue;
        char home[BACKMUX_PATH_MAX];
        if (backmux_checked_snprintf(home, sizeof(home), "%s/%s", user_home_root(), e->d_name) != 0) continue;
        struct backmux_store store;
        if (backmux_init_user_store_from_home(home, &store) != 0) continue;
        if (collect_list_private(&store, name_filter, running_only, false, true, json, rows) != 0) {
            rc = -1;
            break;
        }
    }
    closedir(d);
    return rc;
}

/* Refresh the public port projection of every live global process. Root can
 * observe the process group; non-root cannot, so this is where the PORTS a
 * user sees in `list -a` come from. Best-effort and eventually consistent: a
 * failed observe or rewrite just leaves the last projection in place. Only
 * listening TCP and bound UDP sockets are published (the backmux_observe filter),
 * never outbound connections, so a process's peers cannot leak. */
struct ports_refresh_walk { const struct backmux_store *store; const char *boot_id; };

static int refresh_ports_cb(const char *id, const char *path, struct backmux_run_record *r, void *vctx) {
    (void)path;
    const struct ports_refresh_walk *w = vctx;
    if (r && backmux_eval_state(r, w->boot_id) == STATE_RUNNING) {
        char ports[BACKMUX_PATH_MAX];
        backmux_observe_run_ports_column(r, ports, sizeof(ports));
        /* Written from the record as it is now, under the store lock, and
         * only while it still runs: a purge, an exit stamp, or a rename
         * meanwhile must not be overwritten by the snapshot above. */
        int lock_fd = backmux_store_lock(w->store->record_dir);
        struct backmux_run_record cur;
        char cur_path[BACKMUX_PATH_MAX];
        if (backmux_load_record_by_id(w->store->record_dir, id, &cur, cur_path, sizeof(cur_path)) == 0) {
            if (backmux_eval_state(&cur, w->boot_id) == STATE_RUNNING)
                (void)backmux_write_public_index_atomic(w->store, &cur, ports);
            backmux_free_run_record(&cur);
        }
        backmux_store_unlock(lock_fd);
    }
    return 0;
}

static void refresh_system_public_ports(const struct backmux_store *store) {
    if (store->kind != STORE_SYSTEM_MANAGED) return;
    char boot[128];
    struct ports_refresh_walk w = { store, backmux_boot_id_or_null(boot) };
    backmux_for_each_record(store->record_dir, refresh_ports_cb, &w);
}

/* The system side both list and ps share: root refreshes the projections and
 * reads the global store for real; everyone else gets the redacted index. */
static int collect_system_view(const struct backmux_invocation *inv, const struct backmux_store *system_store,
                               const char *name_filter, bool running_only, bool native, bool json, struct list_rows *rows) {
    if (inv->euid_root) {
        refresh_system_public_ports(system_store);
        return collect_list_private(system_store, name_filter, running_only, true, native, json, rows);
    }
    return collect_list_public(system_store, name_filter, running_only, rows);
}

/* ---- list / ps --------------------------------------------------------- */

/* list is Backmux's scoped ledger. The requested scope resolves against
 * privilege: a normal user's default is their own store, root's the global
 * one. SYSTEM shows the global store (real for root, redacted for a normal
 * user); USER shows personal processes only, even under sudo; BOTH (-a) unions
 * the two. Every list view carries the USER column. */
int backmux_cmd_list(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                  const struct backmux_store *system_store, const char *name_filter,
                  enum backmux_list_scope scope, bool live_only, bool json) {
    if (scope == BACKMUX_LIST_SCOPE_DEFAULT)
        scope = inv->euid_root ? BACKMUX_LIST_SCOPE_SYSTEM : BACKMUX_LIST_SCOPE_USER;
    struct list_rows rows = {0};
    int rc = 0;
    if (scope != BACKMUX_LIST_SCOPE_USER && /* the system side of SYSTEM and BOTH */
        collect_system_view(inv, system_store, name_filter, live_only, true, json, &rows) != 0)
        rc = 3;
    if (rc == 0 && scope != BACKMUX_LIST_SCOPE_SYSTEM) { /* the user side of USER and BOTH */
        int crc = (scope == BACKMUX_LIST_SCOPE_BOTH && inv->euid_root)
                      ? collect_all_user_stores(name_filter, live_only, json, &rows)
                      : collect_list_private(user_store, name_filter, live_only, false, true, json, &rows);
        if (crc != 0) rc = 3;
    }
    if (rc == 0) {
        if (rows.count > 1) qsort(rows.items, rows.count, sizeof(rows.items[0]), compare_list_rows);
        rc = backmux_list_output(&rows, json);
    }
    free_list_rows(&rows);
    return rc;
}

/* ps is Docker's machine-wide, running-first view. Docker has no user/system
 * split, so a faithful ps shows everything running on the machine and speaks
 * only Docker: no scope flags, no USER column. A normal user sees their own
 * processes in full and the global processes redacted; root sees the global store
 * directly. -a adds ended processes. */
int backmux_cmd_ps(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                const struct backmux_store *system_store, int argc, char **argv) {
    const char **filters = calloc((size_t)argc + 1, sizeof(*filters));
    if (!filters) return 3;
    struct backmux_ps_options opts = {.filters = filters};
    struct list_rows rows = {0};
    int rc = backmux_ps_parse(argc, argv, &opts);
    bool argv_needed = opts.full && !opts.quiet;
    if (rc == 0 && ((!inv->euid_root && collect_list_private(user_store, opts.name, !opts.all, false, false, argv_needed, &rows) != 0) ||
                    collect_system_view(inv, system_store, opts.name, !opts.all, false, argv_needed, &rows) != 0))
        rc = 3;
    if (rc == 0) {
        if (rows.count > 1) qsort(rows.items, rows.count, sizeof(rows.items[0]), compare_list_rows);
        rc = backmux_ps_output(&rows, &opts);
    }
    free_list_rows(&rows);
    free(filters);
    return rc;
}

/* ---- purge / prune ----------------------------------------------------- */

static void unlink_public_index(const struct backmux_store *store, const char *id) {
    if (store->kind != STORE_SYSTEM_MANAGED || !id || !*id) return;
    char path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%s/%s.json", store->public_dir, id) == 0) unlink(path);
}

/* Purge derives its unlink targets from the store layout and the process id;
 * a path string stored inside a record is never followed for deletion. */
static void unlink_call_artifacts(const struct backmux_store *store, const struct backmux_run_record *r, bool purge) {
    char log_path[BACKMUX_PATH_MAX], sock_path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(log_path, sizeof(log_path), "%s/%s.log", store->log_dir, r->id) == 0) {
        if (r->has_log && strcmp(r->log_path, log_path) != 0)
            fprintf(stderr, "backmux: warning: record %s names a log outside the store; left untouched: %s\n", r->id, r->log_path);
        if (purge) {
            static const char *const transient[] = {".screen", ".altscreen", ".msgs", ".acp.queue", ".acp.queue.lock"};
            for (size_t i = 0; i < sizeof(transient) / sizeof(*transient); i++) {
                char path[BACKMUX_PATH_MAX];
                if (backmux_checked_snprintf(path, sizeof(path), "%s/%s%s", store->log_dir, r->id, transient[i]) == 0)
                    unlink(path);
            }
        } else backmux_unlink_log_artifacts(log_path);
    }
    if (backmux_format_console_sock_path(store, r->id, sock_path, sizeof(sock_path)) == 0) {
        if (r->has_console && strcmp(r->console_sock, sock_path) != 0)
            fprintf(stderr, "backmux: warning: record %s names a console socket outside the store; left untouched: %s\n", r->id, r->console_sock);
        unlink(sock_path);
        backmux_remove_fifo_exchanges(sock_path); /* a FIFO console's half-made channels */
    }
    backmux_cleanup_mcp_bridge_dir(store, r->id);
}

/* An --rm process's exit note: ".<id>.exit.tmp" holding "<code> <name>". The
 * dot-and-.tmp name puts it under sweep_tmp_litter, which deletes it after
 * a minute, so notes never pile up. */
static void write_exit_note(const struct backmux_store *store, const struct backmux_run_record *r) {
    char path[BACKMUX_PATH_MAX];
    if (backmux_checked_snprintf(path, sizeof(path), "%s/.%s.exit.tmp", store->record_dir, r->id) != 0) return;
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC | O_NOFOLLOW, 0600);
    if (fd < 0) return;
    char line[ALIAS_MAX_LEN + 32];
    int n = snprintf(line, sizeof(line), "%d %s\n", r->exit_code, r->has_name ? r->name : "");
    if (n > 0) (void)backmux_write_all(fd, line, (size_t)n);
    close(fd);
}

bool backmux_auto_removed_exit(const struct backmux_store *store, const char *token, int *code) {
    if (!store || !token || !*token) return false;
    DIR *d = opendir(store->record_dir);
    if (!d) return false;
    bool found = false;
    time_t newest = 0;
    const struct dirent *e;
    while ((e = readdir(d))) {
        size_t n = strlen(e->d_name);
        if (e->d_name[0] != '.' || n != 1 + ID_STR_LEN - 1 + 9 || strcmp(e->d_name + n - 9, ".exit.tmp") != 0) continue;
        char id[ID_STR_LEN];
        memcpy(id, e->d_name + 1, ID_STR_LEN - 1);
        id[ID_STR_LEN - 1] = '\0';
        char path[BACKMUX_PATH_MAX], buf[ALIAS_MAX_LEN + 32] = {0};
        struct stat st;
        if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", store->record_dir, e->d_name) != 0) continue;
        int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
        if (fd < 0) continue;
        ssize_t got = fstat(fd, &st) == 0 && S_ISREG(st.st_mode) ? read(fd, buf, sizeof(buf) - 1) : -1;
        close(fd);
        if (got <= 0 || time(NULL) - st.st_mtime > 60) continue;
        int c;
        char name[ALIAS_MAX_LEN + 1] = "";
        if (sscanf(buf, "%d %64s", &c, name) < 1) continue;
        bool match = !strcmp(name, token) || (backmux_valid_id_prefix(token) && !strncmp(id, token, strlen(token)));
        if (match && (!found || st.st_mtime >= newest)) { /* a reused name: the latest removal */
            found = true;
            newest = st.st_mtime;
            *code = c;
        }
    }
    closedir(d);
    return found;
}

void backmux_auto_remove_settle(const struct backmux_store *store, const char *id, int timeout_ms) {
    for (int waited = 0;; waited += 20) {
        struct backmux_run_record r;
        char path[BACKMUX_PATH_MAX];
        if (backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) != 0) return; /* already gone */
        char boot[128];
        const char *boot_id = backmux_boot_id_or_null(boot);
        bool auto_remove = r.auto_remove, stamped = r.has_exit_code;
        enum run_state st = backmux_eval_state(&r, boot_id);
        backmux_free_run_record(&r);
        if (!auto_remove) return;
        /* Prefer the reaper's stamp (it carries the exit code into the note);
         * past the timeout, a dead process is removed without one. */
        if (st != STATE_RUNNING && (stamped || waited >= timeout_ms)) {
            bool removed = false;
            (void)backmux_prune_one_run(store, id, boot_id, true, &removed);
            return;
        }
        if (waited >= timeout_ms) return; /* still running: the watcher keeps watching */
        struct timespec sl = {.tv_sec = 0, .tv_nsec = 20 * 1000000L};
        nanosleep(&sl, NULL);
    }
}

/* Unlink a process's record. A test build fails it on request: the suite
 * cannot make the store refuse an unlink (backmux resets its directory's mode
 * when it starts), and a refused unlink must never read as a removal. */
static int unlink_record(const char *path) {
#ifdef BACKMUX_TESTING
    if (getenv("BACKMUX_TEST_UNLINK_FAILS")) {
        errno = EACCES;
        return -1;
    }
#endif
    return unlink(path);
}

int backmux_prune_one_run(const struct backmux_store *store, const char *id, const char *boot, bool allow_stale, bool *removed) {
    return backmux_prune_one_run_ex(store, id, boot, allow_stale, false, "remove", removed);
}

int backmux_prune_one_run_ex(const struct backmux_store *store, const char *id, const char *boot, bool allow_stale,
                          bool allow_unknown, const char *op, bool *removed) {
    if (removed) *removed = false;
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(store->record_dir, id, &r, path, sizeof(path)) != 0) return 5;
    /* Diagnostics name the operation that was run (purge, delete, remove):
     * a refusal worded for purge read wrong under delete. op NULL: the
     * caller reports (the Docker-style rm speaks Docker's words). */
    const char *label = r.has_name && r.name[0] ? r.name : id;
    enum run_state st = backmux_eval_state(&r, boot ? boot : NULL);
    uint64_t here = backmux_current_pid_ns();
    int rc = 0;
    if (st == STATE_UNKNOWN && !allow_unknown && r.pid_ns != 0 && here != 0 && r.pid_ns != here) {
        if (op)
            fprintf(stderr,
                    "backmux: error: cannot %s %s: it was started in another PID namespace and this shell cannot tell "
                    "whether it ended (no exit was recorded, and no supervisor answers); %s it from the shell that "
                    "started it, or remove its record anyway with backmux delete %s\n", op, label, op, label);
        rc = 2;
    } else if (st == STATE_UNKNOWN && !allow_unknown) {
        if (op) fprintf(stderr, "backmux: error: cannot %s %s: its state is unknown\n", op, label);
        rc = 2;
    } else if (st != STATE_EXITED && st != STATE_FAILED && st != STATE_UNKNOWN && st != STATE_CREATED && !(allow_stale && st == STATE_STALE)) {
        if (op) fprintf(stderr, "backmux: error: cannot %s %s: it is %s: backmux end %s first\n", op, label, backmux_state_str(st), label);
        rc = 2;
    }
    if (rc != 0) {
        backmux_free_run_record(&r);
        return rc;
    }
    /* Under the store lock so a racing exit stamp cannot recreate the
     * record after this unlink (see backmux_mark_run_finished). */
    int lock_fd = backmux_store_lock(store->record_dir);
    if (lock_fd < 0) { backmux_free_run_record(&r); return 4; }
    /* A redial launching it, or one that finished since the look above:
     * the process is starting or running, not ended. */
    struct backmux_run_record cur;
    char cur_path[BACKMUX_PATH_MAX];
    bool running_now = false, saved_now = false;
    bool purge = op && !strcmp(op, "purge");
    if (backmux_load_record_by_id(store->record_dir, id, &cur, cur_path, sizeof(cur_path)) == 0) {
        running_now = backmux_eval_state(&cur, boot ? boot : NULL) == STATE_RUNNING;
        saved_now = cur.saved;
        backmux_free_run_record(&cur);
    }
    if (running_now || backmux_existing_run_claimed(store, id)) {
        backmux_store_unlock(lock_fd);
        if (op) fprintf(stderr, "backmux: error: cannot %s %s: it is being redialed\n", op, label);
        backmux_free_run_record(&r);
        return 2;
    }
    if (purge && (saved_now || backmux_acp_msg_has_pending(store, &r))) {
        backmux_store_unlock(lock_fd);
        backmux_free_run_record(&r);
        return 0;
    }
    if (purge && backmux_history_retain_name(store, &r) != 0) {
        backmux_store_unlock(lock_fd);
        backmux_free_run_record(&r);
        return 4;
    }
    if (r.auto_remove && r.has_exit_code) write_exit_note(store, &r);
    /* The record is what the removal is: if it stays, nothing was removed,
     * and its log and screens stay with it. */
    if (unlink_record(path) != 0 && errno != ENOENT) {
        int err = errno;
        backmux_store_unlock(lock_fd);
        if (op) fprintf(stderr, "backmux: error: cannot %s %s: its record could not be removed: %s\n", op, label, strerror(err));
        backmux_free_run_record(&r);
        errno = err;
        return 4;
    }
    unlink_call_artifacts(store, &r, purge);
    unlink_public_index(store, id);
    backmux_store_unlock(lock_fd);
    if (removed) *removed = true;
    backmux_free_run_record(&r);
    return 0;
}

struct prune_sweep_stats { int removed, orphaned, kept_live, kept_stale, kept_saved, kept_queued, failed, failed_errno; };

/* A young .<id>.reserve marks a process mid-creation (log and socket exist
 * before the record JSON); the sweep must not eat it. A stale reserve is a
 * dead start's litter: clear it and let the orphan collection proceed. */
static bool orphan_creation_reserved(const struct backmux_store *store, const char *id) {
    char reserve[BACKMUX_PATH_MAX];
    struct stat st;
    if (backmux_checked_snprintf(reserve, sizeof(reserve), "%s/.%s.reserve", store->record_dir, id) != 0) return false;
    if (lstat(reserve, &st) != 0 || !S_ISREG(st.st_mode)) return false;
    if (time(NULL) - st.st_mtime < 600) return true;
    unlink(reserve);
    return false;
}

/* Collect abandoned dot-prefixed temp files (left by a writer that died
 * mid-write); a 60s age gate protects any live writer's window. */
static void sweep_tmp_litter(const char *dir) {
    DIR *d = opendir(dir);
    if (!d) return;
    struct dirent *e;
    while ((e = readdir(d))) {
        bool is_tmp = backmux_has_suffix(e->d_name, ".tmp") || !strncmp(e->d_name, ".acp-queue.tmp.", 15);
        if (e->d_name[0] != '.' || !is_tmp) continue;
        char path[BACKMUX_PATH_MAX];
        struct stat st;
        if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", dir, e->d_name) != 0) continue;
        if (lstat(path, &st) == 0 && S_ISREG(st.st_mode) && time(NULL) - st.st_mtime > 60) unlink(path);
    }
    closedir(d);
}

/* One orphan sweep: any artifact in dir with the given suffix whose id has
 * no record left is removed (a public entry, log, or console socket whose
 * record is gone must never resurrect a process). */
static void sweep_orphaned_artifacts(const struct backmux_store *store, const char *dir,
                                     const char *suffix, struct prune_sweep_stats *stats) {
    DIR *d = opendir(dir);
    if (!d) return;
    const struct dirent *e;
    while ((e = readdir(d))) {
        char id[ID_STR_LEN], json_path[BACKMUX_PATH_MAX], artifact_path[BACKMUX_PATH_MAX];
        if (!id_from_artifact_name(e->d_name, suffix, id)) continue;
        if (backmux_checked_snprintf(json_path, sizeof(json_path), "%s/%s.json", store->record_dir, id) != 0 ||
            backmux_checked_snprintf(artifact_path, sizeof(artifact_path), "%s/%s", dir, e->d_name) != 0) continue;
        int lock = backmux_store_lock(store->record_dir);
        struct stat st;
        if (lock >= 0 && lstat(json_path, &st) != 0 && errno == ENOENT &&
            !orphan_creation_reserved(store, id) && unlink(artifact_path) == 0)
            stats->orphaned++;
        backmux_store_unlock(lock);
    }
    closedir(d);
}

struct prune_walk {
    const struct backmux_store *store;
    const char *boot_id;
    bool include_stale;
    bool only_stale; /* purge lost: nothing but the lost ones */
    struct prune_sweep_stats *stats;
};

static int prune_record_cb(const char *id, const char *path, struct backmux_run_record *r, void *vctx) {
    (void)id;
    struct prune_walk *w = vctx;
    if (!r) {
        unlink(path);
        return 0;
    }
    enum run_state st = backmux_eval_state(r, w->boot_id);
    /* The sweep accounts for everything it sees: live processes are end's
     * business, stale needs -a, and housekeeping never removes a saved
     * process record (delete does). */
    if (st == STATE_RUNNING) {
        w->stats->kept_live++;
    } else if (r->saved && (st == STATE_EXITED || st == STATE_FAILED || st == STATE_STALE)) {
        w->stats->kept_saved++;
    } else if (w->only_stale && st != STATE_STALE) {
        /* purge lost: the ended ones are a plain purge's */
    } else if (st == STATE_STALE && !w->include_stale) {
        w->stats->kept_stale++;
    } else if (backmux_acp_msg_has_pending(w->store, r)) {
        w->stats->kept_queued++;
    } else if (st == STATE_EXITED || st == STATE_FAILED || st == STATE_STALE) {
        /* Under the store lock, as a targeted purge: a racing exit stamp
         * must not recreate the record after this unlink. */
        int lock_fd = backmux_store_lock(w->store->record_dir);
        if (lock_fd < 0) { w->stats->failed++; w->stats->failed_errno = errno; return 0; }
        /* A `backmux save` since the look above keeps it. */
        struct backmux_run_record cur;
        char cur_path[BACKMUX_PATH_MAX];
        if (backmux_load_record_by_id(w->store->record_dir, r->id, &cur, cur_path, sizeof(cur_path)) == 0) {
            bool saved_now = cur.saved;
            /* A redial since the look above made it live again. */
            bool running_now = backmux_eval_state(&cur, w->boot_id) == STATE_RUNNING;
            backmux_free_run_record(&cur);
            if (saved_now) {
                backmux_store_unlock(lock_fd);
                w->stats->kept_saved++;
                return 0;
            }
            if (running_now) {
                backmux_store_unlock(lock_fd);
                w->stats->kept_live++;
                return 0;
            }
        }
        if (backmux_existing_run_claimed(w->store, r->id)) {
            backmux_store_unlock(lock_fd);
            w->stats->kept_live++;
            return 0;
        }
        if (backmux_acp_msg_has_pending(w->store, r)) {
            backmux_store_unlock(lock_fd);
            w->stats->kept_queued++;
            return 0;
        }
        if (backmux_history_retain_name(w->store, r) != 0) {
            w->stats->failed++;
            w->stats->failed_errno = errno;
            backmux_store_unlock(lock_fd);
            return 0;
        }
        if (unlink_record(path) != 0) {
            /* ENOENT: another purge removed it since we looked (under this
             * same lock), and it is that purge's to report. Anything else:
             * the record stays, so it was not removed. */
            if (errno != ENOENT) {
                w->stats->failed++;
                w->stats->failed_errno = errno;
            }
            backmux_store_unlock(lock_fd);
            return 0;
        }
        unlink_call_artifacts(w->store, r, true);
        unlink_public_index(w->store, r->id);
        backmux_store_unlock(lock_fd);
        /* the one-line summary says how many; list shows what is left */
        w->stats->removed++;
    }
    return 0;
}

static int cmd_prune_store_all(const struct backmux_store *store, int lost, struct prune_sweep_stats *stats) {
    memset(stats, 0, sizeof(*stats));
    backmux_reconcile_prior_boot(store);
    char boot[128];
    struct prune_walk w = { store, backmux_boot_id_or_null(boot), lost != 0, lost == 2, stats };
    backmux_for_each_record(store->record_dir, prune_record_cb, &w);
    sweep_orphaned_artifacts(store, store->log_dir, ".screen", stats);
    sweep_orphaned_artifacts(store, store->log_dir, ".altscreen", stats);
    sweep_orphaned_artifacts(store, store->log_dir, ".msgs", stats);
    sweep_orphaned_artifacts(store, store->log_dir, ".acp.queue", stats);
    sweep_orphaned_artifacts(store, store->log_dir, ".acp.queue.lock", stats);
    sweep_orphaned_artifacts(store, store->console_dir, ".sock", stats);
    sweep_orphaned_artifacts(store, store->public_dir, ".json", stats);
    sweep_tmp_litter(store->record_dir);
    if (strcmp(store->log_dir, store->record_dir) != 0) sweep_tmp_litter(store->log_dir);
    sweep_tmp_litter(store->public_dir);
    int collected = 0;
    if (backmux_collect_history(store, w.boot_id, lost != 0, &collected) != 0) {
        fprintf(stderr, "backmux: error: could not remove every log and recording that is not kept\n");
        return 4;
    }
    if (collected) fprintf(stderr, "Removed %d log or recording file%s that %s not kept.\n", collected, collected == 1 ? "" : "s",
                           collected == 1 ? "was" : "were");
    return 0;
}

/* purge: housekeeping for the native workflow (save what is worth reusing,
 * purge the rest). It sweeps one store and takes no process names: removing
 * one named process is delete's job (or the Docker-style rm). It only clears
 * processes that have ended and are not saved; ending running ones is purge
 * all's. The scope is explicit: -s/--system sweeps the root-managed store
 * (root only; a normal user is re-run through sudo before reaching here),
 * everything else the caller's own store. */
int backmux_cmd_purge_action(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                          const struct backmux_store *system_store, int lost, bool system_scope) {
    const struct backmux_store *store = system_scope ? system_store : user_store;
    struct prune_sweep_stats stats;
    int rc = cmd_prune_store_all(store, lost, &stats);
    backmux_sweep_auth_wraps(store->base);
    if (rc == 0)
        backmux_sig_note(inv, "Removed %d %s, unsaved process%s.\n", stats.removed, lost == 2 ? "lost" : "ended",
                      stats.removed == 1 ? "" : "es");
    if (rc == 0 && stats.orphaned)
        backmux_sig_note(inv, "Removed %d orphaned artifact%s.\n", stats.orphaned, stats.orphaned == 1 ? "" : "s");
    if (rc == 0 && stats.kept_saved)
        backmux_sig_note(inv, "Kept %d saved process%s.\n", stats.kept_saved, stats.kept_saved == 1 ? "" : "es");
    /* A plain purge keeps the lost ones, and says so. Why kept: a lost
     * process is one the person did not end - a restart took it - and its
     * record is what starts it again (recall, the launcher, a layout), so
     * sweeping it with the ended ones would throw away the terminal just
     * when it is wanted back. Why said: the sweep was silent, while the
     * launcher listed them, so a purge after a restart looked as if it had
     * not worked (seen: 6 removed, 24 still listed). */
    if (rc == 0 && stats.kept_stale > 0)
        backmux_sig_note(inv, "Kept %d lost process%s (gone with no exit recorded, as after a restart): backmux purge lost removes %s.\n",
                      stats.kept_stale, stats.kept_stale == 1 ? "" : "es", stats.kept_stale == 1 ? "it" : "them");
    if (rc == 0 && stats.kept_queued > 0)
        backmux_sig_note(inv, "Kept %d ended ACP broker%s with queued messages: backmux rm removes %s.\n",
                         stats.kept_queued, stats.kept_queued == 1 ? "" : "s", stats.kept_queued == 1 ? "it" : "them");
    if (rc == 0 && stats.failed > 0) {
        fprintf(stderr, "backmux: error: %d ended, unsaved process%s could not be removed: %s\n", stats.failed,
                stats.failed == 1 ? "" : "es", strerror(stats.failed_errno));
        rc = 4;
    }
    return rc;
}
