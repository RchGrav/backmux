/* console/mux_procs.c - what a process record is now (a running terminal,
 * a running process without a terminal, ended), the bar's counters and
 * load, and opening a record as a pane: attach, view, or start again. The
 * Record Manager (mux_manager.c) lists the records and calls these. */
#include "mux.h"
#include "backmux/app.h"
#include "backmux/app_record_index.h"
#include "backmux/platform.h"
#include "mux_links.h"
#include "mux_manager.h"

#define MUX_RECORDING_SIZE_MS 5000
#define MUX_INDEX_SLOTS 16

static struct {
    const struct mux *owner;
    struct bm_record_index *idx;
    uint64_t last_pane_gen;
} g_record_indices[MUX_INDEX_SLOTS];

static int index_slot_find(const struct mux *m) {
    for (int i = 0; m && i < MUX_INDEX_SLOTS; i++)
        if (g_record_indices[i].owner == m) return i;
    return -1;
}

struct bm_record_index *mux_record_index_get(const struct mux *m) {
    int slot = index_slot_find(m);
    return slot >= 0 ? g_record_indices[slot].idx : NULL;
}

void mux_record_index_open(struct mux *m) {
    if (!m || !m->store || index_slot_find(m) >= 0) return;
    int free_slot = -1;
    for (int i = 0; i < MUX_INDEX_SLOTS; i++)
        if (!g_record_indices[i].owner) { free_slot = i; break; }
    if (free_slot < 0) return;
    char boot[128];
    const char *boot_id = backmux_boot_id_or_null(boot);
    const char *self_id = getenv("BACKMUX_ID");
    const char *home = backmux_console_home();
    struct bm_record_index *idx = bm_record_index_open(
        m->store->base, m->store->record_dir, m->store->log_dir, m->store->console_dir,
        home, boot_id, self_id, backmux_current_pid_ns());
    if (!idx) return;
    g_record_indices[free_slot].owner = m;
    g_record_indices[free_slot].idx = idx;
    g_record_indices[free_slot].last_pane_gen = 0;
}

void mux_record_index_close(struct mux *m) {
    int slot = index_slot_find(m);
    if (slot < 0) return;
    bm_record_index_close(g_record_indices[slot].idx);
    g_record_indices[slot].owner = NULL;
    g_record_indices[slot].idx = NULL;
    g_record_indices[slot].last_pane_gen = 0;
}

int mux_record_index_fd(const struct mux *m) {
    struct bm_record_index *idx = mux_record_index_get(m);
    return idx ? bm_record_index_fd(idx) : -1;
}

static void apply_cached_layouts(struct mux *m, struct bm_record_index *idx) {
    size_t nlay = bm_record_index_layout_count(idx);
    if (nlay > MUX_LAYOUT_MAX) nlay = MUX_LAYOUT_MAX;
    m->nlay = (int)nlay;
    for (size_t i = 0; i < nlay; i++) {
        struct bm_record_layout_row row = {0};
        if (bm_record_index_layout_at(idx, i, &row) && row.name)
            snprintf(m->lay_names[i], sizeof(m->lay_names[0]), "%s", row.name);
        else m->lay_names[i][0] = '\0';
    }
    for (int z = 0; z < MUX_ZONES; z++) {
        const char *al = bm_record_index_autoload(idx, z + 1);
        snprintf(m->lay_autoload[z], sizeof(m->lay_autoload[0]), "%s", al ? al : "");
    }
}

bool mux_record_index_on_ready(struct mux *m) {
    struct bm_record_index *idx = mux_record_index_get(m);
    if (!idx || !bm_record_index_on_ready(idx)) return false;
    struct bm_record_stats st = {0};
    if (bm_record_index_stats(idx, &st)) {
        m->n_tty = st.n_tty;
        m->n_scroll = st.n_scroll;
        m->n_ended = st.n_ended;
        m->recording_bytes = st.recording_bytes;
        if (st.need_reconcile) {
            backmux_reconcile_prior_boot(m->store);
            bm_record_index_request_refresh(idx);
        }
    }
    apply_cached_layouts(m, idx);
    if (m->manager && !m->manager->playback_only && !m->manager->player && !m->manager->export_step &&
        !m->manager->editing && !m->manager->naming && !m->manager->removing &&
        !(m->manager->attach_here && m->manager->tab == TAB_RUNNING))
        mux_manager_sync_snapshot(m);
    return true;
}

