/* runtime/msg_sender.c - the pane a backmux msg is sent from.
 *
 * A command run inside a pane is that pane's: the pane's process is one of
 * its ancestors. BACKMUX_ID is not proof of that: a program that several
 * panes share (an agent's app server started from the first of them) passes
 * the first pane's BACKMUX_ID to the commands it runs for all of them. So
 * BACKMUX_ID (or --as) is a claim that is checked, not taken. Ordinary
 * descendants belong to their nearest pane. A shared managed app-server
 * instead belongs to its verified socket clients, even when it descends
 * from one pane: automatic selection requires complete peer ownership. */
#include "backmux/config.h"
#include "backmux/app.h"
#include "backmux/types.h"
#include "backmux/core.h"
#include "backmux/platform.h"
#include "backmux/store.h"
#include "backmux/runtime.h"
#include "backmux/runtime_internal.h"
#include "msg_sender_policy.h"

#define ANCESTRY_MAX 64

struct pane_rec {
    char id[ID_STR_LEN], name[ALIAS_MAX_LEN + 1], execution[33];
    char console_sock[BACKMUX_PATH_MAX];
    pid_t pid, broker;
};

struct ino_set {
    unsigned long long *v;
    size_t n, cap;
};

struct sender_scan {
    struct pane_rec *panes;
    size_t npanes, cap;
    char boot[128];
    bool has_boot, agents_only;
    pid_t ancestors[ANCESTRY_MAX];
    int nancestors;
    struct ino_set mine, peers, resolved_peers;
    bool unknown_peers;
    bool found[]; /* sized npanes: panes a peer belongs to */
};

static bool ino_has(const struct ino_set *s, unsigned long long v) {
    for (size_t i = 0; i < s->n; i++)
        if (s->v[i] == v) return true;
    return false;
}

static int ino_add(struct ino_set *s, unsigned long long v) {
    if (ino_has(s, v)) return 0;
    if (s->n == s->cap) {
        size_t cap = s->cap ? s->cap * 2 : 64;
        unsigned long long *v2 = realloc(s->v, cap * sizeof(*v2));
        if (!v2) return -1;
        s->v = v2, s->cap = cap;
    }
    s->v[s->n++] = v;
    return 0;
}

static bool recipe_has_registry_id(const struct backmux_run_record *r) {
    for (int i = 0; i < r->recipe.envc; i++) {
        if (r->recipe.env && r->recipe.env[i] &&
            strncmp(r->recipe.env[i], "BACKMUX_REGISTRY_ID=", 20) == 0 &&
            r->recipe.env[i][20] != '\0') {
            return true;
        }
    }
    return false;
}

/* Running records of this boot: a pane's program and its broker. r is NULL
 * for a record that does not parse. */
static int add_pane(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    struct sender_scan *s = ctx;
    (void)id; (void)path;
    /* running as checked now: alive, this boot, and started when the record
     * says - not a pid used again since */
    if (s->agents_only) {
        bool native_agent = r && r->broker_pid > 1 && r->has_console && r->console_sock[0] &&
                            r->proc_starttime_ticks && recipe_has_registry_id(r);
        if (!native_agent) {
            return 0;
        }
    }
    if (!r || backmux_eval_state(r, s->has_boot ? s->boot : NULL) != STATE_RUNNING) return 0;
    if (r->pid <= 1 && r->broker_pid <= 1) return 0;
    if (s->npanes == s->cap) {
        size_t cap = s->cap ? s->cap * 2 : 32;
        struct pane_rec *p = realloc(s->panes, cap * sizeof(*p));
        if (!p) return -1;
        s->panes = p, s->cap = cap;
    }
    struct pane_rec *p = &s->panes[s->npanes++];
    snprintf(p->id, sizeof(p->id), "%s", r->id);
    memcpy(p->execution, r->execution_id, sizeof(p->execution));
    snprintf(p->console_sock, sizeof(p->console_sock), "%s", r->has_console ? r->console_sock : "");
    char display[ID_DISPLAY_HEX_LEN + 1];
    snprintf(p->name, sizeof(p->name), "%s", r->has_name && r->name[0] ? r->name : backmux_run_id_display(r->id, display));
    p->pid = r->pid, p->broker = r->broker_pid;
    return 0;
}

/* The pane whose program or broker is pid or one of its ancestors; -1 none. */
static int pane_of(const struct pane_rec *panes, size_t n, pid_t pid) {
    for (int step = 0; step < ANCESTRY_MAX && pid > 1; step++) {
        for (size_t i = 0; i < n; i++)
            if (panes[i].pid == pid || panes[i].broker == pid) return (int)i;
        pid_t ppid = 0;
        char name[32];
        if (backmux_proc_parent_and_name(pid, &ppid, name, sizeof(name)) != 0) return -1;
        pid = ppid;
    }
    return -1;
}

