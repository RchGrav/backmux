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

void backmux_free_list_rows(struct list_rows *rows) {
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

static bool visible(const struct list_rows *rows, const char *id) {
    return backmux_bridge_id_allowed(id) && (!rows->filter || rows->filter(rows->context, id));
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
    if (!visible(w->rows, r->id)) return 0;
    enum run_state st = backmux_eval_state(r, w->boot_id);
    /* Keep unknown: a process in another PID namespace may still be running. */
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
    /* Native JSON has no ports column. Docker can request both argv and ports. */
    if (st == STATE_RUNNING && !(w->native && w->json)) backmux_observe_run_ports_column(r, row.ports, sizeof(row.ports));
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
        if (!backmux_record_json_filename_id(e->d_name, file_id, sizeof(file_id))) continue;
        if (backmux_checked_snprintf(path, sizeof(path), "%s/%s", store->public_dir, e->d_name) != 0) continue;
        struct backmux_public_index pi;
        if (backmux_load_public_index(path, &pi) != 0 || strcmp(pi.id, file_id) != 0) continue;
        if (name_filter && (!pi.has_name || strcmp(pi.name, name_filter) != 0)) continue;
        if (!visible(rows, pi.id)) continue;
        bool running = public_call_running(&pi);
        if (running_only && !running) continue;
        struct list_row row = {0};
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
int backmux_collect_list(const struct backmux_invocation *inv, const struct backmux_store *user_store,
                         const struct backmux_store *system_store, const char *name_filter,
                         enum backmux_list_scope scope, bool live_only, bool json, struct list_rows *rows) {
    if (scope == BACKMUX_LIST_SCOPE_DEFAULT)
        scope = inv->euid_root ? BACKMUX_LIST_SCOPE_SYSTEM : BACKMUX_LIST_SCOPE_USER;
    int rc = 0;
    if (scope != BACKMUX_LIST_SCOPE_USER && /* the system side of SYSTEM and BOTH */
        collect_system_view(inv, system_store, name_filter, live_only, true, json, rows) != 0)
        rc = 3;
    if (rc == 0 && scope != BACKMUX_LIST_SCOPE_SYSTEM) { /* the user side of USER and BOTH */
        int crc = (scope == BACKMUX_LIST_SCOPE_BOTH && inv->euid_root)
                      ? collect_all_user_stores(name_filter, live_only, json, rows)
                      : collect_list_private(user_store, name_filter, live_only, false, true, json, rows);
        if (crc != 0) rc = 3;
    }
    if (!rc && rows->count > 1) qsort(rows->items, rows->count, sizeof(rows->items[0]), compare_list_rows);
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
    backmux_free_list_rows(&rows);
    free(filters);
    return rc;
}