/* Refresh a live pane's foreground program/agent via OS process queries only,
 * performing zero store disk reads when store directories are unchanged. */
static void refresh_pane_foreground(struct mux *m, struct pane *p) {
    if (!p || p->ended || p->machine[0] || p->interface || p->pid <= 1) return;
    char prev_prog[sizeof(p->program)], prev_agent[sizeof(p->agent)];
    memcpy(prev_prog, p->program, sizeof(prev_prog));
    memcpy(prev_agent, p->agent, sizeof(prev_agent));
    char agent[AGENT_NAME_MAX] = "";
    if (backmux_agent_in_foreground(-1, p->pid, agent, sizeof(agent)) && agent[0]) {
        snprintf(p->agent, sizeof(p->agent), "%s", agent);
    } else if (!p->agent[0]) {
        pid_t fg = 0;
        char **argv = NULL;
        int argc = 0;
        if (backmux_proc_foreground_group(p->pid, &fg) == 0 && fg > 0 &&
            backmux_proc_argv(fg, &argv, &argc) == 0 && argc > 0 && argv[0] && argv[0][0]) {
            const char *b = strrchr(argv[0], '/');
            b = b ? b + 1 : argv[0];
            snprintf(p->program, sizeof(p->program), "%s", b[0] == '-' ? b + 1 : b);
        }
        backmux_free_argv_alloc(argv, argc);
    }
    if (strcmp(prev_prog, p->program) != 0 || strcmp(prev_agent, p->agent) != 0) m->dirty = true;
}

/* Whether a record's process runs now. A console's broker and program must
 * both be there (backmux_console_record_alive); a process without a console is
 * taken at its pid's word. Ended: it says so, or it is gone. */
static bool record_running(const struct backmux_run_record *r) {
    if (r->has_exit_code || r->has_ended_at || (r->has_state && strcmp(r->state, "running") != 0)) return false;
    char boot[128];
    const char *now = backmux_boot_id_or_null(boot);
    if (r->has_boot && now && strcmp(r->boot_id, now) != 0) return false;
    if (r->has_console) return backmux_path_exists(r->console_sock) && backmux_console_record_alive(r);
    return r->pid > 1 && (kill(r->pid, 0) == 0 || errno == EPERM);
}

/* A running terminal can be a pane (a pane shows a screen). A running
 * process without one - a program on pipes, or a server's log - is opened
 * in a viewer pane. An ended process can be started again. */
static int record_cat(const struct backmux_run_record *r) {
    if (!record_running(r)) return PK_ENDED;
    if (r->has_console && r->recipe.mode_tty) return PK_TTY;
    return PK_SCROLL;
}

static void fill_pick(struct pick *p, const char *id, const struct backmux_run_record *r) {
    memset(p, 0, sizeof(*p));
    snprintf(p->id, sizeof(p->id), "%s", id);
    if (r->has_name && r->name[0]) snprintf(p->name, sizeof(p->name), "%s", r->name);
    else snprintf(p->name, sizeof(p->name), "%.12s", id);
    if (r->has_console) snprintf(p->sock, sizeof(p->sock), "%s", r->console_sock);
    if (r->recipe.argc > 0 && r->recipe.argv) snprintf(p->program, sizeof(p->program), "%s", r->recipe.argv[0]);
    if (r->recipe.argc > 1) (void)backmux_format_argv_human(p->args, sizeof(p->args), r->recipe.argc - 1, r->recipe.argv + 1);
    snprintf(p->working, sizeof(p->working), "%s",
             r->recipe.has_working ? r->recipe.working : (r->has_observed ? r->observed_cwd : ""));
    if (r->has_started_at) snprintf(p->started, sizeof(p->started), "%s", r->started_at);
    (void)backmux_agent_of_record(r, p->agent, sizeof(p->agent));
    p->acp = false;
    p->tty = r->recipe.mode_tty;
    p->pipe = r->has_console && !r->recipe.mode_tty;
    p->shell = r->recipe.mode_shell;
    p->exit_code = r->has_exit_code ? r->exit_code : -1;
    char boot[128];
    const char *now = backmux_boot_id_or_null(boot);
    p->lost = (r->has_state && !strcmp(r->state, "lost")) ||
              (!r->has_exit_code && !r->has_term_signal && r->has_boot && now && strcmp(r->boot_id, now) != 0);
}

