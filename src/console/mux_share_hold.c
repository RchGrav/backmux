#include "mux_share_int.h"
#include "mux_links.h"

/* console/mux_share_hold.c - a pane's connection moves between workspaces
 * through the primary: the workspace that shows the pane's zone wants it,
 * the one that holds it lets go, and then the first connects
 * (mux_share_int.h). */

static void let_go(struct pane *p) {
    if (p->wfd >= 0 && p->wfd != p->rfd) close(p->wfd);
    if (p->rfd >= 0) close(p->rfd);
    p->rfd = p->wfd = -1;
    p->out_start = p->out_end = 0;
    p->detach_ms = 0;
}

static void connect_pane(struct mux *m, struct pane *p) {
    struct pane *np = mux_open_id(m, p->id, p->name);
    if (!np) return;
    backmux_screen_free(p->scr);
    p->scr = np->scr, np->scr = NULL;
    p->rfd = np->rfd, p->wfd = np->wfd, np->rfd = np->wfd = -1;
    p->heard = np->heard;
    snprintf(p->sock, sizeof(p->sock), "%s", np->sock);
    mux_pane_free(np);
    mux_relayout(m);
}

/* ---- the primary's records of connections and zones ------------------------- */

static struct hold *hold_of(struct mux_share *sh, const char *id) {
    struct hold *spare = NULL;
    for (int i = 0; i < HOLDS; i++) {
        if (sh->holds[i].id[0] && !strcmp(sh->holds[i].id, id)) return &sh->holds[i];
        if (!sh->holds[i].id[0] && !spare) spare = &sh->holds[i];
    }
    if (!spare) return NULL;
    snprintf(spare->id, sizeof(spare->id), "%s", id);
    spare->by = spare->wanted = NOBODY;
    return spare;
}

void share_on_release(struct mux *m, const char *id);
void share_on_take(struct mux *m, const char *id);

static void tell(struct mux *m, int who, const char *verb, const char *id) {
    if (who == SELF) (!strcmp(verb, "take") ? share_on_take : share_on_release)(m, id);
    else if (who >= 0) share_say(m, who, "%s id=%s", verb, id);
}

void share_prim_hold(struct mux *m, int who, const char *id, bool held) {
    struct hold *h = hold_of(m->share, id);
    if (!h) return;
    if (held) {
        h->by = who;
        return;
    }
    if (h->by == who) h->by = NOBODY;
    if (h->wanted != NOBODY && h->by == NOBODY) {
        int to = h->wanted;
        h->wanted = NOBODY;
        h->by = to;
        tell(m, to, "take", id);
    }
}

void share_prim_want(struct mux *m, int who, const char *id) {
    struct mux_share *sh = m->share;
    int at = -1, pid = who == SELF ? (int)getpid() : who >= 0 ? sh->peer_pid[who] : 0;
    /* Only the workspace that shows the pane's zone connects to it. */
    if (!share_find_id(m, id, &at) || !pid || sh->zone_pid[zone_of(at)] != pid) return;
    struct hold *h = hold_of(sh, id);
    if (!h) return;
    if (h->by == NOBODY || h->by == who) {
        h->by = who;
        tell(m, who, "take", id);
        return;
    }
    h->wanted = who;
    tell(m, h->by, "release", id);
}

void share_prim_shows(struct mux *m, int who, int pid, int z) {
    struct mux_share *sh = m->share;
    for (int i = 0; i < MUX_ZONES; i++)
        if (sh->zone_pid[i] == pid && i != z) {
            sh->zone_pid[i] = 0;
            share_say(m, -1, "shown z=%d pid=0", i);
        }
    if (z >= 0 && z < MUX_ZONES && (sh->zone_pid[z] == 0 || sh->zone_pid[z] == pid)) {
        sh->zone_pid[z] = pid;
        share_say(m, -1, "shown z=%d pid=%d", z, pid);
    }
    if (who >= 0) sh->peer_pid[who] = pid;
}

void share_on_release(struct mux *m, const char *id) {
    struct pane *p = share_find_id(m, id, NULL);
    if (p && connected(p)) let_go(p);
    m->advertise = true;
    share_list_drop(m->share->held, &m->share->nheld, id);
    if (primary(m)) share_prim_hold(m, SELF, id, false);
    else share_say(m, -1, "drop id=%s", id);
}

void share_on_take(struct mux *m, const char *id) {
    struct mux_share *sh = m->share;
    share_list_drop(sh->wanting, &sh->nwanting, id);
    struct pane *p = share_find_id(m, id, NULL);
    if (p && !connected(p)) connect_pane(m, p);
    bool ok = p && connected(p);
    m->advertise = true;
    if (ok) share_list_add(sh->held, &sh->nheld, id);
    if (primary(m)) share_prim_hold(m, SELF, id, ok);
    else share_say(m, -1, "%s id=%s", ok ? "hold" : "drop", id);
}

void share_say_held(struct mux *m, const char *id, bool held) {
    if (primary(m)) share_prim_hold(m, SELF, id, held);
    else share_say(m, -1, "%s id=%s", held ? "hold" : "drop", id);
}

/* ---- the panes nobody holds --------------------------------------------------- */

static bool held_anywhere(const struct mux_share *sh, const char *id) {
    for (int i = 0; i < HOLDS; i++)
        if (sh->holds[i].id[0] && !strcmp(sh->holds[i].id, id)) return sh->holds[i].by != NOBODY;
    return false;
}

static void remove_pane(struct mux *m, int s) {
    struct pane *p = m->base[s];
    m->base[s] = NULL;
    share_drop_pane(m, p);
    m->advertise = m->dirty = true;
}

/* A pane that no workspace holds has no connection that would close when
 * its process ends: the primary asks the process's record, as the Record
 * Manager does (docs/linked-workspaces.md, section 5, rule 7). */
void share_prim_check(struct mux *m) {
    for (int s = 0; s < MUX_SLOTS; s++) {
        struct pane *p = m->base[s];
        if (!p || !p->id[0] || connected(p) || held_anywhere(m->share, p->id)) continue;
        int cat = mux_record_pick(m, p->id, NULL);
        if (cat < 0 || cat == PK_ENDED) remove_pane(m, s);
    }
}

/* Another terminal attached the process plainly: its pane leaves the map.
 * A workspace that held it sees its connection close as well. */
void share_prim_attached(struct mux *m, const char *id) {
    int at = -1;
    struct pane *p = share_find_id(m, id, &at);
    if (!p || connected(p)) return; /* held here: the connection closes, and the pane goes as it ends */
    mux_links_note_place(m, id, at, p->name); /* when another machine took it */
    remove_pane(m, at);
    share_settle(m);
}

/* The process comes back to the place it left, when that place is free and
 * the process is still a running terminal (docs/linked-workspaces.md,
 * section 9, rule 6); otherwise it runs on, unshown. The workspace that
 * shows the place's zone connects it. */
void share_prim_return(struct mux *m, const char *id) {
    int slot = -1;
    char name[ALIAS_MAX_LEN + 1];
    if (!mux_links_take_place(m, id, &slot, name, sizeof(name))) return;
    if (slot < 0 || slot >= MUX_SLOTS || m->base[slot] || share_find_id(m, id, NULL)) return;
    if (mux_record_pick(m, id, NULL) != PK_TTY) return;
    struct pane *p = share_unheld_pane(id, name);
    if (!p) return;
    m->base[slot] = p;
    m->advertise = m->dirty = true;
    mux_relayout(m);
}
