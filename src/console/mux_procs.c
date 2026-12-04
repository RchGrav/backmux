/* console/mux_procs.c - what a process record is now (a running terminal,
 * a running process without a terminal, ended), the bar's counters and
 * load, and opening a record as a pane: attach, view, or start again. The
 * Record Manager (mux_manager.c) lists the records and calls these. */
#include "mux.h"

#define MUX_RECORDING_SIZE_MS 5000

/* Whether a record's process runs now. A console's broker and program must
 * both be there (backmux_console_record_alive); a process without a console is
 * taken at its pid's word. Ended: it says so, or it is gone. */
static bool record_running(const struct backmux_run_record *r) {
    if (r->has_exit_code || r->has_ended_at || (r->has_state && strcmp(r->state, "running") != 0)) return false;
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
    p->tty = r->recipe.mode_tty;
    p->pipe = r->has_console && !r->recipe.mode_tty;
    p->shell = r->recipe.mode_shell;
    p->exit_code = r->has_exit_code ? r->exit_code : -1;
    char boot[128];
    const char *now = backmux_boot_id_or_null(boot);
    p->lost = !r->has_exit_code && r->has_boot && now && strcmp(r->boot_id, now) != 0;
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

static int count_cb(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    (void)path;
    struct mux *m = ctx;
    if (!r) return 0;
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

/* Once a second while the bar or the name bars are up: the counts, the
 * machine's load, every pane's. */
void mux_refresh_stats(struct mux *m) {
    if (m->now < m->next_stats) return;
    m->next_stats = m->now + MUX_STATS_MS;
    m->n_tty = m->n_scroll = m->n_ended = 0;
    (void)backmux_for_each_record(m->store->record_dir, count_cb, m);
    if (mux_bar_on(m) && m->now >= m->next_recording_size) {
        m->next_recording_size = m->now + MUX_RECORDING_SIZE_MS;
        if (backmux_recording_disk_bytes(m->store, &m->recording_bytes) != 0) m->recording_bytes = 0;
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
            mux_pane_identify(m, m->base[i]);
            mux_pane_load(m->base[i], m->now);
        }
    m->dirty = true;
}

/* A process as a pane, by its record's console - not placed yet. NULL
 * (and a notice saying why) when it has no record or no console. */
struct pane *mux_open_id(struct mux *m, const char *id, const char *fallback_name) {
    struct backmux_run_record r;
    char path[BACKMUX_PATH_MAX];
    if (backmux_load_record_by_id(m->store->record_dir, id, &r, path, sizeof(path)) != 0) {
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
    struct pane *np = mux_pane_open(id, name, sock, m->arows, m->tcols, &why);
    if (!np) mux_notice(m, "cannot attach %s: %s", name, why ? why : "console unavailable");
    return np;
}

/* Start the retained process before attaching its pane. */
bool mux_start_again(struct mux *m, const char *id, const char *name, bool tty, bool pipe) {
    char err[200], out[ID_STR_LEN + 8];
    char *args[] = {tty ? "-dt" : pipe ? "-di" : "-d", (char *)id, NULL};
    char *from_pane[] = {"manager", "relaunch", (char *)id, m->active ? m->active->id : NULL, NULL};
    struct backmux_run_record record;
    char path[BACKMUX_PATH_MAX];
    bool dynamic = false;
    if (backmux_load_record_by_id(m->store->record_dir, id, &record, path, sizeof(path)) == 0) {
        dynamic = record.dynamic_home;
        backmux_free_run_record(&record);
    }
    if (mux_run_self(dynamic ? from_pane : args, err, sizeof(err), out, sizeof(out)) != 0) {
        mux_notice(m, "cannot start %s: %s", name, err[0] ? err : "backmux failed");
        return false;
    }
    return true;
}

/* A process as a pane, placed where the view puts the next one, and made
 * the active pane. */
static bool open_pane_id(struct mux *m, const char *id, const char *fallback_name) {
    struct pane *np = mux_open_id(m, id, fallback_name);
    if (!np) return false;
    if (mux_add_pane(m, np) != 0) {
        mux_pane_free(np);
        mux_notice(m, "every window is full");
        return false;
    }
    mux_pane_identify(m, np);
    return true;
}

/* A terminal is attached as a pane. A process without a terminal is opened
 * in a pane of its own: a terminal process that runs backmux attach (a
 * program on pipes: its input too) or backmux logs --view -f (a service),
 * with --rm so it leaves no record once closed. An ended process is started
 * again in the background, and shown as a pane when it has a terminal. */
bool mux_launch_pick(struct mux *m, const struct pick *p, int cat) {
    if (cat == PK_TTY)
        for (int s = 0; s < MUX_SLOTS; s++)
            if (m->base[s] && !strcmp(m->base[s]->id, p->id)) { /* already a pane here: select it and show it */
                mux_set_focus(m, m->base[s]);
                mux_relayout(m);
                return true;
            }
    if (mux_pane_total(m) >= MUX_MAX_PANES && (cat != PK_ENDED || p->tty)) {
        mux_notice(m, "pane limit reached (%d)", MUX_MAX_PANES);
        return false;
    }
    char err[200], id[ID_STR_LEN + 8];
    if (cat == PK_TTY) {
        const char *why = NULL;
        struct pane *np = mux_pane_open(p->id, p->name, p->sock, m->arows, m->tcols, &why);
        if (!np) {
            mux_notice(m, "cannot attach %s: %s", p->name, why ? why : "console unavailable");
            return false;
        }
        if (mux_add_pane(m, np) != 0) {
            mux_pane_free(np);
            mux_notice(m, "every window is full");
            return false;
        }
        mux_pane_identify(m, np);
        return true;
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
        char *args[] = {"-dt", "--rm", "--name", vname, "--", self, p->pipe ? "attach" : "logs", (char *)p->id,
                        p->pipe ? NULL : "--view", "-f", NULL};
        char *anon[] = {"-dt", "--rm", "--", self, p->pipe ? "attach" : "logs", (char *)p->id, p->pipe ? NULL : "--view", "-f", NULL};
        if ((mux_run_self(args, err, sizeof(err), id, sizeof(id)) != 0 || !id[0]) &&
            (mux_run_self(anon, err, sizeof(err), id, sizeof(id)) != 0 || !id[0])) {
            mux_notice(m, "cannot open %s: %s", p->name, err[0] ? err : "the viewer did not start");
            return false;
        }
        return open_pane_id(m, id, p->name);
    }
    if (!mux_start_again(m, p->id, p->name, p->tty, p->pipe)) return false;
    if (p->tty) return open_pane_id(m, p->id, p->name);
    mux_notice(m, "started %s", p->name);
    return true;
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

/* A new terminal (prefix Enter): the person's shell, started in the
 * background in the active pane's working directory, then attached where
 * the view puts the next pane. Why the active pane's directory: the pane
 * you are in is almost always where the next one is wanted (Zellij does the
 * same; tmux uses the session's). */
void mux_new_terminal(struct mux *m) {
    if (mux_pane_total(m) >= MUX_MAX_PANES) {
        mux_notice(m, "pane limit reached (%d)", MUX_MAX_PANES);
        return;
    }
    const char *shell = getenv("SHELL");
    if (!shell || shell[0] != '/' || access(shell, X_OK) != 0) shell = "/bin/sh";
    char cwd[BACKMUX_PATH_MAX];
    mux_active_cwd(m, cwd, sizeof(cwd));
    char err[200], id[ID_STR_LEN + 8];
    char *args[] = {"-dt", "--", (char *)shell, NULL};
    if (mux_run_self_in(cwd[0] ? cwd : NULL, args, err, sizeof(err), id, sizeof(id)) != 0 || !id[0]) {
        mux_notice(m, "cannot start a terminal: %s", err[0] ? err : "backmux failed");
        return;
    }
    (void)open_pane_id(m, id, "terminal");
}