/* A command as a person reads it: the program's name without its folder
 * (or a login shell's leading -), then its arguments. */
static void command_text(int argc, char **argv, char *out, size_t n) {
    out[0] = '\0';
    if (argc <= 0 || !argv || !argv[0]) return;
    const char *base = strrchr(argv[0], '/');
    base = base ? base + 1 : argv[0];
    int k = snprintf(out, n, "%s", base[0] == '-' ? base + 1 : base);
    if (argc > 1 && k > 0 && (size_t)k + 1 < n) {
        out[k] = ' ';
        (void)backmux_format_argv_human(out + k + 1, n - (size_t)k - 1, argc - 1, argv + 1);
    }
}

/* What a record's process runs now, read from the live process as backmux
 * list reads its COMMAND: a hosting shell's foreground workload, else the
 * terminal's program (an idle shell shows as itself, since the grid has no
 * SHELL column); a process without a terminal, its own arguments. When
 * none can be read, or the process has ended, its launch command. */
static void command_now(const struct backmux_run_record *r, int cat, char *out, size_t n) {
    out[0] = '\0';
    struct backmux_term_state t = {0};
    if (cat == PK_TTY && backmux_observe_terminal(r, &t) == 0) {
        if (t.hosting_shell && t.workload_argc > 0) command_text(t.workload_argc, t.workload_argv, out, n);
        else command_text(t.argc, t.argv, out, n);
    } else if (cat == PK_SCROLL && r->pid > 1) {
        char **argv = NULL;
        int argc = 0;
        if (backmux_proc_argv(r->pid, &argv, &argc) == 0) command_text(argc, argv, out, n);
        backmux_free_argv_alloc(argv, argc);
    }
    backmux_free_term_state(&t);
    if (!out[0] && r->recipe.argv) command_text(r->recipe.argc, r->recipe.argv, out, n);
}

int mux_record_look_meta(const struct mux *m, const char *id, char *command, size_t n, bool *acp_out,
                         char *view_broker, size_t vb_n) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (command && n) command[0] = '\0';
    if (acp_out) *acp_out = false;
    if (view_broker && vb_n) view_broker[0] = '\0';
    if (backmux_load_record_by_id(m->store->record_dir, id, &r, path, sizeof(path)) != 0) return -1;
    int cat = record_cat(&r);
    if (acp_out) {
        *acp_out = false;
    }
    if (command && n) {
        command_now(&r, cat, command, n);
    }
    (void)view_broker;
    (void)vb_n;
    backmux_free_run_record(&r);
    return cat;
}

int mux_record_look(const struct mux *m, const char *id, char *command, size_t n) {
    return mux_record_look_meta(m, id, command, n, NULL, NULL, 0);
}

int mux_record_pick(const struct mux *m, const char *id, struct pick *p) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(m->store->record_dir, id, &r, path, sizeof(path)) != 0) return -1;
    int cat = record_cat(&r);
    if (p) fill_pick(p, id, &r);
    backmux_free_run_record(&r);
    return cat;
}

struct count_walk {
    struct mux *m;
    const char *boot_id;
    bool need_reconcile;
};

static int count_cb(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    (void)path;
    struct count_walk *w = ctx;
    struct mux *m = w->m;
    if (!r) return 0;
    if (backmux_record_needs_prior_boot_reconcile(r, w->boot_id)) w->need_reconcile = true;
    /* the process this terminal itself runs in is not counted: the Record
     * Manager does not offer to attach it inside itself */
    const char *here = getenv("BACKMUX_ID");
    if (here && !strcmp(here, id)) return 0;
    int cat = record_cat(r);
    if (cat == PK_TTY) m->n_tty++;
    else if (cat == PK_SCROLL) m->n_scroll++;
    else m->n_ended++;
    return 0;
}