/* A managed Codex server can be a descendant of the first terminal that
 * started it while executing commands for several independent terminals.
 * Stop at the nearest recorded process: an ordinary child inside a nested
 * pane must not inherit a more distant server's shared-client semantics. */
static pid_t shared_daemon_before_pane(const struct pane_rec *panes, size_t n) {
    pid_t pid = getpid();
    for (int step = 0; step < ANCESTRY_MAX && pid > 1; step++) {
        for (size_t i = 0; i < n; i++)
            if (panes[i].pid == pid || panes[i].broker == pid) return 0;
        char **argv = NULL;
        int argc = 0;
        if (backmux_proc_argv(pid, &argv, &argc) == 0) {
            bool shared = sender_shared_daemon_argv(argc, argv);
            backmux_free_argv_alloc(argv, argc);
            if (shared) return pid;
        }
        pid_t parent;
        char name[32];
        if (backmux_proc_parent_and_name(pid, &parent, name, sizeof(name)) != 0) break;
        pid = parent;
    }
    return 0;
}

static bool pid_in_ancestors(const struct sender_scan *s, pid_t pid) {
    if (pid <= 1) return false;
    for (int i = 0; i < s->nancestors; i++)
        if (s->ancestors[i] == pid) return true;
    return false;
}

static int add_caller_pane(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    struct sender_scan *s = ctx;
    if (!r) return 0;
    if (!pid_in_ancestors(s, r->pid) && !pid_in_ancestors(s, r->broker_pid)) return 0;
    return add_pane(id, path, r, ctx);
}

/* Attribution requires a direct ancestor. A socket peer may serve several
 * panes, and neither a session label nor BACKMUX_ID identifies its caller. */
int bm_caller_record(const char *directory, char *id, size_t n, char execution[33]) {
    struct backmux_store store;
    if (!directory || !id || !n || !execution || backmux_init_user_store_dir(directory, &store)) return EINVAL;
    id[0] = '\0';
    execution[0] = 0;
    struct sender_scan scan = {0};
    pid_t pid = getpid();
    for (int step = 0; step < ANCESTRY_MAX && pid > 1; step++) {
        scan.ancestors[scan.nancestors++] = pid;
        pid_t ppid = 0;
        char name[32];
        if (backmux_proc_parent_and_name(pid, &ppid, name, sizeof(name)) != 0) break;
        pid = ppid;
    }
    scan.has_boot = backmux_current_boot_id(scan.boot, sizeof(scan.boot));
    int rc = 0;
    if (backmux_walk_records_checked(store.record_dir, add_caller_pane, &scan)) {
        if (errno != ENOENT) rc = EIO;
    } else {
        int here = pane_of(scan.panes, scan.npanes, getpid());
        if (here >= 0) {
            if (backmux_checked_snprintf(id, n, "%s", scan.panes[here].id)) rc = EINVAL;
            memcpy(execution, scan.panes[here].execution, 33);
        }
    }
    free(scan.panes);
    return rc;
}

/* Credential privileges require a live broker in the direct ancestry. Socket
 * peers, harness names and inherited session IDs do not establish this. */
bool backmux_managed_agent_id(char id[ID_STR_LEN]) {
    char home_buf[BACKMUX_PATH_MAX];
    const char *home = backmux_home_dir(home_buf, sizeof(home_buf));
    struct backmux_store store;
    if (!home || backmux_init_current_user_store(home, &store)) return false;
    uint64_t dev, ino;
    if (backmux_read_proc_exe(getpid(), &dev, &ino)) return false;
    struct sender_scan scan = {.agents_only = true};
    scan.has_boot = backmux_current_boot_id(scan.boot, sizeof(scan.boot));
    bool ok = false;
    if (backmux_walk_records_checked(store.record_dir, add_pane, &scan) == 0) {
        pid_t pid = getppid();
        for (int depth = 0; depth < ANCESTRY_MAX && pid > 1 && !ok; depth++) {
            for (size_t i = 0; i < scan.npanes; i++) {
                struct pane_rec *p = &scan.panes[i];
                if (p->broker != pid) {
                    continue;
                }
                uint64_t d, n;
                struct stat st;
                ok = backmux_read_proc_exe(pid, &d, &n) == 0 && dev == d && ino == n &&
                     p->console_sock[0] &&
                     !lstat(p->console_sock, &st) && (S_ISSOCK(st.st_mode) || S_ISFIFO(st.st_mode));
                if (ok) {
                    if (id) {
                        memcpy(id, p->id, ID_STR_LEN);
                    }
                    break;
                }
            }
            pid_t parent;
            char name[32];
            if (ok || backmux_proc_parent_and_name(pid, &parent, name, sizeof(name))) break;
            pid = parent;
        }
    }
    free(scan.panes);
    return ok;
}

