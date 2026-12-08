/* console/mux_open.c - backmux NAME typed in a pane (runtime/pane_open.c
 * starts it, then asks "open ID FROM"): the process opens as a new pane
 * where a new terminal goes, and becomes the active pane; the pane it was
 * typed in stays as it is. When it ends while it is still the active pane,
 * the focus goes back to that pane (mux.c, drop_ended). A process shown
 * here already becomes the active pane where it is. A linked machine's
 * process is attached through its link (mux_links.c), and its pane opens
 * once its stream is up (mux_link_wait.c). machine and name: the linked
 * machine that asked, for a process its list does not show yet
 * (runtime/linked_open.c). */
#include "mux.h"
#include "mux_links.h"

static struct pane *pane_of(const struct mux *m, const char *id) {
    for (int s = 0; id && id[0] && s < MUX_SLOTS; s++)
        if (m->base[s] && !strcmp(m->base[s]->id, id)) return m->base[s];
    return NULL;
}

struct pane *mux_back_of(const struct mux *m, const struct pane *p) {
    struct pane *to = p->back[0] ? pane_of(m, p->back) : NULL;
    return to && to != p && !to->ended ? to : NULL;
}

int mux_open_request(struct mux *m, const char *id, const char *from, const char *machine, const char *name, char *why,
                     size_t wn) {
    struct pick pick;
    struct pane *was = pane_of(m, id);
    if (!backmux_valid_id(id)) {
        snprintf(why, wn, "no process ID to open");
        return -1;
    }
    if (was) {
        mux_set_focus(m, was);
        mux_relayout(m);
        return 0;
    }
    char lm[ALIAS_MAX_LEN + 1], ln[ALIAS_MAX_LEN + 1];
    bool linked = mux_links_find(m, id, lm, sizeof(lm), ln, sizeof(ln)); /* a linked machine's */
    int kind = linked ? PK_TTY : mux_record_pick(m, id, &pick);
    if (!linked && kind < 0 && machine && backmux_valid_alias(machine)) { /* no record here: the machine's */
        linked = true, kind = PK_TTY;
        snprintf(lm, sizeof(lm), "%s", machine);
        snprintf(ln, sizeof(ln), "%s", name && backmux_valid_alias(name) ? name : id);
    }
    if (kind != PK_TTY) {
        snprintf(why, wn, "%s", kind == PK_ENDED ? "it has ended" : "it has no terminal to show");
        return -1;
    }
    bool add = m->add_new;
    m->add_new = true; /* where a new terminal goes, never the active pane's place */
    bool ok = linked ? mux_links_attach(m, lm, id, ln) : mux_launch_pick(m, &pick, PK_TTY);
    m->add_new = add;
    struct pane *np = ok ? pane_of(m, id) : NULL;
    if (!np && ok && linked) np = mux_link_waiting(m, id); /* on the map once its stream is up */
    if (!np) {
        snprintf(why, wn, "%s", m->notice[0] ? m->notice : "it could not be shown");
        return -1;
    }
    if (backmux_valid_id(from)) snprintf(np->back, sizeof(np->back), "%s", from);
    return 0;
}