/* Once a second while the bar or the name bars are up: the counts (from the
 * event-driven RecordIndexActor snapshot — zero store disk scans), the
 * machine's load, and every pane's foreground/load stats. */
void mux_refresh_stats(struct mux *m) {
    if (m->now < m->next_stats) return;
    m->next_stats = m->now + MUX_STATS_MS;
    int prev_tty = m->n_tty, prev_scroll = m->n_scroll, prev_ended = m->n_ended, prev_cpu = m->sys_cpu;
    uint64_t prev_rec = m->recording_bytes, prev_mem = m->mem_used;
    int slot = index_slot_find(m);
    bool store_changed = false;
    if (slot >= 0 && g_record_indices[slot].idx) {
        struct bm_record_index *idx = g_record_indices[slot].idx;
        struct bm_record_stats st = {0};
        if (bm_record_index_stats(idx, &st)) {
            m->n_tty = st.n_tty;
            m->n_scroll = st.n_scroll;
            m->n_ended = st.n_ended;
            m->recording_bytes = st.recording_bytes;
            if (st.need_reconcile) {
                backmux_reconcile_prior_boot(m->store);
                bm_record_index_request_refresh(idx);
            }
            if (st.generation != g_record_indices[slot].last_pane_gen) {
                g_record_indices[slot].last_pane_gen = st.generation;
                store_changed = true;
            }
        }
    } else {
        m->n_tty = m->n_scroll = m->n_ended = 0;
        char boot[128];
        struct count_walk w = {.m = m, .boot_id = backmux_boot_id_or_null(boot)};
        (void)backmux_for_each_record(m->store->record_dir, count_cb, &w);
        if (w.need_reconcile) backmux_reconcile_prior_boot(m->store);
        if (mux_bar_on(m) && m->now >= m->next_recording_size) {
            m->next_recording_size = m->now + MUX_RECORDING_SIZE_MS;
            if (backmux_recording_disk_bytes(m->store, &m->recording_bytes) != 0) m->recording_bytes = 0;
        }
        store_changed = true;
    }
    uint64_t busy = 0, total = 0;
    if (backmux_system_cpu_times(&busy, &total) == 0) {
        m->sys_cpu = m->sys_total && total > m->sys_total ? (int)((busy - m->sys_busy) * 100 / (total - m->sys_total)) : -1;
        m->sys_busy = busy;
        m->sys_total = total;
    } else {
        m->sys_cpu = -1;
    }
    uint64_t mt = 0, ma = 0;
    if (backmux_system_memory(&mt, &ma) == 0) {
        m->mem_total = mt;
        m->mem_used = mt > ma ? mt - ma : 0;
    }
    for (int i = 0; i < MUX_SLOTS; i++)
        if (m->base[i]) {
            if (store_changed || m->base[i]->pid <= 0) mux_pane_identify(m, m->base[i]);
            else refresh_pane_foreground(m, m->base[i]);
            mux_pane_load(m->base[i], m->now);
        }
    if (m->n_tty != prev_tty || m->n_scroll != prev_scroll || m->n_ended != prev_ended ||
        m->sys_cpu != prev_cpu || m->recording_bytes != prev_rec || m->mem_used != prev_mem)
        m->dirty = true;
}

/* A process as a pane, by its record's console - not placed yet. NULL
 * (and a notice saying why) when it has no record or no console. */