bool bm_managed_agent_caller(void) {
    return backmux_managed_agent_id(NULL);
}

static int add_mine(unsigned long long inode, void *ctx) { return ino_add(ctx, inode); }

static int add_peer(unsigned long long inode, unsigned long long peer, void *ctx) {
    struct sender_scan *s = ctx;
    return ino_has(&s->mine, inode) ? ino_add(&s->peers, peer) : 0;
}

struct peer_check { struct sender_scan *scan; bool found; };
static int is_peer(unsigned long long inode, void *ctx) {
    struct peer_check *check = ctx;
    if (!ino_has(&check->scan->peers, inode)) return 0;
    check->found = true;
    return ino_add(&check->scan->resolved_peers, inode);
}

static int mark_peer_pane(pid_t pid, void *ctx) {
    struct sender_scan *s = ctx;
    for (int i = 0; i < s->nancestors; i++)
        if (s->ancestors[i] == pid) return 0;
    int at = pane_of(s->panes, s->npanes, pid); /* first: most processes are in no pane */
    if (at < 0) return 0;
    struct peer_check check = {s, false};
    bool denied = false;
    if (backmux_proc_socket_inodes(pid, is_peer, &check, &denied) != 0 || denied)
        s->unknown_peers = true;
    /* Keep confirmed ownership for explicit --as, even if another fd or
     * process is unreadable. Resolve every endpoint, including multiple
     * connections owned by the same pane; pane count alone is insufficient. */
    if (check.found) s->found[at] = true;
    return 0;
}

/* The ancestors to trace: not pid 1, and not the init or service manager
 * processes that hold sockets to everything. */
static void list_ancestors(struct sender_scan *s, bool embedded, pid_t stop) {
    pid_t pid = embedded ? getpid() : getppid();
    for (int step = 0; step < ANCESTRY_MAX && pid > 1 && pid != stop; step++) {
        pid_t ppid = 0;
        char name[32] = "";
        if (backmux_proc_parent_and_name(pid, &ppid, name, sizeof(name)) != 0) break;
        if (strcmp(name, "init") != 0 && strcmp(name, "systemd") != 0) s->ancestors[s->nancestors++] = pid;
        pid = ppid;
    }
}

static void list_names(const struct sender_scan *s, char *out, size_t n) {
    size_t used = 0;
    out[0] = '\0';
    for (size_t i = 0; i < s->npanes; i++)
        if (s->found[i] && used < n) used += (size_t)snprintf(out + used, n - used, "%s%s", used ? ", " : "", s->panes[i].name);
}

static bool names_pane(const struct pane_rec *p, const char *as) {
    return !strcmp(p->name, as) || (strlen(as) >= 4 && !strncmp(p->id, as, strlen(as)));
}

/* The one pane AS names among those found (all, with any false); -1 none,
 * -2 more than one (an ID prefix two IDs share). */
static int named(const struct sender_scan *s, const char *as, bool any) {
    int at = -1;
    for (size_t i = 0; i < s->npanes; i++)
        if ((any || s->found[i]) && names_pane(&s->panes[i], as)) {
            if (at >= 0) return -2;
            at = (int)i;
        }
    return at;
}

static bool trace_peers(struct sender_scan *s) {
    bool traced = true;
    for (int i = 0; i < s->nancestors; i++) {
        bool denied = false;
        if (backmux_proc_socket_inodes(s->ancestors[i], add_mine, &s->mine, &denied) != 0 || denied) traced = false;
    }
    if (s->mine.n && backmux_unix_socket_peers(add_peer, s) != 0) traced = false;
    if (s->peers.n && backmux_for_each_pid(mark_peer_pane, s) != 0) traced = false;
    return traced;
}

static int count_panes(const struct sender_scan *s, int *last) {
    int count = 0;
    *last = -1;
    for (size_t i = 0; i < s->npanes; i++)
        if (s->found[i]) count++, *last = (int)i;
    return count;
}

int backmux_msg_sender(const struct backmux_store *store, const char *as, char id[ID_STR_LEN]) {
    return backmux_message_sender(store, as, false, id);
}

