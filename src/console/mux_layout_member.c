/* console/mux_layout_member.c - one pane of a layout (mux_layouts.c): its
 * process found by its saved process's ID, else by its name, and taken,
 * attached or started. A layout never starts a second copy of a process:
 * what runs is taken, from wherever it is shown. A linked machine's layout
 * takes that machine's running terminals and starts nothing
 * (docs/linked-workspaces.md, section 8, rule 11). */
#include "mux.h"
#include "mux_links.h"

struct by_name {
    const char *name;
    char id[ID_STR_LEN];
};

static int match_name(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    (void)path;
    struct by_name *w = ctx;
    if (!r || !r->has_name || strcmp(r->name, w->name) != 0) return 0;
    snprintf(w->id, sizeof(w->id), "%s", id);
    return 1;
}

/* The record of the pane: its saved process when it has one, else the
 * process with its name. False when no record has it. */
static bool find_record(const struct mux *m, const struct mux_lay_pane *lp, struct backmux_run_record *r) {
    char path[BACKMUX_PATH_MAX];
    if (lp->id[0] && backmux_load_record_by_id(m->store->record_dir, lp->id, r, path, sizeof(path)) == 0) {
        if (r->saved) return true;
        backmux_free_run_record(r);
    }
    struct by_name w = {lp->name, ""};
    if (backmux_for_each_record(m->store->record_dir, match_name, &w) != 1) return false;
    return backmux_load_record_by_id(m->store->record_dir, w.id, r, path, sizeof(path)) == 0;
}

static bool ended(const struct backmux_run_record *r) {
    return r->has_exit_code || r->has_ended_at || (r->has_state && strcmp(r->state, "running") != 0) ||
           !r->has_console || !backmux_console_record_alive(r);
}

/* A shell named NAME, started in cwd: a pane of an unsaved process is a
 * labeled terminal. */
static struct pane *new_shell(struct mux *m, const char *name, const char *cwd, const char **why) {
    const char *shell = getenv("SHELL");
    if (!shell || shell[0] != '/' || access(shell, X_OK) != 0) shell = "/bin/sh";
    char err[200], id[ID_STR_LEN + 8];
    char *args[] = {"-dt", "--name", (char *)name, "--", (char *)shell, NULL};
    if (mux_run_self_in(cwd && cwd[0] ? cwd : NULL, args, err, sizeof(err), id, sizeof(id)) != 0 || !backmux_valid_id(id)) {
        *why = "the shell did not start";
        return NULL;
    }
    return mux_open_id(m, id, name);
}

/* The machine's process of the pane, by its ID there when the layout gives
 * one, else by its name; a running terminal first. */
static bool linked_row(const struct mux *m, const char *machine, const struct mux_lay_pane *lp, struct mux_link_row *out) {
    struct mux_link_row *rows = NULL;
    size_t n = mux_links_rows(m, &rows);
    bool found = false;
    for (size_t i = 0; i < n; i++) {
        if (strcmp(rows[i].machine, machine) != 0 || strcmp(lp->id[0] ? rows[i].id : rows[i].name, lp->id[0] ? lp->id : lp->name))
            continue;
        if (!found || (out->kind != PK_TTY && rows[i].kind == PK_TTY)) *out = rows[i], found = true;
    }
    free(rows);
    return found;
}

static struct pane *linked_member(struct mux *m, const char *machine, const struct mux_lay_pane *lp, int *how,
                                  const char **why) {
    struct mux_link_row row;
    if (!linked_row(m, machine, lp, &row)) {
        *why = "not on that machine";
        return NULL;
    }
    for (int s = 0; s < MUX_SLOTS; s++)
        if (m->base[s] && !strcmp(m->base[s]->id, row.id) && !strcmp(m->base[s]->machine, machine)) {
            *how = LAY_TAKEN;
            return m->base[s];
        }
    if (row.kind != PK_TTY) {
        *why = row.kind == PK_ENDED ? "it ended there, and a load starts nothing" : "it has no terminal";
        return NULL;
    }
    *how = LAY_ATTACHED;
    struct pane *p = mux_links_open(m, machine, row.id, row.name[0] ? row.name : lp->name);
    if (!p) *why = "attachment failed";
    return p;
}

struct pane *mux_layout_member(struct mux *m, const char *machine, const struct mux_lay_pane *lp, const char *cwd,
                               int *how, const char **why) {
    if (machine) return linked_member(m, machine, lp, how, why);
    struct backmux_run_record r;
    if (!find_record(m, lp, &r)) {
        *how = LAY_NEW;
        struct pane *p = new_shell(m, lp->name, cwd, why);
        if (p) mux_pane_identify(m, p);
        return p;
    }
    struct pane *p = NULL;
    for (int s = 0; s < MUX_SLOTS && !p; s++)
        if (m->base[s] && !strcmp(m->base[s]->id, r.id)) p = m->base[s];
    if (p) {
        *how = LAY_TAKEN;
    } else if (!r.recipe.mode_tty) {
        *why = "it has no terminal";
    } else if (!ended(&r)) {
        *how = LAY_ATTACHED;
        p = mux_open_id(m, r.id, r.name);
    } else if (r.saved) {
        *how = LAY_STARTED;
        if (mux_start_again(m, r.id, r.name, true, false)) p = mux_open_id(m, r.id, r.name);
    } else if (backmux_argv_is_hosting_shell(r.recipe.argc, r.recipe.argv)) {
        /* an unsaved terminal starts again as its shell, nothing typed */
        char err[200], out[ID_STR_LEN + 8];
        char *args[] = {"layout", "_shell", r.id, NULL};
        *how = LAY_STARTED;
        if (mux_run_self(args, err, sizeof(err), out, sizeof(out)) == 0) p = mux_open_id(m, r.id, r.name);
        else *why = "its shell did not start";
    } else {
        *why = "it ended, and only a saved process starts again";
    }
    if (!p && !*why) *why = "attachment failed";
    if (p && *how != LAY_TAKEN) mux_pane_identify(m, p);
    backmux_free_run_record(&r);
    return p;
}