struct pane *mux_open_id(struct mux *m, const char *id, const char *fallback_name) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(m->store->record_dir, id, &r, path, sizeof(path)) != 0) {
        char machine[ALIAS_MAX_LEN + 1], name[ALIAS_MAX_LEN + 1];
        if (mux_links_find(m, id, machine, sizeof(machine), name, sizeof(name))) /* a linked machine's */
            return mux_links_open(m, machine, id, fallback_name && *fallback_name ? fallback_name : name);
        mux_notice(m, "%s has no record", fallback_name);
        return NULL;
    }
    char name[ALIAS_MAX_LEN + 1], sock[BACKMUX_PATH_MAX];
    snprintf(name, sizeof(name), "%s", r.has_name && r.name[0] ? r.name : fallback_name);
    snprintf(sock, sizeof(sock), "%s", r.has_console ? r.console_sock : "");
    backmux_free_run_record(&r);
    if (!sock[0]) {
        mux_notice(m, "%s has no console", name);
        return NULL;
    }
    const char *why = NULL;
    int rows, cols;
    mux_open_size(m, id, &rows, &cols);
    struct pane *np = mux_pane_open(id, name, sock, rows, cols, &why);
    if (!np) mux_notice(m, "cannot attach %s: %s", name, why ? why : "console unavailable");
    return np;
}

/* Only use the compatibility command before handing work to the host.
 * A missing receipt after submission is not permission to launch again. */
bool mux_launch_record(struct mux *m, const char *id, const char *cwd, bool launch,
                       char started[ID_STR_LEN], char *error, size_t size) {
    const char *source = mux_links_local_id(m->active);
    bool system = m->store->kind == STORE_SYSTEM_MANAGED;
    if (!system && backmux_self_exe_unchanged()) {
        /* A pane's observed directory may have disappeared. */
        if (cwd && access(cwd, X_OK)) cwd = NULL;
        int rc = bm_pane_launch_record(m->store->base, id, source, cwd, launch, started, error, size);
        if (rc != EILSEQ) return rc == 0;
    }
    char *args[6] = {"manager"};
    int n = 1;
    if (system) args[n++] = "--system";
    args[n++] = launch ? "launch" : "relaunch";
    args[n++] = (char *)id;
    args[n++] = (char *)source;
    args[n] = NULL;
    char out[ID_STR_LEN + 8];
    if (mux_run_self_in(cwd, args, error, size, out, sizeof(out)) != 0) return false;
    if (!backmux_valid_id(out)) {
        snprintf(error, size, "Check the process list before launching again.");
        return false;
    }
    memcpy(started, out, ID_STR_LEN);
    return true;
}

/* Start the retained process before attaching its pane. */
bool mux_start_again(struct mux *m, const char *id, const char *name) {
    char err[200], started[ID_STR_LEN];
    if (!mux_launch_record(m, id, NULL, false, started, err, sizeof(err))) {
        mux_notice(m, "cannot start %s: %s", name, err[0] ? err : "backmux failed");
        return false;
    }
    return true;
}

/* A process as a pane, made the active pane: at the free place at, or
 * with at -1 where a new pane goes. */
static bool open_pane_id(struct mux *m, const char *id, const char *fallback_name, int at) {
    struct pane *np = mux_open_id(m, id, fallback_name);
    if (!np) return false;
    if ((at >= 0 ? mux_add_pane_at(m, np, at) : mux_add_pane(m, np)) != 0) {
        mux_pane_free(np);
        mux_notice(m, at >= 0 ? "that subquad is taken" : MUX_ZONES_FULL);
        return false;
    }
    mux_pane_identify(m, np);
    return true;
}

bool mux_open_pane_id(struct mux *m, const char *id, const char *fallback_name, int at) {
    return open_pane_id(m, id, fallback_name, at);
}

static bool take_id(struct mux *m, const char *id, const char *fallback_name, struct pane *replace) {
    struct pane *np = mux_open_id(m, id, fallback_name);
    if (!np) return false;
    if ((replace ? mux_replace_pane(m, replace, np) : mux_take_place(m, np, NULL)) != 0) {
        mux_pane_free(np);
        return false;
    }
    mux_pane_identify(m, np);
    return true;
}

/* Attach or launch in a free subquad (mux_take.c). A process
 * without a terminal is opened in a pane of its own: a terminal process
 * that runs backmux attach (a program on pipes: its input too) or backmux
 * logs --view -f (a service), with --rm so it leaves no record once
 * closed. An ended process is started again in the background, and shown
 * as a pane when it has a terminal. */
