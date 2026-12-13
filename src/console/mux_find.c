/* console/mux_find.c - a pane, or a place, by the word for it.
 *
 * One rule wherever a pane is named on this terminal (backmux swap, the
 * layouts' requests): a label ("2C", or "w2C"; "w2" for a window's only
 * pane; "2Cz3" in zone 3), a process name, or a process id, each by the
 * shortest prefix that is unique. An exact
 * name or id wins outright; anything that could mean two things is refused,
 * naming both. Why: a person, a script and an agent can all name a pane the
 * same way, and never move the wrong one. */
#include "mux.h"

/* The pane the word names, or NULL. *slot gets the base place named (a
 * place may be empty: then the pane is NULL and *slot >= 0); *why says why
 * nothing matched or why the word is refused. */
struct pane *mux_find(const struct mux *m, const char *word, int *slot, const char **why) {
    static char msg[160];
    *slot = -1;
    *why = NULL;
    if (!word || !*word) {
        *why = "nothing named";
        return NULL;
    }
    size_t wl = strlen(word);
    for (int i = 0; i < MUX_SLOTS; i++) { /* exact name or id */
        struct pane *p = m->base[i];
        if (p && (!strcmp(p->name, word) || !strcmp(p->id, word))) {
            *slot = i;
            return p;
        }
    }
    int place = mux_parse_position(m, word), zone, win;
    char quad;
    if (place < 0 && backmux_parse_label(word, &zone, &win, &quad) && !quad) {
        char q[5][BACKMUX_LABEL_MAX];
        for (int i = 0; i < 5; i++) backmux_format_label(q[i], sizeof(q[i]), zone, win, i ? "ABCD"[i - 1] : 0);
        snprintf(msg, sizeof(msg), "%.16s has more than one process: say %s, %s, %s or %s", word, q[1], q[2], q[3], q[4]);
        *why = msg;
        return NULL;
    }
    struct pane *hit = NULL;
    int hits = 0, hit_slot = -1;
    char first[ALIAS_MAX_LEN + 1] = "", second[ALIAS_MAX_LEN + 1] = "";
    for (int i = 0; i < MUX_SLOTS; i++) {
        struct pane *p = m->base[i];
        if (!p || (strncmp(p->name, word, wl) != 0 && strncmp(p->id, word, wl) != 0)) continue;
        if (hits == 0) snprintf(first, sizeof(first), "%s", p->name);
        else if (hits == 1) snprintf(second, sizeof(second), "%s", p->name);
        hits++;
        hit = p;
        hit_slot = i;
    }
    if (place >= 0 && hits > 0) {
        char at[BACKMUX_LABEL_MAX];
        mux_quad_label(place, at);
        snprintf(msg, sizeof(msg), "'%s' is both subquad %s and %s: give more of the name", word, at, first);
        *why = msg;
        return NULL;
    }
    if (place >= 0) {
        *slot = place;
        return m->base[place];
    }
    if (hits > 1) {
        snprintf(msg, sizeof(msg), "'%.40s' could be %.32s or %.32s%s: give more of it", word, first, second, hits > 2 ? " (or more)" : "");
        *why = msg;
        return NULL;
    }
    if (hits == 0) {
        snprintf(msg, sizeof(msg), "%s is not a pane in that terminal", word);
        *why = msg;
        return NULL;
    }
    *slot = hit_slot;
    return hit;
}
