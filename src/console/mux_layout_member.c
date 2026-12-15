/* console/mux_layout_member.c - one pane of a layout (mux_layouts.c): its
 * process found by its ID, else (a pane line with no ID) by its name, and
 * taken, attached or started. A layout never starts a second copy of a
 * process: what runs is taken, from wherever it is shown. The one
 * exception is a saved process whose multi setting is on and that a pane
 * outside the zone being loaded shows: the load starts a new process from
 * its launch recipe, named NAME-2, NAME-3, ... (runtime/launch_copy.c). An
 * unsaved process that ended starts again under its ID; when purge removed
 * its record, from the copy of the record the layout holds (backmux layout
 * _start). A linked machine's layout takes that machine's running
 * terminals and starts nothing (docs/linked-workspaces.md, section 8,
 * rule 11). */
#include "mux.h"
#include "backmux/app.h"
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

/* The record of the pane: by its ID when the layout gives one, else the
 * process with its name. False when no record has it. */
static bool find_record(const struct mux *m, const struct mux_lay_pane *lp, struct backmux_run_record *r) {
    char path[BACKMUX_PATH_MAX];
    if (lp->id[0]) return backmux_load_record_by_id(m->store->record_dir, lp->id, r, path, sizeof(path)) == 0;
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
    const char *args[] = {shell, NULL};
    struct bm_terminal request = {.directory = m->store->base, .argv = args, .cwd = cwd, .name = name};
    if (!mux_start_terminal(&request, false, id, sizeof(id), err, sizeof(err))) {
        *why = "the shell did not start";
        return NULL;
    }
    return mux_open_id(m, id, name);
}

/* backmux layout _start ID LAYOUT: an unsaved process again under its ID,
 * its record first restored from the layout when it is gone. */
static struct pane *start_unsaved(struct mux *m, const char *layout, const char *id, const char *name, const char **why) {
    static char said[200]; /* the failure, read before the next pane's */
    char *args[] = {"layout", "_start", (char *)id, (char *)layout, NULL};
    if (mux_run_self(args, said, sizeof(said), NULL, 0) != 0) {
        *why = said[0] ? said : "it did not start";
        return NULL;
    }
    return mux_open_id(m, id, name);
}

/* A copy of record r: a running terminal named NAME-N (N digits), the name
 * runtime/launch_copy.c gives a new process from a record whose multi
 * setting is on.
 * One shown in zone z is the one taken; else one shown nowhere. */
struct copy_of {
    const struct mux *m;
    const char *name;
    int z;
    char id[ID_STR_LEN], name_of[ALIAS_MAX_LEN + 1];
    bool in_zone;
};

static int match_copy(const char *id, const char *path, struct backmux_run_record *r, void *ctx) {
    (void)path;
    struct copy_of *w = ctx;
    size_t n = strlen(w->name);
    if (!r || !r->has_name || strncmp(r->name, w->name, n) || r->name[n] != '-' || !r->name[n + 1] ||
        strspn(r->name + n + 1, "0123456789") != strlen(r->name + n + 1) || !r->recipe.mode_tty || ended(r))
        return 0;
    int at = -1;
    for (int s = 0; s < MUX_SLOTS && at < 0; s++)
        if (w->m->base[s] && !strcmp(w->m->base[s]->id, id)) at = s;
    if (at >= 0 && mux_slot_window(at) / 9 != w->z) return 0; /* another zone's */
    if (!w->id[0] || at >= 0) {
        snprintf(w->id, sizeof(w->id), "%s", id);
        snprintf(w->name_of, sizeof(w->name_of), "%s", r->name);
        w->in_zone = at >= 0;
    }
    return w->in_zone;
}

/* backmux manager launch ID: a new process from the launch recipe of a
 * record whose multi setting is on. */
static struct pane *new_copy(struct mux *m, const struct backmux_run_record *r, const char *cwd, const char **why) {
    static char said[200];
    char id[ID_STR_LEN + 8];
    char *args[] = {"manager", "launch", (char *)r->id, (char *)mux_links_local_id(m->active), NULL};
    if (mux_run_self_in(cwd && cwd[0] ? cwd : NULL, args, said, sizeof(said), id, sizeof(id)) != 0 || !backmux_valid_id(id)) {
        *why = said[0] ? said : "a new process from its launch recipe did not start";
        return NULL;
    }
    return mux_open_id(m, id, r->name);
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

struct pane *mux_layout_member(struct mux *m, const char *machine, const char *layout, int z, const struct mux_lay_pane *lp,
                               const char *cwd, int *how, const char **why) {
    if (machine) return linked_member(m, machine, lp, how, why);
    struct backmux_run_record r;
    if (!find_record(m, lp, &r)) {
        struct pane *p = NULL;
        if (lp->id[0]) { /* purge removed its record */
            *how = LAY_STARTED;
            p = start_unsaved(m, layout, lp->id, lp->name, why);
        } else {
            *how = LAY_NEW;
            p = new_shell(m, lp->name, cwd, why);
        }
        if (p) mux_pane_identify(m, p);
        return p;
    }
    struct pane *p = NULL;
    int at = -1;
    for (int s = 0; s < MUX_SLOTS && at < 0; s++)
        if (m->base[s] && !strcmp(m->base[s]->id, r.id)) at = s;
    bool copy = at >= 0 && r.saved && r.recipe.allow_multi && mux_slot_window(at) / 9 != z;
    if (at >= 0 && !copy) {
        *how = LAY_TAKEN;
        p = m->base[at];
    } else if (!r.recipe.mode_tty) {
        *why = "it has no terminal";
    } else if (copy) { /* another zone shows it: a copy of it, as a load before left it, else a new one */
        struct copy_of w = {m, r.name, z, "", "", false};
        (void)backmux_for_each_record(m->store->record_dir, match_copy, &w);
        for (int s = 0; s < MUX_SLOTS && w.in_zone && !p; s++)
            if (m->base[s] && !strcmp(m->base[s]->id, w.id)) p = m->base[s];
        *how = p ? LAY_TAKEN : w.id[0] ? LAY_ATTACHED : LAY_STARTED;
        if (!p) p = w.id[0] ? mux_open_id(m, w.id, w.name_of) : new_copy(m, &r, cwd, why);
    } else if (!ended(&r)) {
        *how = LAY_ATTACHED;
        p = mux_open_id(m, r.id, r.name);
    } else if (r.saved) {
        *how = LAY_STARTED;
        if (mux_start_again(m, r.id, r.name, true, false)) p = mux_open_id(m, r.id, r.name);
    } else {
        *how = LAY_STARTED;
        p = start_unsaved(m, layout, r.id, r.name, why);
    }
    if (!p && !*why) *why = "attachment failed";
    if (p && *how != LAY_TAKEN) mux_pane_identify(m, p);
    backmux_free_run_record(&r);
    return p;
}