bool mux_launch_pick_at(struct mux *m, const struct pick *p, int cat, struct pane *replace, int target_slot) {
    if (replace) {
        struct pane *known = mux_pane_for_record(m, p->id);
        if (known) return mux_replace_pane(m, replace, known) == 0;
    }
    if (cat == PK_TTY)
        for (int s = 0; s < MUX_SLOTS; s++)
            if (m->base[s] && !strcmp(m->base[s]->id, p->id)) {
                if (target_slot >= 0) return mux_pull_place(m, m->base[s], target_slot) == 0;
                return mux_take_place(m, NULL, m->base[s]) == 0;
            }
    if (!replace && mux_pane_total(m) >= MUX_MAX_PANES && (cat != PK_ENDED || p->tty)) {
        mux_notice(m, MUX_PANES_FULL);
        return false;
    }
    char err[200];
    struct backmux_view view = {0};
    if (cat == PK_TTY) {
        char machine[ALIAS_MAX_LEN + 1], addr[64];
        bool pull = !replace && (target_slot >= 0 || mux_links_held(m, p->id, machine, sizeof(machine), addr, sizeof(addr), NULL));
        int slot = target_slot >= 0 ? target_slot : pull ? mux_pull_slot(m) : -1;
        if (pull && slot < 0) return false;
        const char *why = NULL;
        struct pane *np = mux_pane_open(p->id, p->name, p->sock, replace ? replace->rows : m->arows,
                                        replace ? replace->cols : m->tcols, &why);
        if (!np) {
            mux_notice(m, "cannot attach %s: %s", p->name, why ? why : "console unavailable");
            return false;
        }
        int result = replace ? mux_replace_pane(m, replace, np)
                             : pull ? mux_pull_place(m, np, slot) : mux_take_place(m, np, NULL);
        if (result != 0) {
            mux_pane_free(np);
            return false;
        }
        mux_pane_identify(m, np);
        return true;
    }
    if (cat == PK_SCROLL && p->acp) {
        struct pane *ep = mux_pane_for_record(m, p->id);
        if (ep) return (target_slot >= 0 ? mux_pull_place(m, ep, target_slot) : mux_take_place(m, NULL, ep)) == 0;
        if (backmux_open_agent_view(p->id, &view, err, sizeof(err)) != 0) {
            mux_notice(m, "Cannot open %s. %s", p->name, err);
            return false;
        }
        bool opened = target_slot >= 0 ? open_pane_id(m, view.id, p->name, target_slot) : take_id(m, view.id, p->name, replace);
        if (opened) mux_chat_avoid(m, m->active, false);
        backmux_release_view(&view, !opened);
        return opened;
    }
    if (cat == PK_SCROLL) {
        char self[BACKMUX_PATH_MAX];
        if (backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0) {
            mux_notice(m, "cannot find backmux itself");
            return false;
        }
        /* named for what it shows (srv-log, pipey-view), so its name bar and
         * the list say so; a name already taken gets a generated one */
        char vname[ALIAS_MAX_LEN + 1];
        snprintf(vname, sizeof(vname), "%.*s-%s", ALIAS_MAX_LEN - 5, p->name, p->pipe ? "view" : "log");
        const char *args[] = {self, p->pipe ? "attach" : "logs", p->id, p->pipe ? NULL : "--view", "-f", NULL};
        struct bm_terminal request = {.directory = m->store->base, .argv = args, .name = vname,
                                      .auto_remove = true, .cleanup = &view.cleanup};
        if (!mux_start_terminal(&request, false, view.id, sizeof(view.id), err, sizeof(err))) {
            mux_notice(m, "cannot open %s: %s", p->name, err[0] ? err : "the viewer did not start");
            return false;
        }
        bool opened = target_slot >= 0 ? open_pane_id(m, view.id, p->name, target_slot) : take_id(m, view.id, p->name, replace);
        backmux_release_view(&view, !opened);
        return opened;
    }
    if (!mux_start_again(m, p->id, p->name)) return false;
    if (p->tty) return target_slot >= 0 ? open_pane_id(m, p->id, p->name, target_slot) : take_id(m, p->id, p->name, replace);
    mux_notice(m, "started %s", p->name);
    return true;
}

bool mux_launch_pick(struct mux *m, const struct pick *p, int cat, struct pane *replace) {
    return mux_launch_pick_at(m, p, cat, replace, -1);
}