int backmux_message_sender(const struct backmux_store *store, const char *as, bool embedded, char id[ID_STR_LEN]) {
    id[0] = '\0';
    /* A nested shell may clear its environment. Always check the nearest
     * running ancestor before considering an outside inbox. */
    const char *claim = getenv("BACKMUX_ID");
    struct sender_scan head = {0};
    head.has_boot = backmux_current_boot_id(head.boot, sizeof(head.boot));
    if (backmux_for_each_record(store->record_dir, add_pane, &head) != 0 && head.npanes == 0) {
        free(head.panes);
        return as ? (fprintf(stderr, "backmux: message not sent: cannot read the process records\n"), -1) : 0;
    }
    struct sender_scan *s = calloc(1, sizeof(*s) + (head.npanes + 1) * sizeof(bool));
    if (!s) {
        free(head.panes);
        return -1;
    }
    memcpy(s, &head, sizeof(head));
    int rc = 0;
    int here = pane_of(s->panes, s->npanes, getpid());
    pid_t shared = shared_daemon_before_pane(s->panes, s->npanes);
    bool saw_shared = shared != 0;
    if (here >= 0 && !shared) {
        if (as && !names_pane(&s->panes[here], as)) { /* --as must name this pane */
            fprintf(stderr, "backmux: message not sent: this command runs in %s, not %s\n", s->panes[here].name, as);
            rc = -1;
        } else {
            memcpy(id, s->panes[here].id, ID_STR_LEN);
        }
        goto out;
    }
    /* A person or an outside command with no pane claim must not inherit
     * an identity from a socket peer, including a connected terminal. */
    if (!shared && !as && !(claim && *claim)) goto out;
    if (shared) s->ancestors[s->nancestors++] = shared;
    else list_ancestors(s, embedded, 0);
    bool traced = trace_peers(s);
    int last;
    int count = count_panes(s, &last);
    /* A daemon outside the selected store is not a pane in that store.
     * No ancestry, selected-store claim or verified client means an ordinary
     * outside operator, even when the enclosing terminal uses a daemon. */
    bool selected_claim = claim && *claim && named(s, claim, true) >= 0;
    if (shared && !sender_shared_scope(here >= 0, count)) {
        if (!as && !(claim && *claim)) goto out;
        /* An unrelated outer daemon must not hide a shared program belonging
         * to this store lower in the ancestry (for example an isolated test).
         * Apply the ordinary claimed-sender path below that store boundary. */
        s->mine.n = s->peers.n = s->resolved_peers.n = 0;
        s->unknown_peers = false;
        s->nancestors = 0;
        list_ancestors(s, embedded, shared);
        shared = 0;
        traced = trace_peers(s);
        count = count_panes(s, &last);
    }
    if (saw_shared && count == 0 && (shared || as || selected_claim)) {
        fputs("backmux: message not sent: cannot identify a connected pane for the shared managed app-server\n", stderr);
        rc = -1;
        goto out;
    }
    char names[512];
    list_names(s, names, sizeof(names));
    /* Outside a managed daemon, retain the legacy fallback when peer tracing
     * is unavailable: --as names a running pane, otherwise BACKMUX_ID stands. */
    int pick = as ? named(s, as, !saw_shared && !traced) : -1;
    if (as && pick == -2) {
        fprintf(stderr, "backmux: message not sent: --as %s names more than one process\n", as);
        rc = -1;
    } else if (as && pick < 0) {
        fprintf(stderr, "backmux: message not sent: --as %s is not a pane this command runs for (%s)\n", as,
                !traced ? "no running pane has that name" : count ? names : "it runs for none");
        rc = -1;
    } else if (as) {
        memcpy(id, s->panes[pick].id, ID_STR_LEN);
    } else if ((shared && !sender_peers_complete(s->peers.n, s->resolved_peers.n,
                                               !traced || s->unknown_peers)) ||
               (count > 0 && (!traced || s->unknown_peers))) {
        fputs("backmux: message not sent: unresolved socket peers prevent automatic sender attribution; "
              "use --as for a verified connected pane\n", stderr);
        rc = -1;
    } else if (count == 1) {
        memcpy(id, s->panes[last].id, ID_STR_LEN);
    } else if (count > 1) {
        fprintf(stderr,
                "backmux: message not sent: this command runs for a program that several panes share (%s).\n"
                "Name the pane it is sent from: backmux msg --as NAME ...\n",
                names);
        rc = -1;
    }
out:
    free(s->mine.v);
    free(s->peers.v);
    free(s->resolved_peers.v);
    free(s->panes);
    free(s);
    return rc;
}