/* The active pane's working directory now: its foreground program's, else
 * its own process's. Empty when there is no active pane or it cannot be read. */
void mux_active_cwd(const struct mux *m, char *cwd, size_t n) {
    cwd[0] = '\0';
    if (!m->active || m->active->pid <= 0) return;
    pid_t fg = 0, at = m->active->pid;
    if (backmux_proc_foreground_group(at, &fg) == 0 && fg > 0) at = fg;
    if (backmux_proc_cwd(at, cwd, n) != 0 && backmux_proc_cwd(m->active->pid, cwd, n) != 0) cwd[0] = '\0';
}

/* A new pane (prefix Enter): the person's shell, started
 * in the background in the active pane's working directory, then attached
 * at the free place at, or with at -1 where a new pane goes in the zone
 * in view (mux_new_place). Why the active pane's directory: the pane you
 * are in is almost always where the next one is wanted (Zellij does the
 * same; tmux uses the session's). */
void mux_new_terminal(struct mux *m, int at) {
    if (mux_pane_total(m) >= MUX_MAX_PANES) {
        mux_notice(m, MUX_PANES_FULL);
        return;
    }
    const char *shell = getenv("SHELL");
    if (!shell || shell[0] != '/' || access(shell, X_OK) != 0) shell = "/bin/sh";
    char cwd[BACKMUX_PATH_MAX];
    mux_active_cwd(m, cwd, sizeof(cwd));
    char err[200], id[ID_STR_LEN + 8];
    const char *args[] = {shell, NULL};
    struct bm_terminal request = {.directory = m->store->base, .argv = args, .cwd = cwd};
    if (!mux_start_terminal(&request, false, id, sizeof(id), err, sizeof(err))) {
        mux_notice(m, "cannot start a terminal: %s", err[0] ? err : "backmux failed");
        return;
    }
    (void)open_pane_id(m, id, "terminal", at);
}

/* Each view is a disposable terminal client. The broker owns the session. */
int backmux_open_agent_view(const char *broker, struct backmux_view *view, char *err, size_t en) {
    char self[BACKMUX_PATH_MAX];
    if (backmux_resolve_self_executable_path("backmux", self, sizeof(self)) != 0) {
        snprintf(err, en, "Cannot locate the Backmux executable.");
        return -1;
    }
    char cwd[BACKMUX_PATH_MAX] = "";
    struct backmux_store st;
    if (backmux_ensure_user_store_for_current_user(&st) != 0) {
        snprintf(err, en, "Cannot open the process store.");
        return -1;
    }
    struct backmux_run_record r;
    char rpath[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(st.record_dir, broker, &r, rpath, sizeof(rpath)) == 0) {
        for (int i = 3; i + 1 < r.recipe.argc && r.recipe.argv && r.recipe.argv[i]; i++) {
            if (!strcmp(r.recipe.argv[i], "--")) break;
            if (!strcmp(r.recipe.argv[i], "--cwd") && r.recipe.argv[i + 1]) {
                snprintf(cwd, sizeof(cwd), "%s", r.recipe.argv[i + 1]);
                break;
            }
        }
        if (!cwd[0] && r.recipe.has_working) snprintf(cwd, sizeof(cwd), "%s", r.recipe.working);
        backmux_free_run_record(&r);
    }
    const char *args[] = {self, "interface", "-r", broker, NULL};
    struct bm_terminal request = {.directory = st.base, .argv = args, .cwd = cwd,
                                  .auto_remove = true, .cleanup = &view->cleanup};
    return mux_start_terminal(&request, false, view->id, sizeof(view->id), err, en) ? 0 : -1;
}

void backmux_release_view(struct backmux_view *view, bool end) {
    if (view->cleanup) {
        bm_view_release(view->cleanup, end);
        view->cleanup = NULL;
        view->id[0] = '\0';
        return;
    }
    /* The compatibility CLI returns only a process ID. */
    if (!end || !backmux_valid_id(view->id)) return;
    char *args[] = {"end", view->id, NULL};
    (void)mux_run_self(args, NULL, 0, NULL, 0);
}
